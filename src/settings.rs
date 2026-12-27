//! The settings most people change, in the window. What is changed counts at
//! once and is written in config.toml, among the comments that are there.

use toml::Value;
use winit::{
    event::KeyEvent,
    keyboard::{Key, NamedKey},
};

use crate::{
    app::{App, Overlay},
    config::{self, Config, CursorShape, Keep},
    gfx::Rect,
    text::Span,
    theme,
    ui::{Action, Look, NORMAL, SMALL, Ui},
    words::tr,
};

pub enum What {
    Switch(fn(&Config) -> bool),
    Number { now: fn(&Config) -> f32, step: f32, least: f32, most: f32, whole: bool, says: fn(f32) -> String },
    /// One of several names.
    Choice { now: fn(&Config) -> String, all: fn(&App) -> Vec<String>, says: fn(&str) -> String },
}

pub struct Row {
    /// Before the first one of its kind.
    pub heading: Option<&'static str>,
    /// Where it is in config.toml.
    at: (&'static str, &'static str),
    pub label: &'static str,
    pub what: What,
}

#[derive(Default)]
pub struct Sheet {
    /// A row, or one of the two buttons after the last.
    pub marked: usize,
    scroll: f32,
    /// The marked row is to be seen.
    follow: bool,
    /// The settings could not be written.
    pub problem: Option<String>,
}

fn two(v: f32) -> String {
    let text = format!("{v:.2}");
    text.trim_end_matches('0').trim_end_matches('.').replace('.', tr("."))
}

fn themes(app: &App) -> Vec<String> {
    let mut all = ["system", "dark", "light"].map(String::from).to_vec();
    let files = config::path().and_then(|p| std::fs::read_dir(p.with_file_name("themes")).ok());
    let mut own: Vec<_> = files.into_iter().flatten().filter_map(|f| Some(f.ok()?.file_name().to_str()?.strip_suffix(".toml")?.to_string())).collect();
    own.push(app.config.colors.theme.clone());
    own.retain(|n| !all.contains(n) && !n.starts_with('.'));
    own.sort();
    own.dedup();
    all.append(&mut own);
    all
}

fn theme_name(name: &str) -> String {
    match name {
        "system" => tr("As the desktop").into(),
        "dark" => tr("Dark").into(),
        "light" => tr("Light").into(),
        other => other.into(),
    }
}

fn cursor_name(name: &str) -> String {
    match name {
        "block" => tr("Block").into(),
        "beam" => tr("Beam").into(),
        _ => tr("Underline").into(),
    }
}

fn cursor(c: &Config) -> String {
    match c.terminal.cursor {
        CursorShape::Block => "block",
        CursorShape::Beam => "beam",
        CursorShape::Underline => "underline",
    }
    .into()
}

fn keep_name(name: &str) -> String {
    match name {
        "ask" => tr("Ask"),
        "always" => tr("They go on"),
        _ => tr("They end"),
    }
    .into()
}

fn keep(c: &Config) -> String {
    match c.terminal.keep {
        Keep::Ask => "ask",
        Keep::Always => "always",
        Keep::Never => "never",
    }
    .into()
}

