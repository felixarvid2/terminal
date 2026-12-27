//! What a key press, a mouse event or a paste is in bytes to the program.
//! The rules for keys are those of Alacritty, including the kitty keyboard
//! protocol, which alacritty_terminal keeps the modes of.
//!
//! Parts of this file are adapted from Alacritty's src/input/keyboard.rs,
//! rewritten and shortened. Copyright 2020 The Alacritty Project, licensed
//! under the Apache License 2.0: see LICENSE-ALACRITTY.

use alacritty_terminal::term::TermMode;
use winit::{
    event::ElementState,
    keyboard::{Key, KeyLocation, ModifiersState, NamedKey},
};

pub struct KeyPress<'a> {
    pub key: &'a Key,
    /// The key as it would be without Shift, Ctrl and the like.
    pub plain: &'a Key,
    pub text: &'a str,
    pub location: KeyLocation,
    pub state: ElementState,
    pub repeat: bool,
}

pub fn encode(k: &KeyPress, mods: ModifiersState, mode: TermMode) -> Vec<u8> {
    let released = k.state == ElementState::Released;
    let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    if released {
        let plain_text = matches!(k.key, Key::Named(NamedKey::Enter | NamedKey::Tab | NamedKey::Backspace));
        if !mode.contains(TermMode::REPORT_EVENT_TYPES) || (plain_text && !all) {
            return Vec::new();
        }
        return sequence(k, mods, mode).unwrap_or_default();
    }
    if let Some(bytes) = legacy(k, mods, mode) {
        return bytes;
    }
    if needs_sequence(k, mods, mode) {
        return sequence(k, mods, mode).unwrap_or_default();
    }
    let mut out = Vec::with_capacity(k.text.len() + 1);
    // Alt is a leading escape, as in xterm.
    if mods.alt_key() && !k.text.is_empty() {
        out.push(0x1b);
    }
    out.extend_from_slice(k.text.as_bytes());
    out
}

/// Keys that have had their own bytes since long before kitty's protocol.
fn legacy(k: &KeyPress, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let kitty = mode.intersects(TermMode::REPORT_ALL_KEYS_AS_ESC | TermMode::DISAMBIGUATE_ESC_CODES);
    let Key::Named(named) = k.key else { return None };
    if !mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC) && mods.is_empty() {
        match named {
            NamedKey::Enter => return Some(b"\r".into()),
            NamedKey::Backspace => return Some(b"\x7f".into()),
            NamedKey::Tab => return Some(b"\t".into()),
            _ => {}
        }
    }
    if kitty {
        return None;
    }
    let alt = |b: &[u8]| {
        let mut v = if mods.alt_key() { vec![0x1b] } else { Vec::new() };
        v.extend_from_slice(b);
        Some(v)
    };
    match named {
        NamedKey::Tab if mods.shift_key() => alt(b"\x1b[Z"),
        NamedKey::Tab => alt(b"\t"),
        NamedKey::Enter => alt(b"\r"),
        NamedKey::Escape => alt(b"\x1b"),
        NamedKey::Backspace if mods.control_key() => alt(b"\x08"),
        NamedKey::Backspace => alt(b"\x7f"),
        _ => None,
    }
}

fn needs_sequence(k: &KeyPress, mods: ModifiersState, mode: TermMode) -> bool {
    if mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC) {
        return true;
    }
    let ambiguous = matches!(k.key, Key::Named(NamedKey::Escape))
        || k.location == KeyLocation::Numpad
        || (!mods.is_empty()
            && (mods != ModifiersState::SHIFT
                || matches!(k.key, Key::Named(NamedKey::Tab | NamedKey::Enter | NamedKey::Backspace))));
    match k.key {
        _ if mode.contains(TermMode::DISAMBIGUATE_ESC_CODES) && ambiguous => true,
        // Named keys, except those that are text (Space).
        Key::Named(named) => named.to_text().is_none(),
        _ => k.text.is_empty(),
    }
}

