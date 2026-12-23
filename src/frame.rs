//! How the window looks: measured from the screenshot the program is designed
//! after. What moves by itself (the terminals) can be drawn anew alone; the
//! rest is drawn all at once.

use crate::{
    app::{App, Confirm, Focus, Overlay, Tab},
    gfx::{Layer, Rect},
    icons::Icon,
    panel::Context,
    text::Span,
    theme::{self, Rgba},
    ui::{Action, Look, MenuKind, NORMAL, SMALL, Ui},
    view,
    words::{sv, tr},
};

const CONTROL: f32 = 34.0;

impl App {
    pub fn frame(&mut self, ui: &mut Ui) {
        let window = self.window_rect();
        let body = self.body();
        let opacity = self.config.window.opacity;
        if matches!(self.overlay, Overlay::Overview(_)) {
            ui.scene.rect(body, theme::TAB_BAR);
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
            ui.scene.bordered(window, radius, theme::TITLE.alpha(0.0), theme::TITLE.alpha(0.1), line);
            self.edges(ui, window);
        }
        ui.mouse = mouse;
        match &self.overlay {
            Overlay::Menu(kind, marked) => self.draw_menu(ui, kind, *marked),
            Overlay::Help => self.help(ui),
            Overlay::Confirm(c) => self.confirm(ui, c),
            Overlay::None | Overlay::Overview(_) => {}
        }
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
        ui.scene.rect(bar, theme::HEADER);
        ui.hit(bar, Action::Titlebar);

        let overview = matches!(self.overlay, Overlay::Overview(_));
        let title = match self.tab() {
            _ if overview => tr("Flikar", "Tabs").to_string(),
            Some(t) => t.title(),
            None => String::new(),
        };
        let color = if self.focused { theme::TITLE } else { theme::DIM };
        let side = ui.s(if w > ui.s(620.0) { 222.0 } else { 80.0 });
        if w > ui.s(470.0) {
            ui.label(bar.inset(side, 0.0), 0.5, NORMAL, Span::new(title, color).weight(700));
        }

        let size = ui.s(CONTROL);
        let at = |x: f32| Rect::new(x - size / 2.0, (h - size) / 2.0, size, size).round();
        let menu = |kind: &MenuKind| matches!(&self.overlay, Overlay::Menu(k, _) if k == kind);
        ui.icon_button(Icon::NewTab, at(ui.s(22.4)), 17.0, false, Action::NewTab);
        let line = ui.s(1.0);
        ui.scene.rect(Rect::new(ui.s(40.0), ui.s(12.0), line, h - 2.0 * ui.s(12.0)), Rgba::new(0x2a2a3a));
        let down = Rect { x: ui.s(44.0), w: ui.s(26.0), ..at(0.0) };
        ui.icon_button(Icon::Down, down, 15.0, menu(&MenuKind::New), Action::Menu(MenuKind::New));

        if self.config.agent.enabled {
            let r = at(w - ui.s(197.6));
            ui.icon_button(Icon::Agent, r, 18.0, self.panel.open, Action::Panel);
            if self.agent.permission.is_some() || self.agent.busy() {
                let color = if self.agent.permission.is_some() { theme::YELLOW } else { theme::BLUE };
                ui.scene.circle(r.right() - ui.s(7.0), r.y + ui.s(7.0), 3.5 * ui.scale, color);
            }
        }
        ui.icon_button(Icon::Grid, at(w - ui.s(161.6)), 17.0, overview, Action::Overview);
        ui.icon_button(Icon::Menu, at(w - ui.s(125.6)), 18.0, menu(&MenuKind::Main), Action::Menu(MenuKind::Main));
        let y = h / 2.0;
        let shade = |c: Rgba| if self.focused { c } else { c.mix(theme::HEADER, 0.45) };
        let big = if self.shape.maximized { Icon::Restore } else { Icon::Maximize };
        ui.close_circle(w - 83.2 * ui.scale, y, shade(theme::YELLOW), Icon::Minimize, Action::Minimize);
        ui.close_circle(w - 53.3 * ui.scale, y, shade(theme::GREEN), big, Action::Maximize);
        ui.close_circle(w - 23.2 * ui.scale, y, shade(theme::RED), Icon::Close, Action::CloseWindow);
    }

