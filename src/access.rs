//! What a screen reader is told: the buttons, what is written in the terminal
//! and in the panel, and where the keyboard is. Nothing is put together until
//! a reader asks (AccessKit, and AT-SPI after that).

use std::{
    collections::HashSet,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

use accesskit::{
    Action as Do, ActionRequest, Live, Node, NodeId, Rect as Bounds, Role, TextDirection, TextPosition, TextSelection, Toggled, TreeId,
    TreeInfo, TreeUpdate,
};
use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::cell::Flags,
};

use crate::{
    agent::{Entry, Status, answer},
    app::{App, Focus, Overlay},
    field::Field,
    gfx::Rect,
    reach::in_order,
    settings::{self, What},
    stream::Screen,
    text::Cell,
    ui::Action,
    words::{fill, tr},
};

/// The least time between two times that the reader is told.
const PAUSE: Duration = Duration::from_millis(50);
/// So many lines above the last can be read, and up to twice as many: they
/// are let go of seldom, since what is taken away at the top is a change too.
const LINES: u64 = 500;

pub struct Reader {
    pub adapter: accesskit_winit::Adapter,
    /// Somebody listens.
    on: bool,
    told: Instant,
    /// Something has changed since then.
    due: bool,
    /// The first line that is told of, in which pane, and what it was then.
    from: Option<(Place, u64)>,
}

/// The pane, how many times its lines have been cut up anew, and whether a
/// program fills it.
type Place = (u64, u64, bool);

impl Reader {
    pub fn new(adapter: accesskit_winit::Adapter) -> Self {
        Self { adapter, on: false, told: Instant::now(), due: false, from: None }
    }
}

const WINDOW: NodeId = NodeId(0);

/// The kinds of things that have numbers of their own.
#[derive(Clone, Copy)]
enum Kind {
    Button = 1,
    Pane,
    Line,
    Field,
    FieldLine,
    Panel,
    Entry,
    /// What is said, wherever the keyboard is.
    Said,
    Overlay,
    Setting,
}

fn id(kind: Kind, n: u64) -> NodeId {
    NodeId((kind as u64) << 56 | n & ((1 << 56) - 1))
}

fn of_action(action: &Action) -> NodeId {
    let mut h = DefaultHasher::new();
    format!("{action:?}").hash(&mut h);
    id(Kind::Button, h.finish())
}

fn bounds(r: Rect) -> Bounds {
    Bounds { x0: r.x.into(), y0: r.y.into(), x1: r.right().into(), y1: r.bottom().into() }
}

fn plain(role: Role, r: Rect, says: &str) -> Node {
    let mut n = Node::new(role);
    n.set_bounds(bounds(r));
    // A label's text is its value.
    if role == Role::Label { n.set_value(says) } else { n.set_label(says) }
    n
}

/// A line of text, one character at a time: what it is, where, and how wide.
#[derive(Default)]
struct Run {
    text: String,
    lengths: Vec<u8>,
    places: Vec<f32>,
    widths: Vec<f32>,
}

impl Run {
    fn push(&mut self, text: impl Iterator<Item = char>, x: f32, w: f32) {
        let before = self.text.len();
        self.text.extend(text);
        self.lengths.push((self.text.len() - before).min(255) as u8);
        self.places.push(x);
        self.widths.push(w);
    }

    fn end(&mut self) {
        let x = self.places.last().map_or(0.0, |x| x + self.widths[self.widths.len() - 1]);
        self.push(['\n'].into_iter(), x, 0.0);
    }

    /// Words with the spaces after them.
    fn words(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let (mut at, mut space) = (0, true);
        for (i, n) in self.lengths.iter().enumerate().take(256) {
            let now = self.text[at..].starts_with(char::is_whitespace);
            if space && !now {
                out.push(i as u8);
            }
            space = now;
            at += *n as usize;
        }
        out
    }

    fn node(self, r: Rect) -> Node {
        let mut n = Node::new(Role::TextRun);
        n.set_bounds(bounds(r));
        n.set_text_direction(TextDirection::LeftToRight);
        n.set_word_starts(self.words());
        n.set_value(self.text);
        n.set_character_lengths(self.lengths);
        n.set_character_positions(self.places);
        n.set_character_widths(self.widths);
        n
    }
}

