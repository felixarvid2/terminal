//! The agent's panel beside the terminal: the conversation, what it wants to
//! do, and the field to ask it something.

use std::{collections::VecDeque, rc::Rc, time::Instant};

use crate::{
    agent::{
        Agent, Choice, Entry, Status,
        answer::{self, Block},
        question::{Finished, Question},
    },
    field::Field,
    gfx::Rect,
    icons::Icon,
    text::{Fit, Layout, Span},
    theme::{self, Rgba},
    ui::{Action, Look, NORMAL, SMALL, Ui},
    words::{sv, tr},
};

/// How many commands can be chosen from.
const MANY: usize = 8;

/// A place in the conversation: which text, and where in it.
type Spot = (usize, usize);

/// A text in the conversation, as it was last drawn.
struct Piece {
    at: Rect,
    layout: Rc<Layout>,
    /// The number or dot of an item in a list.
    marker: Option<String>,
}

/// What can be marked, and what is.
#[derive(Default)]
struct Pieces {
    all: Vec<Piece>,
    marked: Option<(Spot, Spot)>,
}

impl Pieces {
    fn range(&self) -> Option<(Spot, Spot)> {
        self.marked.map(|(a, b)| (a.min(b), a.max(b))).filter(|(a, b)| a != b)
    }

    /// Text over as many lines as it takes. Its height.
    #[allow(clippy::too_many_arguments)]
    fn draw(&mut self, ui: &mut Ui, x: f32, y: f32, w: f32, size: f32, line: f32, spans: &[Span], marker: Option<&str>) -> f32 {
        let size = size * ui.scale;
        let layout = ui.text.layout(spans, size, (size * line).round(), Fit::Wrap(w));
        let i = self.all.len();
        if let Some((from, to)) = self.range().filter(|(from, to)| (from.0..=to.0).contains(&i)) {
            let part = (if i == from.0 { from.1 } else { 0 }, if i == to.0 { to.1 } else { layout.text.len() });
            for r in layout.covers(part.0, part.1) {
                ui.scene.rect(Rect::new(x.round() + r.x, y.round() + r.y, r.w, r.h).round(), theme::now().blue.alpha(0.35));
            }
        }
        ui.text.draw(ui.scene, &layout, x, y);
        let h = layout.h;
        self.all.push(Piece { at: Rect::new(x.round(), y.round(), w, h), layout, marker: marker.map(str::to_string) });
        h
    }

    /// The nearest place.
    fn spot(&self, x: f32, y: f32) -> Option<Spot> {
        let far = |p: &Piece| (p.at.y - y).max(y - p.at.bottom()).max(0.0);
        let (i, p) = self.all.iter().enumerate().min_by(|a, b| far(a.1).total_cmp(&far(b.1)))?;
        Some((i, p.layout.at(x - p.at.x, y - p.at.y)))
    }

    fn text(&self) -> Option<String> {
        let (from, to) = self.range()?;
        let (mut out, mut item) = (String::new(), false);
        for i in from.0..=to.0 {
            let p = self.all.get(i)?;
            let text = &p.layout.text;
            // The text may have changed since: an answer grows.
            let part = text.get(if i == from.0 { from.1 } else { 0 }..if i == to.0 { to.1.min(text.len()) } else { text.len() })?;
            if i > from.0 {
                out += if item && p.marker.is_some() { "\n" } else { "\n\n" };
            }
            item = p.marker.is_some();
            // Half an item is only its text.
            if let Some(m) = p.marker.as_ref().filter(|_| to.0 > from.0 && part.len() == text.len()) {
                out += if m == "•" { "-" } else { m };
                out.push(' ');
            }
            out += part;
        }
        (!out.trim().is_empty()).then_some(out)
    }
}

/// The word around a place, or the one character.
fn word(text: &str, at: usize) -> (usize, usize) {
    let part = |c: char| c.is_alphanumeric() || "_-./~".contains(c);
    let (before, after) = text.split_at(at);
    let from = at - before.chars().rev().take_while(|c| part(*c)).map(char::len_utf8).sum::<usize>();
    let to = at + after.chars().take_while(|c| part(*c)).map(char::len_utf8).sum::<usize>();
    if from == to { (at, at + after.chars().next().map_or(0, char::len_utf8)) } else { (from, to) }
}

