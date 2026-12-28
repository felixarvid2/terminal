//! How the window looks: measured from the screenshot the program is designed
//! after. What moves by itself (the terminals) can be drawn anew alone; the
//! rest is drawn all at once.

use alacritty_terminal::{event::EventListener, grid::Dimensions, index::Line};

use crate::{
    app::{App, Confirm, Focus, Overlay},
    commands,
    gfx::{Layer, Rect},
    icons::Icon,
    panel::Context,
    stream::{Progress, Screen},
    tabs::{Pane, Tab},
    text::Span,
    theme::{self, Rgba},
    ui::{Action, Look, MenuKind, NORMAL, SMALL, Ui},
    view,
    words::{fill, tr},
};

const CONTROL: f32 = 34.0;

impl App {
    pub fn frame(&mut self, ui: &mut Ui) {
        let window = self.window_rect();
        let body = self.body();
        let opacity = self.config.window.opacity;
        if matches!(self.overlay, Overlay::Overview(_)) {
            // And where the tabs were.
            let top = self.header_height();
            ui.scene.rect(Rect { y: top, h: window.bottom() - top, ..window }, theme::now().tab_bar);
        } else {
            ui.scene.rect(body, self.theme.background.alpha(opacity));
        }

        // What lies under a menu or a dialog does not feel the mouse.
        let mouse = ui.mouse;
        if !matches!(self.overlay, Overlay::None) {
            ui.mouse = None;
        }
        if matches!(self.overlay, Overlay::Overview(_)) {
            ui.mouse = mouse;
            self.overview(ui);
            self.header(ui);
        } else {
            self.live(ui);
            ui.scene.on(Layer::Above);
            self.around_terminal(ui);
            self.header(ui);
            self.tab_strip(ui);
            self.agent_panel(ui);
        }
        self.toast(ui);
        if !self.filling() {
            let radius = self.config.window.corner_radius * ui.scale;
            let line = ui.s(1.0);
            ui.scene.bordered(window, radius, theme::now().title.alpha(0.0), theme::now().title.alpha(0.1), line);
            self.edges(ui, window);
        }
        ui.mouse = mouse;
        self.over = if matches!(self.overlay, Overlay::None | Overlay::Overview(_)) { 0 } else { ui.hits.len() };
        let blink = self.blink_on();
        if let Overlay::Palette(p) = &mut self.overlay {
            p.draw(ui, window, blink);
        }
        match &self.overlay {
            Overlay::Menu(kind, marked) => self.draw_menu(ui, kind, *marked),
            Overlay::Help => self.help(ui),
            Overlay::Confirm(c, marked) => self.confirm(ui, c, *marked),
            Overlay::None | Overlay::Overview(_) | Overlay::Palette(_) | Overlay::Settings(_) => {}
        }
        self.draw_settings(ui);
        self.draw_button(ui);
    }

    /// Where the window can be pulled to another size.
    fn edges(&self, ui: &mut Ui, r: Rect) {
        use winit::window::ResizeDirection::*;
        let (e, c) = (ui.s(5.0), ui.s(12.0));
        let (right, bottom) = (r.w - e, r.h - e);
        for (rect, direction) in [
            (Rect::new(0.0, 0.0, r.w, e), North),
            (Rect::new(0.0, bottom, r.w, e), South),
            (Rect::new(0.0, 0.0, e, r.h), West),
            (Rect::new(right, 0.0, e, r.h), East),
            (Rect::new(0.0, 0.0, c, e), NorthWest),
            (Rect::new(0.0, 0.0, e, c), NorthWest),
            (Rect::new(r.w - c, 0.0, c, e), NorthEast),
            (Rect::new(right, 0.0, e, c), NorthEast),
            (Rect::new(0.0, bottom, c, e), SouthWest),
            (Rect::new(0.0, r.h - c, e, c), SouthWest),
            (Rect::new(r.w - c, bottom, c, e), SouthEast),
            (Rect::new(right, r.h - c, e, c), SouthEast),
        ] {
            ui.hit(rect, Action::Resize(direction));
        }
    }