/// A row in the terminal. `least`: so many columns, even if they are empty.
fn run<T: EventListener>(screen: &Screen<T>, line: Line, least: usize, cell: &Cell) -> Run {
    let row = &screen.grid()[line];
    let wraps = row[screen.last_column()].flags.contains(Flags::WRAPLINE);
    let full = screen.columns();
    let filled = (0..full).rev().find(|c| !matches!(row[Column(*c)].c, ' ' | '\0')).map_or(0, |c| c + 1);
    let mut run = Run::default();
    for c in 0..if wraps { full } else { filled.max(least.min(full)) } {
        let this = &row[Column(c)];
        if this.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let first = if matches!(this.c, '\t' | '\0') { ' ' } else { this.c };
        let wide = if this.flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
        run.push([first].into_iter().chain(this.zerowidth().unwrap_or(&[]).iter().copied()), c as f32 * cell.w, wide * cell.w);
    }
    if !wraps {
        run.end();
    }
    run
}

/// Which character in the row that is in this column.
fn character(run: &Run, column: usize, cell: &Cell) -> usize {
    let x = (column as f32 + 0.5) * cell.w;
    run.places.iter().rposition(|p| *p <= x).unwrap_or(0).min(run.places.len().saturating_sub(1))
}

struct Tree {
    nodes: Vec<(NodeId, Node)>,
    top: Vec<NodeId>,
    focus: NodeId,
}

impl Tree {
    /// Directly in the window.
    fn add(&mut self, id: NodeId, node: Node) {
        self.nodes.push((id, node));
        self.top.push(id);
    }

    /// Said once, when it comes or changes.
    fn say(&mut self, n: u64, text: &str, now: bool) {
        if text.trim().is_empty() {
            return;
        }
        let mut node = Node::new(Role::Label);
        node.set_value(text);
        node.set_live(if now { Live::Assertive } else { Live::Polite });
        self.add(id(Kind::Said, n), node);
    }

    fn field(&mut self, n: u64, role: Role, r: Rect, says: &str, field: &Field) -> NodeId {
        let me = id(Kind::Field, n);
        let mut node = plain(role, r, says);
        node.add_action(Do::Focus);
        let (lines, places) = field.for_reader();
        let mut children = Vec::new();
        let last = lines.len().saturating_sub(1);
        let at = |(line, byte): (usize, usize)| TextPosition {
            node: id(Kind::FieldLine, n << 32 | line as u64),
            character_index: lines[line][..byte].chars().count(),
        };
        let [anchor, focus] = places.map(at);
        node.set_text_selection(TextSelection { anchor, focus });
        for (i, text) in lines.iter().enumerate() {
            let mut run = Run::default();
            text.chars().for_each(|c| run.push([c].into_iter(), 0.0, 0.0));
            if i < last {
                run.end();
            }
            let line = id(Kind::FieldLine, n << 32 | i as u64);
            // Where the letters are is known to nobody but the text's own
            // layout: the field will do.
            let mut run = run.node(r);
            run.clear_character_positions();
            run.clear_character_widths();
            self.nodes.push((line, run));
            children.push(line);
        }
        node.set_children(children);
        self.add(me, node);
        me
    }

    fn update(self, title: &str, window: Rect) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(title);
        root.set_bounds(bounds(window));
        root.set_children(self.top);
        let mut nodes = self.nodes;
        // Two with one number, or a focus on nothing, may not be.
        let mut seen = HashSet::from([WINDOW]);
        nodes.retain(|(id, _)| seen.insert(*id));
        nodes.push((WINDOW, root));
        let focus = if seen.contains(&self.focus) { self.focus } else { WINDOW };
        let mut info = TreeInfo::new(WINDOW);
        info.toolkit_name = Some("ai-terminal".into());
        info.toolkit_version = Some(env!("CARGO_PKG_VERSION").into());
        TreeUpdate { nodes, tree: Some(info), tree_id: TreeId::ROOT, focus }
    }
}

impl App {
    pub fn reader_event(&mut self, event: accesskit_winit::WindowEvent) {
        use accesskit_winit::WindowEvent as E;
        let Some(reader) = &mut self.reader else { return };
        match event {
            E::InitialTreeRequested => {
                (reader.on, reader.from) = (true, None);
                self.tell_reader_now();
            }
            E::AccessibilityDeactivated => reader.on = false,
            E::ActionRequested(request) => self.asked_by_reader(&request),
        }
    }

