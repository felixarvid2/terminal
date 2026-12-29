//! The process that holds on to the terminals, so that they live on without
//! their window: when it has been closed with something running, or has fallen
//! over. There is one for each user, started by the first window, and it ends
//! when there is nothing to hold on to.
//!
//! It does very little, and so there is little that can go wrong in it: what
//! it has is open files. The windows read and write the terminals as if it
//! were not there. When a window is gone the keeper starts a process that
//! does the same without a window (watch.rs), until there is a window again.

mod client;
pub mod watch;
mod wire;

pub use client::{Arrived, Client, Event, Hold, new_key};
pub use wire::{Kept, Left, dir};

use std::{
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::{AsFd, OwnedFd},
        unix::{fs::{MetadataExt, OpenOptionsExt}, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{FlockOperation, flock},
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, accept_with, bind, listen, socket_with},
    process::{Signal, kill_process, pidfd_send_signal, setsid},
};

use crate::{saved::Window, words::tr};
use wire::{Ask, FILES, SOCKET, Tell, Wire};

/// So long without anything to hold on to.
const LINGER: Duration = Duration::from_millis(1500);
/// A window that has given something away may be about to open the next one.
const MOVING: Duration = Duration::from_secs(5);
/// To start, or to let go. Longer than that and something is wrong.
const SLOW: Duration = Duration::from_secs(10);
/// A window that falls over so soon may do so because of what it has taken.
const SOON: Duration = Duration::from_secs(60);
/// How many times somebody is set to watch the same terminals.
const TRIES: u32 = 3;

struct Held {
    kept: Kept,
    files: Vec<OwnedFd>,
}

impl Held {
    /// As when a window closes.
    fn hang_up(&self) {
        let _ = pidfd_send_signal(&self.files[1], Signal::HUP);
    }

    /// What is running in it, unless it is a shell that waits.
    fn program(&self) -> Option<String> {
        let shell = self.kept.launch["shell"].as_bool().unwrap_or(false);
        let pid = rustix::termios::tcgetpgrp(&self.files[0]).map_or(self.kept.pid, |p| p.as_raw_nonzero().get());
        if shell && pid == self.kept.pid {
            return None;
        }
        fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|n| n.trim_end().to_string())
    }
}