    fn header(&self, ui: &mut Ui) {
        let h = self.header_height();
        if h == 0.0 {
            return;
        }
        let w = self.window_rect().w;
        let bar = Rect::new(0.0, 0.0, w, h);
        ui.scene.rect(bar, theme::now().title_bar);
        ui.hit(bar, Action::Titlebar);

        let overview = matches!(self.overlay, Overlay::Overview(_));
        let title = match self.tab() {
            _ if overview => tr("Tabs").to_string(),
            Some(t) => t.title(),
            None => String::new(),
        };
        let color = if self.focused { theme::now().title } else { theme::now().dim };
        let side = ui.s(if w > ui.s(620.0) { 222.0 } else { 80.0 });
        if w > ui.s(470.0) {
            ui.label(bar.inset(side, 0.0), 0.5, NORMAL, Span::new(title, color).weight(700));
        }

        if self.tabs.len() == 1 && let Some(p) = self.tab().and_then(Tab::progress) {
            let line = ui.s(3.0);
            progress_bar(ui, Rect::new(0.0, h - line, w, line), p, self.beat());
        }

        let size = ui.s(CONTROL);
        let at = |x: f32| Rect::new(x - size / 2.0, (h - size) / 2.0, size, size).round();
        let menu = |kind: &MenuKind| matches!(&self.overlay, Overlay::Menu(k, _) if k == kind);
        ui.icon_button(Icon::NewTab, at(ui.s(22.4)), 17.0, false, Action::NewTab);
        let line = ui.s(1.0);
        ui.scene.rect(Rect::new(ui.s(40.0), ui.s(12.0), line, h - 2.0 * ui.s(12.0)), theme::now().separator);
        let down = Rect { x: ui.s(44.0), w: ui.s(26.0), ..at(0.0) };
        ui.icon_button(Icon::Down, down, 15.0, menu(&MenuKind::New), Action::Menu(MenuKind::New));

        if self.config.agent.enabled {
            let r = at(w - ui.s(197.6));
            ui.icon_button(Icon::Agent, r, 18.0, self.panel.open, Action::Panel);
            if self.agent.permission.is_some() || self.agent.busy() {
                let color = if self.agent.permission.is_some() { theme::now().yellow } else { theme::now().blue };
                ui.scene.circle(r.right() - ui.s(7.0), r.y + ui.s(7.0), 3.5 * ui.scale, color);
            }
        }
        ui.icon_button(Icon::Grid, at(w - ui.s(161.6)), 17.0, overview, Action::Overview);
        ui.icon_button(Icon::Menu, at(w - ui.s(125.6)), 18.0, menu(&MenuKind::Main), Action::Menu(MenuKind::Main));
        let y = h / 2.0;
        let shade = |c: Rgba| if self.focused { c } else { c.mix(theme::now().title_bar, 0.45) };
        let big = if self.shape.maximized { Icon::Restore } else { Icon::Maximize };
        ui.close_circle(w - 83.2 * ui.scale, y, shade(theme::now().minimize), Icon::Minimize, Action::Minimize);
        ui.close_circle(w - 53.3 * ui.scale, y, shade(theme::now().maximize), big, Action::Maximize);
        ui.close_circle(w - 23.2 * ui.scale, y, shade(theme::now().close), Icon::Close, Action::CloseWindow);
    }

    fn tab_strip(&self, ui: &mut Ui) {
        let Some(bar) = self.tab_bar() else { return };
        ui.scene.rect(bar, theme::now().tab_bar);
        ui.hit(bar, Action::Titlebar);
        let line = ui.s(1.0);
        ui.scene.rect(Rect::new(bar.x, bar.bottom() - line, bar.w, line), theme::now().line);

        let n = self.tabs.len() as f32;
        let (side, gap, least) = (ui.s(11.0), ui.s(7.0), ui.s(90.0));
        let room = bar.w - 2.0 * side;
        let w = ((room - gap * (n - 1.0)) / n).max(least);
        // More tabs than there is room for: the active one is always seen.
        let hidden = (n * (w + gap) - gap - room).max(0.0);
        let wanted = self.active as f32 * (w + gap) - (room - w) / 2.0;
        let scrolled = wanted.clamp(0.0, hidden);
        ui.scene.push_clip(Rect::new(side, bar.y, room, bar.h));
        let hover: Vec<bool> = (0..self.tabs.len()).map(|i| ui.hover(self.tab_rect(ui, bar, i, w, gap, scrolled))).collect();
        for (i, tab) in self.tabs.iter().enumerate() {
            let r = self.tab_rect(ui, bar, i, w, gap, scrolled);
            let active = i == self.active;
            let radius = ui.s(6.0);
            if active || hover[i] {
                ui.scene.rounded(r, radius, if active { theme::now().tab_active } else { theme::now().tab_hover });
            } else if i > 0 && i - 1 != self.active && !hover[i - 1] {
                let x = (r.x - (gap + line) / 2.0).round();
                ui.scene.rect(Rect::new(x, r.y + ui.s(9.0), line, r.h - ui.s(18.0)), theme::now().line);
            }
            ui.named(r, Action::Tab(tab.id), tab.title());
            let color = if active { theme::now().tab_text_active } else { theme::now().tab_text };
            // Centered in the tab, if it can be without touching the button.
            let pad = ui.s(if w > ui.s(150.0) { 34.0 } else { 26.0 });
            let close = active || hover[i];
            let mut place = if w > ui.s(150.0) { r.inset(pad, 0.0) } else { Rect { x: r.x + ui.s(8.0), w: r.w - ui.s(8.0) - if close { pad } else { ui.s(8.0) }, ..r } };
            if let Some(p) = tab.progress() {
                let line = ui.s(3.0);
                progress_bar(ui, Rect::new(r.x + radius, r.bottom() - line, r.w - 2.0 * radius, line), p, self.beat());
            }
            if tab.bell() {
                ui.scene.circle(r.x + ui.s(14.0), r.y + r.h / 2.0, 3.5 * ui.scale, theme::now().yellow);
                place = Rect { x: place.x + ui.s(6.0), w: place.w - ui.s(12.0), ..place };
            }
            ui.label(place, 0.5, NORMAL, Span::new(tab.title(), color).weight(460));
            if close {
                let b = ui.s(24.0);
                let button = Rect::new(r.right() - ui.s(18.2) - b / 2.0, r.y + (r.h - b) / 2.0, b, b).round();
                if ui.hover(button) {
                    ui.scene.rounded(button, b / 2.0, theme::now().title.alpha(0.14));
                }
                ui.icon(Icon::Close, button, 13.0, theme::now().tab_close);
                ui.hit(button, Action::CloseTab(tab.id));
            }
        }
        ui.scene.pop_clip();
    }

