//! A terminal tab: a program on a PTY, and alacritty_terminal's emulation of
//! the screen it draws on. A thread per tab reads the PTY, passes the bytes
//! through stream.rs and tells the window what happened.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::{Event as TermEvent, EventListener, OnResize, WindowSize},
    grid::Dimensions,
    index::{Column, Line, Point},
    sync::FairMutex,
    term::{self, ClipboardType, Osc52, Term, TermMode, cell::Flags},
    tty::{self, ChildEvent, EventedPty, EventedReadWrite},
    vte::ansi::{CursorShape as VteShape, CursorStyle, Rgb},
};
use polling::{Event as PollEvent, Events, PollMode, Poller};

use crate::{
    agent::question::{Finished, Place},
    blocks,
    config::{self, CursorShape},
    input,
    marks::{Capture, Mark},
    ssh::Call,
    stream::{Piece, Progress, Screen, Stream, scheme},
    shell::{self, Launch},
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
    ColorRequest(usize, Arc<dyn Fn(Rgb) -> String + Send + Sync>),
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
    Resize(WindowSize),
    /// The colours have changed.
    Theme,
    Quit,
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
    light: AtomicBool,
    /// Nobody will see what is left.
    closing: AtomicBool,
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
}

impl Shared {
    fn new(size: WindowSize) -> io::Result<Self> {
        Ok(Self {
            queue: Mutex::default(),
            poller: Arc::new(Poller::new()?),
            size: Mutex::new(size),
            awake: AtomicBool::new(false),
            drawn: Mutex::new(Instant::now()),
            just_drawn: Condvar::new(),
            tell_size: AtomicBool::new(false),
            tell_theme: AtomicBool::new(false),
            light: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            away: Mutex::default(),
            running: Mutex::default(),
        })
    }

    fn send(&self, msg: Msg) {
        self.queue.lock().unwrap().push(msg);
        let _ = self.poller.notify();
    }
}

#[derive(Clone)]
pub struct Proxy {
    shared: Arc<Shared>,
    notify: Notify,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => self.shared.send(Msg::Write(text.into_bytes().into())),
            TermEvent::TextAreaSizeRequest(format) => {
                let size = *self.shared.size.lock().unwrap();
                self.shared.send(Msg::Write(format(size).into_bytes().into()));
            }
            TermEvent::Title(t) => (self.notify)(SessionEvent::Title(Some(t))),
            TermEvent::ResetTitle => (self.notify)(SessionEvent::Title(None)),
            TermEvent::Bell => (self.notify)(SessionEvent::Bell),
            TermEvent::ClipboardStore(kind, text) => (self.notify)(SessionEvent::ClipboardStore(kind, text)),
            TermEvent::ColorRequest(i, format) => (self.notify)(SessionEvent::ColorRequest(i, format)),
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
    /// The PTY's other end, to ask which program has the terminal.
    pty: File,
    child: i32,
    pub launch: Launch,
    /// The program has ended; the tab shows its last words.
    pub ended: bool,
    /// The program that has the terminal, when that was looked up, and the
    /// server if it is ssh.
    server: RefCell<Option<(i32, Instant, Option<Call>)>>,
}

