//! A terminal tab: a program on a PTY, and alacritty_terminal's emulation of
//! the screen it draws on. A thread per tab reads the PTY, passes the bytes
//! through stream.rs and tells the window what happened.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::fd::OwnedFd,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc::{Sender, channel},
    },
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event as TermEvent, EventListener, WindowSize},
    grid::Dimensions,
    index::{Column, Line, Point},
    sync::FairMutex,
    term::{self, ClipboardType, Osc52, Term, TermMode, cell::Flags},
    vte::ansi::{CursorShape as VteShape, CursorStyle, Rgb},
};
use polling::{Event as PollEvent, Events, PollMode, Poller};

use crate::{
    agent::question::{Finished, Place},
    blocks,
    config::{self, CursorShape},
    input,
    keeper::Kept,
    log::{self, Log, Past},
    marks::{Capture, Mark},
    pack::{Reader, Writer},
    pastes::{self, Pastes},
    pty::Pty,
    ssh::Call,
    stream::{Piece, Progress, Screen, Stream, scheme},
    shell::{self, Launch},
    theme::Theme,
    words::tr,
};

/// How much is read before the window gets a chance to draw.
pub(crate) const READ: usize = 256 * 1024;
/// A program that draws one synchronized update after the other waits for the
/// window this often, so that every now and then one is seen.
const SEEN: Duration = Duration::from_millis(30);

pub enum SessionEvent {
    /// Something new to draw.
    Wakeup,
    Title(Option<String>),
    Bell,
    ClipboardStore(ClipboardType, String),
    CommandStarted,
    CommandEnded(Finished),
    /// To a server, or back.
    Moved,
    Notify { title: Option<String>, body: String },
    Progress(Progress),
    /// The program ended. `stay`: with an error worth reading.
    Exited { stay: bool },
}

/// Bytes to carry out before the window may have a look.
const TURN: usize = 32 * 1024;

/// How long pictures may take of what is read at once (256 KiB).
const PATIENCE: Duration = Duration::from_secs(1);

type Notify = Arc<dyn Fn(SessionEvent) + Send + Sync>;

enum Msg {
    Write(Cow<'static, [u8]>),
    /// The program asks what a colour is, and how it wants to be told.
    Color(usize, Arc<dyn Fn(Rgb) -> String + Send + Sync>),
    Resize(WindowSize),
    /// The colours have changed.
    Theme,
    Quit,
    /// Another process goes on. Tells when everything is in the log.
    Release(Sender<()>),
}

struct Shared {
    queue: Mutex<Vec<Msg>>,
    poller: Arc<Poller>,
    size: Mutex<WindowSize>,
    /// A Wakeup is on its way that the window has not drawn yet.
    awake: AtomicBool,
    /// When the window last drew it.
    drawn: Mutex<Instant>,
    just_drawn: Condvar,
    /// The program asked to be told whenever the size changes.
    tell_size: AtomicBool,
    /// Or the colours (mode 2031).
    tell_theme: AtomicBool,
    /// For pastes.rs: see there.
    taken_back: AtomicU32,
    written: AtomicU64,
    light: AtomicBool,
    theme: Mutex<Theme>,
    /// Nobody will see what is left.
    closing: AtomicBool,
    /// What another process has already read is carried out once more: it has
    /// been answered, and told about.
    past: AtomicBool,
    /// For the next process, if there is to be one.
    log: Mutex<Option<Log>>,
    /// It has become long.
    full: AtomicBool,
    away: Mutex<Option<Away>>,
    /// What the user has started, if it is not private.
    running: Mutex<Option<String>>,
}

/// What the program has written and the screen does not show yet. One thread
/// reads while the other one carries out, so that neither waits for long.
#[derive(Default)]
struct Pipe {
    /// The bytes, and whether there will be no more.
    waiting: Mutex<(Vec<u8>, bool)>,
    changed: Condvar,
}

impl Pipe {
    /// Waits when there is a lot already: the program must not get ahead.
    fn put(&self, bytes: &[u8]) {
        let mut waiting = self.changed.wait_while(self.waiting.lock().unwrap(), |w| w.0.len() >= READ).unwrap();
        waiting.0.extend_from_slice(bytes);
        self.changed.notify_all();
    }

    fn close(&self) {
        self.waiting.lock().unwrap().1 = true;
        self.changed.notify_all();
    }

    /// All there is, into an empty buffer. Nothing: it took too long. False:
    /// that was all.
    fn take(&self, into: &mut Vec<u8>, timeout: Option<Duration>) -> bool {
        let nothing = |w: &mut (Vec<u8>, bool)| w.0.is_empty() && !w.1;
        let waiting = self.waiting.lock().unwrap();
        let mut waiting = match timeout {
            Some(t) => self.changed.wait_timeout_while(waiting, t, nothing).unwrap().0,
            None => self.changed.wait_while(waiting, nothing).unwrap(),
        };
        std::mem::swap(&mut waiting.0, into);
        self.changed.notify_all();
        !(into.is_empty() && waiting.1)
    }

    /// It is quiet: the buffer is not needed.
    fn rest(&self) {
        let waiting = &mut self.waiting.lock().unwrap().0;
        if waiting.is_empty() {
            *waiting = Vec::new();
        }
    }
}

impl Shared {
    fn new(size: WindowSize, theme: Theme) -> io::Result<Self> {
        Ok(Self {
            queue: Mutex::default(),
            poller: Arc::new(Poller::new()?),
            size: Mutex::new(size),
            awake: AtomicBool::new(false),
            drawn: Mutex::new(Instant::now()),
            just_drawn: Condvar::new(),
            tell_size: AtomicBool::new(false),
            tell_theme: AtomicBool::new(false),
            taken_back: AtomicU32::new(0),
            written: AtomicU64::new(0),
            light: AtomicBool::new(false),
            theme: Mutex::new(theme),
            closing: AtomicBool::new(false),
            past: AtomicBool::new(false),
            log: Mutex::default(),
            full: AtomicBool::new(false),
            away: Mutex::default(),
            running: Mutex::default(),
        })
    }

    fn send(&self, msg: Msg) {
        if self.past.load(Ordering::Relaxed) {
            return;
        }
        self.queue.lock().unwrap().push(msg);
        let _ = self.poller.notify();
    }