    #[allow(clippy::too_many_arguments)]
    fn tab_rect(&self, ui: &Ui, bar: Rect, i: usize, w: f32, gap: f32, scrolled: f32) -> Rect {
        let x = ui.s(11.0) + i as f32 * (w + gap) - scrolled;
        Rect::new(x, bar.y + ui.s(5.8), w, ui.s(36.2)).round()
    }

    /// The terminals themselves: what changes when a program writes something.
    pub fn live(&mut self, ui: &mut Ui) {
        ui.scene.on(Layer::Live);
        let in_use = self.pane().map(|p| p.id);
        let places = self.places().0;
        // The title says it when there is only one.
        let several = places.len() > 1;
        for (id, r) in places {
            ui.scene.push_clip(r);
            self.live_pane(ui, id, r, in_use == Some(id));
            if several && let Some(server) = self.find(id).and_then(|p| p.session.server()) {
                self.server_label(ui, r, server.name());
            }
            ui.scene.pop_clip();
        }
    }

    fn live_pane(&mut self, ui: &mut Ui, id: u64, r: Rect, in_use: bool) {
        let (x, y) = self.origin(r);
        let blink = self.blink_on();
        let cell = self.shape.cell;
        let focused = in_use && self.focused && self.focus == Focus::Terminal && self.button.is_none() && matches!(self.overlay, Overlay::None);
        let link = self.link.as_ref().filter(|(p, ..)| *p == id).map(|(.., m)| m.clone());
        let Some(pane) = self.tabs.iter_mut().flat_map(|t| &mut t.panes).find(|p| p.id == id) else { return };
        let (command, scrolled, target) = {
            let mut term = pane.session.term.lock();
            let (mut matches, mut current) = (Vec::new(), None);
            if let Some(s) = self.search.as_mut().filter(|_| in_use) {
                s.index.refresh(&term);
                (matches, current) = (s.index.visible(&term), s.index.current(&term));
            }
            // Where a link goes, if its text says something else or may be
            // read as something else.
            let target = self.link.as_ref().filter(|(p, ..)| *p == id).map(|(_, uri, m)| (view::address(uri), m));
            let target = target.filter(|(goes, m)| term.bounds_to_string(*m.start(), *m.end()).replace('\n', "") != *goes);
            let target = target.map(|(goes, _)| goes);
            let marker = self.copy_mode.as_ref().filter(|_| in_use).map(|m| m.cursor(&term));
            let look = view::Look { focused, cursor_on: blink || !term.cursor_style().blinking, matches, current, link, marker };
            pane.view.update(&mut term, ui.text, &self.theme, &look);
            self.frame_at = self.frame_at.into_iter().chain(pane.view.next_frame).min();
            (self.config.terminal.command_on_top.then(|| command_above(&term)).flatten(), term.grid().display_offset() > 0, target)
        };
        pane.session.drawn();
        pane.view.draw(ui.scene, &cell, x, y);
        if let Some(at) = pane.view.cursor_at(&cell, x, y).filter(|_| in_use) {
            self.cursor_at = at;
        }
        if in_use && !self.preedit.is_empty() {
            let at = self.cursor_at;
            let size = (self.config.font.size + self.zoom) * crate::text::POINT;
            let span = Span::new(&self.preedit, theme::now().title).mono();
            let w = ui.width(size, span.clone());
            let line = ui.s(1.0);
            ui.scene.rect(Rect::new(at.x, at.y, w, at.h), theme::now().surface);
            ui.label(Rect::new(at.x, at.y, w + 2.0, at.h), 0.0, size, span);
            ui.scene.rect(Rect::new(at.x, at.bottom() - line, w, line), theme::now().title);
        }
        let Some(pane) = self.find(id) else { return };
        self.failures(ui, pane, r, y);
        if let Some((text, failed)) = command {
            // Whose output this is, when its command line is out of sight.
            let size = (self.config.font.size + self.zoom) * crate::text::POINT;
            let bar = Rect::new(r.x, r.y, r.w, y - r.y + cell.h + ui.s(3.0)).round();
            let line = ui.s(1.0);
            ui.scene.rect(bar, theme::now().tab_bar);
            ui.scene.rect(Rect::new(bar.x, bar.bottom() - line, bar.w, line), theme::now().line);
            let color = if failed { theme::now().red } else { theme::now().green };
            let mark = ui.label(Rect::new(x, y, bar.w, cell.h), 0.0, size, Span::new("❯ ", color).mono());
            ui.label(Rect::new(x + mark, y, bar.w - mark - ui.s(16.0), cell.h), 0.0, size, Span::new(text, theme::now().text).mono());
        }
        if let Some((track, thumb)) = self.scrollbar(pane, r) {
            let hover = ui.hover(track);
            if hover || scrolled {
                let w = ui.s(if hover { 7.0 } else { 4.0 });
                let bar = Rect::new(track.right() - w - ui.s(3.0), thumb.y + ui.s(2.0), w, thumb.h - ui.s(4.0));
                ui.scene.rounded(bar, w / 2.0, theme::now().title.alpha(if hover { 0.45 } else { 0.25 }));
            }
        }
        if let Some(uri) = target {
            self.link_target(ui, r, &uri);
        }
    }