    /// Something may have changed.
    pub fn tell_reader(&mut self) {
        let Some(reader) = self.reader.as_mut().filter(|r| r.on) else { return };
        if reader.told.elapsed() < PAUSE {
            reader.due = true;
        } else {
            self.tell_reader_now();
        }
    }

    /// When there is something left to tell.
    pub fn reader_waits(&self) -> Option<Instant> {
        self.reader.as_ref().filter(|r| r.on && r.due).map(|r| r.told + PAUSE)
    }

    fn tell_reader_now(&mut self) {
        let update = self.describe();
        let Some(reader) = &mut self.reader else { return };
        reader.adapter.update_if_active(|| update);
        (reader.told, reader.due) = (Instant::now(), false);
        // In an update of its own, or it would look as if all of the text
        // were new.
        if self.let_go_of_lines() {
            let update = self.describe();
            self.reader.iter_mut().for_each(|r| r.adapter.update_if_active(|| update.clone()));
        }
    }

    fn let_go_of_lines(&mut self) -> bool {
        let Some(pane) = self.pane() else { return false };
        let bottom = {
            let screen = pane.session.term.lock();
            screen.id(screen.bottommost_line())
        };
        match self.reader.as_mut().and_then(|r| r.from.as_mut()) {
            Some((_, first)) if bottom - (*first).min(bottom) > 2 * LINES => {
                *first = bottom - LINES;
                true
            }
            _ => false,
        }
    }

    fn describe(&mut self) -> TreeUpdate {
        let mut t = Tree { nodes: Vec::new(), top: Vec::new(), focus: WINDOW };
        if matches!(self.overlay, Overlay::None) {
            self.describe_terminals(&mut t);
        }
        self.describe_buttons(&mut t);
        if self.panel.open && matches!(self.overlay, Overlay::None) {
            self.describe_panel(&mut t);
        }
        match (&self.overlay, &self.button) {
            (Overlay::None, Some((action, _))) => t.focus = of_action(action),
            (Overlay::None, None) => {
                if let (Focus::Search, Some(s)) = (self.focus, &self.search) {
                    let (now, all) = s.index.count();
                    t.focus = t.field(1, Role::SearchInput, s.field_at, tr("Search the terminal"), &s.field);
                    if !s.field.is_empty() {
                        t.say(3, &fill("Hit {n} of {all}", &[("n", &now.unwrap_or(0)), ("all", &all)]), false);
                    }
                }
            }
            _ => self.describe_overlay(&mut t),
        }
        if let Some((text, _)) = &self.toast {
            t.say(0, text, false);
        }
        if let Some(pane) = self.pane().filter(|p| p.offer) && let Some(f) = pane.ran.back() {
            let status = f.status.unwrap_or_default();
            t.say(4, &fill("{name} ended with status {status}", &[("name", &f.title()), ("status", &status)]), false);
        }
        if self.panel.open && let Some(p) = &self.agent.permission {
            t.say(1, &format!("{} {}\n{}", tr("The agent asks for permission:"), p.title, p.arguments), true);
        }
        let title = self.tab().map(|t| t.title()).unwrap_or_default();
        t.update(&title, self.window_rect())
    }