impl Session {
    pub fn start(
        config: &config::Terminal,
        mut launch: Launch,
        cwd: Option<PathBuf>,
        size: Size,
        cell: (u32, u32),
        notify: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> io::Result<Self> {
        // xterm-256color: known everywhere, also over ssh.
        let env = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor"), ("TERM_PROGRAM", "ai-terminal"),
                   ("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))]
            .map(|(k, v)| (k.to_string(), v.to_string()));
        let options = tty::Options {
            shell: Some(tty::Shell::new(launch.program.clone(), launch.args.clone())),
            working_directory: cwd.filter(|d| d.is_dir()).or_else(|| std::env::var_os("HOME").map(PathBuf::from)),
            drain_on_exit: true,
            env: env.into_iter().chain(launch.env.iter().cloned()).collect(),
        };
        let window = window_size(size, cell);
        let pty = tty::new(&options, window, 0)?;
        let shared = Arc::new(Shared::new(window)?);
        let notify: Notify = Arc::new(notify);
        let proxy = Proxy { shared: shared.clone(), notify: notify.clone() };
        let term = Arc::new(FairMutex::new(Screen::new(Term::new(options_for(config), &size, proxy), config.scrollback)));
        // Each line as if it had been typed. A tab would be a question.
        let first = launch.first.take().map(|f| input::paste(&f.replace('\t', " "), TermMode::NONE)).filter(|f| !f.is_empty());
        let mut first = first.map(|f| [f, b"\r".to_vec()].concat());
        let session = Self {
            term: term.clone(),
            size,
            cell,
            shared: shared.clone(),
            pty: pty.file().try_clone()?,
            child: pty.child().id() as i32,
            launch: launch.clone(),
            ended: false,
            server: RefCell::new(None),
        };
        if !launch.tells() {
            first.take().into_iter().for_each(|f| session.write(f));
        }
        let worker = Worker {
            term,
            shared,
            notify,
            child: session.child,
            shell: launch.shell,
            stream: Stream::new(),
            prompt_end: None,
            first,
            running: None,
            name: launch.name().to_string(),
            outer: None,
        };
        std::thread::Builder::new().name("pty".into()).spawn(move || worker.run(pty))?;
        Ok(session)
    }

    /// The settings have changed.
    pub fn set_options(&self, config: &config::Terminal) {
        self.term.lock().set_options(options_for(config), config.scrollback);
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
        blocks::resize(&mut self.term.lock(), size);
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
}

impl Worker {
    /// Carries out what comes through the pipe until it is closed.
    fn carry_out(mut self, pipe: &Pipe) -> Self {
        let mut bytes = Vec::with_capacity(READ);
        loop {
            bytes.clear();
            let sync = self.stream.sync;
            let more = pipe.take(&mut bytes, sync.map(|t| t.saturating_duration_since(Instant::now())));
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

    fn run(self, mut pty: tty::Pty) {
        let started = Instant::now();
        let (shared, notify, shell, ssh) = (self.shared.clone(), self.notify.clone(), self.shell, self.name == "ssh");
        let pipe = Arc::new(Pipe::default());
        let other_end = pipe.clone();
        let screen = std::thread::Builder::new().name("screen".into()).spawn(move || self.carry_out(&other_end));
        let Ok(screen) = screen else { return notify(SessionEvent::Exited { stay: false }) };
        let finish = |text: Option<String>| {
            pipe.close();
            // Its panic has been printed already.
            let Ok(mut worker) = screen.join() else { return };
            if let Some(text) = text {
                worker.say(&text);
            }
        };
        let mut unwritten: VecDeque<u8> = VecDeque::new();
        let mut writable = false;
        let mut buf = vec![0; READ];
        let mut events = Events::new();
        // SAFETY: the PTY is deregistered below, before it is dropped.
        if let Err(e) = unsafe { pty.register(&shared.poller, PollEvent::readable(0), PollMode::Level) } {
            finish(Some(format!("poll: {e}")));
            return notify(SessionEvent::Exited { stay: true });
        }
        let status = 'run: loop {
            events.clear();
            match shared.poller.wait(&mut events, None) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => break None,
                Ok(_) => {}
            }
            for msg in std::mem::take(&mut *shared.queue.lock().unwrap()) {
                match msg {
                    Msg::Write(bytes) => unwritten.extend(bytes.iter()),
                    Msg::Resize(size) => {
                        pty.on_resize(size);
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
                        let _ = pty.deregister(&shared.poller);
                        return pipe.close();
                    }
                }
            }
            while !unwritten.is_empty() {
                match pty.writer().write(unwritten.as_slices().0) {
                    Ok(0) => break,
                    Ok(n) => drop(unwritten.drain(..n)),
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    // The program is gone; its exit is on the way.
                    Err(_) => unwritten.clear(),
                }
            }
            if writable == unwritten.is_empty() {
                writable = !writable;
                let _ = pty.reregister(&shared.poller, PollEvent::new(0, true, writable), PollMode::Level);
            }
            // Before reading: what the program wrote last comes along below.
            let exited = pty.next_child_event().map(|ChildEvent::Exited(status)| status);
            let mut gone = false;
            loop {
                // As much as there is, up to a buffer full: a read gives no
                // more than 4 KiB at a time.
                let mut n = 0;
                let more = loop {
                    match pty.reader().read(&mut buf[n..]) {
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
        let _ = pty.deregister(&shared.poller);
        // ssh ends as the shell on the server did, but for its own mistakes.
        let failed = status.is_none_or(|s| if ssh { s.code() == Some(255) } else { !s.success() });
        let stay = failed && (!shell || started.elapsed() < Duration::from_secs(1));
        finish(stay.then(|| {
            let how = status.map(|s| s.to_string()).unwrap_or_default();
            format!("\r\n\x1b[0;2m[{} ({how}). {}]\x1b[0m\x1b[?25l",
                    tr("The program ended"),
                    tr("Press Enter to close"))
        }));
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
        let shared = Arc::new(Shared::new(window_size(size, (10, 22))).unwrap());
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
        }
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
                        *running = Some(Running { command, private, full_screen: false, visited: false, capture: Capture::default() });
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
                            (self.notify)(SessionEvent::CommandEnded(Finished {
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
                            }));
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
        self.shared.tell_size.store(self.stream.tell_size, Ordering::Relaxed);
        self.shared.tell_theme.store(self.stream.tell_theme, Ordering::Relaxed);
        used
    }
}

/// Mode 2048: the size, in rows and columns and in pixels.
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
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};

    struct Tab {
        session: Session,
        events: Receiver<SessionEvent>,
    }

    impl Tab {
        fn new(launch: Launch) -> Self {
            let (tx, events) = channel();
            let session = Session::start(
                &Default::default(), launch, Some("/tmp".into()), Size { cols: 80, rows: 24 }, (8, 16),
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
}