/// CSI number ; modifiers : event ; text u, or the older forms of the same.
fn sequence(k: &KeyPress, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let kitty = mode.intersects(
        TermMode::REPORT_ALL_KEYS_AS_ESC | TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_EVENT_TYPES,
    );
    let released = k.state == ElementState::Released;
    let event_type = mode.contains(TermMode::REPORT_EVENT_TYPES) && (k.repeat || released);
    let text = Some(k.text).filter(|t| {
        mode.contains(TermMode::REPORT_ASSOCIATED_TEXT) && !released && !t.is_empty() && !t.chars().any(char::is_control)
    });

    let mut modifiers = u8::from(mods.shift_key())
        | u8::from(mods.alt_key()) << 1
        | u8::from(mods.control_key()) << 2
        | u8::from(mods.super_key()) << 3;

    let (payload, end) = numpad(k, kitty)
        .or_else(|| functional(k, kitty, modifiers != 0 || event_type || text.is_some(), mode))
        .or_else(|| control(k, mode, &mut modifiers))
        .or_else(|| textual(k, mode, mods, text))?;

    let mut out = format!("\x1b[{payload}");
    if modifiers != 0 || event_type || text.is_some() {
        out.push_str(&format!(";{}", modifiers + 1));
    }
    if event_type {
        out.push_str(if released { ":3" } else { ":2" });
    }
    if let Some(text) = text {
        let codes: Vec<String> = text.chars().map(|c| (c as u32).to_string()).collect();
        out.push_str(&format!(";{}", codes.join(":")));
    }
    // SS3 for F1-F4 and, in application mode, the arrows: only without
    // modifiers, which `functional` has seen to.
    if end == 'o' {
        return Some(format!("\x1bO{payload}").into_bytes());
    }
    out.push(end);
    Some(out.into_bytes())
}

fn numpad(k: &KeyPress, kitty: bool) -> Option<(String, char)> {
    if k.location != KeyLocation::Numpad || !kitty {
        return None;
    }
    let code = match k.key {
        Key::Character(c) => match c.as_str() {
            d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => 57399 + u32::from(d.as_bytes()[0] - b'0'),
            "." | "," => 57409,
            "/" => 57410,
            "*" => 57411,
            "-" => 57412,
            "+" => 57413,
            "=" => 57415,
            _ => return None,
        },
        Key::Named(n) => match n {
            NamedKey::Enter => 57414,
            NamedKey::ArrowLeft => 57417,
            NamedKey::ArrowRight => 57418,
            NamedKey::ArrowUp => 57419,
            NamedKey::ArrowDown => 57420,
            NamedKey::PageUp => 57421,
            NamedKey::PageDown => 57422,
            NamedKey::Home => 57423,
            NamedKey::End => 57424,
            NamedKey::Insert => 57425,
            NamedKey::Delete => 57426,
            _ => return None,
        },
        _ => return None,
    };
    Some((code.to_string(), 'u'))
}

fn functional(k: &KeyPress, kitty: bool, extended: bool, mode: TermMode) -> Option<(String, char)> {
    let Key::Named(named) = k.key else { return None };
    // Letters: CSI 1;5A, CSI A, or SS3 A in application mode ('o' marks it).
    let letter = |c: char, app: bool| {
        Some(if extended {
            ("1".to_string(), c)
        } else if app {
            (c.to_string(), 'o')
        } else {
            (String::new(), c)
        })
    };
    let cursor = mode.contains(TermMode::APP_CURSOR);
    let number = |n: u32| Some((n.to_string(), '~'));
    let f = !kitty;
    match named {
        NamedKey::ArrowUp => letter('A', cursor),
        NamedKey::ArrowDown => letter('B', cursor),
        NamedKey::ArrowRight => letter('C', cursor),
        NamedKey::ArrowLeft => letter('D', cursor),
        NamedKey::Home => letter('H', cursor),
        NamedKey::End => letter('F', cursor),
        NamedKey::Insert => number(2),
        NamedKey::Delete => number(3),
        NamedKey::PageUp => number(5),
        NamedKey::PageDown => number(6),
        NamedKey::F1 => letter('P', f),
        NamedKey::F2 => letter('Q', f),
        // CSI R would be a cursor position report.
        NamedKey::F3 if kitty => number(13),
        NamedKey::F3 => letter('R', f),
        NamedKey::F4 => letter('S', f),
        NamedKey::F5 => number(15),
        NamedKey::F6 => number(17),
        NamedKey::F7 => number(18),
        NamedKey::F8 => number(19),
        NamedKey::F9 => number(20),
        NamedKey::F10 => number(21),
        NamedKey::F11 => number(23),
        NamedKey::F12 => number(24),
        NamedKey::F13 => number(25),
        NamedKey::F14 => number(26),
        NamedKey::F15 => number(28),
        NamedKey::F16 => number(29),
        NamedKey::F17 => number(31),
        NamedKey::F18 => number(32),
        NamedKey::F19 => number(33),
        NamedKey::F20 => number(34),
        NamedKey::ContextMenu if kitty => Some(("57363".into(), 'u')),
        NamedKey::ContextMenu => number(29),
        _ => None,
    }
}