/// A question that the user looks at before it is sent. The field has what
/// would be sent.
pub struct Review {
    /// As it is shown in the conversation.
    shown: String,
    /// What the field had before.
    draft: String,
}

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
    /// The commands the user has chosen for this question; otherwise the last
    /// one is attached if it failed.
    attach: Option<Vec<u64>>,
    /// Several commands to choose from are shown.
    more: bool,
    pub review: Option<Review>,
    pieces: Pieces,
    /// Where the conversation is seen.
    view: Rect,
    /// When the approval came up: a click meant for something else should
    /// not land on it.
    pub asked: Option<Instant>,
}

pub struct Context<'a> {
    pub agent: &'a Agent,
    /// The commands that have ended, the last one last.
    pub ran: &'a VecDeque<Finished>,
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
            more: false,
            review: None,
            pieces: Pieces::default(),
            view: Rect::default(),
            asked: None,
        }
    }

    /// The commands that can be sent, the last one last.
    fn attachable(ran: &VecDeque<Finished>) -> impl Iterator<Item = &Finished> {
        let can = |f: &&Finished| !f.private && !f.full_screen;
        ran.iter().filter(can).skip(ran.iter().filter(can).count().saturating_sub(MANY))
    }

    pub fn attached<'a>(&self, ran: &'a VecDeque<Finished>) -> Vec<&'a Finished> {
        match &self.attach {
            Some(chosen) => Self::attachable(ran).filter(|f| chosen.contains(&f.id)).collect(),
            None => ran.back().filter(|f| f.failed()).into_iter().collect(),
        }
    }

    pub fn attach(&mut self, id: u64, ran: &VecDeque<Finished>) {
        let mut chosen: Vec<u64> = self.attached(ran).iter().map(|f| f.id).collect();
        match chosen.iter().position(|c| *c == id) {
            Some(i) => drop(chosen.remove(i)),
            None => chosen.push(id),
        }
        self.attach = Some(chosen);
    }

    pub fn show_more(&mut self) {
        self.more = !self.more;
    }

    /// Another terminal, or a new conversation.
    pub fn forget_commands(&mut self) {
        (self.attach, self.more) = (None, false);
    }

    /// One more has ended.
    pub fn command_ended(&mut self) {
        // Not in the middle of choosing.
        if !self.more {
            self.attach = None;
        }
    }

    /// The conversation has them now.
    pub fn asked(&mut self) {
        (self.attach, self.more, self.scroll) = (Some(Vec::new()), false, 0.0);
    }

    // ---- Looking at a question before it is sent

    pub fn start_review(&mut self, q: Question) {
        let draft = match self.review.take() {
            Some(r) => r.draft,
            None => self.field.text(),
        };
        self.field.set(&q.sent);
        self.review = Some(Review { shown: q.shown, draft });
    }

    pub fn stop_review(&mut self) {
        if let Some(r) = self.review.take() {
            self.field.set(&r.draft);
        }
    }

    /// What is in the field, as a question.
    pub fn reviewed(&self) -> Option<Question> {
        Some(Question { shown: self.review.as_ref()?.shown.clone(), sent: self.field.text() })
    }

    /// The question in the field is on its way.
    pub fn sent(&mut self) {
        // Someone who asked for an explanation may have been writing something else.
        let draft = self.review.take().filter(|r| r.draft.trim() != r.shown).map(|r| r.draft);
        self.field.set(&draft.unwrap_or_default());
    }

    // ---- Marking what has been said

    /// Whether there is text under the mouse.
    pub fn over_text(&self, x: f32, y: f32) -> bool {
        self.view.contains(x, y) && self.pieces.all.iter().any(|p| p.at.contains(x, y))
    }

    pub fn press(&mut self, x: f32, y: f32, clicks: u8) {
        self.field.unmark();
        self.pieces.marked = None;
        let Some(at) = self.pieces.spot(x, y).filter(|_| self.view.contains(x, y)) else { return };
        let text = &self.pieces.all[at.0].layout.text;
        let (from, to) = match clicks {
            1 => (at.1, at.1),
            2 => word(text, at.1),
            _ => (0, text.len()),
        };
        self.pieces.marked = Some(((at.0, from), (at.0, to)));
    }

    pub fn drag(&mut self, x: f32, y: f32) {
        // Past the edge there may be more.
        let over = (self.view.y - y).max(0.0) - (y - self.view.bottom()).max(0.0);
        if over != 0.0 {
            self.scroll_by(over.clamp(-40.0, 40.0));
        }
        let y = y.clamp(self.view.y, self.view.bottom().max(self.view.y));
        if let (Some(at), Some(marked)) = (self.pieces.spot(x, y), &mut self.pieces.marked) {
            marked.1 = at;
        }
    }

    pub fn marked(&self) -> Option<String> {
        self.pieces.text()
    }

    pub fn unmark(&mut self) {
        self.pieces.marked = None;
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
        let height = conversation(ui, &mut self.pieces, x, 0.0, w, cx);
        ui.scene.pop_clip();
        if self.scroll > 0.0 && height > self.height {
            // What is being read stays where it is when more arrives below.
            self.scroll += height - self.height;
        }
        (self.height, self.room) = (height, view.h);
        self.scroll_by(0.0);
        ui.scene.push_clip(view);
        let y = if height > view.h { view.bottom() - height + self.scroll } else { view.y };
        conversation(ui, &mut self.pieces, x, y.round(), w, cx);
        self.view = view;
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
        let most = if self.review.is_some() { (r.h * 0.6).max(line) } else { 7.0 * line };
        let height = height.min(most).round();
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

        let row = Rect::new(bounds.x, bounds.y - ui.s(30.0), bounds.w, ui.s(26.0));
        let side = ui.s(24.0);
        let right = Rect::new(row.right() - side, row.y + ((row.h - side) / 2.0).round(), side, side);
        if self.review.is_some() {
            let text = tr("Det här skickas. Ändra det om du vill.", "This will be sent. Change it if you want to.");
            ui.label(Rect::new(row.x + ui.s(2.0), row.y, row.w - side - ui.s(6.0), row.h), 0.0, SMALL, Span::new(text, theme::now().yellow));
            ui.icon_button(Icon::Close, right, 11.0, false, Action::StopReview);
            return row.y - ui.s(8.0);
        }
        let mut rows: Vec<&Finished> = Self::attachable(cx.ran).collect();
        let several = rows.len() > 1;
        let chosen: Vec<u64> = self.attached(cx.ran).iter().map(|f| f.id).collect();
        let mut others = 0;
        if !self.more && several {
            rows.drain(..rows.len() - 1);
            others = chosen.iter().filter(|c| **c != rows[0].id).count();
        }
        let mut buttons = 0.0;
        if !self.field.is_empty() {
            // To the left of the arrow, whether it is there or not.
            ui.icon_button(Icon::Eye, Rect { x: right.x - if several { side + ui.s(2.0) } else { 0.0 }, ..right }, 15.0, false, Action::Review);
            buttons += side + ui.s(2.0);
        }
        if several {
            ui.icon_button(if self.more { Icon::ChevronDown } else { Icon::Up }, right, 14.0, self.more, Action::MoreCommands);
            buttons += side + ui.s(2.0);
        }
        if rows.is_empty() {
            return if self.field.is_empty() { bounds.y - ui.s(8.0) } else { row.y - ui.s(8.0) };
        }
        let mut top = row.y;
        for (i, f) in rows.iter().rev().enumerate() {
            top = row.y - i as f32 * row.h;
            let row = Rect { y: top, w: row.w - if i == 0 { buttons } else { 0.0 }, ..row };
            let mut text = if self.more { f.title() } else { format!("{} {}", tr("Skicka med", "Include"), f.title()) };
            if others > 0 {
                text += &if sv() { format!(" och {others} till") } else { format!(" and {others} more") };
            }
            tick(ui, row, chosen.contains(&f.id), &text, f.failed(), Action::Attach(f.id));
        }
        if self.more {
            top -= ui.s(22.0);
            let text = tr("Skicka med de här kommandona:", "Include these commands:");
            ui.label(Rect::new(row.x + ui.s(2.0), top, row.w, ui.s(22.0)), 0.0, SMALL, Span::new(text, theme::now().dim));
        }
        top - ui.s(8.0)
    }
}