    fn describe_terminals(&mut self, t: &mut Tree) {
        let in_use = self.pane().map(|p| p.id);
        let cell = self.shape.cell;
        let mut from = self.reader.as_ref().and_then(|r| r.from);
        for (pane_id, r) in self.places().0 {
            let Some(pane) = self.find(pane_id) else { continue };
            let (x, y) = self.origin(r);
            let screen = pane.session.term.lock();
            let bottom = screen.id(screen.bottommost_line());
            let top = screen.id(if screen.alternate() { Line(0) } else { screen.topmost_line() });
            // The others: only what can be seen.
            let mut first = screen.id(Line(0));
            if in_use == Some(pane_id) {
                let place = (pane_id, screen.reflows, screen.alternate());
                first = match from {
                    Some((p, first)) if p == place && first <= bottom => first,
                    _ => bottom.saturating_sub(LINES),
                }
                .max(top);
                from = Some((place, first));
            }
            // In copy mode the keys move another cursor.
            let mode = self.copy_mode.as_ref().filter(|_| in_use == Some(pane_id));
            let cursor = mode.map_or(screen.grid().cursor.point, |m| m.cursor(&screen));
            let marked = mode.and(screen.selection.as_ref()).and_then(|s| s.to_range(&screen));
            let other = marked.map_or(cursor, |r| if r.start == cursor { r.end } else { r.start });

            let line_id = |id_: u64| id(Kind::Line, pane_id << 32 | id_ & 0xffff_ffff);
            let mut children = Vec::new();
            let offset = screen.grid().display_offset() as i32;
            let mut places = [cursor, other].map(|p: Point| (p, TextPosition { node: WINDOW, character_index: 0 }));
            for n in first..=bottom {
                let Some(line) = screen.line(n) else { continue };
                let least = if cursor.line == line { cursor.column.0 } else { 0 };
                let run = run(&screen, line, least, &cell);
                for (p, at) in &mut places {
                    // What is marked may begin above the first line.
                    if p.line == line || at.node == WINDOW && p.line < line {
                        let index = if p.line == line { character(&run, p.column.0, &cell) } else { 0 };
                        *at = TextPosition { node: line_id(n), character_index: index };
                    }
                }
                let at = Rect::new(x, y + (line.0 + offset) as f32 * cell.h, r.w, cell.h);
                t.nodes.push((line_id(n), run.node(at)));
                children.push(line_id(n));
            }
            let mut node = plain(Role::Terminal, r, &pane.title());
            if places.iter().all(|(_, at)| at.node != WINDOW) {
                node.set_text_selection(TextSelection { anchor: places[1].1, focus: places[0].1 });
            }
            node.set_children(children);
            node.set_read_only();
            node.add_action(Do::Focus);
            drop(screen);
            let me = id(Kind::Pane, pane_id);
            t.add(me, node);
            if in_use == Some(pane_id) {
                t.focus = me;
            }
        }
        self.reader.iter_mut().for_each(|r| r.from = from);
    }

    /// Those that the keyboard reaches, in the same order.
    fn describe_buttons(&self, t: &mut Tree) {
        let over = !matches!(self.overlay, Overlay::None | Overlay::Overview(_));
        if matches!(self.overlay, Overlay::Settings(_)) {
            return;
        }
        let hits = if over { self.hits.get(self.over..).unwrap_or(&[]) } else { &self.hits };
        let panel = self.panel_rect().filter(|_| !over);
        let active = self.tab().map(|t| t.id);
        let ran = self.pane().map(|p| &p.ran);
        for i in in_order(hits, panel, self.px(12.0)) {
            let hit = &hits[i];
            let role = match (&hit.action, &self.overlay) {
                // They are described as fields.
                (Action::Field | Action::SearchField | Action::PaletteField, _) => continue,
                (_, Overlay::Menu(..)) => Role::MenuItem,
                (_, Overlay::Palette(_)) | (Action::Tab(_), Overlay::Overview(_)) => Role::ListBoxOption,
                (Action::Tab(_), _) => Role::Tab,
                (Action::Attach(_), _) => Role::CheckBox,
                _ => Role::Button,
            };
            let mut node = plain(role, hit.rect, hit.name().unwrap_or_default());
            node.add_action(Do::Click);
            node.add_action(Do::Focus);
            match &hit.action {
                Action::Tab(id) => node.set_selected(Some(*id) == active),
                Action::Attach(id) => {
                    let on = ran.is_some_and(|r| self.panel.attached(r).iter().any(|f| f.id == *id));
                    node.set_toggled(if on { Toggled::True } else { Toggled::False });
                }
                Action::SearchExpression => {
                    let on = self.search.as_ref().is_some_and(|s| s.expression);
                    node.set_toggled(if on { Toggled::True } else { Toggled::False });
                }
                Action::Panel => node.set_expanded(self.panel.open),
                // It stands above the button.
                Action::Insert(command) => {
                    if let Some(warning) = answer::warning(command) {
                        node.set_description(warning);
                    }
                }
                _ => {}
            }
            t.add(of_action(&hit.action), node);
        }
    }

    fn describe_panel(&self, t: &mut Tree) {
        let Some(r) = self.panel_rect() else { return };
        let mut log = plain(Role::Log, r, tr("The conversation with the agent"));
        let mut children = Vec::new();
        for (i, e) in self.agent.entries.iter().enumerate() {
            let n = id(Kind::Entry, i as u64);
            t.nodes.push((n, plain(Role::Label, r, &read(e))));
            children.push(n);
        }
        log.set_children(children);
        t.add(id(Kind::Panel, 0), log);
        t.say(5, &news(&self.agent.status, &self.agent.entries), false);
        let field = t.field(0, Role::MultilineTextInput, self.panel.field_at, tr("The question to the agent"), &self.panel.field);
        if self.focus == Focus::Panel {
            t.focus = field;
        }
    }

