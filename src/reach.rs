//! The buttons, with the keyboard: Tab goes between them, Enter presses, and
//! Esc goes back.

use winit::{
    event::KeyEvent,
    keyboard::{Key, NamedKey},
};

use crate::{
    app::{App, Focus, Overlay},
    gfx::Rect,
    ui::{Action, Hit, MenuKind, Ui},
};

/// In the order they are read: row by row, and what is in the panel last.
/// The numbers are places in `hits`.
pub fn in_order(hits: &[Hit], panel: Option<Rect>, row: f32) -> Vec<usize> {
    let mut all: Vec<_> = (0..hits.len()).filter(|i| hits[*i].name().is_some()).collect();
    // One that is drawn twice is one button.
    let mut seen: Vec<&Action> = Vec::new();
    all.retain(|i| {
        let new = !seen.contains(&&hits[*i].action);
        seen.push(&hits[*i].action);
        new
    });
    let middle = |i: &usize| hits[*i].rect.center();
    let in_panel = |i: &usize| panel.is_some_and(|p| p.contains(middle(i).0, middle(i).1));
    all.sort_by(|a, b| in_panel(a).cmp(&in_panel(b)).then(middle(a).1.total_cmp(&middle(b).1)));
    let mut out = Vec::new();
    while let Some(first) = all.first() {
        let (side, top) = (in_panel(first), middle(first).1);
        let n = all.iter().take_while(|i| in_panel(i) == side && middle(i).1 - top < row).count();
        let mut line: Vec<_> = all.drain(..n).collect();
        line.sort_by(|a, b| middle(a).0.total_cmp(&middle(b).0));
        out.append(&mut line);
    }
    out
}

/// More than once is what these are for.
fn stays(action: &Action) -> bool {
    use Action as A;
    matches!(
        action,
        A::SearchOlder | A::SearchNewer | A::SearchExpression | A::ShowSent(_) | A::Attach(_) | A::MoreCommands | A::CloseTab(_) | A::CopyText(_)
            | A::Maximize | A::Explain | A::ExplainScreen
    )
}

impl App {
    /// To the next button, or the one before.
    pub fn step_button(&mut self, on: bool) {
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        let order = in_order(&self.hits, self.panel_rect(), self.px(12.0));
        let place = |a: &Action| order.iter().position(|i| self.hits[*i].action == *a);
        let n = order.len();
        if n == 0 {
            // Full screen: what the buttons do is in the menu.
            return self.act(Action::Menu(MenuKind::Main));
        }
        let next = |from: usize| if on { (from + 1) % n } else { (from + n - 1) % n };
        let to = match (&self.button, self.focus) {
            // It may have gone since.
            (Some((action, i)), _) => place(action).map_or(*i % n, next),
            (None, Focus::Panel) => place(&Action::Field).map_or(0, next),
            (None, Focus::Search) => place(&Action::SearchField).map_or(0, next),
            (None, Focus::Terminal) if on => 0,
            (None, Focus::Terminal) => n - 1,
        };
        let action = self.hits[order[to]].action.clone();
        self.go_to_button(action, to);
    }

    /// Writing is done in a field, so that is gone into at once.
    pub fn go_to_button(&mut self, action: Action, place: usize) {
        match action {
            Action::Field => self.focus(Focus::Panel),
            Action::SearchField => self.focus(Focus::Search),
            _ => self.button = Some((action, place)),
        }
        self.redraw();
    }

    pub fn button_key(&mut self, event: &KeyEvent) {
        match event.logical_key {
            Key::Named(NamedKey::Tab) => self.step_button(!self.mods.shift_key()),
            Key::Named(NamedKey::ArrowRight | NamedKey::ArrowDown) => self.step_button(true),
            Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowUp) => self.step_button(false),
            Key::Named(NamedKey::PageUp) => self.panel.scroll_by(300.0),
            Key::Named(NamedKey::PageDown) => self.panel.scroll_by(-300.0),
            Key::Named(NamedKey::Escape) => self.button = None,
            Key::Named(NamedKey::Enter | NamedKey::Space) if !event.repeat => {
                let Some((action, place)) = self.button.take() else { return };
                if self.hits.iter().any(|h| h.action == action) {
                    let keep = stays(&action).then(|| (action.clone(), place));
                    self.act(action);
                    self.button = keep;
                }
            }
            _ => {}
        }
        self.redraw();
    }

    pub fn draw_button(&self, ui: &mut Ui) {
        let Some((action, _)) = self.button.as_ref().filter(|_| matches!(self.overlay, Overlay::None)) else { return };
        if let Some(r) = ui.hits.iter().find(|h| h.action == *action).map(|h| h.rect) {
            ui.ring(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_read_in_rows() {
        let hit = |x, y, action, says: &'static str| Hit::new(Rect::new(x, y, 10.0, 10.0), action, says);
        let hits = [
            hit(0.0, 0.0, Action::Titlebar, ""),
            hit(50.0, 2.0, Action::CloseWindow, ""),
            hit(0.0, 0.0, Action::NewTab, ""),
            hit(90.0, 40.0, Action::Send, ""),
            hit(90.0, 60.0, Action::Pick(1), "one"),
            hit(20.0, 80.0, Action::Dismiss, ""),
            hit(20.0, 0.0, Action::NewTab, ""),
        ];
        let panel = Some(Rect::new(80.0, 30.0, 40.0, 90.0));
        assert_eq!(in_order(&hits, panel, 5.0), [2, 1, 5, 3, 4]);
        assert_eq!(in_order(&hits, None, 5.0), [2, 1, 3, 4, 5]);
    }
}