    fn tab_strip(&self, ui: &mut Ui) {
        let Some(bar) = self.tab_bar() else { return };
        ui.scene.rect(bar, theme::TAB_BAR);
        ui.hit(bar, Action::Titlebar);
        let line = ui.s(1.0);
        ui.scene.rect(Rect::new(bar.x, bar.bottom() - line, bar.w, line), theme::LINE);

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
                ui.scene.rounded(r, radius, if active { theme::TAB_ACTIVE } else { theme::TAB_HOVER });
            } else if i > 0 && i - 1 != self.active && !hover[i - 1] {
                let x = (r.x - (gap + line) / 2.0).round();
                ui.scene.rect(Rect::new(x, r.y + ui.s(9.0), line, r.h - ui.s(18.0)), theme::LINE);
            }
            ui.hit(r, Action::Tab(tab.id));
            let color = if active { theme::TAB_TEXT_ACTIVE } else { theme::TAB_TEXT };
            // Centered in the tab, if it can be without touching the button.
            let pad = ui.s(if w > ui.s(150.0) { 34.0 } else { 26.0 });
            let close = active || hover[i];
            let mut place = if w > ui.s(150.0) { r.inset(pad, 0.0) } else { Rect { x: r.x + ui.s(8.0), w: r.w - ui.s(8.0) - if close { pad } else { ui.s(8.0) }, ..r } };
            if tab.bell {
                ui.scene.circle(r.x + ui.s(14.0), r.y + r.h / 2.0, 3.5 * ui.scale, theme::YELLOW);
                place = Rect { x: place.x + ui.s(6.0), w: place.w - ui.s(12.0), ..place };
            }
            ui.label(place, 0.5, NORMAL, Span::new(tab.title(), color).weight(460));
            if close {
                let b = ui.s(24.0);
                let button = Rect::new(r.right() - ui.s(18.2) - b / 2.0, r.y + (r.h - b) / 2.0, b, b).round();
                if ui.hover(button) {
                    ui.scene.rounded(button, b / 2.0, theme::TITLE.alpha(0.14));
                }
                ui.icon(Icon::Close, button, 13.0, Rgba::new(0xb9bbc0));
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

    /// The terminal itself: what changes when a program writes something.
    pub fn live(&mut self, ui: &mut Ui) {
        ui.scene.on(Layer::Live);
        let r = self.terminal_rect();
        let (x, y) = self.grid_origin();
        let scrollbar = self.scrollbar();
        let blink = self.blink_on();
        ui.scene.push_clip(r);
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let scrolled = {
            let mut term = tab.session.term.lock();
            let (mut matches, mut current) = (Vec::new(), None);
            if let Some(s) = &mut self.search {
                s.index.refresh(&term);
                (matches, current) = (s.index.visible(&term), s.index.current(&term));
            }
            let look = view::Look {
                focused: self.focused && self.focus == Focus::Terminal && matches!(self.overlay, Overlay::None),
                cursor_on: blink || !term.cursor_style().blinking,
                matches,
                current,
                link: self.link.as_ref().map(|(_, m)| m.clone()),
            };
            tab.view.update(&mut term, ui.text, &self.theme, &look);
            term.grid().display_offset() > 0
        };
        tab.session.drawn();
        tab.view.draw(ui.scene, &self.shape.cell, x, y);
        if let Some(at) = tab.view.cursor_at(&self.shape.cell, x, y) {
            self.cursor_at = at;
        }
        if !self.preedit.is_empty() {
            let at = self.cursor_at;
            let size = (self.config.font.size + self.zoom) * crate::text::POINT;
            let span = Span::new(&self.preedit, theme::TITLE).mono();
            let w = ui.width(size, span.clone());
            let line = ui.s(1.0);
            ui.scene.rect(Rect::new(at.x, at.y, w, at.h), theme::SURFACE);
            ui.label(Rect::new(at.x, at.y, w + 2.0, at.h), 0.0, size, span);
            ui.scene.rect(Rect::new(at.x, at.bottom() - line, w, line), theme::TITLE);
        }
        if let Some((track, thumb)) = scrollbar {
            let hover = ui.hover(track);
            if hover || scrolled {
                let w = ui.s(if hover { 7.0 } else { 4.0 });
                let bar = Rect::new(track.right() - w - ui.s(3.0), thumb.y + ui.s(2.0), w, thumb.h - ui.s(4.0));
                ui.scene.rounded(bar, w / 2.0, theme::TITLE.alpha(if hover { 0.45 } else { 0.25 }));
            }
        }
        ui.scene.pop_clip();
    }

    fn around_terminal(&mut self, ui: &mut Ui) {
        let r = self.terminal_rect();
        ui.scene.push_clip(r);
        ui.hit(r, Action::Terminal);
        let scrollbar = self.scrollbar();
        self.scrolls = scrollbar.is_some();
        if let Some((track, _)) = scrollbar {
            ui.hit(track, Action::Scrollbar);
        }
        self.search_bar(ui, r);
        self.offer(ui, r);
        ui.scene.pop_clip();
    }

    fn search_bar(&mut self, ui: &mut Ui, r: Rect) {
        let blink = self.blink_on();
        let focused = self.focus == Focus::Search && self.focused;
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
            ui.scene.rounded(at, radius, theme::TITLE.alpha(if s.expression { 0.14 } else { 0.08 }));
        }
        ui.label(at, 0.5, SMALL, Span::new(".*", if s.expression { theme::TITLE } else { theme::DIM }).mono());
        ui.hit(at, Action::SearchExpression);
        x -= ui.s(8.0);
        if !s.field.is_empty() {
            let (current, all) = s.index.count();
            let text = current.map_or_else(|| all.to_string(), |c| format!("{c}/{all}"));
            let span = Span::new(&text, if s.missing { theme::RED } else { theme::DIM });
            let w = ui.width(SMALL, span.clone());
            ui.label(Rect::new(x - w, bounds.y, w + 1.0, h), 0.0, SMALL, span);
            x -= w + ui.s(4.0);
        }
        let find = Rect::new(bounds.x + pad, bounds.y, ui.s(20.0), h);
        ui.icon(Icon::Search, find, 16.0, if s.missing { theme::RED } else { theme::DIM });
        let left = find.right() + ui.s(6.0);
        let line = s.field.fit(&mut ui.text.fonts, NORMAL * ui.scale, 0.0);
        s.field_at = Rect::new(left, (bounds.y + (h - line) / 2.0).round(), x - left - ui.s(4.0), line);
        ui.hit(Rect { y: bounds.y, h, ..s.field_at }, Action::SearchField);
        s.cursor_at = s.field.draw(ui, s.field_at, focused, blink, tr("Sök i terminalen", "Search the terminal"));
    }

