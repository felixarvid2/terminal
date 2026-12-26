//! The agent's panel beside the terminal: the conversation, what it wants to
//! do, and the field to ask it something.

use std::time::Instant;

use crate::{
    agent::{
        Agent, Choice, Entry, Status,
        answer::{self, Block},
        question::Finished,
    },
    field::Field,
    gfx::Rect,
    icons::Icon,
    text::Span,
    theme::{self, Rgba},
    ui::{Action, Look, NORMAL, SMALL, Ui},
    words::tr,
};

pub struct Panel {
    pub open: bool,
    /// Logical pixels.
    pub width: f32,
    pub field: Field,
    /// Where the field's text was drawn, and its cursor.
    pub field_at: Rect,
    pub cursor_at: Rect,
    /// Pixels up from the end of the conversation.
    pub scroll: f32,
    height: f32,
    room: f32,
    /// The user's own choice for this question; otherwise a failed command
    /// is attached.
    pub attach: Option<bool>,
    /// When the approval came up: a click meant for something else should
    /// not land on it.
    pub asked: Option<Instant>,
}

pub struct Context<'a> {
    pub agent: &'a Agent,
    pub last: Option<&'a Finished>,
    pub focused: bool,
    pub cursor_on: bool,
    /// Counts while the agent is thinking.
    pub beat: usize,
}

impl Panel {
    pub fn new(width: f32) -> Self {
        Self {
            open: false,
            width,
            field: Field::new(true),
            field_at: Rect::default(),
            cursor_at: Rect::default(),
            scroll: 0.0,
            height: 0.0,
            room: 0.0,
            attach: None,
            asked: None,
        }
    }

    /// The last command, if there is one that can be sent.
    pub fn attachable(last: Option<&Finished>) -> Option<&Finished> {
        last.filter(|f| !f.private && !f.full_screen)
    }