/// A box to tick, and what it is for.
fn tick(ui: &mut Ui, row: Rect, on: bool, text: &str, failed: bool, action: Action) {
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
    let mut x = tick.right() + ui.s(8.0);
    if failed {
        ui.scene.circle(x + ui.s(4.0), row.y + row.h / 2.0, 3.0 * ui.scale, theme::now().red);
        x += ui.s(13.0);
    }
    let color = if hover { theme::now().text } else { theme::now().dim };
    ui.label(Rect::new(x, row.y, row.right() - x, row.h), 0.0, SMALL, Span::new(text, color));
    ui.hit(row, action);
}

fn conversation(ui: &mut Ui, pieces: &mut Pieces, x: f32, top: f32, w: f32, cx: &Context) -> f32 {
    pieces.all.clear();
    let mut y = top + ui.s(4.0);
    if cx.agent.entries.is_empty() && cx.agent.permission.is_none() {
        y = welcome(ui, pieces, x, y, w, cx);
    }
    for (i, entry) in cx.agent.entries.iter().enumerate() {
        y = match entry {
            Entry::You { shown, sent, open } => you(ui, pieces, x, y, w, i, shown, sent, *open),
            Entry::Agent(text) => blocks(ui, pieces, x, y, w, text),
            Entry::Tool { title, failed } => {
                let color = if *failed { theme::now().red } else { theme::now().dim };
                let side = ui.s(20.0);
                let row = Rect::new(x, y, side, side);
                ui.icon(if *failed { Icon::Warning } else { Icon::Tool }, row, 14.0, color);
                let text = if *failed { format!("{title}: {}", tr("misslyckades", "failed")) } else { title.clone() };
                let h = pieces.draw(ui, x + side + ui.s(4.0), y + ui.s(1.0), w - side - ui.s(4.0), SMALL, 1.4, &[Span::new(text, color)], None);
                y + h.max(side) + ui.s(6.0)
            }
            Entry::Note(text) => y + pieces.draw(ui, x, y, w, SMALL, 1.4, &[Span::new(text, theme::now().dim)], None) + ui.s(10.0),
            Entry::Problem(text) => problem(ui, pieces, x, y, w, text),
        };
    }
    if let Some(p) = &cx.agent.permission {
        y = permission(ui, pieces, x, y, w, &p.title, &p.arguments, p.allow_always.is_some());
    } else if cx.agent.busy() {
        let dots = ".".repeat(cx.beat % 4);
        y += ui.wrapped(x, y, w, SMALL, &[Span::new(format!("{}{dots}", tr("Agenten tänker", "The agent is thinking")), theme::now().dim)]) + ui.s(8.0);
    }
    y + ui.s(6.0) - top
}