/// The keys that are control characters, and with everything reported also
/// the modifier keys themselves.
fn control(k: &KeyPress, mode: TermMode, modifiers: &mut u8) -> Option<(String, char)> {
    let Key::Named(named) = k.key else { return None };
    let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let right = k.location == KeyLocation::Right;
    let pick = |l: u32, r: u32| if right { r } else { l };
    let (code, own) = match named {
        NamedKey::Tab => (9, 0),
        NamedKey::Enter => (13, 0),
        NamedKey::Escape => (27, 0),
        NamedKey::Space => (32, 0),
        NamedKey::Backspace => (127, 0),
        NamedKey::Shift if all => (pick(57441, 57447), 1),
        NamedKey::Control if all => (pick(57442, 57448), 4),
        NamedKey::Alt if all => (pick(57443, 57449), 2),
        NamedKey::Super if all => (pick(57444, 57450), 8),
        NamedKey::CapsLock if all => (57358, 0),
        NamedKey::ScrollLock if all => (57359, 0),
        NamedKey::NumLock if all => (57360, 0),
        _ => return None,
    };
    // winit tells about the modifier after the key; the protocol wants it with it.
    if k.state == ElementState::Pressed {
        *modifiers |= own;
    } else {
        *modifiers &= !own;
    }
    Some((code.to_string(), 'u'))
}