    pub fn attached<'a>(&self, last: Option<&'a Finished>) -> Option<&'a Finished> {
        Self::attachable(last).filter(|f| self.attach.unwrap_or(f.failed()))
    }

    pub fn scroll_by(&mut self, pixels: f32) {
        self.scroll = (self.scroll + pixels).clamp(0.0, (self.height - self.room).max(0.0));
    }

    pub fn draw(&mut self, ui: &mut Ui, r: Rect, cx: &Context) {
        ui.scene.rect(r, theme::now().tab_bar);
        let line = ui.s(1.0);
        ui.scene.rect(Rect::new(r.x, r.y, line, r.h), theme::now().line);
        ui.hit(r, Action::Transcript);
        ui.scene.push_clip(r);

        let head = Rect::new(r.x, r.y, r.w, ui.s(46.0));
        self.head(ui, head, cx);
        let foot = self.foot(ui, r, cx);

        let pad = ui.s(14.0);
        let view = Rect::new(r.x + line, head.bottom(), r.w - line, foot - head.bottom());
        let (x, w) = (r.x + pad, r.w - 2.0 * pad);
        // Once unseen, to know the height.
        ui.scene.push_clip(Rect::new(-1e5, -1e5, 0.0, 0.0));
        let height = conversation(ui, x, 0.0, w, cx);
        ui.scene.pop_clip();
        if self.scroll > 0.0 && height > self.height {
            // What is being read stays where it is when more arrives below.
            self.scroll += height - self.height;
        }
        (self.height, self.room) = (height, view.h);
        self.scroll_by(0.0);
        ui.scene.push_clip(view);
        let y = if height > view.h { view.bottom() - height + self.scroll } else { view.y };
        conversation(ui, x, y.round(), w, cx);
        if height > view.h {
            let bar = (view.h * view.h / height).max(ui.s(30.0));
            let top = view.y + (view.h - bar) * (1.0 - self.scroll / (height - view.h));
            let (bw, radius) = (ui.s(4.0), ui.s(2.0));
            ui.scene.rounded(Rect::new(r.right() - 2.0 * bw, top, bw, bar), radius, theme::now().title.alpha(0.22));
        }
        ui.scene.pop_clip();
        ui.scene.pop_clip();

        let edge = ui.s(4.0);
        ui.hit(Rect::new(r.x - edge, r.y, 2.0 * edge, r.h), Action::PanelEdge);
    }

    fn head(&mut self, ui: &mut Ui, r: Rect, cx: &Context) {
        let pad = ui.s(14.0);
        let (color, status) = match &cx.agent.status {
            Status::Off => (theme::now().dim, ""),
            Status::Connecting => (theme::now().yellow, tr("Ansluter", "Connecting")),
            Status::Disconnected(_) => (theme::now().red, tr("Inte ansluten", "Not connected")),
            Status::Idle => (theme::now().green, tr("Redo", "Ready")),
            Status::Working => (theme::now().blue, tr("Arbetar", "Working")),
        };
        let icon = Rect::new(r.x + pad, r.y, ui.s(18.0), r.h);
        ui.icon(Icon::Agent, icon, 18.0, theme::now().mauve);
        let button = ui.s(30.0);
        let buttons = 2.0 * button + ui.s(4.0) + ui.s(8.0);
        let x = icon.right() + ui.s(8.0);
        let room = r.right() - buttons - x;
        let w = ui.label(Rect::new(x, r.y, room, r.h), 0.0, NORMAL, Span::new(tr("Agenten", "The agent"), theme::now().title).weight(700));
        let dot = x + w + ui.s(16.0);
        if !status.is_empty() {
            ui.scene.circle(dot, r.y + r.h / 2.0 + ui.s(0.5), 3.5 * ui.scale, color);
            let from = dot + ui.s(9.0);
            ui.label(Rect::new(from, r.y, r.right() - buttons - from, r.h), 0.0, SMALL, Span::new(status, theme::now().dim));
        }
        let y = r.y + ((r.h - button) / 2.0).round();
        let close = Rect::new(r.right() - ui.s(8.0) - button, y, button, button);
        ui.icon_button(Icon::Close, close, 13.0, false, Action::Panel);
        if !cx.agent.entries.is_empty() {
            let new = Rect { x: close.x - button - ui.s(4.0), ..close };
            ui.icon_button(Icon::Plus, new, 17.0, false, Action::NewConversation);
        }
    }

    /// The field and what is around it. Where it begins.
    fn foot(&mut self, ui: &mut Ui, r: Rect, cx: &Context) -> f32 {
        let (pad, gap) = (ui.s(12.0), ui.s(9.0));
        let button = ui.s(30.0);
        let inner = r.w - 2.0 * pad - 3.0 * gap - button;
        let size = NORMAL * ui.scale;
        let height = self.field.fit(&mut ui.text.fonts, size, inner);
        let line = (size * 1.35).round();
        let height = height.min(7.0 * line);
        let bounds = Rect::new(r.x + pad, r.bottom() - pad - height - 2.0 * gap, r.w - 2.0 * pad, height + 2.0 * gap);
        let border = if cx.focused { theme::now().blue } else { theme::now().surface_high };
        let (radius, thin) = (ui.s(10.0), ui.s(1.0));
        ui.scene.bordered(bounds, radius, theme::now().title_bar, border, thin);
        ui.hit(bounds, Action::Field);
        self.field_at = Rect::new(bounds.x + gap, bounds.y + gap, inner, height);
        self.cursor_at = self.field.draw(ui, self.field_at, cx.focused, cx.cursor_on, tr("Fråga agenten", "Ask the agent"));
        let send = Rect::new(bounds.right() - button - ui.s(4.0), bounds.bottom() - button - ui.s(4.0), button, button);
        if cx.agent.busy() {
            ui.icon_button(Icon::Stop, send, 16.0, false, Action::Stop);
        } else if self.field.is_empty() {
            ui.icon(Icon::Send, send, 18.0, theme::now().surface_high);
        } else {
            ui.icon_button(Icon::Send, send, 18.0, false, Action::Send);
        }

        let mut top = bounds.y;
        if let Some(f) = Self::attachable(cx.last) {
            let on = self.attach.unwrap_or(f.failed());
            let row = Rect::new(bounds.x, top - ui.s(30.0), bounds.w, ui.s(26.0));
            let hover = ui.hover(row);
            let side = ui.s(16.0);
            let tick = Rect::new(row.x + ui.s(2.0), row.y + ((row.h - side) / 2.0).round(), side, side);
            let (radius, thin) = (ui.s(4.0), ui.s(1.0));
            if on {
                ui.scene.rounded(tick, radius, theme::now().blue);
                ui.icon(Icon::Check, tick, 13.0, theme::now().on_color);
            } else {
                ui.scene.bordered(tick, radius, theme::now().title_bar, theme::now().dim, thin);
            }
            let x = tick.right() + ui.s(8.0);
            let color = if hover { theme::now().text } else { theme::now().dim };
            let text = format!("{} {}", tr("Skicka med", "Include"), f.title());
            ui.label(Rect::new(x, row.y, row.right() - x, row.h), 0.0, SMALL, Span::new(text, color));
            ui.hit(row, Action::Attach);
            top = row.y;
        }
        top - ui.s(8.0)
    }
}