fn welcome(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, cx: &Context) -> f32 {
    let mut y = y + ui.s(4.0);
    let text = tr(
        "Agenten förklarar fel och föreslår kommandon. Den ser bara det du skickar, och lösenord och nycklar stryks först.",
        "The agent explains errors and suggests commands. It sees only what you send, with passwords and keys removed first.",
    );
    y += ui.wrapped(x, y, w, NORMAL, &[Span::new(text, theme::now().tab_text)]) + ui.s(14.0);
    if let Status::Disconnected(reason) = &cx.agent.status {
        y = problem(ui, pieces, x, y, w, reason) + ui.s(4.0);
    }
    let h = ui.s(34.0);
    if let Some(f) = cx.ran.back().filter(|f| f.failed()) {
        let label = format!("{} {}", tr("Förklara felet från", "Explain the error from"), f.title());
        ui.button(Rect::new(x, y, w, h), &label, Look::Strong, Action::Explain);
        y += h + ui.s(8.0);
    }
    ui.button(Rect::new(x, y, w, h), tr("Förklara det som syns i terminalen", "Explain what the terminal shows"), Look::Plain, Action::ExplainScreen);
    y + h + ui.s(8.0)
}

#[allow(clippy::too_many_arguments)]
fn you(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, index: usize, shown: &str, sent: &str, open: bool) -> f32 {
    let pad = ui.s(10.0);
    let spans = [Span::new(shown, theme::now().title)];
    let size = NORMAL * ui.scale;
    let inner = w - ui.s(24.0) - 2.0 * pad;
    let l = ui.text.layout(&spans, size, (size * 1.4).round(), Fit::Wrap(inner));
    let bubble = Rect::new(x + w - l.w - 2.0 * pad, y, l.w + 2.0 * pad, l.h + 1.4 * pad);
    let radius = ui.s(10.0);
    ui.scene.rounded(bubble, radius, theme::now().surface);
    pieces.draw(ui, bubble.x + pad, y + 0.7 * pad, inner, NORMAL, 1.4, &spans, None);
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
        y = mono_box(ui, pieces, x, y, w, sent, theme::now().tab_text) + ui.s(10.0);
    }
    y + ui.s(4.0)
}

fn mono_box(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, text: &str, color: Rgba) -> f32 {
    let pad = ui.s(10.0);
    let size = SMALL * ui.scale;
    let spans = [Span::new(text, color).mono()];
    let l = ui.text.layout(&spans, size, (size * 1.35).round(), Fit::Wrap(w - 2.0 * pad));
    let bounds = Rect::new(x, y, w, l.h + 2.0 * pad);
    let (radius, thin) = (ui.s(8.0), ui.s(1.0));
    ui.scene.bordered(bounds, radius, theme::now().well, theme::now().line, thin);
    pieces.draw(ui, x + pad, y + pad, w - 2.0 * pad, SMALL, 1.35, &spans, None);
    bounds.bottom()
}

