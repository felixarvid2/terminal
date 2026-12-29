//! The window: tabs, keys, the mouse, and what each button does. How it all
//! looks is in frame.rs.

use std::{
    os::unix::{ffi::OsStringExt, process::CommandExt},
    path::PathBuf,
    process::Stdio,
    sync::{Arc, mpsc::{Receiver, channel}},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, search::Match, viewport_to_point},
};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, StartCause, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy},
    keyboard::{Key, ModifiersState, NamedKey},
    platform::{
        modifier_supplement::KeyEventExtModifierSupplement,
        startup_notify::{self, EventLoopExtStartupNotify, WindowAttributesExtStartupNotify},
        wayland::WindowAttributesExtWayland,
    },
    window::{CursorIcon, Fullscreen, ResizeDirection, UserAttentionType, Window, WindowId},
};

use crate::{
    access::Reader,
    agent::{
        Agent,
        acp,
        answer,
        question::{self, Place, Question},
    },
    blocks,
    clipboard::Clipboard,
    config::{self, Config},
    copy_mode::CopyMode,
    desktop::KeepCompose,
    drops,
    field::{Did, Field},
    fonts::Installed,
    gfx::{self, Drawn, Painter, Rect, Scene},
    hints::Hints,
    input::{self, KeyPress, MouseKind},
    keys::{Keys, Need},
    layout::{Divider, Way},
    palette::Palette,
    panel::Panel,
    saved,
    search::Index,
    keeper::{self, Client},
    left::{Asking, Left, To},
    session::{Proxy, SessionEvent},
    settings::Sheet,
    shell::{self, Launch},
    stream::{Progress, Screen},
    tabs::{Closed, Pane, STALE, Tab},
    text::{Cell, Fonts, POINT, Text},
    theme::{self, Theme},
    ui::{Action, Hit, MenuKind, Ui},
    view,
    words::{fill, tr},
};

/// The least time between two times that the tabs are written down.
const SAVE: Duration = Duration::from_secs(5);

pub const APP_ID: &str = "lfs.ainative.Terminal";

pub enum UserEvent {
    Session(u64, SessionEvent),
    Agent(acp::Event),
    Keeper(keeper::Event),
    Containers(Vec<String>),
    /// All the system's.
    Fonts(Box<Installed>),
    /// config.toml has been written.
    Config,
    /// The desktop is light, or dark.
    Light(bool),
    /// Let go of over the window: where, in logical pixels.
    Dropped(drops::What, (f64, f64)),
    /// A screen reader wants something.
    Reader(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for UserEvent {
    fn from(e: accesskit_winit::Event) -> Self {
        Self::Reader(e)
    }
}

/// What the command line asked for.
#[derive(Default)]
pub struct Options {
    pub command: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Tabs that have been saved under a name.
    pub set: Option<String>,
    /// What has been left in the background under this number.
    pub resume: Option<u64>,
}

/// The window's size and state, in pixels.
#[derive(Clone, Copy)]
pub struct Shape {
    pub w: f32,
    pub h: f32,
    pub scale: f32,
    pub maximized: bool,
    pub fullscreen: bool,
    pub cell: Cell,
}

pub struct Win {
    pub window: Arc<Window>,
    pub gpu: Painter,
    pub text: Text,
    pub scene: Scene,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Focus {
    Terminal,
    Panel,
    Search,
}

pub enum Confirm {
    /// A tab or a pane, the programs in it, and whether they could go on in
    /// the background.
    Close(u64, Vec<String>, bool),
    Window(Vec<String>, bool),
    Paste(String),
    /// A set that has this name already.
    Replace(String),
}

pub enum Overlay {
    None,
    Menu(MenuKind, Option<usize>),
    /// The tabs in miniature, and the marked one.
    Overview(usize),
    Palette(Box<Palette>),
    Help,
    /// And which of the buttons is marked.
    Confirm(Confirm, usize),
    Settings(Box<Sheet>),
}

pub struct Search {
    pub field: Field,
    pub field_at: Rect,
    pub cursor_at: Rect,
    pub index: Index,
    /// The text is a regular expression.
    pub expression: bool,
    /// There is no such text, or it is no valid expression.
    pub missing: bool,
}

#[derive(Clone, PartialEq, Debug)]
enum Drag {
    None,
    /// A button that acts when the mouse is let go over it.
    Click(Action),
    Title(f32, f32),
    Select,
    Report(u8),
    Divider(Divider),
    Tab(u64),
    Panel(f32),
    Scrollbar(f32),
    Field,
    /// In the agent's answers.
    Transcript,
    SearchField,
}

pub struct App {
    pub proxy: EventLoopProxy<UserEvent>,
    pub config: Config,
    pub theme: Theme,
    /// Whether the desktop is, if somebody has asked.
    light: bool,
    /// The first answer to that, while the window opens.
    asked: Option<Receiver<bool>>,
    pub options: Options,
    pub win: Option<Win>,
    pub shape: Shape,
    pub gpu_name: String,
    /// On their way, until there is a window.
    fonts: Option<JoinHandle<Fonts>>,
    /// Until the first window is open.
    gpu: Option<gfx::Early>,
    /// Until the first program is started.
    compose: Option<KeepCompose>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub closed: Vec<Closed>,
    pub keys: Keys,
    /// Places on the screen to choose from with the keys.
    pub hints: Option<Hints>,
    pub copy_mode: Option<CopyMode>,
    pub next_id: u64,
    pub agent: Agent,
    pub panel: Panel,
    pub search: Option<Search>,
    pub overlay: Overlay,
    pub focus: Focus,
    /// The window has the keyboard.
    pub focused: bool,
    pub containers: Vec<String>,
    /// When the desktop was last told something.
    pub notified: Option<Instant>,
    pub toast: Option<(String, Instant)>,
    /// Points added to the font size.
    pub zoom: f32,
    pub clipboard: Option<Clipboard>,
    pub hits: Vec<Hit>,
    /// The hits from here on are in what lies on top of the window.
    pub over: usize,
    /// The button that the keyboard is at, and which of them it is.
    pub button: Option<(Action, usize)>,
    pub reader: Option<Reader>,
    pub mouse: Option<(f32, f32)>,
    /// While the user types.
    mouse_hidden: bool,
    pub mods: ModifiersState,
    drag: Drag,
    clicks: (Instant, f32, f32, u8),
    /// Parts of a line that the touchpad has scrolled.
    wheel: f32,
    /// The last cell that was reported to a program.
    reported: (usize, usize),
    /// The pane, the address, and where it is.
    pub link: Option<(u64, String, Match)>,
    pub preedit: String,
    pub cursor_at: Rect,
    ime_at: Rect,
    /// The keyboard or the mouse was used: the cursor shows.
    input_at: Instant,
    drawn_at: Instant,
    /// Nothing has been drawn for a while, and what is not needed was given back.
    rested: bool,
    redraw_at: Option<Instant>,
    /// When a picture that moves, and that is in the window, is to change.
    pub frame_at: Option<Instant>,
    /// Other windows are over all of this one, or it is not shown.
    covered: bool,
    /// Something besides the terminal is to be drawn anew.
    all: std::cell::Cell<bool>,
    pub started: Instant,
    pub exit: bool,
    /// The tabs for the next time, if that is wanted. They are written when
    /// the window closes, and now and then before that: it may not get to it.
    pub store: Option<saved::Store>,
    /// The set that was last opened or saved.
    pub set: Option<String>,
    /// Holds on to the terminals, if that is wanted: see left.rs.
    pub keeper: Option<Arc<Client>>,
    pub left: Left,
    /// The settings are those in the file, or there is none.
    config_read: bool,
    /// The window was not opened for something in particular.
    pub plain: bool,
    pub to_save: bool,
    pub saved_at: Instant,
    /// config.toml is watched.
    watching: bool,
    error: Option<String>,
    /// AI_TERMINAL_TRACE is set: say how long every picture took (tests/speed.py).
    trace: bool,
}

const BLINK: Duration = Duration::from_millis(550);
const BLINK_FOR: Duration = Duration::from_secs(10);
const BEAT: Duration = Duration::from_millis(400);
const TOAST: Duration = Duration::from_secs(5);
const FRAME: Duration = Duration::from_millis(6);
/// So long after the last picture.
const REST: Duration = Duration::from_secs(2);
const AUTOSCROLL: Duration = Duration::from_millis(40);
/// Commands that each terminal remembers, for questions about them.
const REMEMBERED: usize = 20;

/// What can be done while the program connects to the screen.
pub struct Early {
    config: Config,
    problem: Option<String>,
    fonts: Option<JoinHandle<Fonts>>,
    gpu: gfx::Early,
    compose: Option<KeepCompose>,
}

impl Early {
    /// To be called before there are other threads.
    pub fn new() -> Self {
        let compose = KeepCompose::new();
        let (config, problem) = config::load();
        let gpu = gfx::Early::new(&config.gpu);
        let font = config.font.clone();
        let search = move || Fonts::new(&font);
        let fonts = (config.font.family != config::Font::default().family).then(|| std::thread::Builder::new().name("fonts".into()).spawn(search).ok()).flatten();
        Self { config, problem, fonts, gpu, compose }
    }
}

impl App {
    pub fn new(proxy: EventLoopProxy<UserEvent>, options: Options, early: Early) -> Self {
        let Early { config, problem, fonts, gpu, compose } = early;
        let config_read = problem.is_none();
        let now = Instant::now();
        let mut app = Self {
            proxy,
            theme: Theme::choose(&config.colors, false).0,
            light: false,
            asked: None,
            watching: false,
            options,
            win: None,
            fonts,
            gpu: Some(gpu),
            compose,
            gpu_name: String::new(),
            shape: Shape { w: 1.0, h: 1.0, scale: 1.0, maximized: false, fullscreen: false, cell: Cell::default() },
            tabs: Vec::new(),
            active: 0,
            closed: Vec::new(),
            keys: Keys::new(&config.keys).unwrap_or_else(|_| Keys::usual()),
            hints: None,
            copy_mode: None,
            next_id: 0,
            agent: Agent::new(),
            panel: Panel::new(config.agent.panel_width),
            search: None,
            overlay: Overlay::None,
            focus: Focus::Terminal,
            focused: true,
            containers: Vec::new(),
            notified: None,
            toast: problem.map(|p| (p, now + 3 * TOAST)),
            zoom: 0.0,
            clipboard: None,
            hits: Vec::new(),
            over: 0,
            button: None,
            reader: None,
            mouse: None,
            mouse_hidden: false,
            mods: ModifiersState::empty(),
            drag: Drag::None,
            clicks: (now, 0.0, 0.0, 0),
            wheel: 0.0,
            reported: (usize::MAX, 0),
            link: None,
            preedit: String::new(),
            cursor_at: Rect::default(),
            ime_at: Rect::default(),
            input_at: now,
            drawn_at: now,
            rested: false,
            redraw_at: None,
            frame_at: None,
            covered: false,
            all: std::cell::Cell::new(true),
            started: now,
            exit: false,
            store: None,
            set: None,
            keeper: None,
            left: Left::default(),
            config_read,
            plain: false,
            to_save: false,
            saved_at: now,
            error: None,
            trace: std::env::var_os("AI_TERMINAL_TRACE").is_some(),
            config,
        };
        app.ask_desktop();
        app
    }

    /// Why the window could not be opened.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn open_window(&mut self, events: &ActiveEventLoop) -> Result<(), String> {
        // Not dark for a moment and then light.
        if let Some(light) = self.asked.as_ref().and_then(|a| a.recv_timeout(Duration::from_millis(150)).ok()) {
            self.light = light;
        }
        if let Some(p) = self.set_theme() && self.toast.is_none() {
            self.toast = Some((p, Instant::now() + 3 * TOAST));
        }
        let c = &self.config.window;
        let mut attributes = Window::default_attributes()
            .with_title("Terminal")
            .with_inner_size(LogicalSize::new(c.width, c.height))
            .with_min_inner_size(LogicalSize::new(360.0, 200.0))
            .with_decorations(false)
            .with_transparent(true)
            // Until the screen reader can be told of it.
            .with_visible(false)
            .with_name(APP_ID, "ai-terminal");
        if let Some(token) = events.read_token_from_env() {
            // Not for the programs in the terminal.
            startup_notify::reset_activation_token_env();
            attributes = attributes.with_activation_token(token);
        }
        let window = Arc::new(events.create_window(attributes).map_err(|e| e.to_string())?);
        let adapter = accesskit_winit::Adapter::with_event_loop_proxy(events, &window, self.proxy.clone());
        self.reader = Some(Reader::new(adapter));
        window.set_visible(true);
        window.set_ime_allowed(true);
        let fonts = self.fonts.take().and_then(|f| f.join().ok()).unwrap_or_else(|| Fonts::new(&self.config.font));
        let text = Text::new(fonts, &self.config.font, window.scale_factor() as f32);
        self.look_at(&window, text.cell);
        self.gpu.iter_mut().for_each(gfx::Early::clean);
        self.compose = None;
        // The shell gets going while the graphics driver does.
        let launch = match self.options.command.as_slice() {
            [] => self.shell(),
            argv => Launch::command(argv),
        };
        // A window for something else has nothing to do with the saved tabs.
        self.plain = self.options.command.is_empty() && self.options.cwd.is_none() && self.options.set.is_none() && self.options.resume.is_none();
        if !self.config.window.restore_tabs {
            // Not when the file could not be read: that may say otherwise.
            if self.config_read {
                saved::forget();
            }
        } else if self.plain {
            self.store = saved::Store::open();
        }
        let set = self.options.set.take().is_some_and(|name| self.open_set(&name));
        let resumed = !set && self.resume();
        if !set && !resumed && !self.restore() {
            let cwd = self.options.cwd.take().or_else(|| std::env::current_dir().ok());
            self.open_tab(launch, cwd, None);
        }
        if self.tabs.is_empty() {
            return Err(self.toast.take().map(|(t, _)| t).unwrap_or_default());
        }
        let gpu = Painter::new(events, window.clone(), &self.config.gpu, self.gpu.take())?;
        self.watch_config();
        let proxy = self.proxy.clone();
        let tell = move |what, at| drop(proxy.send_event(UserEvent::Dropped(what, at)));
        self.clipboard = Some(Clipboard::new(&events.owned_display_handle(), Box::new(tell)));
        self.gpu_name = gpu.name();
        crate::crash::card(&self.gpu_name);
        self.win = Some(Win { window, gpu, text, scene: Scene::new() });
        self.look_at_window();
        self.update_title();
        self.redraw();
        self.tell_of_crash();
        Ok(())
    }

    fn tell_of_crash(&mut self) {
        // What is wrong with the settings comes first. This waits.
        if self.toast.is_some() {
            return;
        }
        if let Some(path) = crate::crash::unseen() {
            let what = tr("The terminal was ended by an error the last time. The report is only on this computer:");
            self.toast = Some((format!("{what} {}", path.display()), Instant::now() + 3 * TOAST));
        }
        // For tests/window.py.
        #[cfg(debug_assertions)]
        if std::env::var_os("AI_TERMINAL_CRASH").is_some() {
            panic!("AI_TERMINAL_CRASH is set");
        }
    }

    // ---- Where things are

    fn look_at_window(&mut self) {
        if let Some(Win { window, text, .. }) = &self.win {
            self.look_at(&window.clone(), text.cell);
        }
    }

    fn look_at(&mut self, window: &Window, cell: Cell) {
        let size = window.inner_size();
        self.shape = Shape {
            w: size.width as f32,
            h: size.height as f32,
            scale: window.scale_factor() as f32,
            maximized: window.is_maximized(),
            fullscreen: window.fullscreen().is_some(),
            cell,
        };
    }

    /// Fills the screen: no rounded corners and no edges to pull.
    pub fn filling(&self) -> bool {
        self.shape.fullscreen || self.shape.maximized
    }

    pub fn window_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.shape.w, self.shape.h)
    }