fn conversation(ui: &mut Ui, x: f32, top: f32, w: f32, cx: &Context) -> f32 {
    let mut y = top + ui.s(4.0);
    if cx.agent.entries.is_empty() && cx.agent.permission.is_none() {
        y = welcome(ui, x, y, w, cx);
    }
    for (i, entry) in cx.agent.entries.iter().enumerate() {
        y = match entry {
            Entry::You { shown, sent, open } => you(ui, x, y, w, i, shown, sent, *open),
            Entry::Agent(text) => blocks(ui, x, y, w, text),
            Entry::Tool { title, failed } => {
                let color = if *failed { theme::now().red } else { theme::now().dim };
                let side = ui.s(20.0);
                let row = Rect::new(x, y, side, side);
                ui.icon(if *failed { Icon::Warning } else { Icon::Tool }, row, 14.0, color);
                let text = if *failed { format!("{title}: {}", tr("misslyckades", "failed")) } else { title.clone() };
                let h = ui.wrapped(x + side + ui.s(4.0), y + ui.s(1.0), w - side - ui.s(4.0), SMALL, &[Span::new(text, color)]);
                y + h.max(side) + ui.s(6.0)
            }
            Entry::Note(text) => y + ui.wrapped(x, y, w, SMALL, &[Span::new(text, theme::now().dim)]) + ui.s(10.0),
            Entry::Problem(text) => problem(ui, x, y, w, text),
        };
    }
    if let Some(p) = &cx.agent.permission {
        y = permission(ui, x, y, w, &p.title, &p.arguments, p.allow_always.is_some());
    } else if cx.agent.busy() {
        let dots = ".".repeat(cx.beat % 4);
        y += ui.wrapped(x, y, w, SMALL, &[Span::new(format!("{}{dots}", tr("Agenten tänker", "The agent is thinking")), theme::now().dim)]) + ui.s(8.0);
    }
    y + ui.s(6.0) - top
}

fn welcome(ui: &mut Ui, x: f32, y: f32, w: f32, cx: &Context) -> f32 {
    let mut y = y + ui.s(4.0);
    let text = tr(
        "Agenten förklarar fel och föreslår kommandon. Den ser bara det du skickar, och lösenord och nycklar stryks först.",
        "The agent explains errors and suggests commands. It sees only what you send, with passwords and keys removed first.",
    );
    y += ui.wrapped(x, y, w, NORMAL, &[Span::new(text, theme::now().tab_text)]) + ui.s(14.0);
    if let Status::Disconnected(reason) = &cx.agent.status {
        y = problem(ui, x, y, w, reason) + ui.s(4.0);
    }
    let h = ui.s(34.0);
    if let Some(f) = cx.last.filter(|f| f.failed()) {
        let label = format!("{} {}", tr("Förklara felet från", "Explain the error from"), f.title());
        ui.button(Rect::new(x, y, w, h), &label, Look::Strong, Action::Explain);
        y += h + ui.s(8.0);
    }
    ui.button(Rect::new(x, y, w, h), tr("Förklara det som syns i terminalen", "Explain what the terminal shows"), Look::Plain, Action::ExplainScreen);
    y + h + ui.s(8.0)
}