fn blocks(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, text: &str) -> f32 {
    let mut y = y;
    let gap = ui.s(9.0);
    for block in answer::parse(text) {
        y += match &block {
            Block::Text(spans) => pieces.draw(ui, x, y, w, NORMAL, 1.4, &styled(spans, 400), None) + gap,
            Block::Heading(spans) => pieces.draw(ui, x, y + ui.s(4.0), w, NORMAL, 1.4, &styled(spans, 700), None) + ui.s(4.0) + gap,
            Block::Item { depth, marker, spans } => {
                let left = x + ui.s(14.0) * *depth as f32;
                let mark = Span::new(marker, theme::now().dim);
                let room = (ui.width(NORMAL, mark.clone()) + ui.s(7.0)).max(ui.s(14.0));
                ui.wrapped(left, y, room, NORMAL, &[mark]);
                pieces.draw(ui, left + room, y, x + w - left - room, NORMAL, 1.4, &styled(spans, 400), Some(marker)) + ui.s(5.0)
            }
            Block::Code { text, command } => code(ui, pieces, x, y, w, text, *command) - y + gap,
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

fn code(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, text: &str, command: bool) -> f32 {
    let mut y = mono_box(ui, pieces, x, y, w, text, theme::now().title) + ui.s(6.0);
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

fn problem(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, text: &str) -> f32 {
    let (pad, side) = (ui.s(10.0), ui.s(18.0));
    let size = SMALL * ui.scale;
    let spans = [Span::new(text, theme::now().text)];
    let room = w - 2.0 * pad - side - ui.s(6.0);
    let l = ui.text.layout(&spans, size, (size * 1.4).round(), Fit::Wrap(room));
    let bounds = Rect::new(x, y, w, l.h.max(side) + 2.0 * pad);
    let radius = ui.s(8.0);
    ui.scene.rounded(bounds, radius, theme::now().red.alpha(0.12));
    ui.icon(Icon::Warning, Rect::new(x + pad, y + pad, side, side), 15.0, theme::now().red);
    pieces.draw(ui, x + pad + side + ui.s(6.0), y + pad, room, SMALL, 1.4, &spans, None);
    bounds.bottom() + ui.s(10.0)
}

#[allow(clippy::too_many_arguments)]
fn permission(ui: &mut Ui, pieces: &mut Pieces, x: f32, y: f32, w: f32, title: &str, arguments: &str, always: bool) -> f32 {
    let (pad, gap) = (ui.s(12.0), ui.s(8.0));
    // The card's background needs its height: what is in it is laid out twice.
    let inside = |ui: &mut Ui, pieces: &mut Pieces, top: f32| {
        let (x, w) = (x + pad, w - 2.0 * pad);
        let mut y = top + pad;
        y += ui.wrapped(x, y, w, SMALL, &[Span::new(tr("Agenten vill göra det här:", "The agent wants to do this:"), theme::now().yellow)]) + ui.s(4.0);
        y += pieces.draw(ui, x, y, w, NORMAL, 1.4, &[Span::new(title, theme::now().title).weight(700)], None) + gap;
        if !arguments.is_empty() {
            y = mono_box(ui, pieces, x, y, w, arguments, theme::now().text) + gap;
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
    let before = pieces.all.len();
    let bottom = inside(ui, pieces, y);
    pieces.all.truncate(before);
    ui.scene.pop_clip();
    let (radius, thin) = (ui.s(10.0), ui.s(1.0));
    ui.scene.bordered(Rect::new(x, y, w, bottom - y), radius, theme::now().title_bar, theme::now().yellow.alpha(0.7), thin);
    inside(ui, pieces, y);
    bottom + gap
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config,
        text::{Fonts, Text},
    };

    fn ran(commands: &[(&str, i32)]) -> VecDeque<Finished> {
        let finished = |(i, (c, status)): (usize, &(&str, i32))| Finished {
            id: i as u64, command: Some(c.to_string()), status: Some(*status), output: "x".into(), private: c.starts_with(' '), ..Default::default()
        };
        commands.iter().enumerate().map(finished).collect()
    }

    fn names(all: &[&Finished]) -> Vec<String> {
        all.iter().map(|f| f.title()).collect()
    }

    #[test]
    fn commands_to_send_along() {
        let mut p = Panel::new(400.0);
        // The last one, if it failed.
        assert!(p.attached(&ran(&[("false", 2), ("ls", 0)])).is_empty());
        let all = ran(&[("ls", 0), (" hemligt", 2), ("make", 2)]);
        assert_eq!(names(&p.attached(&all)), ["make"]);
        // What the user chooses, in the order it was run.
        p.show_more();
        p.attach(0, &all);
        assert_eq!(names(&p.attached(&all)), ["ls", "make"]);
        // Never what was kept out of the history.
        p.attach(1, &all);
        assert_eq!(names(&p.attached(&all)), ["ls", "make"]);
        // Another command does not undo a choice that is being made.
        p.command_ended();
        assert_eq!(p.attached(&all).len(), 2);
        p.asked();
        assert!(p.attached(&all).is_empty());
        p.command_ended();
        assert_eq!(names(&p.attached(&all)), ["make"]);
        assert_eq!(Panel::attachable(&ran(&[("a", 0); 30])).count(), MANY);
    }

    #[test]
    fn a_question_is_looked_at_first() {
        let mut p = Panel::new(400.0);
        p.field.set("halvskrivet");
        p.start_review(Question { shown: "Förklara".into(), sent: "Allt som skickas".into() });
        p.start_review(Question { shown: "Förklara 2".into(), sent: "Allt".into() });
        assert_eq!(p.field.text(), "Allt");
        p.stop_review();
        assert_eq!(p.field.text(), "halvskrivet");
        // As it is after the user's changes.
        p.start_review(Question { shown: "Förklara".into(), sent: "Allt".into() });
        p.field.set("Mindre");
        assert_eq!(p.reviewed(), Some(Question { shown: "Förklara".into(), sent: "Mindre".into() }));
        p.sent();
        assert!(p.review.is_none() && p.field.text() == "halvskrivet");
        p.start_review(Question { shown: "halvskrivet".into(), sent: "halvskrivet, och mer".into() });
        p.sent();
        assert!(p.field.is_empty());
    }

    #[test]
    fn marking_answers() {
        let font = config::Font::default();
        let mut text = Text::new(Fonts::find(&font), &font, 1.0);
        let mut pieces = Pieces::default();
        let mut y = 0.0;
        for (t, marker) in [("Första stycket", None), ("ett", Some("•")), ("två", Some("•")), ("rad 1\n\nrad 3", None)] {
            let layout = text.layout(&[Span::new(t, theme::now().text)], 15.0, 20.0, Fit::Wrap(300.0));
            let at = Rect::new(10.0, y, 300.0, layout.h);
            y += layout.h + 10.0;
            pieces.all.push(Piece { at, layout, marker: marker.map(str::to_string) });
        }
        // From left of it all to the end of the first text.
        assert_eq!((pieces.spot(0.0, 5.0), pieces.spot(900.0, 5.0)), (Some((0, 0)), Some((0, "Första stycket".len()))));
        // Between two texts it is the nearest one, and on an empty line there is nothing.
        assert_eq!(pieces.spot(0.0, 28.0), Some((1, 0)));
        assert_eq!(pieces.spot(900.0, 90.0 + 30.0), Some((3, 6)));
        let mut marked = |a, b| {
            pieces.marked = Some((a, b));
            pieces.text()
        };
        assert_eq!(marked((0, 8), (3, 5)).unwrap(), "stycket\n\n- ett\n- två\n\nrad 1");
        // Backwards is the same, and half an item is only its text.
        assert_eq!(marked((2, 1), (1, 0)).unwrap(), "- ett\nt");
        assert_eq!(marked((1, 0), (1, 3)).unwrap(), "ett");
        assert_eq!(marked((1, 1), (1, 1)), None);
        // The answer was drawn anew in the meantime.
        assert_eq!(marked((0, 2), (0, 5)), None);
        assert_eq!(marked((9, 0), (9, 2)), None);
        // The two lines with text, and not the one between.
        assert_eq!(pieces.all[3].layout.covers(0, 99).count(), 2);

        assert_eq!(word("kör ls -la, nu", 9), (8, 11));
        assert_eq!(word("i ~/kod/åäö.txt.", 6), (2, "i ~/kod/åäö.txt.".len()));
        assert_eq!((word("a, b", 1), word("a, b", 2), word("ab", 2)), ((0, 1), (2, 3), (0, 2)));
    }
}
