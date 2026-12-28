//! Tabs, and the panes that a tab is divided into. Every pane has a terminal
//! of its own.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use alacritty_terminal::term::TermMode;

use crate::{
    agent::{endpoint, question::Finished, redact::Redactor},
    app::{App, Confirm, Focus, Overlay, UserEvent},
    config::Keep,
    gfx::Rect,
    keeper::{Hold, Kept, Terminals, new_key},
    layout::{self, Divider, Layout, Way},
    saved::{self, Place},
    session::{Handles, Session, SessionEvent, Size},
    sets,
    shell::{self, Launch},
    stream::Progress,
    theme,
    ui::Action,
    view::View,
    words::{fill, tr},
};

/// Progress that has not been told anything new about for this long is over.
pub const STALE: Duration = Duration::from_secs(15);
const CLOSED: usize = 20;

pub struct Pane {
    pub id: u64,
    pub session: Session,
    pub title: Option<String>,
    /// The commands that have ended, the last one last.
    pub ran: VecDeque<Finished>,
    /// The last command failed, and nobody has said no to an explanation.
    pub offer: bool,
    /// Since when a command has been running.
    pub running: Option<Instant>,
    pub took: Duration,
    pub bell: bool,
    pub progress: Option<(Progress, Instant)>,
    pub view: View,
    /// When it was last drawn as a whole (`App::around`).
    pub around: (bool, Option<u64>),
    /// The keeper has it, too. After the session: that ends first.
    pub hold: Option<Hold>,
}

/// Whom a description of the tabs is for.
#[derive(Clone, Copy, PartialEq)]
pub enum For {
    /// The next window, some other day: directories.
    Next,
    /// A set that the user saves: the commands that run, too.
    Set,
    /// A window that goes on with the same terminals.
    Keeper,
}

impl Pane {
    fn new(id: u64, session: Session) -> Self {
        session.set_light(!theme::now().dark);
        Self {
            id,
            session,
            title: None,
            ran: VecDeque::new(),
            offer: false,
            running: None,
            took: Duration::ZERO,
            bell: false,
            progress: None,
            view: View::new(),
            around: Default::default(),
            hold: None,
        }
    }

    /// With the server first, if it does not say that itself.
    pub fn title(&self) -> String {
        let title = self.title.as_deref().map(str::trim).filter(|t| !t.is_empty());
        let Some(server) = self.session.server() else { return title.unwrap_or(self.session.launch.name()).to_string() };
        let name = server.name();
        match title {
            Some(t) if t.contains(name.rsplit('@').next().unwrap_or(name)) => t.to_string(),
            Some(t) => format!("{name}: {t}"),
            None => name.to_string(),
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.session.term.lock().mode()
    }

    /// The program can take several lines without running them.
    pub fn takes_pastes(&self) -> bool {
        self.mode().contains(TermMode::BRACKETED_PASTE) && !self.session.by_line()
    }

    pub fn report_focus(&self, focused: bool) {
        if self.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.session.write(if focused { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
        }
    }

    /// The shell waits for a command.
    pub fn at_prompt(&self) -> bool {
        self.running.is_none() && !self.session.ended && (self.session.launch.shell && self.session.busy().is_none() || self.session.away())
    }
}

pub struct Tab {
    pub id: u64,
    /// What the user calls it.
    pub name: Option<String>,
    pub panes: Vec<Pane>,
    pub layout: Layout,
    /// The pane in use.
    pub active: u64,
    /// Only the pane in use is shown.
    pub zoomed: bool,
    /// What is typed goes to all panes.
    pub broadcast: bool,
}

impl Tab {
    pub fn pane(&self) -> &Pane {
        // There is always one: a tab is closed together with its last pane.
        self.panes.iter().find(|p| p.id == self.active).unwrap_or(&self.panes[0])
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        let i = self.panes.iter().position(|p| p.id == self.active).unwrap_or(0);
        &mut self.panes[i]
    }

    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.pane().title())
    }

