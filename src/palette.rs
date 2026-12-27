//! A box to type in: every command by name, a set of tabs, or a new name.

use winit::{
    event::KeyEvent,
    keyboard::{Key, NamedKey},
};

use crate::{
    app::{App, Overlay},
    field::{Did, Field},
    gfx::Rect,
    icons::Icon,
    keys::{self, COMMANDS, Need},
    sets,
    text::Span,
    theme,
    ui::{Action, NORMAL, SMALL, Ui},
    words::{fill, tr},
};

const SHOWN: usize = 11;

pub struct Row {
    label: String,
    keys: String,
    action: Action,
}

pub struct Palette {
    pub field: Field,
    cursor_at: Rect,
    rows: Vec<Row>,
    marked: usize,
    asks: Asks,
}

/// What is typed in it.
enum Asks {
    Command,
    /// A new name for this tab.
    TabName(u64),
    /// A name to save the tabs under.
    SetName,
    /// One of these.
    Set(Vec<String>),
    /// What goes on in the background, or another window.
    Other(&'static str, Vec<(String, Action)>),
}

impl App {
    fn open_box(&mut self, asks: Asks, text: &str) {
        let mut field = Field::new(false);
        field.set(text);
        field.select_all();
        self.overlay = Overlay::Palette(Box::new(Palette { field, cursor_at: Rect::default(), rows: Vec::new(), marked: 0, asks }));
        self.palette_edited();
    }

    pub fn open_palette(&mut self) {
        self.open_box(Asks::Command, "");
    }

    pub fn name_set(&mut self) {
        let name = self.set.clone().unwrap_or_default();
        self.open_box(Asks::SetName, &name);
    }

    pub fn choose_set(&mut self) {
        match sets::names() {
            names if names.is_empty() => self.say(tr("No tabs have been saved under a name yet.")),
            names => self.open_box(Asks::Set(names), ""),
        }
    }

    /// One of these, each with what it does.
    pub fn choose(&mut self, says: &'static str, among: Vec<(String, Action)>) {
        self.open_box(Asks::Other(says, among), "");
    }

    pub fn rename(&mut self) {
        let Some(tab) = self.tab() else { return };
        let (id, title) = (tab.id, tab.title());
        self.open_box(Asks::TabName(id), &title);
    }

    pub fn palette_cursor(&self) -> Rect {
        if let Overlay::Palette(p) = &self.overlay { p.cursor_at } else { Rect::default() }
    }

    /// What can be done now and fits what has been typed, the best first.
    fn commands(&self, typed: &str) -> Vec<Row> {
        let tab = self.tab();
        let available = |need: Need| match need {
            Need::Tabs => false,
            Need::Panes => tab.is_some_and(|t| t.panes.len() > 1),
            Need::Agent => self.config.agent.enabled,
            Need::Nothing | Need::Terminal | Need::History => true,
        };
        let mut rows: Vec<(i32, Row)> = COMMANDS
            .iter()
            .filter(|c| available(c.need) && c.action != Action::Palette && (c.action != Action::Reopen || !self.closed.is_empty()))
            .filter_map(|c| {
                // The other language counts a little less.
                let score = c.words().iter().enumerate().filter_map(|(i, w)| Some(keys::fits(typed, w)? - i as i32)).max()?;
                Some((score, Row { label: c.label().into(), keys: self.keys.show(c.name), action: c.action.clone() }))
            })
            .collect();
        if self.tabs.len() > 1 {
            for t in &self.tabs {
                let label = fill("Tab: {name}", &[("name", &t.title())]);
                rows.extend(keys::fits(typed, &label).map(|score| (score, Row { label, keys: String::new(), action: Action::Tab(t.id) })));
            }
        }
        rows.sort_by_key(|(score, _)| -score);
        rows.into_iter().map(|(_, r)| r).collect()
    }

    pub fn palette_edited(&mut self) {
        let Overlay::Palette(p) = &self.overlay else { return };
        let typed = p.field.text();
        let rows = match &p.asks {
            Asks::Command => self.commands(&typed),
            Asks::Set(names) => fitting(&typed, names.iter().map(|n| (n, Action::OpenNamed(n.clone())))),
            Asks::Other(_, all) => fitting(&typed, all.iter().map(|(n, a)| (n, a.clone()))),
            Asks::TabName(_) | Asks::SetName => return,
        };
        if let Overlay::Palette(p) = &mut self.overlay {
            (p.rows, p.marked) = (rows, 0);
        }
    }

    pub fn palette_key(&mut self, event: &KeyEvent) {
        let (Overlay::Palette(p), Some(win), Some(clipboard)) = (&mut self.overlay, &mut self.win, &mut self.clipboard) else { return };
        let last = p.rows.len().saturating_sub(1);
        match event.logical_key {
            Key::Named(NamedKey::Escape) => self.overlay = Overlay::None,
            Key::Named(NamedKey::ArrowDown | NamedKey::Tab) => p.marked = if p.marked < last { p.marked + 1 } else { 0 },
            Key::Named(NamedKey::ArrowUp) => p.marked = p.marked.checked_sub(1).unwrap_or(last),
            Key::Named(NamedKey::PageDown) => p.marked = (p.marked + SHOWN).min(last),
            Key::Named(NamedKey::PageUp) => p.marked = p.marked.saturating_sub(SHOWN),
            Key::Named(NamedKey::Enter) => {
                let i = p.marked;
                return self.pick(i);
            }
            _ => {
                if p.field.key(&mut win.text.fonts, event, self.mods, clipboard) == Did::Edited {
                    self.palette_edited();
                }
            }
        }
        self.redraw();
    }