    /// Which computer the pane is on, in its corner.
    fn server_label(&self, ui: &mut Ui, r: Rect, name: &str) {
        let (pad, h) = (ui.s(8.0), ui.s(20.0));
        let span = Span::new(name, theme::now().on_color).weight(600);
        let w = (ui.width(SMALL, span.clone()) + 2.0 * pad).min(r.w / 2.0).ceil();
        let label = Rect::new(r.right() - w - ui.s(10.0), r.y + ui.s(4.0), w, h).round();
        ui.scene.rounded(label, h / 2.0, theme::now().blue);
        ui.label(Rect::new(label.x + pad, label.y, w - 2.0 * pad + 1.0, h), 0.0, SMALL, span);
    }

    /// At the bottom of the pane, or at the top if the mouse is down there.
    fn link_target(&self, ui: &mut Ui, r: Rect, uri: &str) {
        let (pad, h) = (ui.s(8.0), ui.s(26.0));
        let span = Span::new(uri, theme::now().text);
        let w = (ui.width(SMALL, span.clone()) + 2.0 * pad).min(r.w).ceil();
        let low = self.mouse.is_some_and(|(_, y)| y > r.bottom() - 2.0 * h);
        let bar = Rect::new(r.x, if low { r.y } else { r.bottom() - h }, w, h);
        ui.scene.rect(bar, theme::now().surface);
        ui.label(Rect::new(bar.x + pad, bar.y, w - 2.0 * pad + 1.0, h), 0.0, SMALL, span);
    }

    /// A red line beside the commands that failed, and red marks where they
    /// are in the scrollbar when that is shown.
    fn failures(&self, ui: &mut Ui, pane: &Pane, r: Rect, y: f32) {
        let screen = pane.session.term.lock();
        if screen.alternate() || screen.blocks.last().is_none() {
            return;
        }
        let offset = screen.grid().display_offset() as i32;
        let rows = screen.screen_lines() as i32;
        let (first, last) = (screen.id(Line(-offset)), screen.id(Line(rows - 1 - offset)));
        let cell = self.shape.cell;
        let w = ui.s(1.5);
        for b in screen.blocks.all().rev().skip_while(|b| b.prompt > last).take_while(|b| b.end.is_none_or(|e| e >= first)) {
            let Some(end) = b.end.filter(|_| b.failed()) else { continue };
            let (from, to) = (b.prompt.max(first) - first, end.min(last + 1).saturating_sub(first));
            if to > from {
                ui.scene.rect(Rect::new(r.x, y + from as f32 * cell.h, w, (to - from) as f32 * cell.h), theme::now().red.alpha(0.8));
            }
        }
        let Some((track, _)) = self.scrollbar_of(&screen, r).filter(|(t, _)| offset > 0 || ui.hover(*t)) else { return };
        let (oldest, all) = (screen.id(screen.topmost_line()), screen.total_lines() as f32);
        let (w, h) = (ui.s(8.0), ui.s(2.0));
        for b in screen.blocks.all().filter(|b| b.failed() && b.prompt >= oldest) {
            let at = track.y + (b.prompt - oldest) as f32 / all * (track.h - h);
            ui.scene.rect(Rect::new(track.right() - w - ui.s(2.0), at.round(), w, h), theme::now().red);
        }
    }

    /// What there is to click on around the text: whether there is history to
    /// scroll in, and the line of the command that is shown at the top.
    pub fn around(&self, pane: &Pane) -> (bool, Option<u64>) {
        let screen = pane.session.term.lock();
        (screen.history_size() > 0, self.config.terminal.command_on_top.then(|| command_line_above(&screen)).flatten())
    }