/// A process at the other end.
struct Peer {
    id: u64,
    wire: Wire,
    /// It looks after what has been left there.
    watches: Option<u64>,
    held: Vec<Held>,
    window: Option<Window>,
    title: String,
    /// When it took over what others had left, and how many have fallen over
    /// with that.
    took: Option<(Instant, u32)>,
    gone: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Watcher {
    /// To be started then.
    None(Instant),
    Starting(Instant),
    There(u64),
    /// It has been tried.
    Never,
}

#[derive(Clone, Copy, PartialEq)]
enum Want {
    Take,
    Stop,
}

/// What a window has left.
struct Group {
    id: u64,
    held: Vec<Held>,
    window: Option<Window>,
    title: String,
    since: u64,
    /// The one that gave it away.
    from: u64,
    /// So many windows in a row have fallen over with it.
    falls: u32,
    tries: u32,
    watcher: Watcher,
    /// Who wants it, since when.
    wanted: Option<(u64, Want, Instant)>,
}

struct Keeper {
    peers: Vec<Peer>,
    groups: Vec<Group>,
    last: u64,
    /// Starts a process that looks after a group.
    start: Box<dyn FnMut(u64)>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Keeper {
    fn new_id(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    fn peer(&mut self, id: u64) -> Option<&mut Peer> {
        self.peers.iter_mut().find(|p| p.id == id && !p.gone)
    }

    fn group(&mut self, id: u64) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    fn tell(&mut self, to: u64, message: &Tell) {
        if let Some(p) = self.peer(to) {
            p.gone |= p.wire.send(message, &[]).is_err();
        }
    }

    fn hear(&mut self, from: u64, message: Ask, files: Vec<OwnedFd>) {
        match message {
            Ask::Keep(kept) => {
                if files.len() == FILES && let Some(p) = self.peer(from) {
                    p.held.retain(|h| h.kept.key != kept.key);
                    p.held.push(Held { kept, files });
                }
            }
            Ask::Layout(window, title) => {
                if let Some(p) = self.peer(from) {
                    (p.window, p.title) = (Some(window), title);
                }
            }
            Ask::End(keys) => {
                let watches = self.peer(from).and_then(|p| {
                    p.held.retain(|h| !keys.contains(&h.kept.key));
                    p.watches
                });
                if let Some(g) = watches.and_then(|w| self.group(w)) {
                    g.held.retain(|h| !keys.contains(&h.kept.key));
                }
            }
            Ask::Give(keys, window, title) => {
                let Some(p) = self.peer(from) else { return };
                let (held, left) = std::mem::take(&mut p.held).into_iter().partition(|h| keys.contains(&h.kept.key));
                p.held = left;
                let id = self.leave(from, held, Some(window), title, 0, Instant::now() + MOVING);
                self.tell(from, &Tell::Given(id));
            }
            Ask::Take(None) => {
                // Not what is on its way to somebody else, nor what may be why
                // windows fall over.
                let peers: Vec<u64> = self.peers.iter().map(|p| p.id).collect();
                let free = self.groups.iter().filter(|g| g.wanted.is_none() && g.falls < 2 && !peers.contains(&g.from));
                let last = free.max_by_key(|g| (g.since, g.id)).map(|g| g.id);
                self.want(last, from, Want::Take);
            }
            Ask::Take(Some(id)) => self.want(Some(id), from, Want::Take),
            Ask::Stop(id) => self.want(Some(id), from, Want::Stop),
            Ask::Pass { left, to } => self.want(Some(left), to, Want::Take),
            Ask::Watch(id) => {
                let found = self.group(id).filter(|g| g.wanted.is_none() && !matches!(g.watcher, Watcher::There(_)));
                let Some(g) = found else { return self.tell(from, &Tell::Nothing) };
                g.watcher = Watcher::There(from);
                let window = g.window.clone();
                if let Some(p) = self.peer(from) {
                    p.watches = Some(id);
                }
                self.hand_over(id, from);
                self.tell(from, &Tell::Taken(window.unwrap_or_default()));
            }
            Ask::Released => {
                let watched = self.peer(from).and_then(|p| p.watches.take());
                if let Some(g) = watched.and_then(|w| self.group(w)) {
                    g.watcher = Watcher::None(Instant::now());
                    let id = g.id;
                    self.answer(id);
                }
            }
            Ask::List => {
                let left = self.groups.iter().map(|g| Left {
                    id: g.id,
                    title: g.title.clone(),
                    since: g.since,
                    terminals: g.held.len(),
                    programs: g.held.iter().filter_map(Held::program).collect(),
                });
                let windows = self.peers.iter().filter(|p| p.id != from && p.window.is_some());
                let message = Tell::Groups { left: left.collect(), windows: windows.map(|p| (p.id, p.title.clone())).collect() };
                self.tell(from, &message);
            }
        }
    }

    /// Terminals without a window. Somebody is to look after them from `when`.
    fn leave(&mut self, from: u64, held: Vec<Held>, window: Option<Window>, title: String, falls: u32, when: Instant) -> u64 {
        let id = self.new_id();
        let watcher = Watcher::None(when);
        self.groups.push(Group { id, held, window, title, since: now(), from, falls, tries: 0, watcher, wanted: None });
        id
    }

    fn want(&mut self, group: Option<u64>, by: u64, want: Want) {
        let Some(g) = group.and_then(|g| self.group(g)).filter(|g| g.wanted.is_none()) else { return self.tell(by, &Tell::Nothing) };
        g.wanted = Some((by, want, Instant::now()));
        let id = g.id;
        match g.watcher {
            Watcher::There(w) => self.tell(w, &Tell::Release),
            _ => self.answer(id),
        }
    }

    /// Nobody has the terminals now: whoever wants them gets them.
    fn answer(&mut self, group: u64) {
        let Some((by, want, _)) = self.group(group).and_then(|g| g.wanted.take()) else { return };
        if self.peer(by).is_none() {
            return;
        }
        let window = self.group(group).and_then(|g| g.window.clone()).unwrap_or_default();
        if want == Want::Take {
            self.hand_over(group, by);
        }
        let Some(i) = self.groups.iter().position(|g| g.id == group) else { return };
        let g = self.groups.remove(i);
        let answer = match want {
            Want::Stop => {
                g.held.iter().for_each(Held::hang_up);
                Tell::Stopped
            }
            Want::Take => {
                if let Some(p) = self.peers.iter_mut().find(|p| p.id == by) {
                    p.held.extend(g.held);
                    p.took = Some((Instant::now(), g.falls));
                }
                Tell::Taken(window)
            }
        };
        self.tell(by, &answer);
    }

    /// The other process gets the same open files.
    fn hand_over(&mut self, group: u64, to: u64) {
        let Some(g) = self.groups.iter().find(|g| g.id == group) else { return };
        let Some(p) = self.peers.iter_mut().find(|p| p.id == to) else { return };
        for h in &g.held {
            let files: Vec<_> = h.files.iter().map(AsFd::as_fd).collect();
            if p.wire.send(&Tell::Session(h.kept.clone()), &files).is_err() {
                p.gone = true;
                return;
            }
        }
    }

    fn lost(&mut self, p: Peer) {
        let at = Instant::now();
        for g in &mut self.groups {
            if g.from == p.id && matches!(g.watcher, Watcher::None(_)) {
                g.watcher = Watcher::None(at);
            }
            if g.wanted.is_some_and(|(by, ..)| by == p.id) {
                g.wanted = None;
            }
        }
        if let Some(g) = p.watches.and_then(|w| self.group(w)) {
            // It has not let go of them. What is in the log may be too much
            // for it, and then it is better to start anew than not at all.
            g.watcher = Watcher::None(at);
            g.held.iter_mut().for_each(|h| h.kept.fresh |= g.tries > 1);
            let id = g.id;
            self.answer(id);
        }
        if !p.held.is_empty() {
            let falls = 1 + p.took.filter(|(t, _)| t.elapsed() < SOON).map_or(0, |(_, falls)| falls);
            self.leave(p.id, p.held, p.window, p.title, falls, at);
        }
    }

    /// Does what is due. How long until there is something more, if anything.
    fn look(&mut self) -> Option<Duration> {
        while let Some(i) = self.peers.iter().position(|p| p.gone) {
            let p = self.peers.remove(i);
            self.lost(p);
        }
        self.groups.retain(|g| !g.held.is_empty());
        let at = Instant::now();
        let mut next: Option<Instant> = None;
        let mut then = |t: Instant| next = Some(next.map_or(t, |n| n.min(t)));
        for g in &mut self.groups {
            if let Some((.., since)) = g.wanted {
                then(since + SLOW);
                if since + SLOW <= at && let Watcher::There(w) = g.watcher {
                    // It does not let go. When it is gone they are free.
                    let pid = self.peers.iter().find(|p| p.id == w).and_then(|p| p.wire.pid());
                    let _ = pid.map(|p| kill_process(p, Signal::KILL));
                }
            }
            match g.watcher {
                Watcher::None(when) | Watcher::Starting(when) if when > at => then(when),
                Watcher::None(_) | Watcher::Starting(_) if g.tries >= TRIES => g.watcher = Watcher::Never,
                Watcher::None(_) | Watcher::Starting(_) => {
                    g.tries += 1;
                    g.watcher = Watcher::Starting(at + SLOW);
                    then(at + SLOW);
                    (self.start)(g.id);
                }
                Watcher::There(_) | Watcher::Never => {}
            }
        }
        next.map(|t| t.saturating_duration_since(at).max(Duration::from_millis(10)))
    }
}

/// Is the keeper, until there is nothing more to keep. Ok at once: there is
/// one already.
pub fn serve(dir: &Path, start: impl FnMut(u64) + 'static) -> io::Result<()> {
    let lock = OpenOptions::new().create(true).append(true).mode(0o600).open(dir.join("lock"))?;
    if flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err() {
        return Ok(());
    }
    let path = dir.join(SOCKET);
    let _ = fs::remove_file(&path);
    let door = socket_with(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC | SocketFlags::NONBLOCK, None)?;
    bind(&door, &SocketAddrUnix::new(&path)?)?;
    listen(&door, 64)?;
    let ours = fs::metadata(&path)?.ino();
    let mut keeper = Keeper { peers: Vec::new(), groups: Vec::new(), last: 0, start: Box::new(start) };
    let mut idle: Option<Instant> = None;
    loop {
        let next = keeper.look();
        let nothing = keeper.peers.is_empty() && keeper.groups.is_empty();
        idle = nothing.then(|| idle.unwrap_or_else(Instant::now));
        if idle.is_some_and(|t| t.elapsed() >= LINGER) {
            // Whoever comes now finds nobody, and starts the next one.
            return fs::remove_file(&path);
        }
        // The user has logged out, and nobody will come back for them.
        if keeper.peers.iter().all(|p| p.watches.is_some()) && !fs::metadata(&path).is_ok_and(|m| m.ino() == ours) {
            let all = keeper.groups.iter().flat_map(|g| &g.held);
            all.for_each(Held::hang_up);
            return Ok(());
        }
        let wait = if nothing { LINGER } else { next.unwrap_or(Duration::MAX).min(Duration::from_secs(60)) };
        let wait = Timespec { tv_sec: wait.as_secs() as i64, tv_nsec: wait.subsec_nanos().into() };
        let doors = std::iter::once(PollFd::new(&door, PollFlags::IN));
        let mut fds: Vec<PollFd> = doors.chain(keeper.peers.iter().map(|p| PollFd::new(&p.wire, PollFlags::IN))).collect();
        match poll(&mut fds, Some(&wait)) {
            Err(rustix::io::Errno::INTR) => continue,
            r => r?,
        };
        let ready: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        let ids: Vec<u64> = keeper.peers.iter().zip(&ready[1..]).filter(|(_, r)| **r).map(|(p, _)| p.id).collect();
        for id in ids {
            let Some(p) = keeper.peer(id) else { continue };
            match p.wire.receive::<Ask>() {
                Ok(Some((message, files))) => keeper.hear(id, message, files),
                Ok(None) => {}
                Err(_) => p.gone = true,
            }
        }
        if ready[0] && let Ok(wire) = accept_with(&door, SocketFlags::CLOEXEC).map_err(io::Error::from).and_then(Wire::new) {
            let id = keeper.new_id();
            keeper.peers.push(Peer { id, wire, watches: None, held: Vec::new(), window: None, title: String::new(), took: None, gone: false });
        }
    }
}

/// This program, also after it has been replaced by a newer one.
pub fn program() -> PathBuf {
    let path = std::env::current_exe().unwrap_or_else(|_| "ai-terminal".into());
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(p) => p.into(),
        None => path,
    }
}

/// Starts this program without anything that ties it to this process.
fn alone(arguments: &[&str]) -> io::Result<()> {
    let mut command = Command::new(program());
    command.args(arguments).current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: only system calls.
    unsafe {
        command.pre_exec(|| {
            setsid()?;
            libc::signal(libc::SIGCHLD, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    // For a keeper, which does not care, this is over at once.
    std::thread::Builder::new().name("wait".into()).spawn(move || child.wait())?;
    Ok(())
}

/// `ai-terminal --keeper`
pub fn run() -> io::Result<()> {
    let Some(dir) = dir() else { return Err(io::ErrorKind::NotFound.into()) };
    serve(&dir, |group| drop(alone(&["--watch", &group.to_string()])))
}

/// Of the files that have come along, in the order they are sent in.
fn handles(files: Vec<OwnedFd>) -> Option<crate::session::Handles> {
    let [pty, program, a, b] = <[OwnedFd; FILES]>::try_from(files).ok()?;
    Some(crate::session::Handles { pty: pty.into(), program, log: [File::from(a), File::from(b)] })
}

/// By their keys.
pub type Terminals = HashMap<u64, (Kept, crate::session::Handles)>;

/// `ai-terminal --list`: the exit status.
pub fn list() -> i32 {
    let Some(client) = dir().and_then(|d| Client::open(&d).ok()) else { return 0 };
    client.list();
    let Event::Groups { left, .. } = client.answer() else { return 1 };
    for l in left {
        // Whatever a program has called itself: one line, and nothing that
        // the terminal acts on.
        let line = format!("{}\t{}\t{}\t{}", l.id, crate::left::ago(l.since), l.title, l.programs.join(", "));
        println!("{}", line.chars().filter(|c| *c == '\t' || !c.is_control()).collect::<String>());
    }
    0
}

/// `ai-terminal --end NUMBER`: the exit status.
pub fn end(id: u64) -> i32 {
    let found = dir().and_then(|d| Client::open(&d).ok()).is_some_and(|c| {
        c.stop(id);
        matches!(c.answer(), Event::Stopped)
    });
    if !found {
        eprintln!("ai-terminal: {}", tr("There is nothing with that number in the background."));
    }
    (!found).into()
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, thread};

    use alacritty_terminal::{grid::Dimensions, index::{Column, Point}};

    use super::*;
    use crate::{
        saved::{Place, Tab},
        session::{Session, Size},
        shell::Launch,
        theme::Theme,
    };

    fn text(s: &Session) -> String {
        let term = s.term.lock();
        term.bounds_to_string(Point::new(term.topmost_line(), Column(0)), Point::new(term.bottommost_line(), term.last_column())).trim_end().into()
    }

    fn until(what: &str, mut check: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(15);
        while !check() {
            assert!(Instant::now() < end, "never: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A keeper in a thread, whose watchers are threads as well.
    fn keeper(name: &str) -> (PathBuf, thread::JoinHandle<io::Result<()>>) {
        let dir = std::env::temp_dir().join(format!("ait-keeper-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let at = dir.clone();
        let thread = thread::spawn(move || {
            let to = at.clone();
            serve(&at, move |group| {
                let to = to.clone();
                thread::spawn(move || watch::run(&to, group, &Default::default()));
            })
        });
        (dir, thread)
    }

    fn window(dir: &Path) -> Arc<Client> {
        let mut client = None;
        until("a keeper", || {
            client = Client::open(dir).ok();
            client.is_some()
        });
        Arc::new(client.unwrap())
    }

    fn sh(script: &str) -> Session {
        let launch = Launch::command(&["sh".into(), "-c".into(), script.into()]);
        Session::start((&Default::default(), Theme::new(&Default::default())), launch, None, Size { cols: 80, rows: 24 }, (8, 16), true, |_| {}).unwrap()
    }

    fn taken(client: &Client, id: Option<u64>) -> Option<(Window, Vec<Session>)> {
        client.take(id);
        let Event::Arrived(Arrived { window, mut terminals }) = client.answer() else { return None };
        let mut keys: Vec<u64> = terminals.keys().copied().collect();
        keys.sort_unstable();
        let mut adopt = |k: u64| {
            let (kept, handles) = terminals.remove(&k).unwrap();
            Session::adopt((&Default::default(), Theme::new(&Default::default())), kept, handles, Some((8, 16)), |_| {}).unwrap().0
        };
        Some((window, keys.into_iter().map(&mut adopt).collect()))
    }

    fn groups(client: &Client) -> (Vec<Left>, Vec<(u64, String)>) {
        client.list();
        let Event::Groups { left, windows } = client.answer() else { panic!("no answer") };
        (left, windows)
    }

    #[test]
    fn goes_on_without_a_window() {
        let (dir, thread) = keeper("on");
        let a = window(&dir);
        // It asks what the terminal is when nobody has a window.
        let one = sh("echo ett; read x; printf '\\033[c\\033]11;?\\007'; stty raw -echo; dd bs=1 count=9 2>/dev/null | tr '\\033' E; echo; echo klar; sleep 60");
        let two = sh("echo tv\u{e5}; exec sleep 60");
        until("both", || text(&one).contains("ett") && text(&two).contains("två"));
        let holds = [a.keep(1, &one).unwrap(), a.keep(2, &two).unwrap()];
        let layout = Window {
            active: 0,
            tabs: vec![Tab { name: Some("min".into()), panes: Place::Pane { cwd: None, command: None, key: Some(1) }, active: 0, zoomed: false }],
        };
        a.layout(layout.clone(), "hej".into());
        let b = window(&dir);
        until("the window", || groups(&b).1.iter().any(|w| w.1 == "hej"));
        assert!(taken(&b, None).is_none());

        // The window falls over.
        one.write(&b"\r"[..]);
        holds.into_iter().for_each(Hold::let_go);
        one.release();
        two.release();
        a.close();
        until("they are left", || !groups(&b).0.is_empty());
        let left = groups(&b).0.remove(0);
        assert_eq!((&*left.title, left.terminals), ("hej", 2));
        // It has said "två", but it may be a while before it is `sleep`.
        until("sleep", || groups(&b).0[0].programs.contains(&"sleep".to_string()));
        thread::sleep(Duration::from_millis(200));
        let (window_, sessions) = taken(&b, None).unwrap();
        assert_eq!(window_, layout);
        until("the answers", || text(&sessions[0]).contains("klar"));
        assert!(text(&sessions[0]).contains("ett") && text(&sessions[0]).contains("E["), "{}", text(&sessions[0]));
        assert_eq!(text(&sessions[1]), "två");
        assert!(groups(&b).0.is_empty());

        // It is closed for real, and then there is nothing to keep.
        let pids: Vec<i32> = sessions.iter().map(Session::pid).collect();
        sessions.into_iter().for_each(drop);
        [1, 2].iter().for_each(|k| drop(b.hold(*k)));
        until("their end", || pids.iter().all(|p| fs::read_link(format!("/proc/{p}/cwd")).is_err()));
        b.close();
        thread.join().unwrap().unwrap();
        assert!(!dir.join(SOCKET).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn given_ended_and_not_taken_again_and_again() {
        let (dir, _thread) = keeper("given");
        let a = window(&dir);
        let mut s = sh("echo hej; exec sleep 60");
        until("hej", || text(&s).contains("hej"));
        a.keep(7, &s).unwrap().let_go();
        // To another window, without anybody in between.
        s.release();
        a.give(vec![7], Window::default(), "flik".into());
        let Event::Given(id) = a.answer() else { panic!("not given") };
        let b = window(&dir);
        // Not to one that has not been told of it.
        assert!(taken(&b, None).is_none());
        s = taken(&b, Some(id)).unwrap().1.remove(0);
        assert_eq!(text(&s), "hej");
        assert!(taken(&b, Some(id)).is_none());

        // Two windows in a row that fall over with it: the next one starts
        // without it, but it can still be had.
        s.release();
        b.close();
        let c = window(&dir);
        until("it is left", || !groups(&c).0.is_empty());
        s = taken(&c, None).unwrap().1.remove(0);
        s.release();
        c.close();
        until("it is left again", || !groups(&a).0.is_empty());
        assert!(taken(&a, None).is_none());
        let id = groups(&a).0[0].id;
        s = taken(&a, Some(id)).unwrap().1.remove(0);
        let pid = s.pid();
        s.release();
        a.give(vec![7], Window::default(), String::new());
        let Event::Given(id) = a.answer() else { panic!("not given") };
        a.stop(id);
        assert!(matches!(a.answer(), Event::Stopped));
        until("its end", || fs::read_link(format!("/proc/{pid}/cwd")).is_err());
        a.stop(id);
        assert!(matches!(a.answer(), Event::Nothing));
    }

    /// While a program writes, windows come and go.
    #[test]
    fn nothing_is_lost() {
        let (dir, _thread) = keeper("lost");
        let mut client = window(&dir);
        let mut s = sh("i=0; while [ $i -lt 4000 ]; do echo rad $i; i=$((i+1)); [ $((i%40)) = 0 ] && sleep .005; done; echo slut; exec sleep 60");
        client.keep(1, &s).unwrap().let_go();
        for i in 0..4 {
            thread::sleep(Duration::from_millis(30 * i));
            // As when a process ends: it reads nothing after that.
            s.release();
            client.close();
            client = window(&dir);
            until("it is left", || !groups(&client).0.is_empty());
            thread::sleep(Duration::from_millis(40));
            let id = groups(&client).0[0].id;
            s = taken(&client, Some(id)).unwrap().1.remove(0);
        }
        until("the end", || text(&s).ends_with("slut"));
        let all = text(&s);
        let rows: Vec<&str> = all.lines().collect();
        let gap = (0..rows.len()).find(|i| rows[*i] != format!("rad {i}")).unwrap();
        assert_eq!(rows.len(), 4001, "after row {gap}: {:?}", &rows[gap..(gap + 2).min(rows.len())]);
        rows[..4000].iter().enumerate().for_each(|(i, r)| assert_eq!(*r, format!("rad {i}")));
    }
}