    /// While nothing else can happen to the terminal.
    fn event(&self, after: u64, event: log::Event) {
        self.log.lock().unwrap().iter_mut().for_each(|l| l.event(after, event));
    }
}

#[derive(Clone)]
pub struct Proxy {
    shared: Arc<Shared>,
    notify: Notify,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        if self.shared.past.load(Ordering::Relaxed) {
            return;
        }
        match event {
            TermEvent::PtyWrite(text) => self.shared.send(Msg::Write(text.into_bytes().into())),
            TermEvent::TextAreaSizeRequest(format) => {
                let size = *self.shared.size.lock().unwrap();
                self.shared.send(Msg::Write(format(size).into_bytes().into()));
            }
            TermEvent::Title(t) => (self.notify)(SessionEvent::Title(Some(t))),
            TermEvent::ResetTitle => (self.notify)(SessionEvent::Title(None)),
            TermEvent::Bell => (self.notify)(SessionEvent::Bell),
            TermEvent::ClipboardStore(_, text) if text.len() > crate::stream::MAX_COPY => {}
            TermEvent::ClipboardStore(kind, text) => (self.notify)(SessionEvent::ClipboardStore(kind, text)),
            TermEvent::ColorRequest(i, format) => self.shared.send(Msg::Color(i, format)),
            // Osc52::OnlyCopy: the clipboard is never read by programs.
            _ => {}
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

fn window_size(size: Size, cell: (u32, u32)) -> WindowSize {
    WindowSize {
        num_lines: size.rows as u16,
        num_cols: size.cols as u16,
        cell_width: cell.0 as u16,
        cell_height: cell.1 as u16,
    }
}

fn options_for(config: &config::Terminal) -> term::Config {
    let shape = match config.cursor {
        CursorShape::Block => VteShape::Block,
        CursorShape::Beam => VteShape::Beam,
        CursorShape::Underline => VteShape::Underline,
    };
    term::Config {
        scrolling_history: Screen::<Proxy>::history_for(config.scrollback),
        default_cursor_style: CursorStyle { shape, blinking: config.cursor_blink },
        kitty_keyboard: true,
        osc52: if config.clipboard_write { Osc52::OnlyCopy } else { Osc52::Disabled },
        ..Default::default()
    }
}

pub struct Session {
    pub term: Arc<FairMutex<Screen<Proxy>>>,
    pub size: Size,
    cell: (u32, u32),
    shared: Arc<Shared>,
    /// To ask which program has the terminal.
    pty: File,
    program: OwnedFd,
    child: i32,
    pub launch: Launch,
    /// The program has ended; the tab shows its last words.
    pub ended: bool,
    /// The program that has the terminal, when that was looked up, and the
    /// server if it is ssh.
    server: RefCell<Option<(i32, Instant, Option<Call>)>>,
    pastes: RefCell<Pastes>,
}

/// What a new window has to know about a terminal that goes on in it.
pub struct Before {
    pub title: Option<String>,
    pub ran: VecDeque<Finished>,
    pub running: Option<Instant>,
}

/// What another process needs to go on: the PTY, the program and the log.
pub struct Handles {
    pub pty: File,
    pub program: OwnedFd,
    pub log: [File; 2],
}

impl Session {
    /// `kept`: with a log, so that another process can go on with it.
    pub fn start(
        (config, theme): (&config::Terminal, Theme),
        mut launch: Launch,
        cwd: Option<PathBuf>,
        size: Size,
        cell: (u32, u32),
        kept: bool,
        notify: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        // xterm-256color: known everywhere, also over ssh.
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "ai-terminal"),
                   ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))];
        let window = window_size(size, cell);
        let pty = Pty::start(&launch, &env, cwd, window)?;
        // Each line as if it had been typed. A tab would be a question.
        let first = launch.first.take().map(|f| input::paste(&f.replace('\t', " "), TermMode::NONE)).filter(|f| !f.is_empty());
        let mut first = first.map(|f| [f, b"\r".to_vec()].concat());
        let shared = Arc::new(Shared::new(window, theme)?);
        // The terminal works without one.
        *shared.log.lock().unwrap() = kept.then(Log::new).and_then(Result::ok);
        let notify: Notify = Arc::new(notify);
        let proxy = Proxy { shared: shared.clone(), notify: notify.clone() };
        let screen = Screen::new(Term::new(options_for(config), &size, proxy), config.scrollback);
        let mut worker = Worker::new(screen, shared, notify, &pty, &launch);
        let early = if launch.tells() { None } else { first.take() };
        worker.first = first;
        let session = Self::with(worker, pty, launch, size, cell)?;
        early.into_iter().for_each(|f| session.write(f));
        Ok(session)
    }

    /// Goes on with a terminal that another process has let go of.
    pub fn adopt(
        (config, theme): (&config::Terminal, Theme),
        kept: Kept,
        handles: Handles,
        cell: Option<(u32, u32)>,
        notify: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> io::Result<(Self, Before)> {
        let launch: Launch = serde_json::from_value(kept.launch)?;
        let pty = Pty::adopt(handles.pty, handles.program, kept.pid)?;
        let (log, past) = Log::open(handles.log);
        let past = past.filter(|_| !kept.fresh);
        // Without a past it is an empty terminal, as large as the program thinks.
        let known = rustix::termios::tcgetwinsize(&pty.file);
        let (cols, rows, w, h) = known.map_or((80, 24, 0, 0), |s| (s.ws_col.max(2), s.ws_row.max(1), s.ws_xpixel, s.ws_ypixel));
        let size = Size { cols: cols.into(), rows: rows.into() };
        let cell = cell.unwrap_or((u32::from(w / cols).max(1), u32::from(h / rows).max(1)));
        let shared = Arc::new(Shared::new(window_size(size, cell), theme)?);
        let notify: Notify = Arc::new(notify);
        let proxy = Proxy { shared: shared.clone(), notify: notify.clone() };
        let make = |columns: usize, rows: usize, limit: usize| {
            let config = config::Terminal { scrollback: limit, ..config.clone() };
            Screen::new(Term::new(options_for(&config), &Size { cols: columns, rows }, proxy.clone()), limit)
        };
        shared.past.store(true, Ordering::Relaxed);
        let mut worker = past.and_then(|past| Worker::load(past, make, &shared, &(Arc::new(|_| {}) as Notify), &pty, &launch));
        shared.past.store(false, Ordering::Relaxed);
        shared.awake.store(false, Ordering::Relaxed);
        let size = worker.as_ref().map_or(size, |w| {
            let term = w.term.lock();
            Size { cols: term.columns(), rows: term.screen_lines() }
        });
        let mut worker = worker.take().unwrap_or_else(|| {
            let screen = make(size.cols, size.rows, config.scrollback);
            let worker = Worker::new(screen, shared.clone(), notify.clone(), &pty, &launch);
            worker.term.lock().carried = log.read();
            worker
        });
        worker.notify = notify;
        *shared.size.lock().unwrap() = window_size(size, cell);
        *shared.log.lock().unwrap() = Some(log);
        let before = Before { title: worker.stream.title().map(Into::into), ran: worker.ran.clone(), running: worker.running.as_ref().map(|r| r.since) };
        let session = Self::with(worker, pty, launch, size, cell)?;
        session.set_options(config);
        Ok((session, before))
    }

    fn with(mut worker: Worker, pty: Pty, launch: Launch, size: Size, cell: (u32, u32)) -> io::Result<Self> {
        let session = Self {
            term: worker.term.clone(),
            size,
            cell,
            shared: worker.shared.clone(),
            pty: pty.file.try_clone()?,
            program: pty.program.try_clone()?,
            child: pty.pid,
            launch,
            ended: false,
            server: RefCell::new(None),
            pastes: RefCell::default(),
        };
        // Before anything new is read.
        worker.keep(false);
        std::thread::Builder::new().name("pty".into()).spawn(move || worker.run(pty))?;
        Ok(session)
    }

    /// None: it has no log, or not any more.
    pub fn handles(&self) -> Option<Handles> {
        let log = self.shared.log.lock().unwrap();
        let [a, b] = log.as_ref()?.files();
        Some(Handles { pty: self.pty.try_clone().ok()?, program: self.program.try_clone().ok()?, log: [a.try_clone().ok()?, b.try_clone().ok()?] })
    }

    pub fn pid(&self) -> i32 {
        self.child
    }

    /// Lets go of the program without ending it. When this returns nothing
    /// here reads what it writes any more.
    pub fn release(self) {
        let (tell, done) = channel();
        self.shared.send(Msg::Release(tell));
        // An error: the thread has ended, and so it is done as well.
        let _ = done.recv_timeout(Duration::from_secs(5));
    }

    /// Away with what has been written. `all`: what is in the window too.
    pub fn clear(&self, all: bool) {
        let mut term = self.term.lock();
        term.clear(all);
        self.shared.event(term.carried, log::Event::Clear(all));
    }

    /// The settings have changed.
    pub fn set_options(&self, config: &config::Terminal) {
        self.term.lock().set_options(options_for(config), config.scrollback);
    }

    pub fn set_theme(&self, theme: Theme) {
        *self.shared.theme.lock().unwrap() = theme;
    }

    pub fn set_light(&self, light: bool) {
        if self.shared.light.swap(light, Ordering::Relaxed) != light {
            self.shared.send(Msg::Theme);
        }
    }

    pub fn write(&self, bytes: impl Into<Cow<'static, [u8]>>) {
        let bytes = bytes.into();
        if !bytes.is_empty() {
            self.shared.send(Msg::Write(bytes));
        }
    }

    pub fn resize(&mut self, size: Size, cell: (u32, u32)) {
        if (self.size, self.cell) == (size, cell) {
            return;
        }
        (self.size, self.cell) = (size, cell);
        let window = window_size(size, cell);
        *self.shared.size.lock().unwrap() = window;
        {
            let mut term = self.term.lock();
            blocks::resize(&mut term, size);
            self.shared.event(term.carried, log::Event::Resize(size.cols, size.rows, cell));
        }
        self.shared.send(Msg::Resize(window));
    }

    /// The window is about to draw: anything newer needs a new Wakeup.
    pub fn drawing(&self) {
        self.shared.awake.store(false, Ordering::Release);
    }

    /// What was new has been drawn.
    pub fn drawn(&self) {
        *self.shared.drawn.lock().unwrap() = Instant::now();
        self.shared.just_drawn.notify_all();
    }

    /// The process group that has the terminal.
    fn foreground(&self) -> i32 {
        rustix::termios::tcgetpgrp(&self.pty).map_or(self.child, |p| p.as_raw_nonzero().get())
    }

    /// The program gets what is typed a line at a time, from the kernel: every
    /// line of a paste would run at once. A program that can take a paste as
    /// one thing reads keys, so if the terminal has been told otherwise, it
    /// was by something else that printed there (a file shown with cat).
    pub fn by_line(&self) -> bool {
        rustix::termios::tcgetattr(&self.pty).is_ok_and(|t| t.local_modes.contains(rustix::termios::LocalModes::ICANON))
    }

    /// The program can take several lines without running them.
    pub fn takes_pastes(&self) -> bool {
        let now = self.look();
        now.says && !self.by_line() && !self.pastes.borrow().doubtful()
    }

    fn look(&self) -> pastes::Now {
        let term = self.term.lock();
        let now = pastes::Now {
            says: term.mode().contains(TermMode::BRACKETED_PASTE),
            taken_back: self.shared.taken_back.load(Ordering::Relaxed),
            written: self.shared.written.load(Ordering::Relaxed),
        };
        self.pastes.borrow_mut().look(&now, || {
            let end = term.grid().cursor.point;
            if end.column.0 == 0 { String::new() } else { term.bounds_to_string(Point::new(end.line, Column(0)), Point::new(end.line, end.column - 1)) }
        });
        now
    }

    /// From the user, and not an answer to the program.
    pub fn write_typed(&self, bytes: Vec<u8>) {
        let now = self.look();
        if self.by_line() {
            self.pastes.borrow_mut().by_line();
        } else {
            self.pastes.borrow_mut().typed(&now, bytes.contains(&b'\r'));
        }
        self.write(bytes);
    }

    /// The name of the program that would be stopped if the tab closed now.
    pub fn busy(&self) -> Option<String> {
        if self.ended {
            return None;
        }
        let pid = self.foreground();
        if self.launch.shell && pid == self.child {
            return None;
        }
        let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        Some(name.trim().to_string())
    }

    /// The server that ssh shows a shell on. Asked for in every picture, so
    /// it is remembered; for long only when it cannot become something else.
    pub fn server(&self) -> Option<Call> {
        if self.ended {
            return None;
        }
        let pid = self.foreground();
        let mut known = self.server.borrow_mut();
        if let Some((of, when, call)) = &*known
            && *of == pid
            && (call.is_some() || self.launch.shell && pid == self.child || when.elapsed() < Duration::from_millis(200))
        {
            return call.clone();
        }
        let call = Call::of(pid);
        *known = Some((pid, Instant::now(), call.clone()));
        call
    }

    /// How to start again what runs here now. None: only a shell.
    pub fn command(&self) -> Option<String> {
        if self.ended {
            return None;
        }
        if let Some(call) = self.server() {
            return Some(shell::line(["ssh".into()].into_iter().chain(call.again())));
        }
        if !self.launch.shell {
            return Some(shell::line([&self.launch.program].into_iter().chain(&self.launch.args)));
        }
        self.shared.running.lock().unwrap().clone()
    }

    /// Where a command would run now.
    pub fn place(&self) -> Place {
        let Some(call) = self.server() else {
            return Place { shell: self.launch.name().to_string(), cwd: self.cwd().map(|c| shell::tilde(&c)), server: None };
        };
        let server = Some(call.name().to_string());
        match &*self.shared.away.lock().unwrap() {
            Some(a) => Place { server, ..a.place() },
            None => Place { server, ..Default::default() },
        }
    }

    /// A shell on a server that tells what runs in it.
    pub fn away(&self) -> bool {
        self.server().is_some() && self.shared.away.lock().unwrap().is_some()
    }

    pub fn cwd(&self) -> Option<PathBuf> {
        cwd(self.foreground()).or_else(|| cwd(self.child))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Relaxed);
        self.shared.send(Msg::Quit);
    }
}

