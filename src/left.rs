//! What the window leaves behind and takes over. The keeper (keeper.rs) holds
//! on to the terminals meanwhile. When it cannot be reached everything works
//! all the same, but for this.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::{
    app::{App, UserEvent},
    config::Keep,
    keeper::{self, Arrived, Client, Event, new_key},
    session::Session,
    tabs::For,
    ui::Action,
    words::{fill, tr},
};

/// So many times a keeper that has fallen over is replaced.
const TRIES: u32 = 3;
/// Between two looks at whether there is a newer version.
const LOOK: Duration = Duration::from_secs(60);

/// What the answer from the keeper is for.
#[derive(Clone, Copy, PartialEq)]
pub enum Asking {
    /// Only to tell that there is more.
    More,
    Resume,
    End,
    Window,
}

/// Where the terminals that the window lets go of are going.
#[derive(Clone, Copy, PartialEq)]
pub enum To {
    Background,
    New,
    Window(u64),
}

#[derive(Default)]
pub struct Left {
    /// In the order the keeper answers in.
    asking: VecDeque<Asking>,
    going: VecDeque<To>,
    tries: u32,
    /// When it was last looked for a newer version. The user has been told
    /// of it: never again.
    looked: Option<Instant>,
    told: bool,
}

impl App {
    pub fn keeps(&self) -> bool {
        self.config.terminal.keep != Keep::Never
    }

    /// Takes over what an older window has left, if this one is for that.
    /// False: there is nothing in the window yet.
    pub fn resume(&mut self) -> bool {
        let wanted = self.options.resume.take();
        if !self.keeps() && wanted.is_none() {
            return false;
        }
        // One that is not there has nothing to give.
        let client = keeper::dir().and_then(|d| Client::open(&d).ok()).map(Arc::new);
        self.keeper = client.clone();
        if let Some(client) = client.filter(|_| wanted.is_some() || self.plain) {
            client.take(wanted);
            match client.answer() {
                Event::Arrived(arrived) => self.arrived(arrived),
                Event::Gone => self.keeper = None,
                _ => {}
            }
        }
        if wanted.is_some() && self.tabs.is_empty() {
            self.say(tr("There is nothing with that number in the background."));
        }
        self.reach_keeper();
        if self.plain {
            self.ask_keeper(Asking::More);
        }
        !self.tabs.is_empty()
    }

    /// In a thread of its own: starts a keeper, if there is none, and listens.
    fn reach_keeper(&mut self) {
        let Some(dir) = keeper::dir().filter(|_| self.keeps() || self.keeper.is_some()) else { return };
        let (proxy, known) = (self.proxy.clone(), self.keeper.clone());
        let listen = move || {
            let client = match known {
                Some(c) => c,
                None => {
                    let Ok(c) = Client::start(&dir).map(Arc::new) else { return };
                    if proxy.send_event(UserEvent::Keeper(Event::Here(c.clone()))).is_err() {
                        return;
                    }
                    c
                }
            };
            client.listen(|e| proxy.send_event(UserEvent::Keeper(e)).is_ok());
        };
        let _ = std::thread::Builder::new().name("keeper".into()).spawn(listen);
    }

    /// The settings have changed.
    pub fn keep_or_not(&mut self, before: Keep) {
        match (before, self.config.terminal.keep) {
            (Keep::Never, Keep::Never) => {}
            (_, Keep::Never) => {
                self.tabs.iter_mut().flat_map(|t| &mut t.panes).for_each(|p| p.hold = None);
                self.keeper.take().iter().for_each(|k| k.close());
            }
            // From the next terminal on: the others have no log.
            (Keep::Never, _) => self.reach_keeper(),
            _ => {}
        }
    }

    pub fn tell_keeper(&self) {
        if let Some(k) = &self.keeper {
            k.layout(self.saved(For::Keeper, None).unwrap_or_default(), self.name());
        }
    }

    /// Of what is in the window.
    fn name(&self) -> String {
        self.tab().map(|t| t.title()).unwrap_or_default()
    }