#[allow(clippy::too_many_arguments)]
fn you(ui: &mut Ui, x: f32, y: f32, w: f32, index: usize, shown: &str, sent: &str, open: bool) -> f32 {
    let pad = ui.s(10.0);
    let spans = [Span::new(shown, theme::now().title)];
    let size = NORMAL * ui.scale;
    let inner = w - ui.s(24.0) - 2.0 * pad;
    let l = ui.text.layout(&spans, size, (size * 1.4).round(), crate::text::Fit::Wrap(inner));
    let bubble = Rect::new(x + w - l.w - 2.0 * pad, y, l.w + 2.0 * pad, l.h + 1.4 * pad);
    let radius = ui.s(10.0);
    ui.scene.rounded(bubble, radius, theme::now().surface);
    ui.text.draw(ui.scene, &l, bubble.x + pad, y + 0.7 * pad);
    let mut y = bubble.bottom() + ui.s(2.0);

    let label = if open { tr("Dölj det som skickades", "Hide what was sent") } else { tr("Visa det som skickades", "Show what was sent") };
    let row = Rect::new(x, y, w, ui.s(22.0));
    let hover = ui.hover(row);
    let span = Span::new(label, if hover { theme::now().text } else { theme::now().dim });
    let text_w = ui.width(12.0, span.clone());
    let area = Rect::new(x + w - text_w, y, text_w, row.h);
    ui.label(Rect { w: text_w + 2.0, ..area }, 0.0, 12.0, span);
    ui.hit(area, Action::ShowSent(index));
    y = row.bottom() + ui.s(6.0);
    if open {
        y = mono_box(ui, x, y, w, sent, theme::now().tab_text) + ui.s(10.0);
    }
    y + ui.s(4.0)
}

fn mono_box(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str, color: Rgba) -> f32 {
    let pad = ui.s(10.0);
    let size = SMALL * ui.scale;
    let l = ui.text.layout(&[Span::new(text, color).mono()], size, (size * 1.35).round(), crate::text::Fit::Wrap(w - 2.0 * pad));
    let bounds = Rect::new(x, y, w, l.h + 2.0 * pad);
    let (radius, thin) = (ui.s(8.0), ui.s(1.0));
    ui.scene.bordered(bounds, radius, theme::now().well, theme::now().line, thin);
    ui.text.draw(ui.scene, &l, x + pad, y + pad);
    bounds.bottom()
}

fn blocks(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str) -> f32 {
    let mut y = y;
    let gap = ui.s(9.0);
    for block in answer::parse(text) {
        y += match &block {
            Block::Text(spans) => ui.wrapped(x, y, w, NORMAL, &styled(spans, 400)) + gap,
            Block::Heading(spans) => ui.wrapped(x, y + ui.s(4.0), w, NORMAL, &styled(spans, 700)) + ui.s(4.0) + gap,
            Block::Item { depth, marker, spans } => {
                let left = x + ui.s(14.0) * *depth as f32;
                let mark = Span::new(marker, theme::now().dim);
                let room = (ui.width(NORMAL, mark.clone()) + ui.s(7.0)).max(ui.s(14.0));
                ui.wrapped(left, y, room, NORMAL, &[mark]);
                ui.wrapped(left + room, y, x + w - left - room, NORMAL, &styled(spans, 400)) + ui.s(5.0)
            }
            Block::Code { text, command } => code(ui, x, y, w, text, *command) - y + gap,
        };
    }
    y + ui.s(3.0)
}

fn styled(spans: &[answer::Span], weight: u16) -> Vec<Span> {
    spans
        .iter()
        .map(|s| Span {
            text: s.text.clone(),
            color: if s.code { theme::now().peach } else { theme::now().text },
            weight: if s.bold { 700 } else { weight },
            italic: s.italic,
            mono: s.code,
        })
        .collect()
}