fn cwd(pid: i32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The shell on a server, when it tells about itself.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Away {
    pub server: String,
    pub shell: String,
    pub directory: Option<String>,
}

impl Away {
    fn place(&self) -> Place {
        Place { shell: self.shell.clone(), cwd: self.directory.clone(), server: Some(self.server.clone()) }
    }
}

struct Running {
    since: Instant,
    command: Option<String>,
    private: bool,
    full_screen: bool,
    /// It has been a shell on a server, whose last command's status ssh has.
    visited: bool,
    capture: Capture,
}

pub(crate) struct Worker {
    pub(crate) term: Arc<FairMutex<Screen<Proxy>>>,
    shared: Arc<Shared>,
    notify: Notify,
    child: i32,
    shell: bool,
    stream: Stream,
    /// The column where the command line starts.
    prompt_end: Option<Column>,
    /// To be typed at the first prompt.
    first: Option<Vec<u8>>,
    running: Option<Running>,
    /// The shell, when it is this computer's.
    name: String,
    /// The command that led to the server (ssh), while a shell there runs its own.
    outer: Option<Running>,
    /// The last commands, for the next window.
    ran: VecDeque<Finished>,
}

/// So many of them.
const RAN: usize = 5;
/// When nothing has come for so long, there is time for other things.
const QUIET: Duration = Duration::from_secs(2);
/// What has been pasted may take so long, when the window lets go.
const PASTE: Duration = Duration::from_secs(1);

impl Running {
    fn save(&self, w: &mut Writer) {
        w.number(blocks::since_1970(self.since));
        w.maybe(self.command.as_deref(), Writer::text);
        [self.private, self.full_screen, self.visited].into_iter().for_each(|f| w.flag(f));
        self.capture.save(w);
    }

    fn load(r: &mut Reader) -> Option<Self> {
        Some(Self {
            since: blocks::instant(r.number()?),
            command: r.maybe(|r| r.text().map(Into::into))?,
            private: r.flag()?,
            full_screen: r.flag()?,
            visited: r.flag()?,
            capture: Capture::load(r)?,
        })
    }
}

impl Worker {
    fn new(screen: Screen<Proxy>, shared: Arc<Shared>, notify: Notify, pty: &Pty, launch: &Launch) -> Self {
        Self {
            term: Arc::new(FairMutex::new(screen)),
            shared,
            notify,
            child: pty.pid,
            shell: launch.shell,
            stream: Stream::new(),
            prompt_end: None,
            first: None,
            running: None,
            name: launch.name().to_string(),
            outer: None,
            ran: VecDeque::new(),
        }
    }

    fn save(&self, screen: &mut Screen<Proxy>, w: &mut Writer) {
        let size = *self.shared.size.lock().unwrap();
        w.number(size.cell_width);
        w.number(size.cell_height);
        w.maybe(self.prompt_end, |w, c| w.number(c.0));
        w.maybe(self.first.as_deref(), Writer::bytes);
        w.maybe(self.running.as_ref(), |w, r| r.save(w));
        w.maybe(self.outer.as_ref(), |w, r| r.save(w));
        w.maybe(self.shared.away.lock().unwrap().as_ref(), |w, a| {
            w.text(&a.server);
            w.text(&a.shell);
            w.maybe(a.directory.as_deref(), Writer::text);
        });
        w.maybe(self.shared.running.lock().unwrap().as_deref(), Writer::text);
        w.list(self.ran.iter(), |w, f| f.save(w));
        screen.save(&self.stream, w);
    }

    /// As it was in another process, and then what has been written since.
    fn load(past: Past, make: impl FnOnce(usize, usize, usize) -> Screen<Proxy>, shared: &Arc<Shared>, notify: &Notify, pty: &Pty, launch: &Launch) -> Option<Self> {
        let r = &mut Reader(&past.snapshot);
        let text = |r: &mut Reader| r.text().map(String::from);
        let cell = (r.number()?, r.number()?);
        let prompt_end = r.maybe(|r| r.number().map(Column))?;
        let first = r.maybe(|r| r.bytes().map(Into::into))?;
        let (running, outer) = (r.maybe(Running::load)?, r.maybe(Running::load)?);
        let away = r.maybe(|r| Some(Away { server: text(r)?, shell: text(r)?, directory: r.maybe(text)? }))?;
        let command = r.maybe(text)?;
        let ran = r.list(Finished::load)?.into();
        let (mut screen, stream) = Screen::load(r, make)?;
        screen.carried = past.after;
        *shared.size.lock().unwrap() = window_size(Size { cols: screen.columns(), rows: screen.screen_lines() }, cell);
        *shared.away.lock().unwrap() = away;
        *shared.running.lock().unwrap() = command;
        let new = Self::new(screen, shared.clone(), notify.clone(), pty, launch);
        let mut worker = Self { stream, prompt_end, first, running, outer, ran, ..new };
        worker.again(past);
        worker.modes();
        Some(worker)
    }

    /// What has happened since the snapshot, in the same order.
    fn again(&mut self, mut past: Past) {
        let (mut at, end) = (past.after, past.after + past.bytes.len() as u64);
        let mut times = past.times.iter().peekable();
        loop {
            while let Some((_, event)) = past.events.pop_front_if(|(after, _)| *after <= at) {
                let mut term = self.term.lock();
                match event {
                    log::Event::Clear(all) => term.clear(all),
                    log::Event::Resize(cols, rows, cell) => {
                        let size = Size { cols, rows };
                        *self.shared.size.lock().unwrap() = window_size(size, cell);
                        blocks::resize(&mut term, size);
                    }
                }
            }
            while let Some((_, time)) = times.next_if(|(from, _)| *from <= at) {
                self.term.lock().blocks.clock = Some(blocks::instant(*time));
            }
            if at >= end {
                break;
            }
            let next = [past.events.front().map(|e| e.0), times.peek().map(|t| t.0)].into_iter().flatten().fold(end, u64::min);
            self.process(&past.bytes[(at - past.after) as usize..(next - past.after) as usize]);
            at = next;
        }
        self.term.lock().blocks.clock = None;
    }

    /// A new snapshot in the log, if it is time for that. `quiet`: nothing
    /// else is going on.
    fn keep(&mut self, quiet: bool) {
        // Nothing may happen to the terminal before the log has it.
        let term = self.term.clone();
        let mut screen = term.lock();
        {
            let mut log = self.shared.log.lock().unwrap();
            let Some(log) = log.as_mut().filter(|l| l.wants_snapshot(quiet)) else { return };
            if !self.stream.at_rest() {
                return log.too_much();
            }
        }
        let mut w = Writer::default();
        self.save(&mut screen, &mut w);
        self.shared.full.store(false, Ordering::Relaxed);
        self.shared.log.lock().unwrap().iter_mut().for_each(|l| l.snapshot(screen.carried, &w.0, quiet));
    }

    /// Carries out what comes through the pipe until it is closed.
    fn carry_out(mut self, pipe: &Pipe) -> Self {
        let mut bytes = Vec::new();
        let mut idle = true;
        loop {
            bytes.clear();
            let sync = self.stream.sync;
            let left = |t: Instant| t.saturating_duration_since(Instant::now());
            let wait = sync.map(left).or((!idle).then_some(QUIET)).or(self.stream.gives_up().map(left));
            let more = pipe.take(&mut bytes, wait);
            idle = bytes.is_empty() && sync.is_none();
            // A program that began a picture and did not end it.
            if self.stream.gives_up().is_some_and(|t| t <= Instant::now()) {
                self.stream.give_up();
            }
            if idle && more {
                bytes = Vec::new();
                pipe.rest();
                self.keep(true);
            }
            // A program that started a synchronized update and did not end it.
            if sync.is_some_and(|t| t <= Instant::now()) {
                self.stream.sync = None;
                self.term.lock().held = false;
                self.wake();
            }
            self.process(&bytes);
            if !more {
                return self;
            }
        }
    }

    /// What the other thread needs to know of the program's wishes.
    fn modes(&self) {
        self.shared.tell_size.store(self.stream.tell_size, Ordering::Relaxed);
        self.shared.tell_theme.store(self.stream.tell_theme, Ordering::Relaxed);
        self.shared.taken_back.store(self.stream.taken_back, Ordering::Relaxed);
    }

    fn run(self, mut pty: Pty) {
        let started = Instant::now();
        let (shared, notify, shell, ssh) = (self.shared.clone(), self.notify.clone(), self.shell, self.name == "ssh");
        let term = self.term.clone();
        let pipe = Arc::new(Pipe::default());
        let other_end = pipe.clone();
        let screen = std::thread::Builder::new().name("screen".into()).spawn(move || self.carry_out(&other_end));
        let Ok(screen) = screen else { return notify(SessionEvent::Exited { stay: false }) };
        // Its panic has been printed already.
        let finish = |then: &dyn Fn(&mut Worker)| {
            pipe.close();
            screen.join().iter_mut().for_each(then);
        };
        // Not by the window: it may be on its way out.
        let color = |i: usize, format: &dyn Fn(Rgb) -> String| {
            let [r, g, b, _] = shared.theme.lock().unwrap().index(i, term.lock().colors()).0;
            format(Rgb { r, g, b })
        };
        let mut unwritten: VecDeque<u8> = VecDeque::new();
        let mut writable = false;
        let mut buf = vec![0; READ / 4];
        let mut events = Events::new();
        const PTY: usize = 0;
        const PROGRAM: usize = 1;
        let poller = &shared.poller;
        // SAFETY: both are taken out below, before they are closed.
        let watched = unsafe {
            poller.add_with_mode(&pty.file, PollEvent::readable(PTY), PollMode::Level)
                .and_then(|()| poller.add_with_mode(&pty.program, PollEvent::readable(PROGRAM), PollMode::Level))
        };
        let forget = |pty: &Pty| {
            let _ = poller.delete(&pty.file);
            let _ = poller.delete(&pty.program);
        };
        if let Err(e) = watched {
            forget(&pty);
            finish(&|w| w.say(&format!("poll: {e}")));
            return notify(SessionEvent::Exited { stay: true });
        }
        let status = 'run: loop {
            events.clear();
            match poller.wait(&mut events, None) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break None,
                Ok(_) => {}
            }
            let mut messages = std::mem::take(&mut *shared.queue.lock().unwrap()).into_iter();
            while let Some(msg) = messages.next() {
                match msg {
                    Msg::Write(bytes) => unwritten.extend(bytes.iter()),
                    Msg::Color(i, format) => unwritten.extend(color(i, &*format).bytes()),
                    Msg::Resize(size) => {
                        pty.resize(size);
                        if shared.tell_size.load(Ordering::Relaxed) {
                            unwritten.extend(size_report(size).bytes());
                        }
                    }
                    Msg::Theme => {
                        if shared.tell_theme.load(Ordering::Relaxed) {
                            unwritten.extend(scheme(shared.light.load(Ordering::Relaxed)).as_bytes());
                        }
                    }
                    Msg::Quit => {
                        forget(&pty);
                        pipe.close();
                        return pty.end();
                    }
                    Msg::Release(tell) => {
                        forget(&pty);
                        // The programs get their answers, and the next one
                        // the terminal as it is now.
                        finish(&|w| w.keep(true));
                        let last = std::mem::take(&mut *shared.queue.lock().unwrap());
                        for msg in messages.chain(last) {
                            match msg {
                                Msg::Write(bytes) => unwritten.extend(bytes.iter()),
                                Msg::Color(i, format) => unwritten.extend(color(i, &*format).bytes()),
                                _ => {}
                            }
                        }
                        let end = Instant::now() + PASTE;
                        while !write(&pty, &mut unwritten) && Instant::now() < end {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        pty.release();
                        let _ = tell.send(());
                        return;
                    }
                }
            }
            write(&pty, &mut unwritten);
            if writable == unwritten.is_empty() {
                writable = !writable;
                let _ = poller.modify_with_mode(&pty.file, PollEvent::new(PTY, true, writable), PollMode::Level);
            }
            // Before reading: what the program wrote last comes along below.
            let exited = if events.iter().any(|e| e.key == PROGRAM) { pty.ended() } else { None };
            let mut gone = false;
            loop {
                // As much as there is, up to a buffer full: a read gives no
                // more than 4 KiB at a time.
                let mut n = 0;
                let more = loop {
                    match (&pty.file).read(&mut buf[n..]) {
                        Ok(0) => break false,
                        Ok(k) => {
                            n += k;
                            if n == buf.len() {
                                break true;
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => {}
                        Err(e) => {
                            // Nobody has the terminal open any more (EIO).
                            gone = e.kind() != ErrorKind::WouldBlock;
                            break false;
                        }
                    }
                };
                if let Some(log) = &mut *shared.log.lock().unwrap() {
                    log.bytes(&buf[..n]);
                    shared.full.store(log.wants_snapshot(false), Ordering::Relaxed);
                }
                shared.written.fetch_add(n as u64, Ordering::Relaxed);
                pipe.put(&buf[..n]);
                // After the exit: everything that is left. Otherwise take
                // turns with what the user types.
                if exited.is_none() || !more {
                    break;
                }
            }
            if gone && exited.is_none() {
                // The exit comes soon; until then poll would return at once.
                std::thread::sleep(Duration::from_millis(5));
            }
            if let Some(status) = exited {
                break 'run status;
            }
        };
        forget(&pty);
        // ssh ends as the shell on the server did, but for its own mistakes.
        let failed = status.is_none_or(|s| if ssh { s.code() == Some(255) } else { !s.success() });
        let stay = failed && (!shell || !pty.adopted() && started.elapsed() < Duration::from_secs(1));
        finish(&|w| if stay {
            let how = status.map(|s| format!(" ({s})")).unwrap_or_default();
            w.say(&format!("\r\n\x1b[0;2m[{}{how}. {}]\x1b[0m\x1b[?25l",
                           tr("The program ended"),
                           tr("Press Enter to close")));
        });
        notify(SessionEvent::Exited { stay });
    }

    fn say(&mut self, text: &str) {
        // Out of whatever the program was in the middle of.
        self.process(b"\x18\x1b[?2026l");
        self.process(text.as_bytes());
    }

    fn wake(&self) {
        if !self.shared.awake.swap(true, Ordering::AcqRel) {
            (self.notify)(SessionEvent::Wakeup);
        }
    }

    /// Without a PTY, for the measurements in bench.rs.
    #[cfg(test)]
    pub(crate) fn alone(size: Size) -> Self {
        let shared = Arc::new(Shared::new(window_size(size, (10, 22)), Theme::new(&Default::default())).unwrap());
        let notify: Notify = Arc::new(|_| {});
        let config = term::Config { scrolling_history: Screen::<Proxy>::history_for(10_000), ..Default::default() };
        let proxy = Proxy { shared: shared.clone(), notify: notify.clone() };
        Self {
            term: Arc::new(FairMutex::new(Screen::new(Term::new(config, &size, proxy), 10_000))),
            shared,
            notify,
            child: 0,
            shell: true,
            stream: Stream::new(),
            prompt_end: None,
            first: None,
            running: None,
            name: String::new(),
            outer: None,
            ran: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn snapshot(&mut self) -> Vec<u8> {
        let (term, mut w) = (self.term.clone(), Writer::default());
        self.save(&mut term.lock(), &mut w);
        w.0
    }

    pub(crate) fn process(&mut self, bytes: &[u8]) {
        let mut rest = bytes;
        let mut patience = PATIENCE;
        while !rest.is_empty() && !self.shared.closing.load(Ordering::Relaxed) {
            // The window waits for as long as this takes.
            let n = self.turn(&rest[..rest.len().min(TURN)]);
            if let Some(request) = self.stream.picture.take() {
                // The window goes on while this is unpacked. Small files
                // can hold large pictures, and many: not all of those.
                let started = Instant::now();
                let ready = if patience.is_zero() { request.refuse() } else { request.unpack() };
                patience = patience.saturating_sub(started.elapsed());
                let size = *self.shared.size.lock().unwrap();
                let answer = self.term.lock().picture(ready, (size.cell_width, size.cell_height));
                answer.into_iter().for_each(|a| self.shared.send(Msg::Write(a.into_bytes().into())));
            }
            rest = &rest[n..];
            if self.stream.sync.is_none() {
                self.wake();
            }
            if self.shared.full.load(Ordering::Relaxed) {
                self.keep(false);
            }
            if self.shared.past.load(Ordering::Relaxed) {
                continue;
            }
            if self.stream.done && self.shared.awake.load(Ordering::Acquire) {
                let drawn = self.shared.drawn.lock().unwrap();
                let since = drawn.elapsed();
                // Not for a tab that nobody sees.
                if since > SEEN && since < Duration::from_secs(1) {
                    drop(self.shared.just_drawn.wait_timeout(drawn, Duration::from_millis(10)));
                }
            }
        }
    }

    fn turn(&mut self, bytes: &[u8]) -> usize {
        self.stream.light = self.shared.light.load(Ordering::Relaxed);
        let mut screen = self.term.lock();
        let (running, prompt_end, first, outer) = (&mut self.running, &mut self.prompt_end, &mut self.first, &mut self.outer);
        let ran = &mut self.ran;
        let used = self.stream.feed(&mut screen, bytes, |screen, piece| match piece {
            Piece::Bytes(b) => {
                if let Some(r) = running {
                    r.capture.push(b);
                    r.full_screen |= screen.alternate();
                }
            }
            Piece::Mark(mark) => {
                let cursor = screen.grid().cursor.point;
                let line = screen.id(cursor.line);
                // Marks on the other screen say nothing about this one.
                let here = screen.counts();
                // fish does not tell where the prompt ends.
                if matches!(mark, Mark::PromptEnd) || matches!(mark, Mark::PromptStart) && self.name == "fish" {
                    first.take().into_iter().for_each(|f| self.shared.send(Msg::Write(f.into())));
                }
                match mark {
                    Mark::PromptStart if here => {
                        let oldest = screen.id(screen.topmost_line());
                        screen.blocks.prompt_starts(line, oldest);
                    }
                    Mark::PromptEnd => {
                        *prompt_end = Some(cursor.column);
                        if here {
                            screen.blocks.input_starts(line, cursor.column.0);
                        }
                    }
                    Mark::CommandStart { command, unsure } if running.is_none() => {
                        let (command, private) = match (command, unsure) {
                            (Some(c), true) => again_or_private(c, typed(&screen.term, prompt_end.take())),
                            (c, _) => {
                                let private = c.as_ref().is_some_and(|c| c.starts_with(' '));
                                (c.filter(|_| !private), private)
                            }
                        };
                        if here {
                            screen.blocks.output_starts(line);
                        }
                        self.shared.running.lock().unwrap().clone_from(&command);
                        let since = screen.blocks.clock.unwrap_or_else(Instant::now);
                        *running = Some(Running { since, command, private, full_screen: false, visited: false, capture: Capture::default() });
                        (self.notify)(SessionEvent::CommandStarted);
                    }
                    Mark::CommandEnd { status } => {
                        if let Some(r) = running.take() {
                            *self.shared.running.lock().unwrap() = None;
                            // Of ssh itself it is only this one.
                            let status = status.filter(|s| !r.visited || *s == 255);
                            if here {
                                // A last line without an end is output too.
                                screen.blocks.ends(line + u64::from(cursor.column > 0), status);
                            }
                            let finished = Finished {
                                id: 0,
                                command: r.command,
                                status,
                                output: r.capture.text(),
                                place: match &*self.shared.away.lock().unwrap() {
                                    Some(a) => a.place(),
                                    None => Place { shell: self.name.clone(), cwd: cwd(self.child).map(|d| shell::tilde(&d)), server: None },
                                },
                                full_screen: r.full_screen,
                                private: r.private,
                            };
                            if ran.len() == RAN {
                                ran.pop_front();
                            }
                            ran.push_back(finished.clone());
                            (self.notify)(SessionEvent::CommandEnded(finished));
                        }
                    }
                    Mark::Server { server, shell } => {
                        let mut away = self.shared.away.lock().unwrap();
                        if away.is_none() {
                            *outer = running.take();
                        }
                        *away = Some(Away { server, shell, directory: None });
                        (self.notify)(SessionEvent::Moved);
                    }
                    Mark::Directory(d) => {
                        if let Some(a) = &mut *self.shared.away.lock().unwrap() {
                            a.directory = Some(d);
                        }
                    }
                    Mark::Home => {
                        if self.shared.away.lock().unwrap().take().is_some() {
                            if here {
                                // `exit`, or what ran when the connection was lost.
                                screen.blocks.ends(line + u64::from(cursor.column > 0), None);
                            }
                            *running = outer.take().map(|r| Running { visited: true, capture: Capture::default(), ..r });
                            (self.notify)(SessionEvent::Moved);
                        }
                    }
                    Mark::PromptStart | Mark::CommandStart { .. } => {}
                }
            }
            Piece::Notify { title, body } => (self.notify)(SessionEvent::Notify { title, body }),
            Piece::Progress(p) => (self.notify)(SessionEvent::Progress(p)),
            Piece::Reply(text) => self.shared.send(Msg::Write(match text {
                Cow::Borrowed(t) => t.as_bytes().into(),
                Cow::Owned(t) => t.into_bytes().into(),
            })),
            Piece::TellCell => {
                let size = *self.shared.size.lock().unwrap();
                self.shared.send(Msg::Write(format!("\x1b[6;{};{}t", size.cell_height, size.cell_width).into_bytes().into()));
            }
            Piece::TellSize => {
                let size = *self.shared.size.lock().unwrap();
                self.shared.send(Msg::Write(size_report(size).into_bytes().into()));
            }
        });
        screen.held = self.stream.sync.is_some();
        screen.carried += used as u64;
        drop(screen);
        self.modes();
        used
    }
}

/// Mode 2048: the size, in rows and columns and in pixels.
/// Writes as much as the program takes now. Whether that was all.
fn write(pty: &Pty, unwritten: &mut VecDeque<u8>) -> bool {
    while !unwritten.is_empty() {
        match (&pty.file).write(unwritten.as_slices().0) {
            Ok(0) => break,
            Ok(n) => drop(unwritten.drain(..n)),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            // The program is gone; its exit is on the way.
            Err(_) => unwritten.clear(),
        }
    }
    unwritten.is_empty()
}

fn size_report(s: WindowSize) -> String {
    let (h, w) = (u32::from(s.num_lines) * u32::from(s.cell_height), u32::from(s.num_cols) * u32::from(s.cell_width));
    format!("\x1b[48;{};{};{h};{w}t", s.num_lines, s.num_cols)
}

/// The command line as it stands on the screen, when Enter has just been
/// pressed: the lines above the cursor, from where the prompt ended.
fn typed<T>(term: &Term<T>, prompt_end: Option<Column>) -> Option<String> {
    let grid = term.grid();
    let top = -(grid.history_size() as i32);
    let last = grid.cursor.point.line.0 - 1;
    let wraps = |line: i32| grid[Line(line)][grid.last_column()].flags.contains(Flags::WRAPLINE);
    let mut first = last;
    while first > top && wraps(first - 1) {
        first -= 1;
    }
    (first >= top).then(|| {
        term.bounds_to_string(
            Point::new(Line(first), prompt_end.unwrap_or(Column(0)).min(grid.last_column())),
            Point::new(Line(last), grid.last_column()),
        )
    })
}

/// bash stored no new history entry. The same command again shows on the
/// screen; anything else was kept out of the history on purpose.
fn again_or_private(previous: String, typed: Option<String>) -> (Option<String>, bool) {
    if typed.is_some_and(|t| t.trim_end() == previous.trim_end()) { (Some(previous), false) } else { (None, true) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, RecvTimeoutError};

    struct Tab {
        session: Session,
        events: Receiver<SessionEvent>,
    }

    impl Tab {
        fn new(launch: Launch) -> Self {
            let (tx, events) = channel();
            let session = Session::start(
                (&Default::default(), Theme::new(&Default::default())), launch, Some("/tmp".into()), Size { cols: 80, rows: 24 }, (8, 16), true,
                move |e| drop(tx.send(e)),
            )
            .unwrap();
            Self { session, events }
        }

        fn wait<T>(&self, what: &str, mut f: impl FnMut(SessionEvent) -> Option<T>) -> T {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                match self.events.recv_timeout(end.saturating_duration_since(Instant::now())) {
                    Ok(e) => {
                        self.session.drawing();
                        if let Some(t) = f(e) {
                            return t;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => panic!("no {what}; the screen:\n{}", self.screen()),
                    Err(e) => panic!("{what}: {e}"),
                }
            }
        }

        fn screen(&self) -> String {
            let term = self.session.term.lock();
            let last = term.grid().last_column();
            term.bounds_to_string(Point::new(Line(0), Column(0)), Point::new(Line(23), last)).trim_end().to_string()
        }

        fn run(&self, line: &str) -> Finished {
            self.session.write(format!("{line}\r").into_bytes());
            self.wait(line, |e| match e {
                SessionEvent::CommandEnded(f) => Some(f),
                _ => None,
            })
        }
    }

    /// A shell with an empty home, so that the tests do not depend on (or
    /// touch) the history and settings of whoever runs them.
    fn shell(name: &str, rc: (&str, &str)) -> Option<(Tab, PathBuf)> {
        shell_with(name, rc, None)
    }

    fn shell_with(name: &str, rc: (&str, &str), first: Option<&str>) -> Option<(Tab, PathBuf)> {
        let program = ["/usr/bin", "/bin", "/usr/local/bin"].iter().map(|d| format!("{d}/{name}")).find(|p| std::path::Path::new(p).exists())?;
        let home = std::env::temp_dir().join(format!("ait-test-{name}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let rc_path = home.join(rc.0);
        std::fs::create_dir_all(rc_path.parent().unwrap()).unwrap();
        std::fs::write(rc_path, rc.1).unwrap();
        // Other tests may write the scripts at the same time; that is the point of the rename.
        let mut launch = Launch::shell(&[program], true).with_first(first.map(Into::into));
        launch.env.extend([("HOME".into(), home.display().to_string()), ("XDG_CONFIG_HOME".into(), home.join(".config").display().to_string()),
                           ("XDG_DATA_HOME".into(), home.display().to_string()), ("HISTFILE".into(), home.join("hist").display().to_string())]);
        Some((Tab::new(launch), home))
    }

    fn command_and_status(f: &Finished) -> (Option<&str>, Option<i32>) {
        (f.command.as_deref(), f.status)
    }

    #[test]
    fn bash_tells_what_failed() {
        let rc = "HISTCONTROL=ignoreboth\nPS1='test> '\nPROMPT_COMMAND='true'\nalias hej='echo hej'\n";
        let Some((tab, home)) = shell("bash", (".bashrc", rc)) else { return };
        let f = tab.run("ls /finns-inte");
        assert_eq!(command_and_status(&f), (Some("ls /finns-inte"), Some(2)));
        assert!(f.output.contains("/finns-inte") && !f.output.contains("test>"), "{}", f.output);
        assert_eq!(f.place, Place { shell: "bash".into(), cwd: Some("/tmp".into()), server: None });
        assert!(f.failed());
        // The same again: no new history entry, but it is known all the same.
        let f = tab.run("ls /finns-inte");
        assert_eq!(command_and_status(&f), (Some("ls /finns-inte"), Some(2)));
        assert!(!f.private);
        // A leading space keeps a command out of the history, and from the agent.
        let f = tab.run(" ls /hemligt");
        assert_eq!(command_and_status(&f), (None, Some(2)));
        assert!(f.private && !f.failed());
        // The user's own settings and $? are untouched by the marks.
        assert_eq!(tab.run("hej").output, "hej");
        assert_eq!(tab.run("(exit 7)").status, Some(7));
        assert_eq!(tab.run("echo \"$?\"").output, "7");
        let f = tab.run("printf '%s;%s\\n' 'a%b' å");
        assert_eq!(command_and_status(&f), (Some("printf '%s;%s\\n' 'a%b' å"), Some(0)));
        assert_eq!(f.output, "a%b;å");
        // Longer than the window is wide, twice.
        let long = format!("false {}", "x".repeat(150));
        assert_eq!(tab.run(&long).command.as_deref(), Some(&long[..]));
        assert_eq!(tab.run(&long).command.as_deref(), Some(&long[..]));
        assert!(tab.session.busy().is_none());
        drop(tab);
        // Not always possible: the shell may be writing its history there.
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn what_is_typed_first() {
        // dash has no marks: it is typed before there is a prompt.
        for (name, rc) in [("bash", ".bashrc"), ("zsh", ".zshrc"), ("fish", ".config/fish/config.fish"), ("dash", ".x")] {
            let command = "echo one\necho \t'tw\x1b[Ao' && sleep 60";
            let Some((tab, home)) = shell_with(name, (rc, ""), Some(command)) else { continue };
            assert_eq!(tab.session.launch.first, None, "{name}: not once more when it is opened again");
            let end = Instant::now() + Duration::from_secs(9);
            let busy = || tab.session.busy().as_deref() == Some("sleep");
            while !(busy() && (name == "dash" || tab.session.command().is_some_and(|c| c.contains("sleep")))) {
                assert!(Instant::now() < end, "{name}:\n{}", tab.screen());
                std::thread::sleep(Duration::from_millis(20));
            }
            // What is running, as it was typed. Not when nobody has told.
            let runs = tab.session.command();
            assert_eq!(runs.as_deref(), (name != "dash").then_some("echo  'tw[Ao' && sleep 60"), "{name}");
            assert_eq!(tab.screen().matches("sleep 60").count(), 1, "{name}:\n{}", tab.screen());
            assert!(tab.screen().matches("one").count() == 2 && tab.screen().matches("tw[Ao").count() == 2, "{name}:\n{}", tab.screen());
            if name != "dash" {
                tab.session.write(&b"\x03"[..]);
                while tab.session.command().is_some() {
                    assert!(Instant::now() < end, "{name}: it has ended");
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            drop(tab);
            let _ = std::fs::remove_dir_all(home);
        }
    }

    /// Everything but ssh itself: the command that it takes to the server,
    /// in the hands of the shell there.
    #[test]
    fn a_shell_on_a_server_tells_too() {
        for (name, rc) in [("bash", ".bash_profile"), ("zsh", ".zshrc"), ("fish", ".config/fish/config.fish")] {
            let rc_text = if name == "fish" { "set -g fish_greeting\nfunction hej; echo hej; end\n" } else { "PS1='there> '\nhej() { echo hej; }\n" };
            let Some((there, home_there)) = shell(name, (rc, rc_text)) else { continue };
            drop(there);
            let Some((_, home)) = shell("bash", (".bashrc", "PS1='here> '\n")) else { return };
            let program = ["/usr/bin", "/bin"].iter().map(|d| format!("{d}/{name}")).find(|p| std::path::Path::new(p).exists()).unwrap();
            let there = crate::ssh::command("felix@web1", Some("/usr"));
            let script = format!(
                "#!/bin/sh\ncat > '{0}/command' <<'END'\n{there}\nEND\nexec env -u AIT_SSH -u ZDOTDIR HOME='{0}' XDG_CONFIG_HOME='{0}/.config' SHELL={program} TMPDIR='{0}' sh -c \"$(cat '{0}/command')\"\n",
                home_there.display()
            );
            let ours = home.join("ait");
            std::fs::write(&ours, script).unwrap();
            std::fs::set_permissions(&ours, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            std::fs::create_dir_all(home.join("bin")).unwrap();
            std::fs::copy("/bin/true", home.join("bin/ssh")).unwrap();
            let mut launch = Launch::shell(&["/bin/bash".into()], true);
            launch.env.extend([
                ("HOME".into(), home.display().to_string()),
                ("AIT_SSH".into(), ours.display().to_string()),
                ("PATH".into(), format!("{}:/usr/bin:/bin", home.join("bin").display())),
            ]);
            let tab = Tab::new(launch);
            tab.session.write(&b"ssh felix@web1\r"[..]);
            tab.wait("shell there", |e| matches!(e, SessionEvent::Moved).then_some(()));
            let f = tab.run("ls /finns-inte");
            assert_eq!(command_and_status(&f), (Some("ls /finns-inte"), Some(2)), "{name}");
            assert!(f.output.contains("/finns-inte") && f.failed(), "{name}: {}", f.output);
            assert_eq!(f.place, Place { shell: name.into(), cwd: Some("/usr".into()), server: Some("felix@web1".into()) });
            assert_eq!(tab.run("hej").output.lines().last(), Some("hej"), "{name}");
            tab.run("cd '/tmp'");
            assert_eq!(tab.run("true").place.cwd.as_deref(), Some("/tmp"), "{name}");
            // Nothing is left there.
            let left: Vec<_> = std::fs::read_dir(&home_there).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).filter(|n| n.starts_with("tmp")).collect();
            assert!(left.is_empty(), "{name}: {left:?}");
            // The status of the last command there is not ssh's.
            tab.session.write(&b"false\r"[..]);
            tab.wait("false", |e| matches!(e, SessionEvent::CommandEnded(_)).then_some(()));
            tab.session.write(&b"exit 3\r"[..]);
            // fish tells that `exit` has ended too.
            let f = tab.wait("end of ssh", |e| match e {
                SessionEvent::CommandEnded(f) if f.place.server.is_none() => Some(f),
                _ => None,
            });
            assert_eq!((command_and_status(&f), f.place.server.as_deref()), ((Some("ssh felix@web1"), None), None), "{name}");
            assert!(!f.output.contains("finns-inte"), "{name}: {}", f.output);
            assert_eq!(command_and_status(&tab.run("(exit 7)")), (Some("(exit 7)"), Some(7)), "{name}");
            drop(tab);
            let _ = std::fs::remove_dir_all(home);
            let _ = std::fs::remove_dir_all(home_there);
        }
    }

    /// In the order they were asked, and by nobody else than the session.
    #[test]
    fn questions_are_answered() {
        let ask = "stty raw -echo; printf '\\033]12;#010203\\007\\033]12;?\\007\\033[c\\033]11;?\\007'; dd bs=1 count=50 2>/dev/null | tr '\\033\\007' 'E.'; exec sleep 60";
        let tab = Tab::new(Launch::command(&["sh".into(), "-c".into(), ask.into()]));
        let end = Instant::now() + Duration::from_secs(15);
        let right = |s: &str| s.contains("E]12;rgb:0101/0202/0303.E[?") && s.contains("cE]11;rgb:");
        while !right(&tab.screen()) {
            assert!(Instant::now() < end, "{}", tab.screen());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn zsh_tells_what_failed() {
        let Some((tab, home)) = shell("zsh", (".zshrc", "PS1='test> '\nsetopt hist_ignore_space\nhej() { echo hej }\n")) else { return };
        let f = tab.run("ls /finns-inte");
        assert_eq!(command_and_status(&f), (Some("ls /finns-inte"), Some(2)));
        assert!(f.output.contains("/finns-inte"));
        assert!(tab.run(" ls /hemligt").private);
        assert_eq!(tab.run("hej").output.lines().last(), Some("hej"));
        assert_eq!(tab.run("echo \"${ZDOTDIR-tom}\"").output.lines().last(), Some("tom"));
        drop(tab);
        // Not always possible: the shell may be writing its history there.
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn fish_tells_what_failed() {
        let Some((tab, home)) = shell("fish", (".config/fish/config.fish", "function fish_greeting; end\nfunction hej; echo hej; end\n")) else { return };
        let f = tab.run("ls /finns-inte");
        assert_eq!(command_and_status(&f), (Some("ls /finns-inte"), Some(2)));
        assert!(f.output.contains("/finns-inte"));
        assert!(tab.run("hej").output.contains("hej"));
        drop(tab);
        // Not always possible: the shell may be writing its history there.
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn programs_are_told_of_a_new_theme() {
        let Some((tab, home)) = shell("bash", (".bashrc", "PS1='test> '\n")) else { return };
        // Asks, and then waits for the change.
        tab.session.write(&b"stty -echo; read -rs -t 9 -d n -p $'\\e[?996n\\e[?2031h' a; echo klar; read -rs -t 9 -d n b; echo \"${a:3} ${b:3}\"; stty echo\r"[..]);
        let mut turned = false;
        let f = tab.wait("end", |e| {
            if !turned && tab.screen().lines().any(|l| l == "klar") {
                turned = true;
                tab.session.set_light(true);
            }
            match e { SessionEvent::CommandEnded(f) => Some(f), _ => None }
        });
        assert_eq!(f.output.lines().last(), Some("997;1 997;2"));
        drop(tab);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_running_program_is_noticed() {
        let Some((tab, home)) = shell("bash", (".bashrc", "PS1='test> '\n")) else { return };
        tab.session.write(&b"sleep 30\r"[..]);
        tab.wait("start", |e| matches!(e, SessionEvent::CommandStarted).then_some(()));
        let end = Instant::now() + Duration::from_secs(5);
        while tab.session.busy().as_deref() != Some("sleep") {
            assert!(Instant::now() < end, "{:?}", tab.session.busy());
            std::thread::sleep(Duration::from_millis(10));
        }
        tab.session.write(&b"\x03"[..]);
        let f = tab.wait("end", |e| match e { SessionEvent::CommandEnded(f) => Some(f), _ => None });
        assert_eq!(f.status, Some(130));
        assert!(!f.failed());
        drop(tab);
        // Not always possible: the shell may be writing its history there.
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_program_that_fails_stays_to_be_read() {
        let argv = ["sh", "-c", "echo 'sista ordet'; exit 3"].map(String::from);
        let tab = Tab::new(Launch::command(&argv));
        let stay = tab.wait("exit", |e| match e { SessionEvent::Exited { stay } => Some(stay), _ => None });
        assert!(stay);
        assert!(tab.screen().contains("sista ordet") && tab.screen().contains('3'), "{}", tab.screen());

        let tab = Tab::new(Launch::command(&["true".to_string()]));
        assert!(!tab.wait("exit", |e| match e { SessionEvent::Exited { stay } => Some(stay), _ => None }));
    }

    #[test]
    fn lots_of_output_arrives_whole() {
        let tab = Tab::new(Launch::command(&["seq", "1", "200000"].map(String::from)));
        tab.wait("exit", |e| matches!(e, SessionEvent::Exited { .. }).then_some(()));
        assert!(tab.screen().ends_with("199999\n200000"), "{}", tab.screen());
    }

    /// In a terminal of its own, as on a server or in a container: the kernel
    /// here does not tell how the shell there reads.
    #[test]
    fn who_takes_pastes_elsewhere() {
        let on = "printf '\\033[?2004h'";
        for (shell, lines, takes) in [
            ("bash --norc -i", &["true"][..], true),
            ("bash --norc -i", &["read x", "yes"], true),
            ("bash --norc -i", &["dash -i", on], false),
            ("bash --norc -i", &["dash -i", on, "exit", "true"], true),
            ("dash -i", &["true"], false),
            ("dash -i", &[on], false),
            ("dash -i", &[on, "true"], false),
            ("dash -i", &["bash --norc -i", "true"], true),
        ] {
            let there = |name: &str| std::process::Command::new(name).arg("-c").arg("true").output().is_ok();
            if !["bash", "dash", "python3"].into_iter().all(there) {
                return;
            }
            let relay = ["python3", "-c", "import pty, sys; pty.spawn(sys.argv[1:])"];
            let mut launch = Launch::command(&relay.into_iter().chain(shell.split(' ')).map(String::from).collect::<Vec<_>>());
            launch.env.extend([("PS1", "here> "), ("INPUTRC", "/dev/null"), ("ENV", "")].map(|(k, v)| (k.into(), v.into())));
            let tab = Tab::new(launch);
            let wait = || std::thread::sleep(Duration::from_millis(400));
            wait();
            for line in lines {
                // Its echo comes first, as when somebody types.
                tab.session.write_typed(line.as_bytes().into());
                wait();
                tab.session.write_typed(b"\r".into());
                wait();
            }
            assert_eq!(tab.session.takes_pastes(), takes, "{shell} {lines:?}:\n{}", tab.screen());
        }
    }

    #[test]
    fn programs_get_answers_and_the_size() {
        let mut tab = Tab::new(Launch::command(&["sh", "-c", "read x; stty size; printf '\\033[6n'; read -r y; exit 1"].map(String::from)));
        tab.session.resize(Size { cols: 100, rows: 24 }, (8, 16));
        tab.session.write(&b"\r"[..]);
        std::thread::sleep(Duration::from_millis(200));
        tab.session.write(&b"\r"[..]);
        tab.wait("exit", |e| matches!(e, SessionEvent::Exited { .. }).then_some(()));
        assert!(tab.screen().contains("24 100"), "{}", tab.screen());
        assert!(tab.screen().contains("^[[3;1R"), "{}", tab.screen());
    }

    impl Tab {
        /// The window lets go, and another one goes on.
        fn handed_over(self) -> (Self, Before) {
            let handles = self.session.handles().unwrap();
            let launch = serde_json::to_value(&self.session.launch).unwrap();
            let kept = Kept { key: 1, pid: self.session.pid(), launch, fresh: false };
            self.session.release();
            let (tx, events) = channel();
            let (session, before) = Session::adopt((&Default::default(), Theme::new(&Default::default())), kept, handles, Some((8, 16)), move |e| drop(tx.send(e))).unwrap();
            (Self { session, events }, before)
        }

        fn until(&self, text: &str) {
            self.wait(text, |_| self.screen().contains(text).then_some(()));
        }
    }

    #[test]
    fn another_window_goes_on() {
        let Some((tab, home)) = shell("bash", (".bashrc", "PS1='test> '\n")) else { return };
        tab.run("X=kvar; cd /usr; printf '\\e]2;hej\\a'; echo f\u{f6}rst; false");
        tab.session.write(&b"read -p 'va''d? ' svar; echo \"$svar $X\"\r"[..]);
        // Not what was typed.
        tab.until("vad?");
        let shown = tab.screen();
        let (tab, before) = tab.handed_over();
        assert_eq!(tab.screen(), shown);
        assert_eq!(before.title.as_deref(), Some("hej"));
        assert!(before.running.is_some());
        let last = before.ran.back().unwrap();
        assert_eq!((last.status, &*last.output), (Some(1), "f\u{f6}rst"));
        assert_eq!(tab.session.place().cwd.as_deref(), Some("/usr"));
        // The command that was running ends in the new one, and is whole there.
        tab.session.write(&b"ja\r"[..]);
        let f = tab.wait("the end", |e| if let SessionEvent::CommandEnded(f) = e { Some(f) } else { None });
        assert!(f.command.unwrap().starts_with("read -p"));
        assert!(f.output.contains("vad?") && f.output.ends_with("ja kvar"), "{}", f.output);
        // Once more, with another size, and the shell is told.
        let (mut tab, before) = tab.handed_over();
        assert!(before.running.is_none());
        tab.session.resize(Size { cols: 61, rows: 24 }, (8, 16));
        assert_eq!(tab.run("stty size").output, "24 61");
        // It ends for real when a window closes.
        let pid = tab.session.pid();
        drop(tab);
        let end = Instant::now() + Duration::from_secs(10);
        while std::path::Path::new(&format!("/proc/{pid}/cwd")).read_link().is_ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(std::path::Path::new(&format!("/proc/{pid}/cwd")).read_link().is_err());
        let _ = std::fs::remove_dir_all(home);
    }

    /// Everything that comes while nobody has it, and all of it once.
    #[test]
    fn nothing_is_lost_in_between() {
        let launch = Launch::command(&["sh".into(), "-c".into(), "i=0; while [ $i -lt 30000 ]; do echo rad $i; i=$((i+1)); done; echo slut; read x".into()]);
        let mut tab = Tab::new(launch);
        for _ in 0..5 {
            std::thread::sleep(Duration::from_millis(15));
            tab = tab.handed_over().0;
        }
        tab.until("slut");
        let term = tab.session.term.lock();
        let text = term.bounds_to_string(Point::new(term.topmost_line(), Column(0)), Point::new(term.bottommost_line(), term.last_column()));
        let rows: Vec<&str> = text.trim_end().lines().collect();
        let first: usize = rows[0].trim_start_matches("rad ").parse().unwrap();
        assert!(rows.len() > 5000);
        for (i, row) in rows[..rows.len() - 1].iter().enumerate() {
            assert_eq!(row.trim_end(), format!("rad {}", first + i));
        }
        assert_eq!(rows.last().unwrap().trim_end(), "slut");
    }

    /// Whenever the process ends, the next one gets to the same terminal.
    #[test]
    fn from_the_log_alone() {
        use crate::stream::tests::anything;
        let pty = || {
            let null = || File::options().read(true).write(true).open("/dev/null").unwrap();
            Pty::adopt(null(), null().into(), 0)
        };
        let Ok(pty) = pty() else { return };
        crate::chance::rounds(150, |mut dice| {
            let mut worker = Worker::alone(Size { cols: 2 + dice.roll(30), rows: 1 + dice.roll(8) });
            *worker.shared.log.lock().unwrap() = Some(Log::new().unwrap());
            worker.keep(false);
            for _ in 0..dice.roll(12) {
                let bytes: Vec<u8> = (0..dice.roll(60)).flat_map(|_| anything(&mut dice)).collect();
                let log = |w: &Worker, f: &mut dyn FnMut(&mut Log)| f(w.shared.log.lock().unwrap().as_mut().unwrap());
                log(&worker, &mut |l| l.bytes(&bytes));
                worker.process(&bytes);
                match dice.roll(6) {
                    0 => {
                        let size = Size { cols: 2 + dice.roll(30), rows: 1 + dice.roll(8) };
                        *worker.shared.size.lock().unwrap() = window_size(size, (10, 22));
                        let mut term = worker.term.lock();
                        blocks::resize(&mut term, size);
                        worker.shared.event(term.carried, log::Event::Resize(size.cols, size.rows, (10, 22)));
                    }
                    1 => {
                        let mut term = worker.term.lock();
                        term.clear(true);
                        worker.shared.event(term.carried, log::Event::Clear(true));
                    }
                    2 if worker.stream.at_rest() => {
                        let term = worker.term.clone();
                        let (mut term, mut w) = (term.lock(), Writer::default());
                        worker.save(&mut term, &mut w);
                        log(&worker, &mut |l| l.snapshot(term.carried, &w.0, dice.roll(2) == 0));
                    }
                    _ => {}
                }
            }
            let files = worker.shared.log.lock().unwrap().as_ref().unwrap().files().each_ref().map(|f| f.try_clone().unwrap());
            let past = Log::open(files).1.unwrap();
            let shared = Arc::new(Shared::new(window_size(Size { cols: 80, rows: 24 }, (10, 22)), Theme::new(&Default::default())).unwrap());
            shared.past.store(true, Ordering::Relaxed);
            let notify: Notify = Arc::new(|_| {});
            let proxy = Proxy { shared: shared.clone(), notify: notify.clone() };
            let make = |columns: usize, rows: usize, limit: usize| {
                let config = term::Config { scrolling_history: Screen::<Proxy>::history_for(limit), ..Default::default() };
                Screen::new(Term::new(config, &Size { cols: columns, rows }, proxy.clone()), limit)
            };
            let launch = Launch::command(&["sh".into()]);
            let other = Worker::load(past, make, &shared, &notify, &pty, &launch).expect("not what was saved");
            let (a, b) = (worker.term.lock(), other.term.lock());
            assert_eq!(format!("{:?}", a.grid().display_iter().collect::<Vec<_>>()), format!("{:?}", b.grid().display_iter().collect::<Vec<_>>()));
            assert_eq!((a.first(), a.grid().cursor.point, a.mode(), a.margins), (b.first(), b.grid().cursor.point, b.mode(), b.margins));
            assert_eq!((worker.stream.title(), worker.running.is_some(), worker.ran.len()), (other.stream.title(), other.running.is_some(), other.ran.len()));
            assert_eq!(worker.shared.size.lock().unwrap().num_cols, shared.size.lock().unwrap().num_cols);
        });
    }
}