    pub fn ask_keeper(&mut self, what: Asking) {
        match &self.keeper {
            Some(k) => {
                k.list();
                self.left.asking.push_back(what);
            }
            None if what == Asking::More => {}
            None => self.say(tr("There is no background process: see keep in the settings.")),
        }
    }

    pub fn keeper_event(&mut self, event: Event) {
        match event {
            Event::Here(client) if self.keeps() => {
                for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes).filter(|p| p.hold.is_none() && !p.session.ended) {
                    pane.hold = client.keep(new_key(), &pane.session).ok();
                }
                self.keeper = Some(client);
                self.tell_keeper();
            }
            Event::Here(client) => client.close(),
            Event::Arrived(arrived) => {
                let first = self.tabs.len();
                self.arrived(arrived);
                if first < self.tabs.len()
                    && let Some(w) = &self.win
                {
                    w.window.focus_window();
                }
            }
            Event::Nothing => self.say(tr("It is not in the background any more.")),
            Event::Stopped => self.say(tr("It has been ended.")),
            Event::Given(id) => {
                match self.left.going.pop_front() {
                    Some(To::New) => {
                        let mut cmd = std::process::Command::new(keeper::program());
                        cmd.arg("--resume").arg(id.to_string());
                        self.launch(cmd, true);
                    }
                    Some(To::Window(to)) => self.keeper.iter().for_each(|k| k.pass(id, to)),
                    Some(To::Background) | None => {}
                }
                self.exit |= self.tabs.is_empty();
            }
            Event::Groups { left, windows } => self.groups(left, windows),
            Event::Release => {}
            Event::Gone => self.keeper_gone(),
        }
        self.redraw();
    }

    fn keeper_gone(&mut self) {
        let Some(client) = self.keeper.take() else { return };
        drop(client);
        self.exit |= self.tabs.is_empty();
        self.left.asking.clear();
        self.left.going.clear();
        self.tabs.iter_mut().flat_map(|t| &mut t.panes).filter_map(|p| p.hold.take()).for_each(keeper::Hold::let_go);
        self.left.tries += 1;
        if self.left.tries <= TRIES {
            self.reach_keeper();
        }
    }

    fn groups(&mut self, left: Vec<keeper::Left>, windows: Vec<(u64, String)>) {
        let Some(asking) = self.left.asking.pop_front() else { return };
        let label = |l: &keeper::Left| {
            let mut parts = vec![l.title.clone()];
            // What it is called may say it already.
            parts.extend(l.programs.iter().filter(|p| !l.title.contains(*p)).cloned());
            parts.push(ago(l.since));
            parts.join(" · ")
        };
        let rows = |action: fn(u64) -> Action| left.iter().rev().map(|l| (label(l), action(l.id))).collect::<Vec<_>>();
        match asking {
            Asking::More if left.is_empty() => {}
            Asking::More => self.say(tr("There is more in the background: use the command Show what goes on in the background.")),
            Asking::Window if windows.is_empty() => self.say(tr("There is no other window.")),
            Asking::Window => self.choose(tr("To which window?"), windows.into_iter().map(|(id, title)| (title, Action::MoveTo(id))).collect()),
            _ if left.is_empty() => self.say(tr("Nothing goes on in the background.")),
            Asking::Resume => self.choose(tr("What do you want to see again?"), rows(Action::Resume)),
            Asking::End => self.choose(tr("What do you want to end?"), rows(Action::EndLeft)),
        }
    }

    fn arrived(&mut self, arrived: Arrived) {
        let Arrived { window, mut terminals } = arrived;
        let first = self.tabs.len();
        self.add(window.tabs, &mut terminals);
        if first < self.tabs.len() {
            self.activate(first + window.active);
        }
    }

    // ---- Letting go

    /// Whether the keeper has all of the tab, or of the window.
    pub fn can_leave(&self, tab: Option<u64>) -> bool {
        let mut panes = self.tabs.iter().filter(|t| tab.is_none_or(|id| t.id == id)).flat_map(|t| &t.panes).filter(|p| !p.session.ended).peekable();
        self.keeper.is_some() && panes.peek().is_some() && panes.all(|p| p.hold.is_some())
    }

    /// The tab, or everything in the window, is for others from now on. The
    /// answer from the keeper is Given.
    fn give(&mut self, tab: Option<u64>, to: To) -> bool {
        let window = self.saved(For::Keeper, tab);
        let (Some(client), Some(window), true) = (self.keeper.clone(), window, self.can_leave(tab)) else {
            self.say(tr("This cannot go on without the window."));
            return false;
        };
        let title = self.tabs.iter().find(|t| Some(t.id) == tab).map_or_else(|| self.name(), |t| t.title());
        let first = self.tabs.iter().position(|t| Some(t.id) == tab);
        let (gone, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| tab.is_none_or(|id| t.id == id));
        self.tabs = stay;
        let mut keys = Vec::new();
        let mut sessions: Vec<Session> = Vec::new();
        for pane in gone.into_iter().flat_map(|t| t.panes) {
            if let Some(hold) = pane.hold.filter(|_| !pane.session.ended) {
                keys.push(hold.key);
                hold.let_go();
                sessions.push(pane.session);
            }
        }
        self.left.going.push_back(to);
        if self.tabs.is_empty() {
            // Nothing more to see here, while they are written down.
            self.win.iter().for_each(|w| w.window.set_visible(false));
        } else {
            self.closed_tab(first.unwrap_or(0));
        }
        // First nobody reads them any more: two at once would lose what the
        // programs write.
        sessions.into_iter().for_each(Session::release);
        client.give(keys, window, title);
        self.redraw();
        true
    }

    /// Closes the window. What is in it goes on.
    pub fn leave_window(&mut self) {
        if self.give(None, To::Background) {
            self.exit = true;
        }
    }

    pub fn leave_tab(&mut self, id: u64) {
        let last = self.tabs.len() == 1;
        if self.give(Some(id), To::Background) {
            self.exit |= last;
        }
    }

    pub fn move_away(&mut self, to: To) {
        let Some(tab) = self.tab() else { return };
        if self.tabs.len() == 1 && to == To::New {
            return self.say(tr("It is the only tab in the window."));
        }
        let id = tab.id;
        // The last one takes the window with it, when the answer has come.
        self.give(Some(id), to);
    }

    /// The same tabs in a new window, which may be of a newer version.
    pub fn restart(&mut self) {
        self.give(None, To::New);
    }

    /// The window is lost, but not what is in it.
    pub fn lose(&mut self) {
        self.tell_keeper();
        for pane in self.tabs.drain(..).flat_map(|t| t.panes) {
            if let Some(hold) = pane.hold {
                hold.let_go();
                pane.session.release();
            }
        }
    }

    /// Whether another version has been installed since the window opened.
    pub fn look_for_update(&mut self) {
        if self.left.told || !self.focused || self.left.looked.is_some_and(|t| t.elapsed() < LOOK) {
            return;
        }
        self.left.looked = Some(Instant::now());
        if replaced() && self.can_leave(None) {
            self.left.told = true;
            self.say(tr("Another version has been installed. The command Start the window anew uses it, and what is running goes on."));
        }
    }
}

/// The program's file has been replaced, and the new one is there.
fn replaced() -> bool {
    let now = std::fs::read_link("/proc/self/exe");
    now.is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)")) && keeper::program().is_file()
}

/// How long ago, in short.
pub fn ago(since: u64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let minutes = now.saturating_sub(since) / 60;
    match minutes {
        0 => tr("just now").into(),
        1..60 => fill("{n} min ago", &[("n", &minutes)]),
        60..2880 => fill("{n} h ago", &[("n", &(minutes / 60))]),
        _ => fill("{n} days ago", &[("n", &(minutes / 1440))]),
    }
}