    pub fn px(&self, v: f32) -> f32 {
        (v * self.shape.scale).round()
    }

    pub fn header_height(&self) -> f32 {
        if self.shape.fullscreen { 0.0 } else { self.px(48.0) }
    }

    pub fn tab_bar(&self) -> Option<Rect> {
        let w = self.window_rect().w;
        (self.tabs.len() > 1).then(|| Rect::new(0.0, self.header_height(), w, self.px(48.0)))
    }

    /// Everything under the header and the tabs.
    pub fn body(&self) -> Rect {
        let r = self.window_rect();
        let top = self.tab_bar().map_or(self.header_height(), |b| b.bottom());
        Rect::new(0.0, top, r.w, (r.h - top).max(0.0))
    }

    pub fn panel_rect(&self) -> Option<Rect> {
        let r = self.body();
        self.panel.open.then(|| {
            let least = self.px(260.0).min(r.w);
            let w = self.px(self.panel.width).min((r.w * 0.6).max(least)).round();
            Rect::new(r.w - w, r.y, w, r.h)
        })
    }

    pub fn terminal_rect(&self) -> Rect {
        let r = self.body();
        Rect { w: self.panel_rect().map_or(r.w, |p| p.x), ..r }
    }

    pub fn redraw(&self) {
        self.all.set(true);
        self.refresh();
    }