pub fn rows() -> Vec<Row> {
    use What::{Choice, Number, Switch};
    let row = |section, key, label, what| Row { heading: None, at: (section, key), label, what };
    let first = |heading, row| Row { heading: Some(heading), ..row };
    vec![
        first(tr("Look"), row("colors", "theme", tr("Colours"), Choice { now: |c| c.colors.theme.clone(), all: themes, says: theme_name })),
        row("font", "family", tr("Font"), Choice { now: |c| c.font.family.clone(), all: App::fonts, says: str::to_string }),
        row("font", "size", tr("Size of the text"), Number { now: |c| c.font.size, step: 0.5, least: 5.0, most: 60.0, whole: false, says: |v| format!("{} pt", two(v)) }),
        row("font", "line_height", tr("Line height"), Number { now: |c| c.font.line_height, step: 0.05, least: 0.8, most: 3.0, whole: false, says: two }),
        row("font", "ligatures", tr("Join signs such as => and !="), Switch(|c| c.font.ligatures)),
        row("window", "opacity", tr("Cover of the background"), Number { now: |c| c.window.opacity, step: 0.05, least: 0.1, most: 1.0, whole: false, says: |v| format!("{} %", (v * 100.0).round()) }),
        row("terminal", "cursor", tr("Cursor"), Choice { now: cursor, all: |_| ["block", "beam", "underline"].map(String::from).to_vec(), says: cursor_name }),
        row("terminal", "cursor_blink", tr("Blinking cursor"), Switch(|c| c.terminal.cursor_blink)),
        row("terminal", "minimum_contrast", tr("Least contrast of the text"), Number { now: |c| c.terminal.minimum_contrast, step: 0.5, least: 1.0, most: 21.0, whole: false, says: two }),
        first(tr("The terminal"), row("terminal", "copy_on_select", tr("Copy what is marked at once"), Switch(|c| c.terminal.copy_on_select))),
        row("terminal", "confirm_close", tr("Ask before a running program is closed"), Switch(|c| c.terminal.confirm_close)),
        row("terminal", "keep", tr("When a window with running programs closes"), Choice { now: keep, all: |_| ["ask", "always", "never"].map(String::from).to_vec(), says: keep_name }),
        row("terminal", "notify_after", tr("Tell when a command is done, after"), Number {
            now: |c| c.terminal.notify_after as f32, step: 5.0, least: 0.0, most: 3600.0, whole: true,
            says: |v| if v == 0.0 { tr("Never").into() } else { format!("{v} s") },
        }),
        row("terminal", "command_on_top", tr("Show the command on top of long output"), Switch(|c| c.terminal.command_on_top)),
        row("terminal", "ssh_integration", tr("See commands on servers over SSH too"), Switch(|c| c.terminal.ssh_integration)),
        row("terminal", "scrollback", tr("Lines to scroll back"), Number { now: |c| c.terminal.scrollback as f32, step: 5000.0, least: 0.0, most: 1_000_000.0, whole: true, says: |v| v.to_string() }),
        row("window", "restore_tabs", tr("Begin with the tabs from the last time"), Switch(|c| c.window.restore_tabs)),
        first(tr("The agent"), row("agent", "enabled", tr("Use the agent"), Switch(|c| c.agent.enabled))),
        row("agent", "offer_help", tr("Offer help when a command fails"), Switch(|c| c.agent.offer_help)),
        row("agent", "review", tr("Show all that will be sent first"), Switch(|c| c.agent.review)),
    ]
}

impl Row {
    /// What it is now, as it is read. A switch: on or off.
    pub fn says(&self, c: &Config) -> String {
        match &self.what {
            What::Switch(now) => if now(c) { tr("On") } else { tr("Off") }.into(),
            What::Number { now, says, .. } => says(now(c)),
            What::Choice { now, says, .. } => says(&now(c)),
        }
    }

    /// `way`: -1 the one before, 1 the one after, 0 the other or the next.
    fn changed(&self, app: &App, way: i8) -> Option<Value> {
        let c = &app.config;
        match &self.what {
            What::Switch(now) => Some(Value::Boolean(!now(c))),
            What::Number { now, step, least, most, whole, .. } => {
                let (now, way) = (now(c), if way < 0 { -1.0 } else { 1.0 });
                // To the next whole step, wherever it was.
                let steps = now / step;
                let next = if way > 0.0 { (steps + 0.01).floor() + 1.0 } else { (steps - 0.01).ceil() - 1.0 };
                let v = ((next * step).clamp(*least, *most) as f64 * 100.0).round() / 100.0;
                (v as f32 != now).then_some(if *whole { Value::Integer(v as i64) } else { Value::Float(v) })
            }
            What::Choice { now, all, .. } => {
                let (now, all) = (now(c), all(app));
                let n = all.len();
                let i = all.iter().position(|a| *a == now);
                let i = match (i, way < 0) {
                    (Some(i), true) => (i + n - 1) % n,
                    (Some(i), false) => (i + 1) % n,
                    (None, _) => 0,
                };
                all.get(i).filter(|a| **a != now).map(|a| Value::String(a.clone()))
            }
        }
    }
}

impl App {
    /// Those where all letters are as wide.
    fn fonts(&self) -> Vec<String> {
        let mut all: Vec<_> = self.win.iter().flat_map(|w| w.text.fonts.db().faces()).filter(|f| f.monospaced).filter_map(|f| Some(f.families.first()?.0.clone())).collect();
        all.push(self.config.font.family.clone());
        all.sort_by_key(|n| n.to_lowercase());
        all.dedup();
        all
    }

    pub fn change_setting(&mut self, i: usize, way: i8) {
        let rows = rows();
        let Some(row) = rows.get(i) else { return };
        let Some(value) = row.changed(self, way) else { return };
        let written = config::write(row.at.0, row.at.1, value);
        if let Overlay::Settings(sheet) = &mut self.overlay {
            sheet.marked = i;
            sheet.problem = written.as_ref().err().cloned();
        }
        if written.is_ok() {
            self.watch_config();
            self.reload();
        }
    }