    fn around_terminal(&mut self, ui: &mut Ui) {
        let all = self.terminal_rect();
        ui.scene.push_clip(all);
        let (places, dividers) = self.places();
        let in_use = self.pane().map(|p| p.id);
        let broadcast = self.tab().is_some_and(|t| t.broadcast);
        for (id, r) in places {
            ui.hit(r, Action::Terminal(id));
            let Some(p) = self.find(id) else { continue };
            let around = self.around(p);
            if let Some((track, _)) = self.scrollbar(p, r) {
                ui.hit(track, Action::Scrollbar(id));
                if let Some(up) = around.1 {
                    let bar = Rect { w: r.w - track.w, h: self.origin(r).1 - r.y + self.shape.cell.h, ..r };
                    ui.hit(bar, Action::ToLine(id, up));
                }
            }
            if let Some(p) = self.find_mut(id) {
                p.around = around;
            }
            if in_use != Some(id) && !broadcast {
                // The one in use is the brightest.
                ui.scene.rect(r, self.theme.background.alpha(0.35));
            }
        }
        let line = ui.s(1.0);
        for d in dividers {
            let (x, y) = d.rect.center();
            let color = if broadcast { theme::now().yellow } else if ui.hover(d.rect) { theme::now().dim } else { theme::now().surface };
            let r = if d.beside { Rect { x: x.floor(), w: line, ..d.rect } } else { Rect { y: y.floor(), h: line, ..d.rect } };
            ui.scene.rect(r, color);
            ui.hit(d.rect, Action::Divider(d));
        }
        self.search_bar(ui, all);
        self.offer(ui, all);
        self.draw_hints(ui);
        self.draw_copy_mode(ui);
        ui.scene.pop_clip();
    }

    fn search_bar(&mut self, ui: &mut Ui, r: Rect) {
        let blink = self.blink_on();
        let focused = self.focus == Focus::Search && self.focused && self.button.is_none();
        let Some(s) = &mut self.search else { return };
        let (h, pad, button) = (ui.s(44.0), ui.s(8.0), ui.s(28.0));
        let w = ui.s(440.0).min(r.w - ui.s(24.0));
        let bounds = Rect::new(r.right() - w - ui.s(16.0), r.y + ui.s(10.0), w, h);
        ui.popup(bounds);
        let y = (bounds.y + (h - button) / 2.0).round();
        let mut x = bounds.right() - pad - button;
        for (icon, size, action) in [
            (Icon::Close, 12.0, Action::CloseSearch),
            (Icon::ChevronDown, 16.0, Action::SearchNewer),
            (Icon::Up, 16.0, Action::SearchOlder),
        ] {
            ui.icon_button(icon, Rect::new(x, y, button, button), size, false, action);
            x -= button + ui.s(2.0);
        }
        let at = Rect::new(x, y, button, button);
        if s.expression || ui.hover(at) {
            let radius = ui.s(7.0);
            ui.scene.rounded(at, radius, theme::now().title.alpha(if s.expression { 0.14 } else { 0.08 }));
        }
        ui.label(at, 0.5, SMALL, Span::new(".*", if s.expression { theme::now().title } else { theme::now().dim }).mono());
        ui.hit(at, Action::SearchExpression);
        x -= ui.s(8.0);
        if !s.field.is_empty() {
            let (current, all) = s.index.count();
            let text = current.map_or_else(|| all.to_string(), |c| format!("{c}/{all}"));
            let span = Span::new(&text, if s.missing { theme::now().red } else { theme::now().dim });
            let w = ui.width(SMALL, span.clone());
            ui.label(Rect::new(x - w, bounds.y, w + 1.0, h), 0.0, SMALL, span);
            x -= w + ui.s(4.0);
        }
        let find = Rect::new(bounds.x + pad, bounds.y, ui.s(20.0), h);
        ui.icon(Icon::Search, find, 16.0, if s.missing { theme::now().red } else { theme::now().dim });
        let left = find.right() + ui.s(6.0);
        let line = s.field.fit(ui.text, NORMAL * ui.scale, 0.0);
        s.field_at = Rect::new(left, (bounds.y + (h - line) / 2.0).round(), x - left - ui.s(4.0), line);
        ui.hit(Rect { y: bounds.y, h, ..s.field_at }, Action::SearchField);
        s.cursor_at = s.field.draw(ui, s.field_at, focused, blink, tr("Search the terminal"));
    }

    /// "make avslutades med kod 2 · Förklara". Nothing has been sent.
    fn offer(&self, ui: &mut Ui, r: Rect) {
        let Some(pane) = self.pane().filter(|p| p.offer) else { return };
        let Some(f) = pane.ran.back() else { return };
        let status = f.status.unwrap_or_default();
        let mut text = fill("{name} ended with status {status}", &[("name", &f.title()), ("status", &status)]);
        if pane.took.as_secs() >= 5 {
            text += &format!(" ({})", commands::how_long(pane.took));
        }
        let label = tr("Explain");
        let (pad, gap, h) = (ui.s(10.0), ui.s(8.0), ui.s(42.0));
        let (icon, close) = (ui.s(18.0), ui.s(26.0));
        let button = ui.button_width(label);
        let fixed = 2.0 * pad + icon + button + close + 3.0 * gap;
        let span = Span::new(text, theme::now().text);
        let w = (ui.width(SMALL, span.clone()) + 2.0).min(r.w - ui.s(32.0) - fixed).max(0.0);
        let bounds = Rect::new(r.right() - ui.s(16.0) - w - fixed, r.bottom() - ui.s(14.0) - h, w + fixed, h).round();
        ui.popup(bounds);
        let mut x = bounds.x + pad;
        ui.icon(Icon::Warning, Rect::new(x, bounds.y, icon, h), 15.0, theme::now().red);
        x += icon + gap;
        ui.label(Rect::new(x, bounds.y, w, h), 0.0, SMALL, span);
        x += w + gap;
        let bh = ui.s(28.0);
        ui.button(Rect::new(x, bounds.y + (h - bh) / 2.0, button, bh).round(), label, Look::Strong, Action::Explain);
        x += button + gap;
        ui.icon_button(Icon::Close, Rect::new(x, bounds.y + (h - close) / 2.0, close, close).round(), 11.0, false, Action::Dismiss);
    }