    /// Only the terminal has changed.
    pub fn refresh(&self) {
        if let Some(w) = &self.win {
            w.window.request_redraw();
        }
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now() + TOAST));
        self.redraw();
    }

    /// Whether a blinking cursor is in its light half.
    pub fn blink_on(&self) -> bool {
        let since = self.input_at.elapsed();
        since > BLINK_FOR || (since.as_millis() / BLINK.as_millis()).is_multiple_of(2)
    }

    pub fn beat(&self) -> usize {
        (self.started.elapsed().as_millis() / BEAT.as_millis()) as usize
    }

    pub fn shell(&self) -> Launch {
        let c = &self.config.terminal;
        let launch = Launch::shell(&c.shell, c.shell_integration);
        if c.shell_integration && c.ssh_integration { launch.with_ssh() } else { launch }
    }

    pub fn cell(&self) -> (u32, u32) {
        (self.shape.cell.w as u32, self.shape.cell.h as u32)
    }

    fn new_window(&mut self) {
        let mut cmd = std::process::Command::new(crate::keeper::program());
        if let Some(cwd) = self.cwd() {
            cmd.arg("--working-directory").arg(cwd);
        }
        self.launch(cmd, true);
    }

    /// Start a program that has nothing to do with this one.
    /// Loud: say so if there is no such program.
    pub fn launch(&mut self, mut cmd: std::process::Command, loud: bool) {
        match cmd.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0).spawn() {
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) if loud => self.say(format!("{}: {e}", cmd.get_program().to_string_lossy())),
            Err(_) => {}
        }
    }

    fn open_settings(&mut self) {
        let Some(path) = config::path() else { return };
        if !path.exists() {
            let made = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, config::EXAMPLE));
            if let Err(e) = made {
                return self.say(format!("{}: {e}", path.display()));
            }
        }
        self.watch_config();
        // The editor may come with arguments of its own ("code --wait").
        let script = r#"for e in "$VISUAL" "$EDITOR" nano vim vi; do
            command -v "${e%% *}" >/dev/null 2>&1 && [ -n "$e" ] && exec $e "$1"
        done; echo "$1"; exit 1"#;
        let argv = ["sh", "-c", script, "config.toml", &path.to_string_lossy()].map(String::from);
        self.open_tab(Launch::command(&argv), None, None);
    }

    pub fn watch_config(&mut self) {
        let proxy = self.proxy.clone();
        self.watching = self.watching || config::watch(move || drop(proxy.send_event(UserEvent::Config)));
    }

    /// What can be changed in a window that is open: all but its size, the
    /// graphics card and the shells that already run.
    pub fn reload(&mut self) {
        let (config, problem) = config::load();
        if let Some(p) = problem {
            // The old ones are better than the defaults.
            return self.say(p);
        }
        let old = std::mem::replace(&mut self.config, config);
        // A theme in a file of its own may be what has been written.
        let before = (self.theme.clone(), theme::now());
        self.ask_desktop();
        let problem = self.set_theme();
        if self.config == old && problem.is_none() && before == (self.theme.clone(), theme::now()) {
            return;
        }
        self.keep_or_not(old.terminal.keep);
        let config = &self.config;
        self.keys = Keys::new(&config.keys).unwrap_or_else(|_| Keys::usual());
        if config.terminal != old.terminal {
            self.tabs.iter().flat_map(|t| &t.panes).for_each(|p| p.session.set_options(&config.terminal));
        }
        if let Some(w) = &mut self.win {
            if config.font.family != old.font.family {
                let (glyphs, installed) = (w.text.generation, w.text.installed.take());
                w.text = Text::new(Fonts::new(&config.font), &config.font, self.shape.scale);
                w.text.generation = glyphs;
                installed.map(|i| w.text.complete(i));
            }
            w.text.ligatures = config.font.ligatures;
            // Everything is drawn anew, with the new colours.
            w.text.generation += 1;
        }
        if !config.agent.enabled && self.panel.open {
            self.panel.open = false;
            self.focus(Focus::Terminal);
        }
        match (self.config.window.restore_tabs, old.window.restore_tabs) {
            // Later, the tabs in the file may be those of another window.
            (true, false) if self.plain => self.store = saved::Store::open(),
            (false, true) => {
                saved::forget();
                self.store = None;
            }
            _ => {}
        }
        let (width, size) = (self.config.agent.panel_width, self.config.font.size);
        if width != old.agent.panel_width {
            self.panel.width = width;
        }
        // Not smaller or larger than it can be, whatever it was zoomed from.
        self.zoom = self.zoom.clamp(5.0 - size, 60.0 - size);
        self.set_font_size();
        match (problem, &mut self.overlay) {
            (problem, Overlay::Settings(sheet)) => sheet.problem = problem,
            (Some(p), _) => self.say(p),
            _ => self.say(tr("The settings have been read.")),
        }
    }

    /// Follow the desktop, the first time a theme does.
    fn ask_desktop(&mut self) {
        if self.asked.is_some() || self.config.colors.theme != "system" {
            return;
        }
        let (first, answer) = channel();
        let proxy = self.proxy.clone();
        crate::desktop::watch(move |light| {
            let _ = first.send(light);
            proxy.send_event(UserEvent::Light(light)).is_ok()
        });
        self.asked = Some(answer);
    }

    /// The colours as the settings and the desktop want them, and what was
    /// wrong if something was.
    fn set_theme(&mut self) -> Option<String> {
        let (mut theme, window, problem) = Theme::choose(&self.config.colors, self.light);
        theme.contrast = self.config.terminal.minimum_contrast;
        if self.theme != theme || theme::now() != window {
            self.theme = theme;
            theme::set(window);
            self.tabs.iter().flat_map(|t| &t.panes).for_each(|p| {
                p.session.set_theme(self.theme.clone());
                p.session.set_light(!window.dark);
            });
            // Every row is made anew.
            self.win.iter_mut().for_each(|w| w.text.generation += 1);
            self.redraw();
        }
        problem
    }

    fn set_zoom(&mut self, step: i8) {
        let size = self.config.font.size;
        let zoom = if step == 0 { 0.0 } else { self.zoom + f32::from(step) };
        self.zoom = zoom.clamp(5.0 - size, 60.0 - size);
        self.set_font_size();
    }

    fn set_font_size(&mut self) {
        let (size, line) = ((self.config.font.size + self.zoom) * POINT, self.config.font.line_height);
        if let Some(w) = &mut self.win {
            w.text.set_size(size * w.window.scale_factor() as f32, line);
        }
        self.look_at_window();
        self.fit();
        self.redraw();
    }

    // ---- What buttons, menus and keys do

    pub fn act(&mut self, action: Action) {
        match action {
            Action::Nothing | Action::Titlebar | Action::Resize(_) | Action::Terminal(_) | Action::Scrollbar(_) | Action::Divider(_) | Action::PanelEdge => {}
            Action::Transcript | Action::Field => self.focus(Focus::Panel),
            Action::SearchField => self.focus(Focus::Search),
            Action::Minimize => self.win.iter().for_each(|w| w.window.set_minimized(true)),
            Action::Maximize => self.win.iter().for_each(|w| w.window.set_maximized(!w.window.is_maximized())),
            Action::Fullscreen => {
                let on = !self.shape.fullscreen;
                self.win.iter().for_each(|w| w.window.set_fullscreen(on.then_some(Fullscreen::Borderless(None))));
            }
            Action::CloseWindow => self.close_window(),
            Action::NewWindow => self.new_window(),
            Action::NewTab => self.new_tab(),
            Action::Container(name) => {
                self.open_tab(Launch::command(&["distrobox".into(), "enter".into(), name]), None, None);
            }
            Action::Tab(id) => {
                if let Some(i) = self.index(id) {
                    self.overlay = Overlay::None;
                    self.activate(i);
                }
            }
            Action::CloseTab(id) => self.close(id, true),
            Action::Close => {
                if let Some(id) = self.pane().map(|p| p.id) {
                    self.close(id, true);
                }
            }
            Action::Reopen => self.reopen(),
            Action::Rename => self.rename(),
            Action::ToBackground => self.tab().map(|t| t.id).into_iter().for_each(|id| self.leave_tab(id)),
            Action::LeaveWindow => self.leave_window(),
            Action::Background => self.ask_keeper(Asking::Resume),
            Action::EndBackground => self.ask_keeper(Asking::End),
            Action::Resume(id) => self.keeper.iter().for_each(|k| k.take(Some(id))),
            Action::EndLeft(id) => self.keeper.iter().for_each(|k| k.stop(id)),
            Action::TabToWindow => self.ask_keeper(Asking::Window),
            Action::TabToNewWindow => self.move_away(To::New),
            Action::MoveTo(window) => self.move_away(To::Window(window)),
            Action::Restart => self.restart(),
            Action::SaveSet => self.name_set(),
            Action::OpenSet => self.choose_set(),
            Action::OpenNamed(name) => drop(self.open_set(&name)),
            Action::StepTab(step) => self.step_tab(step),
            Action::MoveTab(step) => self.move_tab(step),
            Action::NthTab(i) => {
                if i == usize::MAX || i < self.tabs.len() {
                    self.activate(i.min(self.tabs.len() - 1));
                }
            }
            Action::Split(beside) => self.split(beside),
            Action::OnServer(split) => self.on_server(split),
            Action::ToPane(way) => self.step_pane(way),
            Action::Grow(way) => self.grow_pane(way),
            Action::ZoomPane => {
                self.tabs.iter_mut().skip(self.active).take(1).for_each(|t| t.zoomed = !t.zoomed && t.panes.len() > 1);
                self.fit();
            }
            Action::EvenPanes => {
                self.tabs.iter_mut().skip(self.active).take(1).for_each(|t| t.layout.even());
                self.fit();
            }
            Action::Broadcast => self.broadcast(),
            Action::Overview => {
                self.overlay = match self.overlay {
                    Overlay::Overview(_) => Overlay::None,
                    _ => {
                        self.fit();
                        Overlay::Overview(self.active)
                    }
                };
            }
            Action::Copy => self.copy(),
            Action::Paste => {
                if let Some(text) = self.clipboard.as_mut().and_then(Clipboard::paste) {
                    self.paste(text);
                }
            }
            Action::PasteMarked => {
                if let Some(text) = self.clipboard.as_mut().and_then(Clipboard::marked) {
                    self.paste(text);
                }
            }
            Action::SelectAll => {
                if let Some(tab) = self.pane() {
                    let mut term = tab.session.term.lock();
                    let mut s = Selection::new(SelectionType::Simple, Point::new(term.topmost_line(), 0.into()), Side::Left);
                    s.update(Point::new(term.bottommost_line(), term.last_column()), Side::Right);
                    term.selection = Some(s);
                }
                self.selected();
            }
            Action::OpenLink(uri) => {
                let mut cmd = std::process::Command::new("xdg-open");
                cmd.arg(uri);
                self.launch(cmd, true);
            }
            Action::CopyText(text) => {
                self.clipboard.iter_mut().for_each(|c| c.copy(text.clone()));
                self.say(tr("Copied"));
            }
            Action::Zoom(step) => self.set_zoom(step),
            Action::Search => {
                if self.search.is_none() {
                    self.search = Some(Search {
                        field: Field::new(false),
                        field_at: Rect::default(),
                        cursor_at: Rect::default(),
                        index: Index::default(),
                        expression: false,
                        missing: false,
                    });
                }
                self.search.iter_mut().for_each(|s| s.field.select_all());
                self.focus(Focus::Search);
            }
            Action::SearchOlder => self.search_step(true),
            Action::SearchNewer => self.search_step(false),
            Action::SearchExpression => {
                self.search.iter_mut().for_each(|s| s.expression = !s.expression);
                self.search_edited();
            }
            Action::CloseSearch => {
                let search = self.search.take();
                self.focus(Focus::Terminal);
                // On from what was found.
                if let (Some(mut mode), Some(pane)) = (self.copy_mode.take(), self.pane()) {
                    let mut screen = pane.session.term.lock();
                    if let Some(m) = search.and_then(|s| s.index.current(&screen)) {
                        mode.go(&mut screen, *m.start());
                    }
                    drop(screen);
                    self.copy_mode = Some(mode);
                }
            }
            Action::Menu(kind) => {
                if kind == MenuKind::New {
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || drop(proxy.send_event(UserEvent::Containers(shell::containers()))));
                }
                self.overlay = Overlay::Menu(kind, None);
            }
            Action::CloseOverlay => self.overlay = Overlay::None,
            Action::KeepRunning => match std::mem::replace(&mut self.overlay, Overlay::None) {
                Overlay::Confirm(Confirm::Close(id, ..), _) => self.leave_tab(id),
                Overlay::Confirm(Confirm::Window(..), _) => self.leave_window(),
                other => self.overlay = other,
            },
            Action::Confirm => match std::mem::replace(&mut self.overlay, Overlay::None) {
                Overlay::Confirm(Confirm::Close(id, ..), _) => self.close(id, false),
                Overlay::Confirm(Confirm::Window(..), _) => self.exit = true,
                Overlay::Confirm(Confirm::Paste(text), _) => self.type_text(&text),
                Overlay::Confirm(Confirm::Replace(name), _) => self.save_set(name, true),
                other => self.overlay = other,
            },
            Action::Help => self.overlay = Overlay::Help,
            Action::Palette => self.open_palette(),
            Action::PaletteField => {}
            Action::Pick(i) => self.pick(i),
            Action::Hints => self.open_hints(),
            Action::CopyMode => self.open_copy_mode(),
            Action::StepCommand(older) => self.step_command(older),
            Action::ToLine(id, line) => {
                self.go_to_pane(id);
                self.go_to_line(line);
            }
            Action::CopyOutput => self.copy_output(None),
            Action::CopyOutputAt(line) => self.copy_output(Some(line)),
            Action::SelectOutputAt(line) => self.select_output(line),
            Action::OpenHistory => self.open_history(),
            Action::Clear => self.clear(),
            Action::Scroll(way) => self.scroll(match way {
                Way::Up => Scroll::PageUp,
                Way::Down => Scroll::PageDown,
                Way::Left => Scroll::Top,
                Way::Right => Scroll::Bottom,
            }),
            Action::ToggleAgent if self.panel.open && self.focus != Focus::Panel => self.focus(Focus::Panel),
            Action::ToggleAgent => self.act(Action::Panel),
            Action::Settings => self.overlay = Overlay::Settings(Box::default()),
            Action::SettingsFile => {
                self.overlay = Overlay::None;
                self.open_settings();
            }
            Action::Set(row, way) => self.change_setting(row, way),
            Action::Buttons => self.step_button(true),
            Action::Panel => {
                if self.panel.open {
                    self.panel.open = false;
                    self.focus(Focus::Terminal);
                } else {
                    self.open_panel();
                }
                self.fit();
            }
            Action::Explain => self.explain(false),
            Action::ExplainScreen => self.explain(true),
            Action::Dismiss => self.pane_mut().into_iter().for_each(|p| p.offer = false),
            Action::Send => self.send(),
            Action::Stop => self.agent.stop(),
            Action::NewConversation => {
                self.agent.new_conversation();
                self.panel.forget_commands();
                self.panel.unmark();
                self.panel.scroll = 0.0;
                self.focus(Focus::Panel);
            }
            Action::ShowSent(i) => {
                self.agent.toggle(i);
                self.panel.unmark();
            }
            Action::Attach(id) => {
                if let Some(t) = self.tabs.get(self.active) {
                    self.panel.attach(id, &t.pane().ran);
                }
            }
            Action::MoreCommands => self.panel.show_more(),
            Action::Review => self.review(),
            Action::StopReview => self.panel.stop_review(),
            Action::Insert(command) => self.insert(&command),
            Action::Answer(choice) => {
                // It came up under the mouse a moment ago: that click was
                // meant for something else.
                if self.panel.asked.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
                    self.agent.answer(choice);
                    self.panel.asked = None;
                }
            }
        }
        self.redraw();
    }

    pub fn focus(&mut self, focus: Focus) {
        if self.focus != focus {
            if let Some(pane) = self.pane() {
                match (self.focus, focus) {
                    (Focus::Terminal, _) => pane.report_focus(false),
                    (_, Focus::Terminal) => pane.report_focus(self.focused),
                    _ => {}
                }
            }
            self.focus = focus;
            self.preedit.clear();
        }
        self.button = None;
        self.input_at = Instant::now();
        self.redraw();
    }

    // ---- The agent

    fn open_panel(&mut self) {
        if !self.config.agent.enabled {
            return self.say(tr("The agent is turned off in config.toml."));
        }
        self.panel.open = true;
        let proxy = self.proxy.clone();
        self.agent.connect(|| acp::start(move |e| drop(proxy.send_event(UserEvent::Agent(e)))));
        self.focus(Focus::Panel);
        self.fit();
    }

    fn place(&self) -> Place {
        self.pane().map_or_else(Place::default, |p| p.session.place())
    }

    /// What is marked, else the last failure, else what the window shows.
    fn explain(&mut self, screen: bool) {
        let Some(tab) = self.pane() else { return };
        let place = self.place();
        let marked = tab.session.term.lock().selection_to_string().filter(|t| !t.trim().is_empty());
        let question = match (marked, tab.ran.back().filter(|f| f.failed())) {
            (Some(text), _) if !screen => question::explain_text(&text, true, &place),
            (_, Some(f)) if !screen => question::explain(f),
            _ => question::explain_text(&view::screen_text(&*tab.session.term.lock()), false, &place),
        };
        if self.config.agent.review {
            self.open_panel();
            self.look_over(question);
        } else {
            self.ask(question);
        }
    }

    fn own_question(&self) -> Question {
        let none = Default::default();
        let ran = self.pane().map_or(&none, |t| &t.ran);
        question::own(&self.panel.field.text(), &self.panel.attached(ran), &self.place())
    }

    /// The question in the field with all that goes along, to change before
    /// it is sent.
    fn review(&mut self) {
        if self.panel.review.is_none() && !self.panel.field.text().trim().is_empty() {
            self.look_over(self.own_question());
        }
    }

    fn look_over(&mut self, question: Question) {
        if self.panel.open && let Some(q) = self.agent.redacted(question) {
            self.panel.start_review(q);
        }
    }

    fn ask(&mut self, question: Question) -> bool {
        self.open_panel();
        if !self.panel.open {
            return false;
        }
        if self.agent.busy() {
            self.say(tr("The agent is already working. Wait, or stop it first."));
            return false;
        }
        self.agent.ask(question);
        self.panel.asked();
        if let Some(pane) = self.pane_mut() {
            pane.offer = false;
        }
        true
    }

    fn send(&mut self) {
        let text = self.panel.field.text();
        if text.trim().is_empty() {
            return;
        }
        let question = match self.panel.reviewed() {
            Some(q) => q,
            None if self.config.agent.review => return self.review(),
            None => self.own_question(),
        };
        if self.ask(question) {
            self.panel.sent();
        }
    }

    /// A command from the agent onto the command line. Enter is always the
    /// user's own.
    fn insert(&mut self, command: &str) {
        let text = answer::clean(command);
        let Some(tab) = self.pane() else { return };
        let bracketed = tab.takes_pastes();
        let at_prompt = tab.at_prompt();
        if at_prompt && (bracketed || !text.contains('\n')) {
            // To this pane alone: only its command line has been looked at.
            let Some(id) = self.pane().map(|p| p.id) else { return };
            self.write_to(&[id], |mode| input::paste(&text, mode));
            self.focus(Focus::Terminal);
        } else {
            self.clipboard.iter_mut().for_each(|c| c.copy(text.clone()));
            self.say(if at_prompt {
                tr("Copied: the shell cannot take several lines without running them.")
            } else {
                tr("Copied: the tab is not at a free command line.")
            });
        }
    }

    // ---- The terminal

    pub fn copy(&mut self) {
        let text = match self.focus {
            Focus::Panel => self.panel.field.marked().or_else(|| self.panel.marked()),
            Focus::Search => self.search.as_ref().and_then(|s| s.field.marked()),
            Focus::Terminal => None,
        };
        let text = text.or_else(|| self.pane().and_then(|t| t.session.term.lock().selection_to_string()));
        if let (Some(text), Some(c)) = (text, &mut self.clipboard) {
            c.copy(text);
        }
    }

    /// Something has been marked in the terminal: it is there for the middle
    /// button, and on the clipboard too unless the user has turned that off.
    pub fn selected(&mut self) {
        let text = self.pane().and_then(|t| t.session.term.lock().selection_to_string());
        self.marked(text);
    }

    fn marked(&mut self, text: Option<String>) {
        if let (Some(text), Some(c)) = (text, &mut self.clipboard) {
            // Marking an empty place must not cost what was copied before.
            if self.config.terminal.copy_on_select && !text.trim().is_empty() {
                c.copy(text.clone());
            }
            c.mark(text);
        }
    }

    fn paste(&mut self, text: String) {
        let raw = |id: &u64| self.find(*id).is_some_and(|p| !p.takes_pastes());
        if text.contains(['\n', '\r']) && self.receivers().iter().any(raw) {
            // Every line would run at once, one alone as well.
            self.make_sure(Confirm::Paste(text));
            return self.redraw();
        }
        self.type_text(&text);
    }

    /// Files as words on the command line, in the pane where they landed.
    fn dropped(&mut self, what: drops::What, (x, y): (f64, f64)) {
        if !matches!(self.overlay, Overlay::None) {
            return;
        }
        if let Some(w) = &self.win {
            let scale = w.window.scale_factor();
            self.moved((x * scale) as f32, (y * scale) as f32);
            if let Some(id) = self.pane_at_mouse() {
                self.go_to_pane(id);
            }
        }
        self.focus(Focus::Terminal);
        match what {
            drops::What::Text(text) => self.paste(text),
            drops::What::Files(list) => self.drop_files(&drops::files(&list)),
            drops::What::TooMuch => self.say(tr("That is too much to drop here.")),
        }
    }

    fn drop_files(&mut self, files: &[Vec<u8>]) {
        let words: Vec<String> = files.iter().filter_map(|f| drops::word(f)).collect();
        if words.len() < files.len() {
            self.say(tr("A file has a name that cannot be typed."));
        }
        if !words.is_empty() {
            self.type_text(&format!("{} ", words.join(" ")));
        }
    }

    pub fn type_text(&mut self, text: &str) {
        self.write(|mode| input::paste(text, mode));
    }

    /// To the program, from the user. What the bytes are depends on the mode
    /// that the program has set.
    pub fn write(&mut self, bytes: impl Fn(TermMode) -> Vec<u8>) {
        self.write_to(&self.receivers(), bytes);
    }

    /// The panes that get what the user types: never one that is not seen.
    fn receivers(&self) -> Vec<u64> {
        let Some(tab) = self.tab() else { return Vec::new() };
        let all = tab.broadcast && !tab.zoomed;
        tab.panes.iter().filter(|p| (p.id == tab.active || all) && !p.session.ended).map(|p| p.id).collect()
    }

    fn write_to(&mut self, panes: &[u64], bytes: impl Fn(TermMode) -> Vec<u8>) {
        for pane in panes.iter().filter_map(|id| self.find(*id)) {
            let mut mode = pane.mode();
            // The marks around a paste would be text to it.
            mode.set(TermMode::BRACKETED_PASTE, pane.takes_pastes());
            let bytes = bytes(mode);
            if bytes.is_empty() {
                continue;
            }
            {
                let mut term = pane.session.term.lock();
                term.selection = None;
                if term.grid().display_offset() > 0 {
                    term.scroll_display(Scroll::Bottom);
                }
            }
            pane.session.write_typed(bytes);
        }
        self.refresh();
    }

    fn broadcast(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active).filter(|t| t.panes.len() > 1) else { return };
        tab.broadcast = !tab.broadcast;
        let on = tab.broadcast;
        self.say(if on {
            tr("What you type goes to all panes in the tab.")
        } else {
            tr("What you type goes to one pane.")
        });
    }

    fn scroll(&mut self, scroll: Scroll) {
        if let Some(pane) = self.pane() {
            pane.session.term.lock().scroll_display(scroll);
        }
        self.refresh();
    }

    fn search_edited(&mut self) {
        let (Some(tab), Some(s)) = (self.tabs.get(self.active).map(Tab::pane), &mut self.search) else { return };
        let text = s.field.text();
        s.missing = !s.index.look_for(&text, s.expression);
        if !text.is_empty() && !s.missing {
            tab.session.term.lock().scroll_display(Scroll::Bottom);
            self.search_step(true);
        }
        self.redraw();
    }

    fn search_step(&mut self, older: bool) {
        let (Some(tab), Some(s)) = (self.tabs.get(self.active).map(Tab::pane), &mut self.search) else { return };
        if s.field.text().is_empty() {
            return;
        }
        let mut screen = tab.session.term.lock();
        match s.index.step(&screen, older) {
            Some(m) => {
                s.missing = false;
                screen.scroll_to_point(*m.start());
            }
            None => s.missing = true,
        }
        drop(screen);
        self.redraw();
    }

    // ---- Keys

    fn key(&mut self, event: KeyEvent) {
        let pressed = event.state == ElementState::Pressed;
        if pressed {
            self.input_at = Instant::now();
        }
        if !matches!(self.overlay, Overlay::None) {
            if pressed {
                self.overlay_key(&event);
            }
            return;
        }
        if self.hints.is_some() {
            // The keys that opened them may still be held.
            if pressed && !event.repeat {
                self.hint_key(&event.logical_key);
            }
            return;
        }
        if pressed && let Some(action) = self.shortcut(&event.logical_key) {
            // Held keys scroll and zoom, but do not open things again and again.
            let once = matches!(
                action,
                Action::Hints | Action::CopyMode | Action::Palette | Action::Overview | Action::Fullscreen | Action::ZoomPane | Action::ToggleAgent
                    | Action::Broadcast | Action::NewTab | Action::NewWindow | Action::Split(_) | Action::Close | Action::Settings
                    | Action::SettingsFile | Action::Buttons | Action::Help | Action::Menu(_) | Action::Explain | Action::ExplainScreen | Action::OpenHistory
            );
            if !(once && event.repeat) {
                self.act(action);
            }
            return;
        }
        if self.button.is_some() {
            if pressed {
                self.button_key(&event);
            }
            return;
        }
        if self.copy_mode.is_some() && self.focus == Focus::Terminal {
            if pressed {
                self.copy_mode_key(&event.logical_key);
            }
            return;
        }
        let Some(win) = &mut self.win else { return };
        let Some(clipboard) = &mut self.clipboard else { return };
        let fonts = &mut win.text.fonts;
        match self.focus {
            Focus::Terminal => self.terminal_key(&event),
            _ if !pressed => {}
            Focus::Panel => {
                match event.logical_key {
                    Key::Named(NamedKey::Enter) if self.mods.shift_key() => self.panel.field.insert("\n"),
                    Key::Named(NamedKey::Enter) if self.mods.control_key() => self.review(),
                    Key::Named(NamedKey::Enter) => self.send(),
                    Key::Named(NamedKey::Escape) if self.panel.review.is_some() => self.panel.stop_review(),
                    Key::Named(NamedKey::Escape) => self.focus(Focus::Terminal),
                    Key::Named(NamedKey::Tab) => self.step_button(!self.mods.shift_key()),
                    Key::Character(ref c) if self.mods.control_key() && c.eq_ignore_ascii_case("c") && self.panel.field.marked().is_none() => self.copy(),
                    Key::Named(NamedKey::PageUp) => self.panel.scroll_by(300.0),
                    Key::Named(NamedKey::PageDown) => self.panel.scroll_by(-300.0),
                    _ => drop(self.panel.field.key(fonts, &event, self.mods, clipboard)),
                }
                self.redraw();
            }
            Focus::Search => {
                match event.logical_key {
                    Key::Named(NamedKey::Enter) => self.search_step(!self.mods.shift_key()),
                    Key::Named(NamedKey::ArrowUp) => self.search_step(true),
                    Key::Named(NamedKey::ArrowDown) => self.search_step(false),
                    Key::Named(NamedKey::Escape) => self.act(Action::CloseSearch),
                    Key::Named(NamedKey::Tab) => self.step_button(!self.mods.shift_key()),
                    _ => {
                        let Some(s) = &mut self.search else { return };
                        if s.field.key(fonts, &event, self.mods, clipboard) == Did::Edited {
                            self.search_edited();
                        }
                    }
                }
                self.redraw();
            }
        }
    }

    fn overlay_key(&mut self, event: &KeyEvent) {
        if matches!(self.overlay, Overlay::Palette(_)) {
            return self.palette_key(event);
        }
        if matches!(self.overlay, Overlay::Settings(_)) {
            return self.settings_key(event);
        }
        let Key::Named(key) = event.logical_key else { return };
        let count = match &self.overlay {
            Overlay::Menu(kind, _) => self.menu(kind).iter().filter(|i| i.action.is_some()).count(),
            Overlay::Overview(_) => self.tabs.len(),
            _ => 0,
        };
        let columns = (self.tabs.len() as f32).sqrt().ceil() as usize;
        match (&mut self.overlay, key) {
            (_, NamedKey::Escape) | (Overlay::Help, NamedKey::Enter) => self.overlay = Overlay::None,
            (Overlay::Menu(_, s), NamedKey::ArrowDown) => *s = Some(s.map_or(0, |s| (s + 1) % count.max(1))),
            (Overlay::Menu(_, s), NamedKey::ArrowUp) => *s = Some(s.unwrap_or(0).checked_sub(1).unwrap_or(count.max(1) - 1)),
            (Overlay::Menu(kind, Some(s)), NamedKey::Enter) => {
                let (kind, s) = (kind.clone(), *s);
                let action = self.menu(&kind).into_iter().filter_map(|i| i.action).nth(s);
                self.overlay = Overlay::None;
                action.into_iter().for_each(|a| self.act(a));
            }
            (Overlay::Overview(s), NamedKey::ArrowRight) => *s = (*s + 1).min(count - 1),
            (Overlay::Overview(s), NamedKey::ArrowLeft) => *s = s.saturating_sub(1),
            (Overlay::Overview(s), NamedKey::ArrowDown) => *s = (*s + columns).min(count - 1),
            (Overlay::Overview(s), NamedKey::ArrowUp) => *s = s.saturating_sub(columns),
            (Overlay::Overview(s), NamedKey::Enter) => {
                let s = *s;
                self.overlay = Overlay::None;
                self.activate(s);
            }
            (Overlay::Confirm(c, marked), NamedKey::Tab | NamedKey::ArrowLeft | NamedKey::ArrowRight | NamedKey::Enter) => {
                let (c, marked) = (std::mem::replace(c, Confirm::Paste(String::new())), *marked);
                let buttons = self.confirmation(&c).2;
                let step = if key == NamedKey::ArrowLeft { buttons.len() - 1 } else { 1 };
                let enter = key == NamedKey::Enter;
                self.overlay = Overlay::Confirm(c, if enter { marked } else { (marked + step) % buttons.len() });
                if enter {
                    self.act(buttons[marked].1.clone());
                }
            }
            (Overlay::Overview(s), NamedKey::Delete) => {
                let id = self.tabs.get(*s).map(|t| t.id);
                id.into_iter().for_each(|id| self.act(Action::CloseTab(id)));
            }
            _ => {}
        }
        self.redraw();
    }

    fn shortcut(&self, key: &Key) -> Option<Action> {
        let command = self.keys.find(self.mods, key)?;
        let free = match command.need {
            Need::Nothing => true,
            Need::Terminal => self.focus == Focus::Terminal,
            // Programs that fill the window have no history of ours.
            Need::History => self.focus == Focus::Terminal && !self.pane()?.mode().contains(TermMode::ALT_SCREEN),
            Need::Tabs => self.tabs.len() > 1,
            Need::Panes => self.tab()?.panes.len() > 1,
            Need::Agent => self.config.agent.enabled,
        };
        free.then(|| command.action.clone())
    }

    fn terminal_key(&mut self, event: &KeyEvent) {
        let Some(tab) = self.pane() else { return };
        if tab.session.ended {
            if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Enter) {
                self.close(tab.id, false);
            }
            return;
        }
        let plain = event.key_without_modifiers();
        let press = KeyPress {
            key: &event.logical_key,
            plain: &plain,
            text: event.text_with_all_modifiers().unwrap_or(""),
            location: event.location,
            state: event.state,
            repeat: event.repeat,
        };
        if event.state == ElementState::Released {
            // Told to programs that ask for it, but nothing the user typed.
            for pane in self.receivers().iter().filter_map(|id| self.find(*id)) {
                pane.session.write(input::encode(&press, self.mods, pane.mode()));
            }
            return;
        }
        let mods = self.mods;
        self.write(|mode| input::encode(&press, mods, mode));
        let modifier = matches!(event.logical_key, Key::Named(
            NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::AltGraph | NamedKey::Super | NamedKey::Meta | NamedKey::Hyper | NamedKey::CapsLock | NamedKey::NumLock
        ));
        // Ctrl opens links and Shift marks text, with the mouse.
        if self.config.window.hide_mouse && !modifier {
            self.show_mouse(false);
        }
    }

    fn ime(&mut self, event: Ime) {
        let (preedit, commit) = match event {
            Ime::Preedit(text, _) => (text, None),
            Ime::Commit(text) => (String::new(), Some(text)),
            _ => (String::new(), None),
        };
        if let Overlay::Palette(p) = &mut self.overlay {
            p.field.preedit = preedit;
            if let Some(t) = commit {
                p.field.insert(&t);
                self.palette_edited();
            }
            return self.redraw();
        }
        match self.focus {
            _ if self.button.is_some() => {}
            Focus::Terminal if self.copy_mode.is_some() => {}
            Focus::Terminal => {
                self.preedit = preedit;
                commit.into_iter().for_each(|t| self.write(|_| t.clone().into_bytes()));
            }
            Focus::Panel => {
                self.panel.field.preedit = preedit;
                commit.into_iter().for_each(|t| self.panel.field.insert(&t));
            }
            Focus::Search => {
                if let Some(s) = &mut self.search {
                    s.field.preedit = preedit;
                    if let Some(t) = commit {
                        s.field.insert(&t);
                        self.search_edited();
                    }
                }
            }
        }
        self.redraw();
    }

    // ---- The mouse

    fn hovered(&self) -> Option<usize> {
        let (x, y) = self.mouse?;
        self.hits.iter().rposition(|h| h.rect.contains(x, y))
    }

    pub fn action_at_mouse(&self) -> Action {
        self.hovered().map_or(Action::Nothing, |i| self.hits[i].action.clone())
    }

    /// The cell under the mouse in a pane, and which half of it.
    fn cell_at(&self, pane: &Pane, x: f32, y: f32) -> (Point<usize>, Side) {
        let (ox, oy) = self.origin(self.place_of(pane.id));
        let (cell, size) = (self.shape.cell, pane.session.size);
        let column = (x - ox) / cell.w;
        let side = if column >= size.cols as f32 || column.fract() > 0.5 { Side::Right } else { Side::Left };
        let line = ((y - oy) / cell.h).max(0.0) as usize;
        (Point::new(line.min(size.rows - 1), (column.max(0.0) as usize).min(size.cols - 1).into()), side)
    }

    pub fn point_at(&self, pane: &Pane, screen: &Screen<Proxy>, x: f32, y: f32) -> Point {
        viewport_to_point(screen.grid().display_offset(), self.cell_at(pane, x, y).0)
    }

    /// The program wants the mouse; Shift takes it back.
    fn program_has_mouse(&self, pane: &Pane) -> bool {
        !self.mods.shift_key() && !pane.session.ended && pane.mode().intersects(TermMode::MOUSE_MODE)
    }

    fn report(&self, pane: &Pane, button: u8, kind: MouseKind) {
        let Some((x, y)) = self.mouse else { return };
        let (p, _) = self.cell_at(pane, x, y);
        pane.session.write(input::mouse(button, kind, p.column.0, p.line, self.mods, pane.mode()));
    }

    /// The pane under the mouse, whether it is in use or not.
    fn hovered_pane(&self) -> Option<&Pane> {
        self.pane_at_mouse().and_then(|id| self.find(id))
    }

    fn show_mouse(&mut self, show: bool) {
        if self.mouse_hidden == show {
            self.mouse_hidden = !show;
            self.win.iter().for_each(|w| w.window.set_cursor_visible(show));
        }
    }

    fn moved(&mut self, x: f32, y: f32) {
        let before = self.hovered();
        self.mouse = Some((x, y));
        self.show_mouse(true);
        if before != self.hovered() {
            self.redraw();
        }
        match self.drag.clone() {
            Drag::Title(fx, fy) => {
                if (x - fx).abs().max((y - fy).abs()) > self.px(4.0) {
                    self.drag = Drag::None;
                    self.win.iter().for_each(|w| drop(w.window.drag_window()));
                }
            }
            Drag::Select => self.select_to(x, y),
            Drag::Report(button) => {
                let Some(pane) = self.pane() else { return };
                let (p, _) = self.cell_at(pane, x, y);
                if pane.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) && self.reported != (p.line, p.column.0) {
                    self.report(pane, button, MouseKind::Move);
                    self.reported = (p.line, p.column.0);
                }
            }
            Drag::Tab(id) => {
                let over = self.hits.iter().find_map(|h| match h.action {
                    Action::Tab(other) if other != id && h.rect.contains(x, h.rect.y) => Some((other, h.rect)),
                    _ => None,
                });
                if let (Some((other, r)), Some(from)) = (over, self.index(id))
                    && let Some(to) = self.index(other)
                    // Past its middle, or they would change places back and forth.
                    && (x > r.center().0) == (to > from)
                {
                    let tab = self.tabs.remove(from);
                    self.tabs.insert(to, tab);
                    self.active = to;
                    self.redraw();
                }
                if self.dragged_out() {
                    self.say(tr("Let go to open the tab in a new window."));
                }
            }
            Drag::Panel(offset) => {
                let width = (self.window_rect().w - (x - offset)) / self.shape.scale;
                self.panel.width = width.clamp(260.0, 2000.0);
                self.fit();
                self.redraw();
            }
            Drag::Scrollbar(grab) => self.drag_scrollbar(y - grab),
            Drag::Field => {
                let at = self.panel.field_at;
                self.win.iter_mut().for_each(|w| self.panel.field.drag(&mut w.text.fonts, x - at.x, y - at.y));
                self.redraw();
            }
            Drag::Transcript => {
                self.panel.drag(x, y);
                self.redraw();
            }
            Drag::SearchField => {
                if let (Some(w), Some(s)) = (&mut self.win, &mut self.search) {
                    s.field.drag(&mut w.text.fonts, x - s.field_at.x, y - s.field_at.y);
                }
                self.redraw();
            }
            Drag::Divider(divider) => {
                let gap = self.gap();
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.layout.drag(&divider, x - gap / 2.0, y - gap / 2.0, gap);
                }
                self.fit();
                self.redraw();
            }
            Drag::None => {
                if let Some(pane) = self.hovered_pane().filter(|_| matches!(self.action_at_mouse(), Action::Terminal(_))) {
                    let (p, _) = self.cell_at(pane, x, y);
                    if self.reported != (p.line, p.column.0) {
                        if self.program_has_mouse(pane) && pane.mode().contains(TermMode::MOUSE_MOTION) {
                            self.report(pane, 3, MouseKind::Move);
                        }
                        self.reported = (p.line, p.column.0);
                    }
                }
            }
            Drag::Click(_) => {}
        }
        self.update_link();
        self.update_cursor();
    }

    /// With Ctrl held, a link under the mouse can be opened.
    fn update_link(&mut self) {
        let link = (|| {
            if !self.mods.control_key() || !matches!(self.action_at_mouse(), Action::Terminal(_)) {
                return None;
            }
            let (x, y) = self.mouse?;
            let pane = self.hovered_pane()?;
            let (p, _) = self.cell_at(pane, x, y);
            let term = pane.session.term.lock();
            let (uri, place) = view::link_at(&term, viewport_to_point(term.grid().display_offset(), p))?;
            Some((pane.id, uri, place))
        })();
        if self.link != link {
            self.link = link;
            self.redraw();
        }
    }

    fn update_cursor(&self) {
        let Some(win) = &self.win else { return };
        use ResizeDirection::*;
        let icon = match (&self.drag, &self.action_at_mouse()) {
            _ if self.dragged_out() => CursorIcon::Grabbing,
            (Drag::Panel(_), _) | (_, Action::PanelEdge) => CursorIcon::ColResize,
            (Drag::Divider(Divider { beside, .. }), _) | (Drag::None, Action::Divider(Divider { beside, .. })) => {
                if *beside { CursorIcon::ColResize } else { CursorIcon::RowResize }
            }
            (_, Action::Resize(d)) => match d {
                North => CursorIcon::NResize,
                South => CursorIcon::SResize,
                East => CursorIcon::EResize,
                West => CursorIcon::WResize,
                NorthEast => CursorIcon::NeResize,
                NorthWest => CursorIcon::NwResize,
                SouthEast => CursorIcon::SeResize,
                SouthWest => CursorIcon::SwResize,
            },
            (_, Action::Terminal(_)) if self.link.is_some() => CursorIcon::Pointer,
            (_, Action::Terminal(_)) if self.hovered_pane().is_some_and(|p| !self.program_has_mouse(p)) => CursorIcon::Text,
            (_, Action::Field | Action::SearchField | Action::PaletteField) => CursorIcon::Text,
            (_, Action::Transcript) if self.mouse.is_some_and(|(x, y)| self.panel.over_text(x, y)) => CursorIcon::Text,
            _ => CursorIcon::Default,
        };
        win.window.set_cursor(icon);
    }

    fn select_to(&mut self, x: f32, y: f32) {
        if let Some(tab) = self.pane() {
            let (p, side) = self.cell_at(tab, x, y);
            let mut term = tab.session.term.lock();
            let p = viewport_to_point(term.grid().display_offset(), p);
            if let Some(s) = &mut term.selection {
                s.update(p, side);
            }
        }
        self.refresh();
    }

    /// Where a pane's scrollbar's place is, and its thumb.
    pub fn scrollbar(&self, pane: &Pane, r: Rect) -> Option<(Rect, Rect)> {
        self.scrollbar_of(&pane.session.term.lock(), r)
    }

    pub fn scrollbar_of(&self, term: &Screen<Proxy>, r: Rect) -> Option<(Rect, Rect)> {
        let (history, rows, offset) = (term.history_size() as f32, term.screen_lines() as f32, term.grid().display_offset() as f32);
        if history == 0.0 {
            return None;
        }
        let track = Rect::new(r.right() - self.px(12.0), r.y, self.px(12.0), r.h);
        let h = (track.h * rows / (history + rows)).max(self.px(28.0));
        let y = track.y + (track.h - h) * (1.0 - offset / history);
        Some((track, Rect::new(track.x, y, track.w, h)))
    }

    fn drag_scrollbar(&mut self, top: f32) {
        let Some(tab) = self.pane() else { return };
        let Some((track, thumb)) = self.scrollbar(tab, self.place_of(tab.id)) else { return };
        let part = ((top - track.y) / (track.h - thumb.h).max(1.0)).clamp(0.0, 1.0);
        let mut term = tab.session.term.lock();
        let wanted = ((1.0 - part) * term.history_size() as f32).round() as i32;
        let delta = wanted - term.grid().display_offset() as i32;
        term.scroll_display(Scroll::Delta(delta));
        drop(term);
        self.refresh();
    }

    fn pressed(&mut self, button: MouseButton) {
        self.input_at = Instant::now();
        self.button = None;
        let Some((x, y)) = self.mouse else { return };
        let action = self.action_at_mouse();
        let (at, px, py, n) = self.clicks;
        let again = at.elapsed() < Duration::from_millis(400) && (x - px).abs().max((y - py).abs()) < self.px(5.0);
        let clicks = if again && button == MouseButton::Left { n % 3 + 1 } else { 1 };
        self.clicks = (Instant::now(), x, y, clicks);
        match (button, action) {
            (_, Action::Terminal(id)) | (MouseButton::Right, Action::ToLine(id, _)) => {
                self.go_to_pane(id);
                self.update_link();
                self.terminal_pressed(button, x, y, clicks);
            }
            (MouseButton::Left, Action::Divider(d)) => self.drag = Drag::Divider(d),
            (MouseButton::Left, Action::PaletteField) => {}
            (MouseButton::Left, Action::Titlebar) if clicks == 2 => self.act(Action::Maximize),
            (MouseButton::Left, Action::Titlebar) => self.drag = Drag::Title(x, y),
            (MouseButton::Right, Action::Titlebar) => {
                self.win.iter().for_each(|w| w.window.show_window_menu(PhysicalPosition::new(x, y)));
            }
            (MouseButton::Left, Action::Resize(d)) => self.win.iter().for_each(|w| drop(w.window.drag_resize_window(d))),
            (MouseButton::Left, Action::Tab(id)) if matches!(self.overlay, Overlay::None) => {
                self.act(Action::Tab(id));
                self.focus(Focus::Terminal);
                self.drag = Drag::Tab(id);
            }
            (MouseButton::Middle, Action::Tab(id)) => self.act(Action::CloseTab(id)),
            (MouseButton::Left, Action::PanelEdge) => {
                let edge = self.panel_rect().map_or(x, |r| r.x);
                self.drag = Drag::Panel(x - edge);
            }
            (MouseButton::Left, Action::Scrollbar(id)) => {
                self.go_to_pane(id);
                let thumb = self.find(id).and_then(|p| self.scrollbar(p, self.place_of(id)));
                let Some((_, thumb)) = thumb else { return };
                let grab = if thumb.contains(x, y) { y - thumb.y } else { thumb.h / 2.0 };
                self.drag = Drag::Scrollbar(grab);
                self.drag_scrollbar(y - grab);
            }
            (MouseButton::Left, Action::Transcript) => {
                self.focus(Focus::Panel);
                self.panel.press(x, y, clicks);
                self.drag = Drag::Transcript;
            }
            (MouseButton::Left, Action::Field) => {
                self.focus(Focus::Panel);
                self.panel.unmark();
                let at = self.panel.field_at;
                self.win.iter_mut().for_each(|w| self.panel.field.press(&mut w.text.fonts, x - at.x, y - at.y, clicks));
                self.drag = Drag::Field;
            }
            (MouseButton::Left, Action::SearchField) => {
                self.focus(Focus::Search);
                if let (Some(w), Some(s)) = (&mut self.win, &mut self.search) {
                    s.field.press(&mut w.text.fonts, x - s.field_at.x, y - s.field_at.y, clicks);
                }
                self.drag = Drag::SearchField;
            }
            (MouseButton::Left, action) => self.drag = Drag::Click(action),
            _ => {}
        }
    }

    fn terminal_pressed(&mut self, button: MouseButton, x: f32, y: f32, clicks: u8) {
        self.focus(Focus::Terminal);
        if button == MouseButton::Left && self.copy_mode.take().is_some() {
            self.redraw();
        }
        if button == MouseButton::Left && let Some((_, uri, _)) = &self.link {
            self.drag = Drag::Click(Action::OpenLink(uri.clone()));
            return;
        }
        let Some(tab) = self.pane() else { return };
        if self.program_has_mouse(tab) {
            let n = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            self.report(tab, n, MouseKind::Press);
            self.drag = Drag::Report(n);
            return;
        }
        let (p, side) = self.cell_at(tab, x, y);
        match button {
            MouseButton::Left => {
                let mut term = tab.session.term.lock();
                let p = viewport_to_point(term.grid().display_offset(), p);
                if clicks == 3 && self.mods.control_key() {
                    let line = term.id(p.line);
                    drop(term);
                    return self.select_output(line);
                }
                if let (true, Some(s)) = (self.mods.shift_key(), &mut term.selection) {
                    s.update(p, side);
                } else {
                    let kind = match clicks {
                        2 => SelectionType::Semantic,
                        3 => SelectionType::Lines,
                        _ if self.mods.alt_key() => SelectionType::Block,
                        _ => SelectionType::Simple,
                    };
                    term.selection = Some(Selection::new(kind, p, side));
                }
                drop(term);
                self.drag = Drag::Select;
                self.redraw();
            }
            MouseButton::Middle => {
                if let Some(text) = self.clipboard.as_mut().and_then(Clipboard::marked) {
                    self.paste(text);
                }
            }
            MouseButton::Right => {
                let term = tab.session.term.lock();
                let p = viewport_to_point(term.grid().display_offset(), p);
                let link = view::link_at(&term, p).map(|(uri, _)| uri);
                let line = (!term.alternate()).then(|| term.id(p.line));
                let output = line.filter(|l| term.blocks.at(*l).is_some_and(|b| blocks::range(&term, b).is_some()));
                drop(term);
                self.act(Action::Menu(MenuKind::Context { x, y, link, output }));
            }
            _ => {}
        }
    }

    /// A tab, a good bit away from the window.
    fn dragged_out(&self) -> bool {
        let (r, far) = (self.window_rect(), self.px(24.0));
        let out = self.mouse.is_some_and(|(x, y)| x < -far || y < -far || x > r.w + far || y > r.h + far);
        out && self.tabs.len() > 1 && matches!(self.drag, Drag::Tab(id) if self.can_leave(Some(id)))
    }

    fn released(&mut self, button: MouseButton) {
        if button == MouseButton::Left && self.dragged_out() {
            self.drag = Drag::None;
            self.toast = None;
            return self.move_away(To::New);
        }
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Click(action) if button == MouseButton::Left => {
                let opens_link = matches!(&action, Action::OpenLink(u) if self.link.as_ref().is_some_and(|(_, l, _)| l == u));
                if opens_link || self.action_at_mouse() == action {
                    // Choosing something in a menu closes it.
                    if matches!(self.overlay, Overlay::Menu(..)) && !matches!(action, Action::Nothing | Action::Zoom(_)) {
                        self.overlay = Overlay::None;
                    }
                    self.act(action);
                }
            }
            Drag::Select => {
                self.clicked_in_prompt();
                self.selected();
            }
            Drag::Transcript => {
                let text = self.panel.marked();
                self.marked(text);
            }
            Drag::Report(n) => self.pane().into_iter().for_each(|p| self.report(p, n, MouseKind::Release)),
            _ => {}
        }
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        let cell = self.cell().1 as f32;
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / cell,
        };
        if matches!(self.overlay, Overlay::Settings(_)) {
            return self.scroll_settings(lines * cell);
        }
        let action = self.action_at_mouse();
        if action == Action::Field && self.panel.field.scroll_by(lines * cell) {
            return self.redraw();
        }
        if matches!(action, Action::Transcript | Action::Insert(_) | Action::CopyText(_) | Action::ShowSent(_) | Action::Answer(_) | Action::Explain | Action::ExplainScreen)
            && matches!(self.overlay, Overlay::None)
        {
            self.panel.scroll_by(lines * cell);
            return self.redraw();
        }
        if !matches!(action, Action::Terminal(_) | Action::Scrollbar(_) | Action::ToLine(..)) {
            return;
        }
        if self.mods.control_key() {
            self.wheel += lines / 3.0;
            let steps = self.wheel.trunc();
            self.wheel -= steps;
            if steps != 0.0 {
                self.set_zoom(steps.signum() as i8);
            }
            return;
        }
        self.wheel += lines;
        let whole = self.wheel.trunc();
        self.wheel -= whole;
        let n = whole as i32;
        let Some(tab) = self.hovered_pane().filter(|_| n != 0) else { return };
        let mode = tab.mode();
        if self.program_has_mouse(tab) {
            // One report per notch, as other terminals do.
            for _ in 0..(n.unsigned_abs() as usize).div_ceil(3) {
                self.report(tab, if n > 0 { 64 } else { 65 }, MouseKind::Press);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !self.mods.shift_key() {
            let start = if mode.contains(TermMode::APP_CURSOR) { "\x1bO" } else { "\x1b[" };
            let key = format!("{start}{}", if n > 0 { 'A' } else { 'B' });
            tab.session.write(key.repeat(n.unsigned_abs() as usize).into_bytes());
        } else {
            tab.session.term.lock().scroll_display(Scroll::Delta(n));
            self.refresh();
        }
    }

    // ---- What happens elsewhere

    fn session_event(&mut self, id: u64, event: SessionEvent) {
        let Some(i) = self.tab_of(id) else { return };
        let shown = i == self.active;
        let active = shown && self.tabs[i].active == id;
        let seen = shown && self.focused && (active || !self.tabs[i].zoomed);
        let offers = self.config.agent.enabled && self.config.agent.offer_help;
        let Some(tab) = self.find_mut(id) else { return };
        match event {
            SessionEvent::Wakeup => {
                if active && let (Some(mode), Some(pane)) = (&mut self.copy_mode, self.tabs.get_mut(i).map(Tab::pane_mut)) {
                    mode.text_changed(&mut pane.session.term.lock());
                }
                if shown || matches!(self.overlay, Overlay::Overview(_)) {
                    let next = self.drawn_at + FRAME;
                    if Instant::now() >= next {
                        self.refresh();
                    } else {
                        self.redraw_at.get_or_insert(next);
                    }
                }
            }
            SessionEvent::Title(title) => {
                // Emoji may say that they are to be in colour.
                let seen = |c: &char| !c.is_control() && (!answer::invisible(*c) || matches!(c, '\u{fe0e}' | '\u{fe0f}'));
                tab.title = title.map(|t| t.chars().filter(seen).take(300).collect());
                if active {
                    self.update_title();
                }
                self.redraw();
            }
            SessionEvent::Bell => {
                tab.bell = !active;
                if !self.focused {
                    self.win.iter().for_each(|w| w.window.request_user_attention(Some(UserAttentionType::Informational)));
                }
                self.redraw();
            }
            SessionEvent::ClipboardStore(kind, text) => {
                // Only the window in use may change the clipboard.
                if let Some(c) = self.clipboard.as_mut().filter(|_| self.focused && active) {
                    match kind {
                        alacritty_terminal::term::ClipboardType::Clipboard => c.copy(text),
                        alacritty_terminal::term::ClipboardType::Selection => c.mark(text),
                    }
                }
            }
            SessionEvent::CommandStarted => {
                tab.running = Some(Instant::now());
                tab.offer = false;
                self.redraw();
            }
            SessionEvent::Moved => {
                // The title was that of the other computer.
                (tab.running, tab.offer, tab.title) = (None, false, None);
                self.redraw();
            }
            SessionEvent::CommandEnded(mut finished) => {
                let took = tab.running.take().map_or(Duration::ZERO, |t| t.elapsed());
                (tab.took, tab.progress) = (took, None);
                tab.offer = offers && finished.failed();
                let after = Duration::from_secs(self.config.terminal.notify_after);
                if !seen && !after.is_zero() && took >= after && !finished.private {
                    self.notify_finished(&finished, took);
                }
                let Some(tab) = self.find_mut(id) else { return };
                finished.id = tab.ran.back().map_or(1, |f| f.id + 1);
                if tab.ran.len() == REMEMBERED {
                    tab.ran.pop_front();
                }
                tab.ran.push_back(finished);
                // It may have been cd.
                self.to_save = true;
                if active {
                    self.panel.command_ended();
                }
                self.redraw();
            }
            SessionEvent::Notify { title, body } => {
                if !seen {
                    let title = title.unwrap_or_else(|| tab.title());
                    self.notify(&title, &body);
                }
            }
            SessionEvent::Progress(p) => {
                tab.progress = (p != Progress::None).then(|| (p, Instant::now()));
                self.redraw();
            }
            SessionEvent::Exited { stay } => {
                tab.session.ended = true;
                if stay { self.redraw() } else { self.close(id, false) }
            }
        }
    }

    fn agent_event(&mut self, event: acp::Event) {
        let wants = matches!(event, acp::Event::Permission(_));
        self.agent.on_event(event);
        if wants {
            self.panel.asked = Some(Instant::now());
            self.panel.scroll = 0.0;
            if !self.panel.open {
                self.say(tr("The agent wants your approval."));
            }
            if !self.focused {
                self.win.iter().for_each(|w| w.window.request_user_attention(Some(UserAttentionType::Informational)));
            }
        }
        self.redraw();
    }

    // ---- Drawing and time

    fn draw(&mut self, events: &ActiveEventLoop) {
        if self.exit || self.tabs.is_empty() {
            return;
        }
        (self.redraw_at, self.frame_at) = (None, None);
        (self.drawn_at, self.rested) = (Instant::now(), false);
        self.look_at_window();
        let overview = matches!(self.overlay, Overlay::Overview(_));
        for (i, tab) in self.tabs.iter().enumerate().filter(|(i, _)| *i == self.active || overview) {
            debug_assert!(i == self.active || overview);
            tab.panes.iter().for_each(|p| p.session.drawing());
        }
        // The scrollbar comes and goes with the history, and the command at
        // the top with the text.
        let other = |p: &Pane| p.around != self.around(p);
        let new_around = self.places().0.iter().filter_map(|(id, _)| self.find(*id)).any(other);
        let all = self.all.take() || new_around || overview || self.hints.is_some();
        let trace = self.trace.then(cpu);
        let radius = if self.filling() { 0.0 } else { self.config.window.corner_radius * self.shape.scale };
        // A second time when the glyphs did not fit in the atlas.
        for all in [all, true] {
            // Out of self, so that frame() can use both.
            let Some(mut win) = self.win.take() else { return };
            let mut hits = std::mem::take(&mut self.hits);
            if all {
                hits.clear();
                win.scene.clear();
            } else {
                win.scene.clear_live();
            }
            let mut ui = Ui { scene: &mut win.scene, text: &mut win.text, hits: &mut hits, scale: self.shape.scale, mouse: self.mouse };
            if all { self.frame(&mut ui) } else { self.live(&mut ui) }
            self.hits = hits;
            let uploads = win.text.uploads();
            let fitted = uploads.is_some();
            if win.text.wants_fonts() {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    // Nobody is there if the window has closed.
                    let _ = proxy.send_event(UserEvent::Fonts(Box::new(Installed::find())));
                });
            }
            win.gpu.upload(uploads.into_iter().flatten());
            self.win = Some(win);
            if fitted {
                break;
            }
        }
        let at = match (&self.focus, &self.search) {
            _ if matches!(self.overlay, Overlay::Palette(_)) => self.palette_cursor(),
            (Focus::Panel, _) => self.panel.cursor_at,
            (Focus::Search, Some(s)) => s.cursor_at,
            _ => self.cursor_at,
        };
        self.tell_reader();
        let Some(win) = &mut self.win else { return };
        if self.ime_at != at {
            self.ime_at = at;
            win.window.set_ime_cursor_area(PhysicalPosition::new(at.x, at.y), PhysicalSize::new(at.w.max(1.0), at.h));
        }
        let built = trace.map(|t| (t, cpu()));
        let drawn = win.gpu.draw(&mut win.scene, radius);
        if let Some((start, built)) = built {
            eprintln!("frame: {} us to build, {} us to send", (built - start).as_micros(), (cpu() - built).as_micros());
        }
        match drawn {
            Drawn::Yes | Drawn::Hidden => {}
            Drawn::Again => self.redraw(),
            Drawn::Lost => {
                win.text.reset();
                match Painter::new(events, win.window.clone(), &self.config.gpu, None) {
                    Ok(gpu) => {
                        win.gpu = gpu;
                        self.redraw();
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.exit = true;
                    }
                }
            }
        }
    }

    /// When something changes by itself.
    fn next_change(&self) -> Option<Instant> {
        let now = Instant::now();
        let since = self.input_at.elapsed();
        let blinks = match self.focus {
            _ if matches!(self.overlay, Overlay::Palette(_)) => true,
            Focus::Terminal => self.pane().is_some_and(|t| t.session.term.lock().cursor_style().blinking),
            _ => true,
        };
        let blink = (blinks && self.focused && since < BLINK_FOR + BLINK).then(|| {
            let n = since.as_millis() / BLINK.as_millis() + 1;
            self.input_at + BLINK * n as u32
        });
        let progress = self.tabs.iter().flat_map(|t| &t.panes).filter_map(|p| p.progress).map(|(_, t)| t + STALE).min();
        let working = self.tabs.iter().any(|t| t.progress() == Some(Progress::Busy));
        let beat = (working || self.panel.open && self.agent.busy()).then(|| {
            let n = self.started.elapsed().as_millis() / BEAT.as_millis() + 1;
            self.started + BEAT * n as u32
        });
        let autoscroll = (self.drag == Drag::Select && self.outside() != 0).then(|| now + AUTOSCROLL);
        // Not more often than other things are drawn.
        let frame = self.frame_at.filter(|_| !self.covered).map(|t| t.max(self.drawn_at + FRAME));
        let rest = (!self.rested).then(|| self.drawn_at + REST);
        [blink, beat, progress, autoscroll, frame, rest, self.redraw_at, self.toast.as_ref().map(|(_, t)| *t), self.reader_waits()].into_iter().flatten().min()
    }

    /// Gives back the memory that is only needed while much goes on.
    fn rest(&mut self) {
        self.rested = true;
        if let Some(win) = &mut self.win {
            win.gpu.rest();
        }
        // What has been freed is kept for the next time, unless one asks. From
        // every thread: the terminals', and those that have ended.
        // SAFETY: it may be called at any time.
        unsafe { libc::malloc_trim(0) };
    }

    /// Lines to scroll while marking text past the edge of the window.
    fn outside(&self) -> i32 {
        let Some((_, y)) = self.mouse else { return 0 };
        let r = self.pane().map_or_else(|| self.terminal_rect(), |p| self.place_of(p.id));
        let cell = self.cell().1 as f32;
        if y < r.y {
            1 + ((r.y - y) / cell) as i32
        } else if y >= r.bottom() {
            -1 - ((y - r.bottom()) / cell) as i32
        } else {
            0
        }
    }

    fn time_passed(&mut self) {
        // The picture that comes says when the next one is, if it is seen.
        self.frame_at.take_if(|t| *t <= Instant::now());
        if self.reader_waits().is_some_and(|t| t <= Instant::now()) {
            self.tell_reader();
        }
        if self.toast.as_ref().is_some_and(|(_, t)| *t <= Instant::now()) {
            self.toast = None;
            self.redraw();
        }
        for pane in self.tabs.iter_mut().flat_map(|t| &mut t.panes) {
            if pane.progress.is_some_and(|(_, t)| t.elapsed() >= STALE) {
                pane.progress = None;
                self.all.set(true);
            }
        }
        let working = self.agent.busy() || self.tabs.iter().any(|t| t.progress() == Some(Progress::Busy));
        // The fields have cursors of their own.
        if self.focus != Focus::Terminal || working || matches!(self.overlay, Overlay::Palette(_)) {
            self.redraw();
        }
        if self.drag == Drag::Select && let Some((x, y)) = self.mouse && self.outside() != 0 {
            self.scroll(Scroll::Delta(self.outside()));
            self.select_to(x, y);
        }
        self.refresh();
    }
}