    pub fn settings_key(&mut self, event: &KeyEvent) {
        let count = rows().len();
        let back = self.mods.shift_key();
        let Overlay::Settings(sheet) = &mut self.overlay else { return };
        let all = count + 2;
        sheet.follow = true;
        let i = sheet.marked;
        match event.logical_key {
            Key::Named(NamedKey::ArrowUp) => sheet.marked = (i + all - 1) % all,
            Key::Named(NamedKey::Tab) if back => sheet.marked = (i + all - 1) % all,
            Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => sheet.marked = (i + 1) % all,
            Key::Named(NamedKey::Home) => sheet.marked = 0,
            Key::Named(NamedKey::End) => sheet.marked = all - 1,
            Key::Named(NamedKey::ArrowLeft) if i >= count => sheet.marked = count,
            Key::Named(NamedKey::ArrowRight) if i >= count => sheet.marked = count + 1,
            Key::Named(NamedKey::ArrowLeft) => self.change_setting(i, -1),
            Key::Named(NamedKey::ArrowRight) => self.change_setting(i, 1),
            Key::Named(NamedKey::Enter | NamedKey::Space) if event.repeat => {}
            Key::Named(NamedKey::Enter | NamedKey::Space) if i == count => self.act(Action::SettingsFile),
            Key::Named(NamedKey::Enter | NamedKey::Space) if i > count => self.act(Action::CloseOverlay),
            Key::Named(NamedKey::Enter | NamedKey::Space) => self.change_setting(i, 0),
            Key::Named(NamedKey::Escape) => self.overlay = Overlay::None,
            _ => {}
        }
        self.redraw();
    }

    pub fn scroll_settings(&mut self, pixels: f32) {
        if let Overlay::Settings(sheet) = &mut self.overlay {
            sheet.follow = false;
            sheet.scroll -= pixels;
            self.redraw();
        }
    }

    pub fn draw_settings(&mut self, ui: &mut Ui) {
        if !matches!(self.overlay, Overlay::Settings(_)) {
            return;
        }
        self.shade(ui, Action::CloseOverlay);
        let window = self.window_rect();
        let config = &self.config;
        let Overlay::Settings(sheet) = &mut self.overlay else { return };
        let rows = rows();
        let (pad, row, head, foot) = (ui.s(22.0), ui.s(34.0), ui.s(40.0), ui.s(52.0));
        let (heading, bh) = (ui.s(38.0), ui.s(34.0));
        let whole = rows.iter().map(|r| row + if r.heading.is_some() { heading } else { 0.0 }).sum::<f32>();
        let w = ui.s(600.0).min(window.w - ui.s(24.0));
        let h = (2.0 * pad + head + whole + foot).min(window.h - ui.s(16.0));
        let bounds = Rect::new((window.w - w) / 2.0, (window.h - h) / 2.0, w, h).round();
        ui.popup(bounds);
        let inner = bounds.inset(pad, pad);
        ui.label(Rect { h: ui.s(26.0), ..inner }, 0.0, 17.0, Span::new(tr("Settings"), theme::now().title).weight(700));
        let list = Rect::new(inner.x, inner.y + head, inner.w, inner.h - head - foot);

        let mut tops = Vec::new();
        let mut y = 0.0;
        for r in &rows {
            y += if r.heading.is_some() { heading } else { 0.0 };
            tops.push(y);
            y += row;
        }
        if std::mem::take(&mut sheet.follow) && let (Some(top), Some(r)) = (tops.get(sheet.marked), rows.get(sheet.marked)) {
            // With its heading.
            let above = ui.s(4.0) + if r.heading.is_some() { heading } else { 0.0 };
            sheet.scroll = sheet.scroll.min(top - above).max(top + row + ui.s(4.0) - list.h);
        }
        sheet.scroll = sheet.scroll.clamp(0.0, (whole - list.h).max(0.0)).round();

        // The ring around the first row goes outside it.
        let out = ui.s(6.0);
        ui.scene.push_clip(Rect { x: list.x - 2.0 * out, w: list.w + 4.0 * out, ..list });
        for (i, (r, top)) in rows.iter().zip(&tops).enumerate() {
            let at = Rect::new(list.x, list.y + top - sheet.scroll, list.w, row);
            if let Some(name) = r.heading {
                let place = Rect::new(at.x, at.y - heading + ui.s(10.0), at.w, heading - ui.s(10.0));
                ui.label(place, 0.0, SMALL, Span::new(name, theme::now().dim).weight(600));
            }
            if at.bottom() < list.y || at.y > list.bottom() {
                continue;
            }
            let right = control(ui, at, i, r, config);
            ui.label(Rect { w: right - at.x - ui.s(10.0), ..at }, 0.0, NORMAL, Span::new(r.label, theme::now().text));
            if i == sheet.marked {
                let line = ui.s(3.0);
                ui.ring(at.inset(-ui.s(3.0), line));
            }
        }
        ui.scene.pop_clip();
        if whole > list.h {
            let (track, thin) = (list.h * list.h / whole, ui.s(4.0));
            let y = list.y + (list.h - track) * sheet.scroll / (whole - list.h);
            ui.scene.rounded(Rect::new(bounds.right() - 2.0 * thin, y, thin, track).round(), thin / 2.0, theme::now().dim.alpha(0.6));
        }

        let y = inner.bottom() - bh;
        let mut x = inner.x;
        for (n, (label, look, action)) in [(tr("Open config.toml"), Look::Plain, Action::SettingsFile), (tr("Done"), Look::Strong, Action::CloseOverlay)].into_iter().enumerate() {
            let bw = ui.button_width(label);
            if n == 1 {
                x = inner.right() - bw;
            }
            let r = Rect::new(x, y, bw, bh).round();
            ui.button(r, label, look, action);
            if sheet.marked == rows.len() + n {
                ui.ring(r);
            }
            if n == 0 && let Some(p) = &sheet.problem {
                let left = r.right() + ui.s(12.0);
                ui.label(Rect::new(left, y, inner.right() - left - ui.s(90.0), bh), 0.0, SMALL, Span::new(p, theme::now().red));
            }
        }
    }
}