    fn busy(&self) -> Vec<String> {
        self.panes.iter().filter_map(|p| p.session.busy()).collect()
    }

    pub fn bell(&self) -> bool {
        self.panes.iter().any(|p| p.bell)
    }

    /// Of the pane that has come the shortest way.
    pub fn progress(&self) -> Option<Progress> {
        let part = |p: &Progress| match p {
            Progress::Normal(n) | Progress::Error(n) | Progress::Paused(n) => *n,
            _ => 0,
        };
        self.panes.iter().filter_map(|p| p.progress).map(|(p, _)| p).min_by_key(part)
    }
}

/// A tab that can be opened again.
pub struct Closed {
    launch: Launch,
    cwd: Option<PathBuf>,
    name: Option<String>,
}

impl App {
    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    /// The pane in use.
    pub fn pane(&self) -> Option<&Pane> {
        self.tab().map(Tab::pane)
    }

    pub fn pane_mut(&mut self) -> Option<&mut Pane> {
        self.tabs.get_mut(self.active).map(Tab::pane_mut)
    }

    pub fn find(&self, id: u64) -> Option<&Pane> {
        self.tabs.iter().flat_map(|t| &t.panes).find(|p| p.id == id)
    }

    pub fn find_mut(&mut self, id: u64) -> Option<&mut Pane> {
        self.tabs.iter_mut().flat_map(|t| &mut t.panes).find(|p| p.id == id)
    }