    /// "make avslutades med kod 2 · Förklara". Nothing has been sent.
    fn offer(&self, ui: &mut Ui, r: Rect) {
        let Some(f) = self.tab().filter(|t| t.offer).and_then(|t| t.last.as_ref()) else { return };
        let status = f.status.unwrap_or_default();
        let text = if sv() { format!("{} avslutades med kod {status}", f.title()) } else { format!("{} ended with status {status}", f.title()) };
        let label = tr("Förklara", "Explain");
        let (pad, gap, h) = (ui.s(10.0), ui.s(8.0), ui.s(42.0));
        let (icon, close) = (ui.s(18.0), ui.s(26.0));
        let button = ui.button_width(label);
        let fixed = 2.0 * pad + icon + button + close + 3.0 * gap;
        let span = Span::new(text, theme::TEXT);
        let w = (ui.width(SMALL, span.clone()) + 2.0).min(r.w - ui.s(32.0) - fixed).max(0.0);
        let bounds = Rect::new(r.right() - ui.s(16.0) - w - fixed, r.bottom() - ui.s(14.0) - h, w + fixed, h).round();
        ui.popup(bounds);
        let mut x = bounds.x + pad;
        ui.icon(Icon::Warning, Rect::new(x, bounds.y, icon, h), 15.0, theme::RED);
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
        let cx = Context {
            agent: &self.agent,
            last: self.tabs.get(self.active).and_then(|t| t.last.as_ref()),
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
        let l = ui.text.layout(&[Span::new(text, theme::TITLE)], size, (size * 1.4).round(), crate::text::Fit::Wrap(most));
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
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let place = Rect::new(inner.x + (i % columns) as f32 * (cw + gap), inner.y + (i / columns) as f32 * (ch + label + gap), cw, ch);
            let (gw, gh) = (tab.session.size.cols as f32 * cell.w, tab.session.size.rows as f32 * cell.h);
            let scale = (place.w / gw).min(place.h / gh).min(1.0);
            let (cx, cy) = place.center();
            let card = Rect::new(cx - gw * scale / 2.0, cy - gh * scale / 2.0, gw * scale, gh * scale).round();
            let hover = ui.hover(card);
            let (edge, radius) = (ui.s(8.0), ui.s(10.0));
            let border = if i == marked { theme::BLUE } else if hover { theme::DIM } else { theme::LINE };
            let line = ui.s(if i == marked { 2.0 } else { 1.0 });
            ui.scene.on(Layer::Below);
            ui.scene.bordered(card.inset(-edge, -edge), radius, self.theme.background, border, line);
            ui.scene.on(Layer::Live);
            ui.scene.push_clip(card);
            miniature(ui, tab, &self.theme, cell, card, scale);
            ui.scene.pop_clip();
            ui.scene.on(Layer::Above);
            ui.hit(card.inset(-edge, -edge), Action::Tab(tab.id));
            let name = Rect::new(place.x, card.bottom() + edge, place.w, label);
            let color = if i == self.active { theme::TITLE } else { theme::TAB_TEXT };
            ui.label(name, 0.5, NORMAL, Span::new(tab.title(), color));
            if hover {
                let b = ui.s(28.0);
                let button = Rect::new(card.right() - b, card.y, b, b);
                ui.scene.rounded(button, b / 2.0, theme::SURFACE_HIGH);
                ui.icon(Icon::Close, button, 13.0, theme::TITLE);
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
        let w = ui.s(290.0);
        let below = self.header_height() - ui.s(2.0);
        let (x, y) = match kind {
            MenuKind::New => (ui.s(8.0), below),
            MenuKind::Main => (window.w - ui.s(100.0) - w, below),
            MenuKind::Context(x, y, _) => (*x, *y),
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
                ui.scene.rect(Rect::new(r.x + ui.s(6.0), (r.y + r.h / 2.0).round(), r.w - ui.s(12.0), thin), theme::SURFACE_HIGH);
                continue;
            };
            if marked.map_or(ui.hover(r), |m| m == n) {
                let radius = ui.s(7.0);
                ui.scene.rounded(r, radius, theme::SURFACE_HIGH);
            }
            n += 1;
            let text = r.inset(ui.s(10.0), 0.0);
            let keys = ui.label(text, 1.0, 12.0, Span::new(item.keys, theme::DIM));
            ui.label(Rect { w: text.w - keys - ui.s(8.0), ..text }, 0.0, NORMAL, Span::new(item.label, theme::TEXT));
            ui.hit(r, action);
        }
    }

    fn shade(&self, ui: &mut Ui, action: Action) {
        let r = self.window_rect();
        ui.scene.rect(r, theme::CRUST.alpha(0.55));
        ui.hit(r, action);
    }

    fn confirm(&self, ui: &mut Ui, c: &Confirm) {
        self.shade(ui, Action::Nothing);
        let (title, text, go) = self.confirmation(c);
        let r = self.window_rect();
        let pad = ui.s(22.0);
        let w = ui.s(420.0).min(r.w - ui.s(32.0));
        let inner = w - 2.0 * pad;
        let size = NORMAL * ui.scale;
        let l = ui.text.layout(&[Span::new(text, theme::TAB_TEXT)], size, (size * 1.4).round(), crate::text::Fit::Wrap(inner));
        let (head, bh) = (ui.s(30.0), ui.s(36.0));
        let h = 2.0 * pad + head + l.h + ui.s(18.0) + bh;
        let bounds = Rect::new((r.w - w) / 2.0, (r.h - h) / 2.0, w, h).round();
        ui.popup(bounds);
        ui.label(Rect::new(bounds.x + pad, bounds.y + pad - ui.s(4.0), inner, head), 0.0, 17.0, Span::new(title, theme::TITLE).weight(700));
        ui.text.draw(ui.scene, &l, bounds.x + pad, bounds.y + pad + head);
        let gap = ui.s(10.0);
        let bw = ((inner - gap) / 2.0).round();
        let y = bounds.bottom() - pad - bh;
        ui.button(Rect::new(bounds.x + pad, y, bw, bh), tr("Avbryt", "Cancel"), Look::Plain, Action::CloseOverlay);
        ui.button(Rect::new(bounds.x + pad + bw + gap, y, bw, bh), go, Look::Danger, Action::Confirm);
    }

    fn help(&self, ui: &mut Ui) {
        self.shade(ui, Action::CloseOverlay);
        let rows = [
            ("Ctrl+Shift+E", tr("Förklara: det markerade, senaste felet eller skärmen", "Explain: the selection, the last error or the screen")),
            ("Ctrl+Shift+A", tr("Agenten", "The agent")),
            ("Ctrl+Shift+T / N", tr("Ny flik / nytt fönster", "New tab / new window")),
            ("Ctrl+Shift+W / Q", tr("Stäng fliken / fönstret", "Close the tab / the window")),
            ("Ctrl+PgUp / PgDn", tr("Föregående / nästa flik", "Previous / next tab")),
            ("Alt+1 … 9", tr("Gå till en flik", "Go to a tab")),
            ("Ctrl+Shift+O", tr("Översikt över flikarna", "Overview of the tabs")),
            ("Ctrl+Shift+C / V", tr("Kopiera / klistra in", "Copy / paste")),
            ("Ctrl+Shift+F", tr("Sök", "Search")),
            ("Shift+PgUp / PgDn", tr("Bläddra bakåt / framåt", "Scroll back / forward")),
            ("Ctrl++ / - / 0", tr("Textens storlek", "Size of the text")),
            (tr("Ctrl+klick", "Ctrl+click"), tr("Öppna en länk", "Open a link")),
            (tr("Alt+dra", "Alt+drag"), tr("Markera ett block", "Select a block")),
            (tr("Shift+mus", "Shift+mouse"), tr("Markera när ett program använder musen", "Select when a program uses the mouse")),
            ("F11", tr("Helskärm", "Full screen")),
        ];
        let r = self.window_rect();
        let (pad, row) = (ui.s(22.0), ui.s(26.0));
        let w = ui.s(580.0).min(r.w - ui.s(24.0));
        let h = 2.0 * pad + ui.s(36.0) + rows.len() as f32 * row + ui.s(34.0);
        let bounds = Rect::new((r.w - w) / 2.0, ((r.h - h) / 2.0).max(ui.s(8.0)), w, h).round();
        ui.popup(bounds);
        let inner = bounds.inset(pad, pad);
        ui.label(Rect { h: ui.s(26.0), ..inner }, 0.0, 17.0, Span::new(tr("Kortkommandon", "Keyboard shortcuts"), theme::TITLE).weight(700));
        let mut y = inner.y + ui.s(36.0);
        let left = ui.s(150.0);
        for (keys, what) in rows {
            ui.label(Rect::new(inner.x, y, left, row), 0.0, SMALL, Span::new(keys, theme::BLUE).weight(500));
            ui.label(Rect::new(inner.x + left, y, inner.w - left, row), 0.0, SMALL, Span::new(what, theme::TEXT));
            y += row;
        }
        let about = format!("ai-terminal {} · {}", env!("CARGO_PKG_VERSION"), self.gpu_name);
        ui.label(Rect::new(inner.x, y + ui.s(10.0), inner.w, row), 0.0, 12.0, Span::new(about, theme::DIM));
    }
}

fn miniature(ui: &mut Ui, tab: &mut Tab, theme: &theme::Theme, cell: crate::text::Cell, card: Rect, scale: f32) {
    let look = view::Look { focused: true, ..Default::default() };
    tab.view.update(&mut tab.session.term.lock(), ui.text, theme, &look);
    tab.session.drawn();
    ui.scene.transformed(scale, card.x, card.y, |scene| tab.view.draw(scene, &cell, 0.0, 0.0));
}