    fn describe_overlay(&self, t: &mut Tree) {
        let hits = self.hits.get(self.over..).unwrap_or(&[]);
        let window = self.window_rect();
        let me = id(Kind::Overlay, 0);
        let button = |n: usize| in_order(hits, None, self.px(12.0)).get(n).map_or(me, |i| of_action(&hits[*i].action));
        match &self.overlay {
            Overlay::None => {}
            Overlay::Menu(_, marked) => {
                t.gather(me, plain(Role::Menu, window, tr("Menu")));
                t.focus = marked.map_or(me, button);
            }
            Overlay::Overview(marked) => t.focus = self.tabs.get(*marked).map_or(me, |tab| of_action(&Action::Tab(tab.id))),
            Overlay::Palette(p) => {
                let says = p.says();
                let field = t.field(2, Role::TextInput, window, says, &p.field);
                t.focus = field;
                // What is typed goes to the field, but the marked one is read.
                let marked = of_action(&Action::Pick(p.marked()));
                if !p.names() && t.top.contains(&marked) && let Some((_, node)) = t.nodes.iter_mut().find(|(i, _)| *i == field) {
                    node.set_active_descendant(marked);
                }
            }
            Overlay::Help => {
                let mut node = plain(Role::Dialog, window, tr("Keyboard shortcuts"));
                let mut children = Vec::new();
                for (i, (keys, what)) in self.help_rows().into_iter().enumerate() {
                    let n = id(Kind::Overlay, 1 + i as u64);
                    t.nodes.push((n, plain(Role::Label, window, &format!("{keys}: {what}"))));
                    children.push(n);
                }
                node.set_children(children);
                node.set_modal();
                t.add(me, node);
                t.focus = me;
            }
            Overlay::Confirm(c, marked) => {
                let (title, text, buttons) = self.confirmation(c);
                let mut node = plain(Role::AlertDialog, window, &title);
                node.set_description(text);
                node.set_modal();
                t.gather(me, node);
                t.focus = of_action(&buttons[*marked].1);
            }
            Overlay::Settings(sheet) => {
                let mut node = plain(Role::Dialog, window, tr("Settings"));
                node.set_modal();
                let mut children = Vec::new();
                for (i, row) in settings::rows().iter().enumerate() {
                    let role = match row.what {
                        What::Switch(_) => Role::Switch,
                        What::Number { .. } => Role::SpinButton,
                        What::Choice { .. } => Role::ComboBox,
                    };
                    let mut node = plain(role, window, row.label);
                    match row.what {
                        What::Switch(now) => node.set_toggled(if now(&self.config) { Toggled::True } else { Toggled::False }),
                        _ => node.set_value(row.says(&self.config)),
                    }
                    if let What::Number { now, step, least, most, .. } = row.what {
                        node.set_numeric_value(now(&self.config).into());
                        node.set_numeric_value_step(step.into());
                        node.set_min_numeric_value(least.into());
                        node.set_max_numeric_value(most.into());
                    }
                    [Do::Click, Do::Focus, Do::Increment, Do::Decrement].into_iter().for_each(|a| node.add_action(a));
                    let n = id(Kind::Setting, i as u64);
                    t.nodes.push((n, node));
                    children.push(n);
                }
                let rows = children.len();
                for (i, (says, action)) in [(tr("Open config.toml"), Action::SettingsFile), (tr("Done"), Action::CloseOverlay)].iter().enumerate() {
                    let mut node = plain(Role::Button, window, says);
                    node.add_action(Do::Click);
                    t.nodes.push((of_action(action), node));
                    children.push(of_action(action));
                    if sheet.marked == rows + i {
                        t.focus = of_action(action);
                    }
                }
                if sheet.marked < rows {
                    t.focus = children[sheet.marked];
                }
                node.set_children(children);
                t.add(me, node);
                t.say(6, sheet.problem.as_deref().unwrap_or_default(), true);
            }
        }
    }