    fn agent_panel(&mut self, ui: &mut Ui) {
        let Some(r) = self.panel_rect() else { return };
        let none = Default::default();
        let cx = Context {
            agent: &self.agent,
            ran: self.tabs.get(self.active).map_or(&none, |t| &t.pane().ran),
            focused: self.focus == Focus::Panel && self.focused,
            cursor_on: self.blink_on(),
            beat: self.beat(),
        };
        self.panel.draw(ui, r, &cx);
    }

    fn toast(&self, ui: &mut Ui) {
        let Some((text, _)) = &self.toast else { return };
        let r = self.window_rect();
        let (pad, size) = (ui.s(14.0), SMALL * ui.scale);
        let most = (r.w - ui.s(48.0) - 2.0 * pad).min(ui.s(520.0));
        let l = ui.text.layout(&[Span::new(text, theme::now().title)], size, (size * 1.4).round(), crate::text::Fit::Wrap(most));
        let (w, h) = (l.w + 2.0 * pad, l.h + 1.4 * pad);
        let bounds = Rect::new((r.w - w) / 2.0, r.h - h - ui.s(24.0), w, h).round();
        ui.popup(bounds);
        ui.text.draw(ui.scene, &l, bounds.x + pad, bounds.y + 0.7 * pad);
    }

