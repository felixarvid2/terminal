//! A window's connection to the keeper.

use std::{
    hash::{BuildHasher, Hasher, RandomState},
    io,
    os::fd::AsFd,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{Terminals, alone, handles, wire::{Ask, Kept, Left, Tell, Wire}};
use crate::{saved::Window, session::Session};

/// For the keeper to start, or for those who have the terminals to let go.
const PATIENCE: Duration = Duration::from_secs(12);

pub struct Client(Wire);

/// Terminals that have been left, and are this window's now.
pub struct Arrived {
    pub window: Window,
    pub terminals: Terminals,
}

/// What the keeper tells a window.
pub enum Event {
    Here(Arc<Client>),
    Arrived(Arrived),
    Nothing,
    Stopped,
    Given(u64),
    Groups { left: Vec<Left>, windows: Vec<(u64, String)> },
    /// Only for the one that watches: somebody else wants the terminals.
    Release,
    /// The connection is lost.
    Gone,
}

/// As long as there is one of these the keeper holds on to the terminal.
pub struct Hold {
    pub key: u64,
    client: Arc<Client>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.client.ask(&Ask::End(vec![self.key]));
    }
}

impl Hold {
    /// The terminal is for others now.
    pub fn let_go(self) {
        let this = std::mem::ManuallyDrop::new(self);
        // SAFETY: nothing uses it after this, and it is not dropped again.
        drop(unsafe { std::ptr::read(&this.client) });
    }
}

/// For a terminal: no other one has it, in any process.
pub fn new_key() -> u64 {
    // Seeded by the system.
    RandomState::new().build_hasher().finish()
}

impl Client {
    /// The keeper that there is.
    pub fn open(dir: &Path) -> io::Result<Self> {
        Wire::connect(dir).map(Self)
    }

    /// Starts one if that is needed.
    pub fn start(dir: &Path) -> io::Result<Self> {
        let end = Instant::now() + Duration::from_secs(3);
        if let Ok(c) = Self::open(dir) {
            return Ok(c);
        }
        alone(&["--keeper"])?;
        loop {
            match Self::open(dir) {
                Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                r => return r,
            }
        }
    }

    /// If it is not there any more the one that listens gets to know.
    fn ask(&self, message: &Ask) {
        let _ = self.0.send(message, &[]);
    }

    /// Err: it does not hold on to it.
    pub fn keep(self: &Arc<Self>, key: u64, session: &Session) -> io::Result<Hold> {
        let h = session.handles().ok_or(io::ErrorKind::OutOfMemory)?;
        let kept = Kept { key, pid: session.pid(), launch: serde_json::to_value(&session.launch)?, fresh: false };
        self.0.send(&Ask::Keep(kept), &[h.pty.as_fd(), h.program.as_fd(), h.log[0].as_fd(), h.log[1].as_fd()])?;
        Ok(self.hold(key))
    }

    /// On one that the keeper has already.
    pub fn hold(self: &Arc<Self>, key: u64) -> Hold {
        Hold { key, client: self.clone() }
    }

    pub fn layout(&self, window: Window, title: String) {
        self.ask(&Ask::Layout(window, title));
    }

    /// The sessions have been released before this. The answer: Given.
    pub fn give(&self, keys: Vec<u64>, window: Window, title: String) {
        self.ask(&Ask::Give(keys, window, title));
    }

    pub fn list(&self) {
        self.ask(&Ask::List);
    }

    /// None: what was left last.
    pub fn take(&self, id: Option<u64>) {
        self.ask(&Ask::Take(id));
    }

    pub fn stop(&self, id: u64) {
        self.ask(&Ask::Stop(id));
    }

    pub fn pass(&self, left: u64, to: u64) {
        self.ask(&Ask::Pass { left, to });
    }

    pub(super) fn watch(&self, id: u64) {
        self.ask(&Ask::Watch(id));
    }

    pub(super) fn released(&self) {
        self.ask(&Ask::Released);
    }

    /// The next thing it says that is not only a part of something. Gone
    /// also when it has taken too long.
    fn hear(&self, terminals: &mut Terminals) -> Event {
        loop {
            match self.0.receive::<Tell>() {
                Err(_) => return Event::Gone,
                Ok(None) => {}
                Ok(Some((Tell::Session(kept), files))) => {
                    if let Some(h) = handles(files) {
                        terminals.insert(kept.key, (kept, h));
                    }
                }
                Ok(Some((Tell::Taken(window), _))) => return Event::Arrived(Arrived { window, terminals: std::mem::take(terminals) }),
                Ok(Some((Tell::Nothing, _))) => return Event::Nothing,
                Ok(Some((Tell::Stopped, _))) => return Event::Stopped,
                Ok(Some((Tell::Given(id), _))) => return Event::Given(id),
                Ok(Some((Tell::Groups { left, windows }, _))) => return Event::Groups { left, windows },
                Ok(Some((Tell::Release, _))) => return Event::Release,
            }
        }
    }

    /// The one that listens gets to know that it is over.
    pub fn close(&self) {
        let _ = rustix::net::shutdown(&self.0, rustix::net::Shutdown::Both);
    }

    /// Waits for the answer to one question.
    pub fn answer(&self) -> Event {
        self.0.wait_for(Some(PATIENCE));
        let out = self.hear(&mut Terminals::new());
        self.0.wait_for(None);
        out
    }

    /// Tells what the keeper says, for as long as `tell` answers true.
    pub fn listen(&self, tell: impl Fn(Event) -> bool) {
        let mut terminals = Terminals::new();
        loop {
            let event = self.hear(&mut terminals);
            let gone = matches!(event, Event::Gone);
            if !tell(event) || gone {
                return;
            }
        }
    }
}