    pub fn index(&self, tab: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == tab)
    }

    /// Which tab a pane is in.
    pub fn tab_of(&self, pane: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.panes.iter().any(|p| p.id == pane))
    }

    // ---- Where things are

    pub fn gap(&self) -> f32 {
        self.px(7.0)
    }

    /// The panes that are shown, and the lines between them.
    pub fn places(&self) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let r = self.terminal_rect();
        match self.tab() {
            Some(t) if t.zoomed => (vec![(t.active, r)], Vec::new()),
            Some(t) => t.layout.places(r, self.gap()),
            None => Default::default(),
        }
    }

    pub fn place_of(&self, pane: u64) -> Rect {
        self.places().0.iter().find(|(id, _)| *id == pane).map_or_else(|| self.terminal_rect(), |(_, r)| *r)
    }

    /// The grid's upper left corner in a pane.
    pub fn origin(&self, r: Rect) -> (f32, f32) {
        (r.x + self.px(1.0), r.y + self.px(2.4))
    }

    fn size_in(&self, r: Rect) -> Size {
        let (cell, (x, y)) = (self.shape.cell, self.origin(r));
        Size {
            cols: (((r.right() - x) / cell.w) as usize).clamp(2, 4000),
            rows: (((r.bottom() - y) / cell.h) as usize).clamp(1, 2000),
        }
    }

    /// The panes that are shown as big as their places in the window.
    pub fn fit(&mut self) {
        self.to_save = true;
        let cell = self.cell();
        for (id, r) in self.places().0 {
            let size = self.size_in(r);
            if let Some(p) = self.find_mut(id) {
                p.session.resize(size, cell);
            }
        }
    }

    // ---- Opening

    fn start(&mut self, launch: Launch, cwd: Option<PathBuf>, size: Size) -> Option<Pane> {
        let (id, notify) = self.notify_of();
        let name = launch.name().to_string();
        match Session::start((&self.config.terminal, self.theme.clone()), launch, cwd, size, self.cell(), self.keeps(), notify) {
            Ok(session) => {
                let mut pane = Pane::new(id, session);
                pane.hold = self.keeper.as_ref().and_then(|k| k.keep(new_key(), &pane.session).ok());
                Some(pane)
            }
            Err(e) => {
                self.say(format!("{name}: {e}"));
                None
            }
        }
    }

    /// For a new pane: its number, and how its terminal tells what happens.
    fn notify_of(&mut self) -> (u64, impl Fn(SessionEvent) + Send + Sync + 'static) {
        let (id, proxy) = (self.new_id(), self.proxy.clone());
        (id, move |e| drop(proxy.send_event(UserEvent::Session(id, e))))
    }

    /// One that has been without a window.
    fn adopt(&mut self, kept: Kept, handles: Handles) -> Option<Pane> {
        // Without a pane it is ended.
        let hold = self.keeper.as_ref()?.hold(kept.key);
        let (id, notify) = self.notify_of();
        match Session::adopt((&self.config.terminal, self.theme.clone()), kept, handles, Some(self.cell()), notify) {
            Ok((session, before)) => {
                let ran = before.ran.into_iter().zip(1..).map(|(f, id)| Finished { id, ..f }).collect();
                Some(Pane { hold: Some(hold), title: before.title, running: before.running, ran, ..Pane::new(id, session) })
            }
            Err(e) => {
                self.say(e.to_string());
                None
            }
        }
    }

    fn new_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn open_tab(&mut self, launch: Launch, cwd: Option<PathBuf>, name: Option<String>) {
        // With one more tab there may be a tab bar.
        let size = self.size_in(self.terminal_rect());
        let Some(pane) = self.start(launch, cwd, size) else { return };
        let at = (self.active + 1).min(self.tabs.len());
        let (id, active) = (self.new_id(), pane.id);
        self.tabs.insert(at, Tab { id, name, layout: Layout::Pane(active), panes: vec![pane], active, zoomed: false, broadcast: false });
        self.activate(at);
    }

    /// What there is to come back to, in all tabs or `only` one. Some other
    /// day only shells: other programs were started for something that is over.
    pub fn saved(&self, whom: For, only: Option<u64>) -> Option<saved::Window> {
        let mut out = saved::Window::default();
        for (i, tab) in self.tabs.iter().enumerate().filter(|(_, t)| only.is_none_or(|id| t.id == id)) {
            let shell = |id: u64| tab.panes.iter().find(|p| p.id == id && (whom != For::Next || p.session.launch.shell) && !p.session.ended);
            let place = |id: u64| {
                let Pane { session, hold, .. } = shell(id)?;
                let cwd = session.cwd().and_then(|d| d.into_os_string().into_string().ok());
                Some(Place::Pane { cwd, command: session.command().filter(|_| whom == For::Set), key: hold.as_ref().map(|h| h.key).filter(|_| whom == For::Keeper) })
            };
            let Some(panes) = tab.layout.saved(&place) else { continue };
            let ids = tab.layout.panes().into_iter().filter(|id| shell(*id).is_some());
            let active = ids.take_while(|id| *id != tab.active).count().min(panes.count() - 1);
            if i <= self.active {
                out.active = out.tabs.len();
            }
            out.tabs.push(saved::Tab { name: tab.name.clone(), panes, active, zoomed: tab.zoomed });
        }
        (!out.tabs.is_empty()).then_some(out)
    }

    pub fn save(&mut self) {
        self.to_save = false;
        self.saved_at = Instant::now();
        let saved = self.saved(For::Next, None);
        self.tell_keeper();
        // A shell that does not start leaves its message in the window, and
        // the tabs from the last time in the file.
        if let Some(store) = self.store.as_ref().filter(|_| saved.is_some() || self.tabs.is_empty()) {
            // Nothing to do about it if it cannot be done.
            let _ = store.write(saved.as_ref());
        }
    }

    /// The tabs from the last time. False: there were none.
    pub fn restore(&mut self) -> bool {
        let Some(window) = self.store.as_ref().and_then(saved::Store::read) else { return false };
        self.add(window.tabs, &mut Terminals::new());
        if self.tabs.is_empty() {
            return false;
        }
        self.activate(window.active);
        true
    }

    /// More tabs, after those that there are.
    pub fn add(&mut self, tabs: Vec<saved::Tab>, there: &mut Terminals) {
        for t in tabs {
            let mut panes = Vec::new();
            let size = self.size_in(self.terminal_rect());
            let Some(layout) = self.restore_place(t.panes, size, &mut panes, there) else { continue };
            let active = layout.panes()[t.active.min(panes.len() - 1)];
            let zoomed = t.zoomed && panes.len() > 1;
            let id = self.new_id();
            self.tabs.push(Tab { id, name: t.name, layout, panes, active, zoomed, broadcast: false });
        }
        // The window had not told where these were.
        for (_, (kept, handles)) in std::mem::take(there) {
            let Some(pane) = self.adopt(kept, handles) else { continue };
            let (id, active) = (self.new_id(), pane.id);
            self.tabs.push(Tab { id, name: None, layout: Layout::Pane(active), panes: vec![pane], active, zoomed: false, broadcast: false });
        }
    }

    /// The tabs that the user has saved under this name. False: it did not
    /// work, and that has been said.
    pub fn open_set(&mut self, name: &str) -> bool {
        let tabs = match sets::read(name) {
            Ok(tabs) => tabs,
            Err(e) => {
                self.say(e);
                return false;
            }
        };
        let first = self.tabs.len();
        self.add(tabs, &mut Terminals::new());
        if first == self.tabs.len() {
            return false;
        }
        self.set = Some(name.into());
        self.activate(first);
        true
    }

    /// The tabs, the panes and what runs in them, under a name.
    pub fn save_set(&mut self, name: String, replace: bool) {
        match sets::exists(&name) {
            Err(e) => return self.say(e),
            Ok(true) if !replace => {
                return self.make_sure(Confirm::Replace(name));
            }
            Ok(_) => {}
        }
        let Some(mut window) = self.saved(For::Set, None) else { return };
        // The rules may be impossible to read. Then there are the usual ones.
        let redactor = endpoint::redactor().or_else(|_| Redactor::new(&[], &[]));
        let mut left_out = false;
        for tab in &mut window.tabs {
            tab.panes.each(&mut |cwd, command| {
                *cwd = cwd.take().map(|c| shell::tilde(Path::new(&c)));
                let safe = |c: &String| redactor.as_ref().is_ok_and(|r| r.redact(c) == *c);
                left_out |= command.take_if(|c| !safe(c)).is_some();
            });
        }
        let said = match sets::write(&name, &window.tabs) {
            Err(e) => e,
            Ok(()) if left_out => fill("Saved as {name}, but not a command with something secret in it.", &[("name", &name)]),
            Ok(()) => fill("Saved as {name}.", &[("name", &name)]),
        };
        self.say(said);
        self.set = Some(name);
    }

    fn restore_place(&mut self, place: Place, size: Size, panes: &mut Vec<Pane>, there: &mut Terminals) -> Option<Layout> {
        match place {
            Place::Pane { cwd, command, key } => {
                let pane = match key {
                    // It may have ended.
                    Some(k) => there.remove(&k).and_then(|(kept, handles)| self.adopt(kept, handles))?,
                    None => {
                        let launch = self.shell().with_first(command);
                        self.start(launch, cwd.map(|c| shell::untilde(&c)).filter(|d| d.is_dir()), size)?
                    }
                };
                let id = pane.id;
                panes.push(pane);
                Some(Layout::Pane(id))
            }
            Place::Fork { beside, part, halves } => {
                let [a, b] = *halves;
                match (self.restore_place(a, size, panes, there), self.restore_place(b, size, panes, there)) {
                    (Some(a), Some(b)) => Some(Layout::fork(beside, part, [a, b])),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    pub fn new_tab(&mut self) {
        let launch = self.shell();
        let cwd = self.cwd();
        self.open_tab(launch, cwd, None);
    }

    pub fn reopen(&mut self) {
        match self.closed.pop() {
            Some(c) => self.open_tab(c.launch, c.cwd, c.name),
            None => self.say(tr("No tab has been closed.")),
        }
    }

    /// Another pane beside or below the one in use, in the same place.
    pub fn split(&mut self, beside: bool) {
        let Some(pane) = self.pane() else { return };
        // In the same container, if it is one.
        let launch = &pane.session.launch;
        let launch = if launch.program == "distrobox" { launch.clone() } else { self.shell() };
        self.split_with(beside, launch);
    }

    /// One more shell on the server that the pane in use shows: in a new
    /// tab, or in a pane beside it or below it.
    pub fn on_server(&mut self, split: Option<bool>) {
        let Some(pane) = self.pane() else { return };
        let Some(call) = pane.session.server() else {
            return self.say(tr("This pane does not show a server over SSH."));
        };
        let launch = Launch::on_server(&call, pane.session.place().cwd, self.config.terminal.ssh_integration);
        match split {
            Some(beside) => self.split_with(beside, launch),
            None => self.open_tab(launch, self.cwd(), None),
        }
    }

    fn split_with(&mut self, beside: bool, launch: Launch) {
        let Some(pane) = self.pane() else { return };
        let (id, r) = (pane.id, self.place_of(pane.id));
        if (if beside { r.w } else { r.h }) < self.px(if beside { 160.0 } else { 90.0 }) {
            return self.say(tr("The pane is too small to be split."));
        }
        let cwd = self.cwd();
        let half = if beside { Rect { w: r.w / 2.0, ..r } } else { Rect { h: r.h / 2.0, ..r } };
        let Some(new) = self.start(launch, cwd, self.size_in(half)) else { return };
        let new_id = new.id;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.zoomed = false;
            tab.layout.split(id, beside, new_id);
            tab.panes.push(new);
        }
        self.go_to_pane(new_id);
        self.fit();
    }

    pub fn cwd(&self) -> Option<PathBuf> {
        self.pane().and_then(|p| p.session.cwd())
    }

    // ---- Going from one to another

    pub fn activate(&mut self, index: usize) {
        if let Some(old) = self.pane()
            && self.active != index
            && self.focused
        {
            old.report_focus(false);
        }
        self.active = index.min(self.tabs.len().saturating_sub(1));
        self.pane_changed();
        self.fit();
    }

    /// To a pane in the active tab.
    pub fn go_to_pane(&mut self, id: u64) {
        let Some(tab) = self.tabs.get_mut(self.active).filter(|t| t.active != id && t.panes.iter().any(|p| p.id == id)) else { return };
        if self.focused && self.focus == Focus::Terminal {
            tab.pane().report_focus(false);
        }
        tab.active = id;
        let zoomed = tab.zoomed;
        self.pane_changed();
        if zoomed {
            self.fit();
        }
    }

    fn pane_changed(&mut self) {
        (self.link, self.hints, self.copy_mode) = (None, None, None);
        self.preedit.clear();
        let focused = self.focused && self.focus == Focus::Terminal;
        if let Some(pane) = self.pane_mut() {
            pane.bell = false;
            if focused {
                pane.report_focus(true);
            }
        }
        if let Some(s) = &mut self.search {
            // Another terminal, another text.
            s.index = Default::default();
            s.index.look_for(&s.field.text(), s.expression);
        }
        self.panel.forget_commands();
        self.update_title();
        self.redraw();
    }

    pub fn update_title(&self) {
        if let (Some(w), Some(t)) = (&self.win, self.tab()) {
            w.window.set_title(&t.title());
        }
    }

    pub fn step_tab(&mut self, step: i8) {
        self.activate(self.stepped(step));
    }

    fn stepped(&self, step: i8) -> usize {
        let n = self.tabs.len().max(1);
        (self.active + n).saturating_add_signed(step.into()) % n
    }

    pub fn move_tab(&mut self, step: i8) {
        let to = self.stepped(step);
        let tab = self.tabs.remove(self.active);
        self.tabs.insert(to, tab);
        self.active = to;
    }

    pub fn step_pane(&mut self, way: Way) {
        let Some(tab) = self.tab() else { return };
        // The others are there, even if they are not shown.
        let places = tab.layout.places(self.terminal_rect(), self.gap()).0;
        if let Some(id) = layout::neighbour(&places, tab.active, way) {
            self.go_to_pane(id);
        }
    }

    pub fn grow_pane(&mut self, way: Way) {
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.layout.grow(tab.active, way, 0.03);
        }
        self.fit();
    }

    // ---- Closing

    /// A tab, or a pane. The last pane takes its tab with it.
    pub fn close(&mut self, id: u64, ask: bool) {
        let whole = self.index(id).or_else(|| self.tab_of(id).filter(|i| self.tabs[*i].panes.len() == 1));
        let Some(i) = whole.or_else(|| self.tab_of(id)) else { return };
        let tab = &mut self.tabs[i];
        let busy = match whole {
            Some(_) => tab.busy(),
            None => tab.panes.iter().filter(|p| p.id == id).filter_map(|p| p.session.busy()).collect(),
        };
        if ask && (self.config.terminal.confirm_close || self.config.terminal.keep == Keep::Always) && !busy.is_empty() {
            let tab = whole.map(|i| self.tabs[i].id);
            let can = self.keeps() && tab.is_some_and(|t| self.can_leave(Some(t)));
            if can && self.config.terminal.keep == Keep::Always {
                return self.leave_tab(tab.unwrap_or(id));
            }
            return self.make_sure(Confirm::Close(id, busy, can));
        }
        if whole.is_some() {
            return self.close_tab(i);
        }
        let next = tab.layout.remove(id);
        tab.panes.retain(|p| p.id != id);
        tab.zoomed &= tab.active != id && tab.panes.len() > 1;
        tab.broadcast &= tab.panes.len() > 1;
        if tab.active == id {
            tab.active = next.unwrap_or(tab.panes[0].id);
            if i == self.active {
                self.pane_changed();
            }
        }
        self.fit();
        self.redraw();
    }

    fn close_tab(&mut self, i: usize) {
        let tab = self.tabs.remove(i);
        let pane = tab.pane();
        if pane.session.launch.shell && !pane.session.ended {
            self.closed.push(Closed { launch: pane.session.launch.clone(), cwd: pane.session.cwd(), name: tab.name.clone() });
            if self.closed.len() > CLOSED {
                self.closed.remove(0);
            }
        }
        if self.tabs.is_empty() {
            self.exit = true;
            return;
        }
        self.closed_tab(i);
    }

    /// There is one less.
    pub fn closed_tab(&mut self, i: usize) {
        let next = if i < self.active { self.active - 1 } else { self.active };
        self.active = next.min(self.tabs.len() - 1);
        if let Overlay::Overview(s) = &mut self.overlay {
            *s = (*s).min(self.tabs.len() - 1);
        }
        self.activate(self.active);
    }

    pub fn close_window(&mut self) {
        let busy: Vec<String> = self.tabs.iter().flat_map(Tab::busy).collect();
        let can = self.can_leave(None);
        if busy.is_empty() {
            self.exit = true;
        } else if can && self.config.terminal.keep == Keep::Always {
            self.leave_window();
        } else if !self.config.terminal.confirm_close {
            self.exit = true;
        } else {
            self.make_sure(Confirm::Window(busy, can));
        }
    }

    /// The entry under the mouse in the tab bar, or the pane under it.
    pub fn pane_at_mouse(&self) -> Option<u64> {
        match self.action_at_mouse() {
            Action::Terminal(id) | Action::Scrollbar(id) | Action::ToLine(id, _) => Some(id),
            _ => None,
        }
    }
}