/// What the setting is changed with, at the right. Where it begins.
fn control(ui: &mut Ui, at: Rect, i: usize, row: &Row, config: &Config) -> f32 {
    if let What::Switch(now) = row.what {
        let on = now(config);
        let (w, h) = (ui.s(40.0), ui.s(22.0));
        let r = Rect::new(at.right() - w, at.y + (at.h - h) / 2.0, w, h).round();
        let w = theme::now();
        let back = if on { w.blue } else { w.surface_high };
        ui.scene.rounded(r, h / 2.0, if ui.hover(at) { w.lit(back) } else { back });
        let knob = h / 2.0 - ui.s(3.0);
        let x = if on { r.right() - h / 2.0 } else { r.x + h / 2.0 };
        ui.scene.circle(x, r.y + h / 2.0, knob, if on { w.on_color } else { w.text });
        ui.hit(at, Action::Set(i, 0));
        return r.x;
    }
    let (less, more) = if matches!(row.what, What::Number { .. }) { ("−", "+") } else { ("‹", "›") };
    let (b, middle) = (ui.s(28.0), ui.s(if matches!(row.what, What::Number { .. }) { 78.0 } else { 170.0 }));
    let y = at.y + (at.h - b) / 2.0;
    let right = Rect::new(at.right() - b, y, b, b).round();
    let left = Rect::new(right.x - middle - b, y, b, b).round();
    ui.button(left, less, Look::Plain, Action::Set(i, -1));
    ui.button(right, more, Look::Plain, Action::Set(i, 1));
    let place = Rect::new(left.right(), at.y, middle, at.h).inset(ui.s(6.0), 0.0);
    ui.label(place, 0.5, NORMAL, Span::new(row.says(config), theme::now().title));
    left.x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_is_in_the_file() {
        let file: toml::Table = toml::from_str(&config::EXAMPLE.lines().map(|l| match l.strip_prefix('#') {
            Some(r) if r.contains(" = ") && !r.starts_with(' ') => format!("{r}\n"),
            _ => format!("{l}\n"),
        }).collect::<String>()).unwrap();
        for r in rows() {
            let value = &file[r.at.0].as_table().unwrap()[r.at.1];
            let kind = match r.what {
                What::Switch(_) => value.is_bool(),
                What::Number { whole: true, .. } => value.is_integer(),
                What::Number { .. } => value.is_float(),
                What::Choice { .. } => value.is_str(),
            };
            assert!(kind, "{:?}", r.at);
        }
    }

    #[test]
    fn numbers_are_short() {
        assert_eq!([two(11.0), two(1.05), two(4.5)], ["11", "1.05", "4.5"]);
    }
}