    fn overview(&mut self, ui: &mut Ui) {
        let Overlay::Overview(marked) = self.overlay else { return };
        ui.scene.on(Layer::Above);
        let r = {
            let top = self.header_height();
            let w = self.window_rect();
            Rect::new(0.0, top, w.w, w.h - top)
        };
        ui.hit(r, Action::CloseOverlay);
        let n = self.tabs.len();
        let columns = (n as f32).sqrt().ceil() as usize;
        let rows = n.div_ceil(columns);
        let (margin, gap, label) = (ui.s(32.0), ui.s(24.0), ui.s(34.0));
        let inner = r.inset(margin, margin);
        let cw = (inner.w - gap * (columns - 1) as f32) / columns as f32;
        let ch = (inner.h - gap * (rows - 1) as f32) / rows as f32 - label;
        let cell = self.shape.cell;
        let whole = self.terminal_rect();
        let (gap_between, inset) = (self.gap(), (self.px(1.0), self.px(2.4)));
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let place = Rect::new(inner.x + (i % columns) as f32 * (cw + gap), inner.y + (i / columns) as f32 * (ch + label + gap), cw, ch);
            let (gw, gh) = (whole.w, whole.h);
            let scale = (place.w / gw).min(place.h / gh).min(1.0);
            let (cx, cy) = place.center();
            let card = Rect::new(cx - gw * scale / 2.0, cy - gh * scale / 2.0, gw * scale, gh * scale).round();
            let hover = ui.hover(card);
            let (edge, radius) = (ui.s(8.0), ui.s(10.0));
            let border = if i == marked { theme::now().blue } else if hover { theme::now().dim } else { theme::now().line };
            let line = ui.s(if i == marked { 2.0 } else { 1.0 });
            ui.scene.on(Layer::Below);
            ui.scene.bordered(card.inset(-edge, -edge), radius, self.theme.background, border, line);
            ui.scene.on(Layer::Live);
            ui.scene.push_clip(card);
            let r = Rect::new(0.0, 0.0, gw, gh);
            let (places, dividers) = if tab.zoomed { (vec![(tab.active, r)], Vec::new()) } else { tab.layout.places(r, gap_between) };
            for (id, r) in places {
                if let Some(pane) = tab.panes.iter_mut().find(|p| p.id == id) {
                    miniature(ui, pane, &self.theme, cell, Rect { x: r.x + inset.0, y: r.y + inset.1, ..r }, card, scale);
                    self.frame_at = self.frame_at.into_iter().chain(pane.view.next_frame).min();
                }
            }
            for d in dividers {
                let r = d.rect;
                ui.scene.rect(Rect::new(card.x + r.x * scale, card.y + r.y * scale, r.w * scale, r.h * scale).round(), theme::now().line);
            }
            ui.scene.pop_clip();
            ui.scene.on(Layer::Above);
            ui.named(card.inset(-edge, -edge), Action::Tab(tab.id), tab.title());
            let name = Rect::new(place.x, card.bottom() + edge, place.w, label);
            let color = if i == self.active { theme::now().title } else { theme::now().tab_text };
            ui.label(name, 0.5, NORMAL, Span::new(tab.title(), color));
            if hover {
                let b = ui.s(28.0);
                let button = Rect::new(card.right() - b, card.y, b, b);
                ui.scene.rounded(button, b / 2.0, theme::now().surface_high);
                ui.icon(Icon::Close, button, 13.0, theme::now().title);
                ui.hit(button, Action::CloseTab(tab.id));
            }
        }
    }

    fn draw_menu(&self, ui: &mut Ui, kind: &MenuKind, marked: Option<usize>) {
        let window = self.window_rect();
        ui.hit(window, Action::CloseOverlay);
        let items = self.menu(kind);
        let (row, line, pad) = (ui.s(34.0), ui.s(9.0), ui.s(6.0));
        let height = |a: &Option<Action>| if a.is_some() { row } else { line };
        let h: f32 = items.iter().map(|i| height(&i.action)).sum::<f32>() + 2.0 * pad;
        let w = ui.s(330.0);
        let below = self.header_height() - ui.s(2.0);
        let (x, y) = match kind {
            MenuKind::New => (ui.s(8.0), below),
            MenuKind::Main => (window.w - ui.s(100.0) - w, below),
            MenuKind::Context { x, y, .. } => (*x, *y),
        };
        let near = ui.s(6.0);
        let x = x.min(window.w - w - near).max(near);
        let y = if y + h > window.h - near { (y - h).max(near) } else { y };
        let bounds = Rect::new(x, y, w, h).round();
        ui.popup(bounds);
        let (mut y, mut n) = (bounds.y + pad, 0);
        for item in items {
            let r = Rect::new(bounds.x + pad, y, w - 2.0 * pad, height(&item.action));
            y += r.h;
            let Some(action) = item.action else {
                let thin = ui.s(1.0);
                ui.scene.rect(Rect::new(r.x + ui.s(6.0), (r.y + r.h / 2.0).round(), r.w - ui.s(12.0), thin), theme::now().surface_high);
                continue;
            };
            if marked.map_or(ui.hover(r), |m| m == n) {
                let radius = ui.s(7.0);
                ui.scene.rounded(r, radius, theme::now().surface_high);
            }
            n += 1;
            let text = r.inset(ui.s(10.0), 0.0);
            let keys = ui.label(text, 1.0, 12.0, Span::new(item.keys, theme::now().dim));
            ui.label(Rect { w: text.w - keys - ui.s(8.0), ..text }, 0.0, NORMAL, Span::new(&item.label, theme::now().text));
            ui.named(r, action, item.label);
        }
    }

    pub fn shade(&self, ui: &mut Ui, action: Action) {
        let r = self.window_rect();
        ui.scene.rect(r, theme::now().shade.alpha(0.55));
        ui.hit(r, action);
    }

    fn confirm(&self, ui: &mut Ui, c: &Confirm, marked: usize) {
        self.shade(ui, Action::Nothing);
        let (title, text, buttons) = self.confirmation(c);
        let r = self.window_rect();
        let pad = ui.s(22.0);
        let w = ui.s(420.0).min(r.w - ui.s(32.0));
        let inner = w - 2.0 * pad;
        let size = NORMAL * ui.scale;
        let l = ui.text.layout(&[Span::new(text, theme::now().tab_text)], size, (size * 1.4).round(), crate::text::Fit::Wrap(inner));
        let (head, bh) = (ui.s(30.0), ui.s(36.0));
        let h = 2.0 * pad + head + l.h + ui.s(18.0) + bh;
        let bounds = Rect::new((r.w - w) / 2.0, (r.h - h) / 2.0, w, h).round();
        ui.popup(bounds);
        ui.label(Rect::new(bounds.x + pad, bounds.y + pad - ui.s(4.0), inner, head), 0.0, 17.0, Span::new(title, theme::now().title).weight(700));
        ui.text.draw(ui.scene, &l, bounds.x + pad, bounds.y + pad + head);
        let gap = ui.s(10.0);
        let n = buttons.len() as f32;
        let bw = ((inner - gap * (n - 1.0)) / n).round();
        let y = bounds.bottom() - pad - bh;
        for (i, (label, action)) in buttons.into_iter().enumerate() {
            let r = Rect::new(bounds.x + pad + i as f32 * (bw + gap), y, bw, bh);
            let look = if action == Action::Confirm { Look::Danger } else { Look::Plain };
            ui.button(r, label, look, action);
            if i == marked {
                ui.ring(r);
            }
        }
    }

    /// The keys, and what they do.
    pub fn help_rows(&self) -> Vec<(String, &'static str)> {
        let k = |names: &[&str]| self.keys.show_all(names);
        let mut rows = vec![
            (k(&["commands"]), tr("All commands, to search among")),
            (k(&["explain"]), tr("Explain: the selection, the last error or the screen")),
            (k(&["agent"]), tr("The agent")),
            (k(&["new-tab", "new-window"]), tr("New tab / new window")),
            (k(&["split-right", "split-down"]), tr("Split: new pane to the right / below")),
            (k(&["pane-left", "pane-right", "pane-up", "pane-down"]), tr("Go between the panes (with Alt: move the edge)")),
            (k(&["zoom-pane"]), tr("Show only one pane, or all")),
            (k(&["close", "close-window"]), tr("Close the pane or tab / the window")),
            (k(&["reopen-tab"]), tr("Reopen a closed tab")),
            (k(&["previous-tab", "next-tab"]), tr("Previous / next tab")),
            (k(&["overview"]), tr("Overview of the tabs")),
            (k(&["copy", "paste"]), tr("Copy / paste")),
            (k(&["copy-output"]), tr("Copy what the last command printed")),
            (k(&["previous-command", "next-command"]), tr("Previous / next command")),
            (k(&["page-up", "page-down"]), tr("Scroll back / forward")),
            (k(&["search"]), tr("Search")),
            (k(&["copy-mode"]), tr("Select text with the keys")),
            (k(&["hints"]), tr("Pick a link, path or hash with the keys")),
            (k(&["larger-text", "smaller-text", "normal-text"]), tr("Size of the text")),
            (tr("Ctrl+click").into(), tr("Open a link")),
            (tr("Alt+click / drag").into(), tr("Move the cursor on the command line / select a block")),
            (tr("Shift+mouse").into(), tr("Select when a program uses the mouse")),
        ];
        rows.retain(|(keys, _)| !keys.is_empty());
        rows
    }

    fn help(&self, ui: &mut Ui) {
        self.shade(ui, Action::CloseOverlay);
        let rows = self.help_rows();
        let r = self.window_rect();
        let (pad, row) = (ui.s(22.0), ui.s(24.0));
        let w = ui.s(640.0).min(r.w - ui.s(24.0));
        let h = 2.0 * pad + ui.s(36.0) + rows.len() as f32 * row + ui.s(34.0);
        let bounds = Rect::new((r.w - w) / 2.0, ((r.h - h) / 2.0).max(ui.s(8.0)), w, h).round();
        ui.popup(bounds);
        let inner = bounds.inset(pad, pad);
        ui.label(Rect { h: ui.s(26.0), ..inner }, 0.0, 17.0, Span::new(tr("Keyboard shortcuts"), theme::now().title).weight(700));
        let mut y = inner.y + ui.s(36.0);
        let left = ui.s(196.0);
        for (keys, what) in rows {
            ui.label(Rect::new(inner.x, y, left, row), 0.0, SMALL, Span::new(keys, theme::now().blue).weight(500));
            ui.label(Rect::new(inner.x + left, y, inner.w - left, row), 0.0, SMALL, Span::new(what, theme::now().text));
            y += row;
        }
        let about = format!("ai-terminal {} · {}", env!("CARGO_PKG_VERSION"), self.gpu_name);
        ui.label(Rect::new(inner.x, y + ui.s(10.0), inner.w, row), 0.0, 12.0, Span::new(about, theme::now().dim));
    }
}