    /// The reader's user has pressed something.
    fn asked_by_reader(&mut self, request: &ActionRequest) {
        let target = request.target_node;
        let setting = (0..settings::rows().len()).find(|i| id(Kind::Setting, *i as u64) == target);
        if let (Some(i), Overlay::Settings(sheet)) = (setting, &mut self.overlay) {
            sheet.marked = i;
            match request.action {
                Do::Click => self.act(Action::Set(i, 0)),
                Do::Increment => self.act(Action::Set(i, 1)),
                Do::Decrement => self.act(Action::Set(i, -1)),
                _ => self.redraw(),
            }
            return;
        }
        let over = if matches!(self.overlay, Overlay::None | Overlay::Overview(_)) { 0 } else { self.over };
        let action = self.hits.iter().skip(over).filter(|h| h.name().is_some()).map(|h| h.action.clone()).find(|a| of_action(a) == target);
        match (request.action, action) {
            (Do::Click, Some(action)) => {
                self.button = None;
                if matches!(self.overlay, Overlay::Menu(..)) {
                    self.overlay = Overlay::None;
                }
                self.act(action);
            }
            (Do::Focus, Some(action)) if matches!(self.overlay, Overlay::None) => self.go_to_button(action, 0),
            (Do::Focus, None) if target == id(Kind::Field, 0) && self.panel.open => self.focus(Focus::Panel),
            (Do::Focus, None) => {
                if let Some(pane) = self.places().0.iter().map(|(p, _)| *p).find(|p| id(Kind::Pane, *p) == target) {
                    self.go_to_pane(pane);
                    self.focus(Focus::Terminal);
                }
            }
            _ => {}
        }
        self.redraw();
    }
}

impl Tree {
    /// All that is there so far is in this one.
    fn gather(&mut self, id: NodeId, mut node: Node) {
        node.set_children(std::mem::take(&mut self.top));
        self.add(id, node);
    }
}

/// What is new with the agent, as one thing to say. Orca says only the first
/// of several that come at once, and an answer must not be lost to "Ready".
fn news(status: &Status, entries: &[Entry]) -> String {
    match (status, entries.last()) {
        (Status::Off, _) => String::new(),
        (Status::Connecting, _) => tr("Connecting").into(),
        (Status::Working, _) => tr("Working").into(),
        // The reason, when it has just been shown.
        (Status::Disconnected(reason), Some(Entry::Problem(p))) if p == reason => p.clone(),
        (Status::Disconnected(_), _) => tr("Not connected").into(),
        (Status::Idle, Some(last)) => read(last),
        (Status::Idle, None) => tr("Ready").into(),
    }
}

/// An entry in the conversation, as it is read.
fn read(e: &Entry) -> String {
    match e {
        Entry::You { shown, sent, open } => format!("{}: {}", tr("You"), if *open { sent } else { shown }),
        Entry::Agent(text) => format!("{}: {text}", tr("The agent")),
        Entry::Tool { title, failed } => if *failed { fill("{name} failed", &[("name", title)]) } else { title.clone() },
        Entry::Note(text) | Entry::Problem(text) => text.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_in_words() {
        let mut run = Run::default();
        "  ls  -l å".chars().enumerate().for_each(|(i, c)| run.push([c].into_iter(), i as f32 * 8.0, 8.0));
        run.end();
        assert_eq!(run.words(), [2, 6, 9]);
        assert_eq!(run.lengths, [1, 1, 1, 1, 1, 1, 1, 1, 1, 2, 1]);
        let cell = Cell { w: 8.0, ..Default::default() };
        assert_eq!([0, 3, 9, 50].map(|c| character(&run, c, &cell)), [0, 3, 9, 10]);
        assert_eq!(character(&Run::default(), 3, &cell), 0);
    }

    #[test]
    fn one_thing_is_said_of_the_agent() {
        let answer = Entry::Agent("ja".into());
        let gone = Status::Disconnected("nere".into());
        assert_eq!(news(&Status::Idle, &[]), tr("Ready"));
        assert_eq!(news(&Status::Working, std::slice::from_ref(&answer)), tr("Working"));
        assert_eq!(news(&Status::Idle, std::slice::from_ref(&answer)), read(&answer));
        assert_eq!(news(&gone, std::slice::from_ref(&answer)), tr("Not connected"));
        assert_eq!(news(&gone, &[answer, Entry::Problem("nere".into())]), "nere");
        assert_eq!(news(&Status::Idle, &[Entry::Note("igen".into())]), "igen");
    }

    #[test]
    fn numbers_do_not_meet() {
        let all = [id(Kind::Line, 1 << 32), id(Kind::Pane, 1 << 32), of_action(&Action::Copy), of_action(&Action::Paste), WINDOW];
        assert_eq!(HashSet::from(all).len(), all.len());
    }
}
