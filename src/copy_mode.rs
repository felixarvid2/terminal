//! Selecting text with the keys: a cursor of its own that goes anywhere in the
//! text, with the keys of vi and with the arrows.

use alacritty_terminal::{
    event::EventListener,
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    vi_mode::{ViModeCursor, ViMotion},
};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::{
    app::{App, Focus},
    frame::command_line_above,
    gfx::Rect,
    stream::Screen,
    text::Span,
    theme,
    ui::{SMALL, Ui},
    words::tr,
};

/// A line's number, so that it stays on its text when more is printed, and a
/// column.
type Place = (u64, usize);

pub struct CopyMode {
    at: Place,
    /// Where the selection begins, and what kind it is.
    anchor: Option<(Place, SelectionType)>,
    /// The end of the text was in sight, and is to be so again.
    at_end: bool,
}

#[derive(Debug, PartialEq)]
enum Did {
    /// The cursor has moved, or what is selected is something else.
    Moved,
    Copy,
    Leave,
    Nothing,
}

impl CopyMode {
    fn new<T: EventListener>(screen: &Screen<T>) -> Self {
        let offset = screen.grid().display_offset() as i32;
        let mut at = screen.grid().cursor.point;
        // Where one looks.
        at.line = at.line.min(Line(screen.screen_lines() as i32 - 1 - offset));
        Self { at: (screen.id(at.line), at.column.0), anchor: None, at_end: offset == 0 }
    }

    /// The text may have gone, or have been wrapped in another way.
    fn point<T: EventListener>(place: Place, screen: &Screen<T>) -> Point {
        let first = screen.topmost_line();
        let line = if place.0 < screen.id(first) { first } else { screen.line(place.0).unwrap_or(screen.bottommost_line()) };
        Point::new(line, Column(place.1).min(screen.last_column()))
    }

    pub fn cursor<T: EventListener>(&self, screen: &Screen<T>) -> Point {
        Self::point(self.at, screen)
    }

    pub fn go<T: EventListener>(&mut self, screen: &mut Screen<T>, to: Point) {
        self.at = (screen.id(to.line), to.column.0);
        screen.scroll_to_point(to);
        // The command may be shown on top of the first row.
        if to.line.0 + screen.grid().display_offset() as i32 == 0 && command_line_above(screen).is_some() {
            screen.scroll_display(Scroll::Delta(1));
        }
        self.select(screen);
    }

    fn select<T: EventListener>(&self, screen: &mut Screen<T>) {
        screen.selection = self.anchor.map(|(from, kind)| {
            let mut s = Selection::new(kind, Self::point(from, screen), Side::Left);
            s.update(self.cursor(screen), Side::Left);
            s.include_all();
            s
        });
    }