fn code(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str, command: bool) -> f32 {
    let mut y = mono_box(ui, x, y, w, text, theme::now().title) + ui.s(6.0);
    if text.is_empty() {
        return y;
    }
    if let Some(warning) = command.then(|| answer::warning(text)).flatten() {
        let side = ui.s(18.0);
        ui.icon(Icon::Warning, Rect::new(x, y, side, side), 14.0, theme::now().yellow);
        y += ui.wrapped(x + side + ui.s(4.0), y, w - side - ui.s(4.0), SMALL, &[Span::new(warning, theme::now().yellow)]) + ui.s(6.0);
    }
    let h = ui.s(28.0);
    let mut left = x;
    if command {
        let label = tr("Infoga", "Insert");
        let bw = ui.button_width(label);
        ui.button(Rect::new(left, y, bw, h), label, Look::Strong, Action::Insert(text.to_string()));
        left += bw + ui.s(8.0);
    }
    let label = tr("Kopiera", "Copy");
    let bw = ui.button_width(label);
    ui.button(Rect::new(left, y, bw, h), label, Look::Plain, Action::CopyText(text.to_string()));
    y + h
}

fn problem(ui: &mut Ui, x: f32, y: f32, w: f32, text: &str) -> f32 {
    let (pad, side) = (ui.s(10.0), ui.s(18.0));
    let size = SMALL * ui.scale;
    let l = ui.text.layout(&[Span::new(text, theme::now().text)], size, (size * 1.4).round(), crate::text::Fit::Wrap(w - 2.0 * pad - side - ui.s(6.0)));
    let bounds = Rect::new(x, y, w, l.h.max(side) + 2.0 * pad);
    let radius = ui.s(8.0);
    ui.scene.rounded(bounds, radius, theme::now().red.alpha(0.12));
    ui.icon(Icon::Warning, Rect::new(x + pad, y + pad, side, side), 15.0, theme::now().red);
    ui.text.draw(ui.scene, &l, x + pad + side + ui.s(6.0), y + pad);
    bounds.bottom() + ui.s(10.0)
}

fn permission(ui: &mut Ui, x: f32, y: f32, w: f32, title: &str, arguments: &str, always: bool) -> f32 {
    let (pad, gap) = (ui.s(12.0), ui.s(8.0));
    // The card's background needs its height: what is in it is laid out twice.
    let inside = |ui: &mut Ui, top: f32| {
        let (x, w) = (x + pad, w - 2.0 * pad);
        let mut y = top + pad;
        y += ui.wrapped(x, y, w, SMALL, &[Span::new(tr("Agenten vill göra det här:", "The agent wants to do this:"), theme::now().yellow)]) + ui.s(4.0);
        y += ui.wrapped(x, y, w, NORMAL, &[Span::new(title, theme::now().title).weight(700)]) + gap;
        if !arguments.is_empty() {
            y = mono_box(ui, x, y, w, arguments, theme::now().text) + gap;
        }
        let h = ui.s(30.0);
        let mut left = x;
        let mut buttons = vec![(tr("Tillåt en gång", "Allow once"), Look::Strong, Choice::Once)];
        if always {
            buttons.push((tr("Tillåt alltid", "Always allow"), Look::Plain, Choice::Always));
        }
        buttons.push((tr("Neka", "Deny"), Look::Plain, Choice::Deny));
        for (label, look, choice) in buttons {
            let bw = ui.button_width(label);
            if left > x && left + bw > x + w {
                (left, y) = (x, y + h + gap);
            }
            ui.button(Rect::new(left, y, bw, h), label, look, Action::Answer(choice));
            left += bw + gap;
        }
        y + h + pad
    };
    ui.scene.push_clip(Rect::new(-1e5, -1e5, 0.0, 0.0));
    let bottom = inside(ui, y);
    ui.scene.pop_clip();
    let (radius, thin) = (ui.s(10.0), ui.s(1.0));
    ui.scene.bordered(Rect::new(x, y, w, bottom - y), radius, theme::now().title_bar, theme::now().yellow.alpha(0.7), thin);
    inside(ui, y);
    bottom + gap
}