/// The whole terminal, small, in a card. `r`: its place in the tab.
fn miniature(ui: &mut Ui, pane: &mut Pane, theme: &theme::Theme, cell: crate::text::Cell, r: Rect, card: Rect, scale: f32) {
    let look = view::Look { focused: true, ..Default::default() };
    pane.view.update(&mut pane.session.term.lock(), ui.text, theme, &look);
    pane.session.drawn();
    ui.scene.transformed(scale, card.x, card.y, |scene| {
        scene.push_clip(r);
        pane.view.draw(scene, &cell, r.x, r.y);
        scene.pop_clip();
    });
}

/// The command whose output the window begins in the middle of, and whether
/// it failed.
fn command_above<T: EventListener>(screen: &Screen<T>) -> Option<(String, bool)> {
    command_line_above(screen)?;
    let block = screen.blocks.at(screen.id(Line(-(screen.grid().display_offset() as i32))))?;
    let text = commands::typed(screen, block)?;
    let text = crate::agent::question::first_line(&text, 200);
    (!text.is_empty()).then(|| (text, block.failed()))
}

/// Where its command line is.
pub fn command_line_above<T: EventListener>(screen: &Screen<T>) -> Option<u64> {
    let offset = screen.grid().display_offset() as i32;
    if offset == 0 || screen.alternate() {
        return None;
    }
    let top = screen.id(Line(-offset));
    let block = screen.blocks.at(top)?;
    // The strip lies over the first line: not when that is the last one.
    (block.output? <= top && block.end.is_none_or(|e| e > top + 1)).then_some(block.prompt)
}

fn progress_bar(ui: &mut Ui, r: Rect, p: Progress, beat: usize) {
    let (color, from, to) = match p {
        Progress::None => return,
        Progress::Normal(n) => (theme::now().blue, 0.0, f32::from(n) / 100.0),
        Progress::Error(n) => (theme::now().red, 0.0, if n == 0 { 1.0 } else { f32::from(n) / 100.0 }),
        Progress::Paused(n) => (theme::now().yellow, 0.0, if n == 0 { 1.0 } else { f32::from(n) / 100.0 }),
        // Back and forth.
        Progress::Busy => {
            let at = [0, 1, 2, 3, 2, 1][beat % 6] as f32 * 0.25;
            (theme::now().blue, at, at + 0.25)
        }
    };
    let radius = r.h / 2.0;
    ui.scene.rounded(r, radius, theme::now().title.alpha(0.08));
    ui.scene.rounded(Rect::new(r.x + r.w * from, r.y, (r.w * (to - from)).max(r.h), r.h), radius, color);
}