    fn key<T: EventListener>(&mut self, screen: &mut Screen<T>, key: &Key, mods: ModifiersState) -> Did {
        use ViMotion as M;
        let ctrl = mods.control_key();
        let page = screen.screen_lines() as i32;
        let from = self.cursor(screen);
        let named = match key {
            Key::Named(NamedKey::ArrowLeft) if ctrl => Some(M::WordLeft),
            Key::Named(NamedKey::ArrowRight) if ctrl => Some(M::WordRight),
            Key::Named(NamedKey::ArrowLeft) => Some(M::Left),
            Key::Named(NamedKey::ArrowRight) => Some(M::Right),
            Key::Named(NamedKey::ArrowUp) => Some(M::Up),
            Key::Named(NamedKey::ArrowDown) => Some(M::Down),
            Key::Named(NamedKey::Home) if !ctrl => Some(M::First),
            Key::Named(NamedKey::End) if !ctrl => Some(M::Last),
            _ => None,
        };
        let lines = match key {
            Key::Named(NamedKey::PageUp) => Some(page),
            Key::Named(NamedKey::PageDown) => Some(-page),
            Key::Named(NamedKey::Home) if ctrl => Some(i32::MAX),
            Key::Named(NamedKey::End) if ctrl => Some(i32::MIN),
            _ => None,
        };
        if named.is_some() || lines.is_some() {
            // As in a text field.
            if mods.shift_key() && self.anchor.is_none() {
                self.anchor = Some((self.at, SelectionType::Simple));
            }
        }
        let character = match key {
            Key::Character(c) => c.as_str(),
            Key::Named(NamedKey::Space) => " ",
            Key::Named(NamedKey::Enter) => return Did::Copy,
            Key::Named(NamedKey::Escape) if self.anchor.is_some() => {
                self.anchor = None;
                self.select(screen);
                return Did::Moved;
            }
            Key::Named(NamedKey::Escape) => return Did::Leave,
            _ => "",
        };
        let (motion, lines) = match (ctrl, character) {
            (true, "c" | "C") => return if self.anchor.is_some() { Did::Copy } else { Did::Leave },
            (false, "y") => return Did::Copy,
            (false, "q" | "i") => return Did::Leave,
            (false, "v" | " ") => return self.toggle(screen, SelectionType::Simple),
            (false, "V") => return self.toggle(screen, SelectionType::Lines),
            (true, "v") => return self.toggle(screen, SelectionType::Block),
            (false, "o") => {
                // To the other end.
                let Some((from, _)) = &mut self.anchor else { return Did::Nothing };
                std::mem::swap(from, &mut self.at);
                let to = self.cursor(screen);
                self.go(screen, to);
                return Did::Moved;
            }
            (true, "u") => (None, Some(page / 2)),
            (true, "d") => (None, Some(-page / 2)),
            (true, "b") => (None, Some(page)),
            (true, "f") => (None, Some(-page)),
            (true, _) => (named, lines),
            (_, "g") => (None, Some(i32::MAX)),
            (_, "G") => (None, Some(i32::MIN)),
            (_, "h") => (Some(M::Left), None),
            (_, "j") => (Some(M::Down), None),
            (_, "k") => (Some(M::Up), None),
            (_, "l") => (Some(M::Right), None),
            (_, "0") => (Some(M::First), None),
            (_, "$") => (Some(M::Last), None),
            (_, "^") => (Some(M::FirstOccupied), None),
            (_, "H") => (Some(M::High), None),
            (_, "M") => (Some(M::Middle), None),
            (_, "L") => (Some(M::Low), None),
            (_, "b") => (Some(M::SemanticLeft), None),
            (_, "w") => (Some(M::SemanticRight), None),
            (_, "e") => (Some(M::SemanticRightEnd), None),
            (_, "B") => (Some(M::WordLeft), None),
            (_, "W") => (Some(M::WordRight), None),
            (_, "E") => (Some(M::WordRightEnd), None),
            (_, "%") => (Some(M::Bracket), None),
            (_, "{") => (Some(M::ParagraphUp), None),
            (_, "}") => (Some(M::ParagraphDown), None),
            _ => (named, lines),
        };
        let to = match (motion, lines) {
            (Some(m), _) => {
                screen.scroll_to_point(from);
                ViModeCursor::new(from).motion(screen, m).point
            }
            (_, Some(i32::MAX)) => Point::new(screen.topmost_line(), Column(0)),
            // Not to the empty rows below the text.
            (_, Some(i32::MIN)) if !screen.alternate() => Point::new(screen.grid().cursor.point.line, Column(0)),
            (_, Some(up)) => {
                let line = i64::from(from.line.0) - i64::from(up);
                let line = line.clamp(screen.topmost_line().0.into(), screen.bottommost_line().0.into());
                Point::new(Line(line as i32), from.column)
            }
            _ => return Did::Nothing,
        };
        self.go(screen, to);
        Did::Moved
    }

    /// Begins a selection, ends one of the same kind, or makes it another kind.
    fn toggle<T: EventListener>(&mut self, screen: &mut Screen<T>, kind: SelectionType) -> Did {
        self.anchor = match self.anchor {
            Some((_, k)) if k == kind => None,
            Some((from, _)) => Some((from, kind)),
            None => Some((self.at, kind)),
        };
        self.select(screen);
        Did::Moved
    }
}

impl App {
    pub fn open_copy_mode(&mut self) {
        if self.copy_mode.is_some() {
            return self.leave_copy_mode();
        }
        self.focus(Focus::Terminal);
        self.toast = None;
        self.copy_mode = self.pane().map(|p| {
            let mut screen = p.session.term.lock();
            screen.selection = None;
            CopyMode::new(&screen)
        });
        self.redraw();
    }

    pub fn leave_copy_mode(&mut self) {
        let Some(mode) = self.copy_mode.take() else { return };
        if let Some(pane) = self.pane() {
            let mut screen = pane.session.term.lock();
            screen.selection = None;
            if mode.at_end {
                screen.scroll_display(Scroll::Bottom);
            }
        }
        self.redraw();
    }

    pub fn copy_mode_key(&mut self, key: &Key) {
        let Some(mut mode) = self.copy_mode.take() else { return };
        let Some(pane) = self.pane() else { return };
        let did = mode.key(&mut pane.session.term.lock(), key, self.mods);
        let selected = mode.anchor.is_some();
        self.copy_mode = Some(mode);
        match did {
            Did::Nothing => {}
            Did::Moved => self.redraw(),
            Did::Copy if !selected => self.say(tr("Inget är markerat. Tryck v där markeringen ska börja.", "Nothing is selected. Press v where the selection is to begin.")),
            Did::Copy => {
                self.copy();
                self.leave_copy_mode();
            }
            Did::Leave => self.leave_copy_mode(),
        }
    }