    pub fn pick(&mut self, i: usize) {
        let Overlay::Palette(mut p) = std::mem::replace(&mut self.overlay, Overlay::None) else { return };
        let name = p.field.text().trim().to_string();
        match p.asks {
            Asks::TabName(id) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.name = (!name.is_empty()).then_some(name);
                }
                self.update_title();
            }
            Asks::SetName if !name.is_empty() => self.save_set(name, false),
            Asks::SetName => {}
            Asks::Command | Asks::Set(_) | Asks::Other(..) if i < p.rows.len() => self.act(p.rows.swap_remove(i).action),
            Asks::Command | Asks::Set(_) | Asks::Other(..) => {}
        }
        self.redraw();
    }
}

/// The best first.
fn fitting<'a>(typed: &str, all: impl Iterator<Item = (&'a String, Action)>) -> Vec<Row> {
    let row = |label: &String, action| Row { label: label.clone(), keys: String::new(), action };
    let mut rows: Vec<_> = all.filter_map(|(n, a)| Some((-keys::fits(typed, n)?, row(n, a)))).collect();
    rows.sort_by_key(|(score, _)| *score);
    rows.into_iter().map(|(_, r)| r).collect()
}

impl Palette {
    pub fn marked(&self) -> usize {
        self.marked
    }

    /// There is nothing to choose among.
    pub fn names(&self) -> bool {
        matches!(self.asks, Asks::TabName(_) | Asks::SetName)
    }

    pub fn says(&self) -> &'static str {
        match self.asks {
            Asks::Command => tr("What do you want to do?"),
            Asks::TabName(_) => tr("The tab's name"),
            Asks::SetName => tr("Save the tabs as"),
            Asks::Set(_) => tr("Which tabs do you want to open?"),
            Asks::Other(says, _) => says,
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, window: Rect, blink: bool) {
        ui.hit(window, Action::CloseOverlay);
        let (pad, row, head) = (ui.s(8.0), ui.s(32.0), ui.s(46.0));
        let w = ui.s(560.0).min(window.w - ui.s(24.0));
        let room = ((window.h * 0.7 - head - 2.0 * pad) / row).max(1.0) as usize;
        let shown = self.rows.len().min(SHOWN).min(room);
        let list = if self.names() { 0.0 } else { shown.max(1) as f32 * row + pad };
        let bounds = Rect::new((window.w - w) / 2.0, (window.h * 0.12).max(ui.s(8.0)), w, head + list).round();
        ui.popup(bounds);

        let icon = Rect::new(bounds.x + pad, bounds.y, ui.s(28.0), head);
        ui.icon(if self.names() { Icon::Tool } else { Icon::Search }, icon, 16.0, theme::now().dim);
        let line = self.field.fit(&mut ui.text.fonts, NORMAL * ui.scale, 0.0);
        let left = icon.right() + ui.s(6.0);
        let at = Rect::new(left, (bounds.y + (head - line) / 2.0).round(), bounds.right() - 2.0 * pad - left, line);
        ui.hit(Rect { y: bounds.y, h: head, ..at }, Action::PaletteField);
        let hint = self.says();
        self.cursor_at = self.field.draw(ui, at, true, blink, hint);
        if self.names() {
            return;
        }

        let thin = ui.s(1.0);
        ui.scene.rect(Rect::new(bounds.x + thin, bounds.y + head - thin, bounds.w - 2.0 * thin, thin), theme::now().surface_high);
        let mut y = bounds.y + head + pad / 2.0;
        if self.rows.is_empty() {
            let none = if matches!(self.asks, Asks::Set(_) | Asks::Other(..)) { tr("There is no such name.") } else { tr("There is no such command.") };
            let r = Rect::new(bounds.x + 2.0 * pad, y, w - 4.0 * pad, row);
            ui.label(r, 0.0, NORMAL, Span::new(none, theme::now().dim));
        }
        // The marked one is always seen.
        let first = (self.marked + 1).saturating_sub(shown);
        for (i, item) in self.rows.iter().enumerate().skip(first).take(shown) {
            let r = Rect::new(bounds.x + pad, y, w - 2.0 * pad, row);
            y += row;
            let hover = ui.hover(r);
            if i == self.marked || hover {
                let radius = ui.s(7.0);
                ui.scene.rounded(r, radius, if i == self.marked { theme::now().surface_high } else { theme::now().surface });
            }
            let text = r.inset(ui.s(10.0), 0.0);
            let keys = ui.label(text, 1.0, SMALL, Span::new(&item.keys, theme::now().dim));
            ui.label(Rect { w: text.w - keys - ui.s(10.0), ..text }, 0.0, NORMAL, Span::new(&item.label, theme::now().text));
            ui.named(r, Action::Pick(i), item.label.clone());
        }
    }
}