fn textual(k: &KeyPress, mode: TermMode, mods: ModifiersState, text: Option<&str>) -> Option<(String, char)> {
    let Key::Character(c) = k.key else { return None };
    let mut chars = c.chars();
    let (Some(shown), None) = (chars.next(), chars.next()) else {
        // Several characters from one key: only as text.
        return text.map(|_| ("0".to_string(), 'u'));
    };
    let plain = match k.plain {
        Key::Character(p) => p.chars().next().unwrap_or(shown),
        _ => shown.to_lowercase().next().unwrap_or(shown),
    };
    let mut payload = (plain as u32).to_string();
    if mode.contains(TermMode::REPORT_ALTERNATE_KEYS) && mods.shift_key() && shown != plain {
        payload.push_str(&format!(":{}", shown as u32));
    }
    Some((payload, 'u'))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MouseKind {
    Press,
    Release,
    Move,
}

/// Buttons as the protocol numbers them: 0-2 the buttons, 3 none, 64 and up
/// the wheel. Rows and columns from 0.
pub fn mouse(button: u8, kind: MouseKind, col: usize, row: usize, mods: ModifiersState, mode: TermMode) -> Vec<u8> {
    let mut code = button
        + if mods.shift_key() { 4 } else { 0 }
        + if mods.alt_key() { 8 } else { 0 }
        + if mods.control_key() { 16 } else { 0 };
    if kind == MouseKind::Move {
        code += 32;
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if kind == MouseKind::Release { 'm' } else { 'M' };
        return format!("\x1b[<{code};{};{}{end}", col + 1, row + 1).into_bytes();
    }
    if kind == MouseKind::Release {
        code = code & !3 | 3;
    }
    let utf8 = mode.contains(TermMode::UTF8_MOUSE);
    let max = if utf8 { 2015 } else { 223 };
    if col >= max || row >= max {
        return Vec::new();
    }
    let mut out = vec![0x1b, b'[', b'M', 32 + code];
    for pos in [col, row] {
        let v = 33 + pos as u32;
        match char::from_u32(v) {
            Some(c) if utf8 && v >= 128 => out.extend(c.encode_utf8(&mut [0; 4]).bytes()),
            _ => out.push(v as u8),
        }
    }
    out
}

pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    // Control characters are keys to the program: they would end the paste,
    // rub out what is seen before them or stop what is running.
    let keep = |c: &char| !c.is_control() || matches!(c, '\n' | '\r' | '\t');
    let text: String = text.chars().filter(keep).collect();
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) { format!("\x1b[200~{text}\x1b[201~").into_bytes() } else { text.into_bytes() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::keyboard::SmolStr;

    const NONE: ModifiersState = ModifiersState::empty();
    const SHIFT: ModifiersState = ModifiersState::SHIFT;
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const ALT: ModifiersState = ModifiersState::ALT;

    fn named(key: NamedKey, mods: ModifiersState, mode: TermMode) -> String {
        let text = key.to_text().unwrap_or("").to_string();
        press(&Key::Named(key), &Key::Named(key), &text, mods, mode)
    }

    fn press(key: &Key, plain: &Key, text: &str, mods: ModifiersState, mode: TermMode) -> String {
        let k = KeyPress { key, plain, text, location: KeyLocation::Standard, state: ElementState::Pressed, repeat: false };
        String::from_utf8(encode(&k, mods, mode)).unwrap()
    }

    fn ch(c: &str, plain: &str, text: &str, mods: ModifiersState, mode: TermMode) -> String {
        press(&Key::Character(SmolStr::new(c)), &Key::Character(SmolStr::new(plain)), text, mods, mode)
    }

    #[test]
    fn as_in_xterm() {
        let m = TermMode::NONE;
        assert_eq!(ch("å", "å", "å", NONE, m), "å");
        assert_eq!(ch("c", "c", "\x03", CTRL, m), "\x03");
        assert_eq!(ch("b", "b", "b", ALT, m), "\x1bb");
        assert_eq!(named(NamedKey::Space, NONE, m), " ");
        assert_eq!(named(NamedKey::Enter, SHIFT, m), "\r");
        assert_eq!(named(NamedKey::Enter, ALT, m), "\x1b\r");
        assert_eq!(named(NamedKey::Tab, SHIFT, m), "\x1b[Z");
        assert_eq!(named(NamedKey::Backspace, NONE, m), "\x7f");
        assert_eq!(named(NamedKey::Escape, NONE, m), "\x1b");
        assert_eq!(named(NamedKey::ArrowUp, NONE, m), "\x1b[A");
        assert_eq!(named(NamedKey::ArrowUp, NONE, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(named(NamedKey::ArrowLeft, CTRL, TermMode::APP_CURSOR), "\x1b[1;5D");
        assert_eq!(named(NamedKey::Home, NONE, m), "\x1b[H");
        assert_eq!(named(NamedKey::Delete, NONE, m), "\x1b[3~");
        assert_eq!(named(NamedKey::Delete, SHIFT, m), "\x1b[3;2~");
        assert_eq!(named(NamedKey::F1, NONE, m), "\x1bOP");
        assert_eq!(named(NamedKey::F1, CTRL, m), "\x1b[1;5P");
        assert_eq!(named(NamedKey::F5, NONE, m), "\x1b[15~");
        assert_eq!(named(NamedKey::Shift, SHIFT, m), "");
    }

    #[test]
    fn the_kitty_protocol() {
        let d = TermMode::DISAMBIGUATE_ESC_CODES;
        // Shift+Enter: a new line in Claude Code and others.
        assert_eq!(named(NamedKey::Enter, SHIFT, d), "\x1b[13;2u");
        assert_eq!(named(NamedKey::Enter, NONE, d), "\r");
        assert_eq!(named(NamedKey::Escape, NONE, d), "\x1b[27u");
        assert_eq!(ch("c", "c", "\x03", CTRL, d), "\x1b[99;5u");
        assert_eq!(ch("A", "a", "A", SHIFT, d), "A");
        assert_eq!(ch("a", "a", "a", NONE, d), "a");
        assert_eq!(named(NamedKey::ArrowUp, NONE, d), "\x1b[A");
        assert_eq!(named(NamedKey::F3, NONE, d), "\x1b[13~");

        let all = TermMode::KITTY_KEYBOARD_PROTOCOL;
        assert_eq!(ch("a", "a", "a", NONE, all), "\x1b[97;1;97u");
        assert_eq!(ch("A", "a", "A", SHIFT, all), "\x1b[97:65;2;65u");
        assert_eq!(named(NamedKey::Shift, NONE, all), "\x1b[57441;2u");

        let key = Key::Character(SmolStr::new("a"));
        let mut k = KeyPress { key: &key, plain: &key, text: "a", location: KeyLocation::Standard, state: ElementState::Released, repeat: false };
        assert_eq!(encode(&k, NONE, all), b"\x1b[97;1:3u");
        assert!(encode(&k, NONE, d).is_empty());
        k.state = ElementState::Pressed;
        k.repeat = true;
        assert_eq!(encode(&k, NONE, d | TermMode::REPORT_EVENT_TYPES), b"a");
        assert_eq!(encode(&k, NONE, all), b"\x1b[97;1:2;97u");
    }

    #[test]
    fn mouse_reports() {
        assert_eq!(mouse(0, MouseKind::Press, 0, 0, NONE, TermMode::SGR_MOUSE), b"\x1b[<0;1;1M");
        assert_eq!(mouse(0, MouseKind::Release, 299, 4, CTRL, TermMode::SGR_MOUSE), b"\x1b[<16;300;5m");
        assert_eq!(mouse(65, MouseKind::Press, 1, 1, NONE, TermMode::SGR_MOUSE), b"\x1b[<65;2;2M");
        assert_eq!(mouse(3, MouseKind::Move, 0, 0, NONE, TermMode::SGR_MOUSE), b"\x1b[<35;1;1M");
        assert_eq!(mouse(2, MouseKind::Release, 0, 1, NONE, TermMode::NONE), b"\x1b[M#!\"");
        assert!(mouse(0, MouseKind::Press, 300, 0, NONE, TermMode::NONE).is_empty());
    }

    #[test]
    fn pastes() {
        assert_eq!(paste("a\r\nb\n", TermMode::NONE), b"a\rb\r");
        assert_eq!(paste("a\nb\x1b[201~\nrm x", TermMode::BRACKETED_PASTE), b"\x1b[200~a\rb[201~\rrm x\x1b[201~");
        assert_eq!(paste("a\tå\u{9b}201~\x03b\x7f\x15", TermMode::BRACKETED_PASTE), "\x1b[200~a\tå201~b\x1b[201~".as_bytes());
        assert_eq!(paste("ls\x1b\x04\x08", TermMode::NONE), b"ls");
    }
}