    pub fn draw_copy_mode(&self, ui: &mut Ui) {
        let (Some(mode), Some(pane)) = (&self.copy_mode, self.pane()) else { return };
        let r = self.place_of(pane.id);
        let low = {
            let screen = pane.session.term.lock();
            let row = mode.cursor(&screen).line.0 + screen.grid().display_offset() as i32;
            row > screen.screen_lines() as i32 / 2
        };
        let help = if mode.anchor.is_some() {
            tr("Flytta till slutet och tryck Enter för att kopiera. o: andra änden. Esc: avmarkera.", "Move to the end and press Enter to copy. o: the other end. Esc: deselect.")
        } else {
            tr("Flytta med pilarna eller som i vi. v: markera, V: hela rader, Ctrl+v: block. Esc: avsluta.",
               "Move with the arrows or as in vi. v: select, V: whole lines, Ctrl+v: a block. Esc: leave.")
        };
        let span = Span::new(help, theme::TITLE);
        let w = (ui.width(SMALL, span.clone()) + ui.s(26.0)).min(r.w - ui.s(16.0));
        // Not where the cursor is.
        let y = if low { r.y + ui.s(12.0) } else { r.bottom() - ui.s(44.0) };
        let bounds = Rect::new(r.x + (r.w - w) / 2.0, y, w, ui.s(32.0)).round();
        ui.popup(bounds);
        ui.label(bounds.inset(ui.s(12.0), 0.0), 0.5, SMALL, span);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::{Stream, tests::{feed, screen}};

    #[test]
    fn selecting() {
        let mut s = screen(20, 4);
        feed(&mut Stream::new(), &mut s, "ett två-tre fyra\r\nfem (sex) sju\r\n\r\nåtta nio\r\ntio elva tolv\r\n$ ".as_bytes());
        let mut m = CopyMode::new(&s);
        let mut press = |s: &mut Screen<_>, keys: &str| {
            for k in keys.chars() {
                let (key, mods) = match k {
                    '←' => (Key::Named(NamedKey::ArrowLeft), ModifiersState::SHIFT),
                    '\r' => (Key::Named(NamedKey::Enter), ModifiersState::empty()),
                    '\x1b' => (Key::Named(NamedKey::Escape), ModifiersState::empty()),
                    '\x16' => (Key::Character("v".into()), ModifiersState::CONTROL),
                    c => (Key::Character(c.to_string().into()), ModifiersState::empty()),
                };
                let did = m.key(s, &key, mods);
                if did != Did::Moved {
                    return (did, String::new());
                }
            }
            (Did::Moved, s.selection_to_string().unwrap_or_default())
        };
        assert_eq!(press(&mut s, "k0wve").1, "elva");
        // The other end of it, and with what is above, outside the window.
        assert_eq!(press(&mut s, "ogg").1, "ett två-tre fyra\nfem (sex) sju\n\nåtta nio\ntio elva");
        assert_eq!(s.grid().display_offset(), 2);
        assert_eq!(press(&mut s, "V").1, "ett två-tre fyra\nfem (sex) sju\n\nåtta nio\ntio elva tolv\n");
        assert_eq!(press(&mut s, "\x1bjV").1, "fem (sex) sju\n");
        assert_eq!(press(&mut s, "\x1b0k\x16jll").1, "ett\nfem");
        assert_eq!(press(&mut s, "\x1b0wv%").1, "(sex)");
        assert_eq!(press(&mut s, "\x1b0ll←←").1, "fem");
        assert_eq!(press(&mut s, "\r").0, Did::Copy);
        assert_eq!(press(&mut s, "\x1b\x1b").0, Did::Leave);
        assert_eq!(press(&mut s, "x").0, Did::Nothing);
    }

    #[test]
    fn more_text() {
        let (mut s, mut stream) = (screen(10, 3), Stream::new());
        feed(&mut stream, &mut s, b"a1\r\nb2\r\nc3");
        let mut m = CopyMode::new(&s);
        let key = |k: &str| Key::Character(k.into());
        m.key(&mut s, &key("k"), ModifiersState::empty());
        m.key(&mut s, &key("V"), ModifiersState::empty());
        feed(&mut stream, &mut s, b"\r\nd4\r\ne5\r\nf6");
        m.key(&mut s, &key("0"), ModifiersState::empty());
        assert_eq!(s.selection_to_string().unwrap(), "b2\n");
        // It went out of the history.
        for _ in 0..200 {
            feed(&mut stream, &mut s, b"x\r\n");
        }
        let at = m.cursor(&s);
        assert!(at.line >= s.topmost_line());
        m.key(&mut s, &key("j"), ModifiersState::empty());
        crate::blocks::resize(&mut s, crate::session::Size { cols: 1, rows: 2 });
        m.key(&mut s, &key("l"), ModifiersState::empty());
    }
}