/// How long this thread has worked.
fn cpu() -> Duration {
    let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
    Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.win.is_none() && let Err(e) = self.open_window(events) {
            self.error = Some(e);
            events.exit();
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            self.time_passed();
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Session(id, e) => self.session_event(id, e),
            UserEvent::Keeper(e) => self.keeper_event(e),
            UserEvent::Agent(e) => self.agent_event(e),
            UserEvent::Config => self.reload(),
            UserEvent::Light(light) => {
                self.light = light;
                self.set_theme();
            }
            UserEvent::Fonts(fonts) => {
                if self.win.as_mut().is_some_and(|w| w.text.complete(*fonts)) {
                    self.redraw();
                }
            }
            UserEvent::Dropped(what, at) => self.dropped(what, at),
            UserEvent::Reader(e) => self.reader_event(e.window_event),
            UserEvent::Containers(names) => {
                self.containers = names;
                self.redraw();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        if let (Some(reader), Some(win)) = (&mut self.reader, &self.win) {
            reader.adapter.process_event(&win.window, &event);
        }
        match event {
            WindowEvent::RedrawRequested => self.draw(events),
            WindowEvent::CloseRequested => self.close_window(),
            WindowEvent::Resized(size) => {
                self.win.iter_mut().for_each(|w| w.gpu.resize(size.width, size.height));
                self.look_at_window();
                self.fit();
                self.redraw();
            }
            WindowEvent::Occluded(covered) => {
                self.covered = covered;
                self.refresh();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.set_font_size(),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.look_for_update();
                self.input_at = Instant::now();
                if self.focus == Focus::Terminal && let Some(pane) = self.pane() {
                    pane.report_focus(focused);
                }
                self.redraw();
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.mods = mods.state();
                self.update_link();
                self.update_cursor();
            }
            // Keys that were already down when the window got the keyboard.
            WindowEvent::KeyboardInput { is_synthetic: true, .. } => {}
            WindowEvent::KeyboardInput { event, .. } => self.key(event),
            WindowEvent::Ime(event) => self.ime(event),
            WindowEvent::CursorMoved { position, .. } => self.moved(position.x as f32, position.y as f32),
            // In X11, one at a time, and nobody says where.
            WindowEvent::DroppedFile(path) => {
                if matches!(self.overlay, Overlay::None) {
                    self.focus(Focus::Terminal);
                    self.drop_files(&[path.into_os_string().into_vec()]);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                // A drag goes on outside the window.
                if self.drag == Drag::None {
                    self.mouse = None;
                    self.update_link();
                    self.redraw();
                }
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button, .. } => self.pressed(button),
            WindowEvent::MouseInput { button, .. } => self.released(button),
            WindowEvent::MouseWheel { delta, .. } => self.wheel(delta),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.to_save && self.saved_at.elapsed() > SAVE {
            self.save();
        }
        if self.exit {
            events.exit();
        }
        if !self.rested && self.drawn_at.elapsed() >= REST {
            self.rest();
        }
        events.set_control_flow(match self.next_change() {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.save();
        if !self.exit {
            // Not the user's idea: the desktop has gone away.
            self.lose();
        }
        // Before the event loop and its connection to the screen.
        self.tabs.clear();
        self.clipboard = None;
        self.reader = None;
        self.win = None;
    }
}

/// An entry in a menu. None as action: a line between.
pub struct Item {
    pub label: String,
    pub keys: String,
    pub action: Option<Action>,
}

impl App {
    pub fn menu(&self, kind: &MenuKind) -> Vec<Item> {
        // With the keys of the command that has this name, if there is one.
        let item = |label: &str, name: &str, action| Item { label: label.into(), keys: self.keys.show(name), action: Some(action) };
        let line = || Item { label: String::new(), keys: String::new(), action: None };
        let agent = self.config.agent.enabled;
        let mut out = Vec::new();
        match kind {
            MenuKind::New => {
                out.push(item(tr("New tab"), "new-tab", Action::NewTab));
                out.push(item(tr("New window"), "new-window", Action::NewWindow));
                out.push(line());
                out.push(item(tr("New pane to the right"), "split-right", Action::Split(true)));
                out.push(item(tr("New pane below"), "split-down", Action::Split(false)));
                if !self.closed.is_empty() {
                    out.push(line());
                    out.push(item(tr("Reopen closed tab"), "reopen-tab", Action::Reopen));
                }
                if !self.containers.is_empty() {
                    out.push(line());
                    out.extend(self.containers.iter().map(|c| Item { keys: "distrobox".into(), ..item(c, "", Action::Container(c.clone())) }));
                }
            }
            MenuKind::Main => {
                out.push(item(tr("Larger text"), "larger-text", Action::Zoom(1)));
                out.push(item(tr("Smaller text"), "smaller-text", Action::Zoom(-1)));
                out.push(item(tr("Normal size"), "normal-text", Action::Zoom(0)));
                out.push(line());
                out.push(item(tr("Search"), "search", Action::Search));
                out.push(item(tr("Select all"), "select-all", Action::SelectAll));
                out.push(item(tr("Copy the last output"), "copy-output", Action::CopyOutput));
                if agent {
                    out.push(item(tr("Explain"), "explain", Action::Explain));
                }
                out.push(line());
                out.push(item(tr("All commands"), "commands", Action::Palette));
                out.push(item(tr("Full screen"), "full-screen", Action::Fullscreen));
                out.push(item(tr("Settings"), "settings", Action::Settings));
                out.push(item(tr("Keyboard shortcuts"), "help", Action::Help));
            }
            MenuKind::Context { link, output, .. } => {
                if let Some(uri) = link {
                    let open = item(tr("Open link"), "", Action::OpenLink(uri.clone()));
                    out.push(Item { keys: tr("Ctrl+click").into(), ..open });
                    out.push(item(tr("Copy link"), "", Action::CopyText(uri.clone())));
                    out.push(line());
                }
                let marked = self.pane().is_some_and(|t| t.session.term.lock().selection.as_ref().is_some_and(|s| !s.is_empty()));
                if marked {
                    out.push(item(tr("Copy"), "copy", Action::Copy));
                }
                out.push(item(tr("Paste"), "paste", Action::Paste));
                if let Some(line) = output {
                    out.push(item(tr("Copy the command's output"), "", Action::CopyOutputAt(*line)));
                    out.push(item(tr("Select the command's output"), "", Action::SelectOutputAt(*line)));
                }
                if agent {
                    out.push(line());
                    let label = if marked { tr("Explain selection") } else { tr("Explain") };
                    out.push(item(label, "explain", Action::Explain));
                }
                out.push(line());
                out.push(item(tr("New pane to the right"), "split-right", Action::Split(true)));
                out.push(item(tr("New pane below"), "split-down", Action::Split(false)));
                if self.pane().is_some_and(|p| p.session.server().is_some()) {
                    out.push(item(tr("Same server: new tab"), "server-tab", Action::OnServer(None)));
                    out.push(item(tr("Same server: new pane to the right"), "server-right", Action::OnServer(Some(true))));
                }
                if self.tab().is_some_and(|t| t.panes.len() > 1) {
                    out.push(item(tr("Close the pane"), "close", Action::Close));
                }
            }
        }
        out
    }

    pub fn make_sure(&mut self, c: Confirm) {
        // The one that loses nothing, if there is one.
        let buttons = self.confirmation(&c).2;
        let marked = buttons.iter().position(|b| b.1 == Action::KeepRunning).unwrap_or(buttons.len() - 1);
        self.overlay = Overlay::Confirm(c, marked);
        self.redraw();
    }

    /// Heading, text, and the buttons.
    pub fn confirmation(&self, c: &Confirm) -> (String, String, Vec<(&'static str, Action)>) {
        let (heading, text, go) = self.question(c);
        let mut buttons = vec![(tr("Cancel"), Action::CloseOverlay), (go, Action::Confirm)];
        if let Confirm::Close(_, _, true) | Confirm::Window(_, true) = c {
            buttons.insert(1, (tr("Let it go on"), Action::KeepRunning));
        }
        (heading, text, buttons)
    }

    fn question(&self, c: &Confirm) -> (String, String, &'static str) {
        match c {
            Confirm::Close(id, programs, can) => (
                if self.index(*id).is_some() { tr("Close the tab?") } else { tr("Close the pane?") }.into(),
                running(programs, *can),
                if *can { tr("End it") } else { tr("Close") },
            ),
            Confirm::Replace(name) => {
                (fill("Replace {name}?", &[("name", name)]), tr("Tabs have already been saved under that name. What you have changed in the file yourself goes away.").into(), tr("Replace"))
            }
            Confirm::Window(programs, can) => (tr("Close the window?").into(), running(programs, *can), if *can { tr("End it") } else { tr("Close") }),
            Confirm::Paste(text) => {
                const SHOWN: usize = 8;
                let mut lines: Vec<String> = text.lines().take(SHOWN).map(|l| question::first_line(l, 80)).collect();
                let count = text.lines().count();
                if count > SHOWN {
                    lines.push(fill("… and {n} more lines", &[("n", &(count - SHOWN))]));
                }
                (
                    if count > 1 { tr("Paste several lines?") } else { tr("Paste a whole line?") }.into(),
                    format!("{}\n\n{}", tr("The program in the terminal may run each line at once."), lines.join("\n")),
                    tr("Paste"),
                )
            }
        }
    }
}

/// `can`: go on in the background.
fn running(programs: &[String], can: bool) -> String {
    let mut names = programs.to_vec();
    names.sort();
    names.dedup();
    match names.as_slice() {
        [one] if can => fill("{name} is running. It can go on in the background, and you get it back in the next window that you open.", &[("name", one)]),
        all if can => fill("Programs are running: {names}. They can go on in the background, and you get them back in the next window that you open.", &[("names", &all.join(", "))]),
        [one] => fill("{name} is running and will be ended.", &[("name", one)]),
        all => fill("Programs are running and will be ended: {names}.", &[("names", &all.join(", "))]),
    }
}
