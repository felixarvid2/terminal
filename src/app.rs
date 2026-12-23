//! The window: tabs, keys, the mouse, and what each button does. How it all
//! looks is in frame.rs.

use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    grid::{Dimensions, Scroll},
    index::{Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, search::Match, viewport_to_point},
    vte::ansi::Rgb,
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
    agent::{
        Agent,
        acp,
        answer,
        question::{self, Finished, Place, Question},
    },
    clipboard::Clipboard,
    config::{self, Config},
    field::{Did, Field},
    gfx::{Drawn, Gpu, Rect, Scene},
    input::{self, KeyPress, MouseKind},
    panel::Panel,
    search::Index,
    session::{Session, SessionEvent, Size},
    shell::{self, Launch},
    text::{Cell, Fonts, POINT, Text},
    theme::Theme,
    ui::{Action, Hit, MenuKind, Ui},
    view,
    words::{sv, tr},
};

pub const APP_ID: &str = "lfs.ainative.Terminal";

pub enum UserEvent {
    Session(u64, SessionEvent),
    Agent(acp::Event),
    Containers(Vec<String>),
}

/// What the command line asked for.
#[derive(Default)]
pub struct Options {
    pub command: Vec<String>,
    pub cwd: Option<PathBuf>,
}

pub struct Tab {
    pub id: u64,
    pub session: Session,
    title: Option<String>,
    pub last: Option<Finished>,
    /// The last command failed, and nobody has said no to an explanation.
    pub offer: bool,
    running: bool,
    pub bell: bool,
    pub view: view::View,
}

impl Tab {
    pub fn title(&self) -> String {
        match &self.title {
            Some(t) if !t.trim().is_empty() => t.trim().to_string(),
            _ => self.session.launch.name().to_string(),
        }
    }

    fn mode(&self) -> TermMode {
        *self.session.term.lock().mode()
    }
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
    pub gpu: Gpu,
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
    Tab(u64, String),
    Window(Vec<String>),
    Paste(String),
}

pub enum Overlay {
    None,
    Menu(MenuKind, Option<usize>),
    /// The tabs in miniature, and the marked one.
    Overview(usize),
    Help,
    Confirm(Confirm),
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
    Tab(u64),
    Panel(f32),
    Scrollbar(f32),
    Field,
    SearchField,
}

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    pub config: Config,
    pub theme: Theme,
    options: Options,
    pub win: Option<Win>,
    pub shape: Shape,
    pub gpu_name: String,
    /// On their way, until there is a window.
    fonts: Option<std::thread::JoinHandle<Fonts>>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    pub agent: Agent,
    pub panel: Panel,
    pub search: Option<Search>,
    pub overlay: Overlay,
    pub focus: Focus,
    /// The window has the keyboard.
    pub focused: bool,
    pub containers: Vec<String>,
    pub toast: Option<(String, Instant)>,
    /// Points added to the font size.
    pub zoom: f32,
    clipboard: Option<Clipboard>,
    pub hits: Vec<Hit>,
    pub mouse: Option<(f32, f32)>,
    mods: ModifiersState,
    drag: Drag,
    clicks: (Instant, f32, f32, u8),
    /// Parts of a line that the touchpad has scrolled.
    wheel: f32,
    /// The last cell that was reported to a program.
    reported: (usize, usize),
    pub link: Option<(String, Match)>,
    pub preedit: String,
    pub cursor_at: Rect,
    ime_at: Rect,
    /// The keyboard or the mouse was used: the cursor shows.
    input_at: Instant,
    drawn_at: Instant,
    redraw_at: Option<Instant>,
    /// Something besides the terminal is to be drawn anew.
    all: std::cell::Cell<bool>,
    /// There is history to scroll in.
    pub scrolls: bool,
    pub started: Instant,
    exit: bool,
    error: Option<String>,
    /// AI_TERMINAL_TRACE is set: say how long every picture took (tests/speed.py).
    trace: bool,
}

const BLINK: Duration = Duration::from_millis(550);
const BLINK_FOR: Duration = Duration::from_secs(10);
const BEAT: Duration = Duration::from_millis(400);
const TOAST: Duration = Duration::from_secs(5);
const FRAME: Duration = Duration::from_millis(6);
const AUTOSCROLL: Duration = Duration::from_millis(40);

impl App {
    pub fn new(proxy: EventLoopProxy<UserEvent>, options: Options) -> Self {
        let (config, problem) = config::load();
        let now = Instant::now();
        Self {
            proxy,
            theme: Theme::new(&config.colors),
            options,
            win: None,
            fonts: {
                let font = config.font.clone();
                std::thread::Builder::new().name("fonts".into()).spawn(move || Fonts::find(&font)).ok()
            },
            gpu_name: String::new(),
            shape: Shape { w: 1.0, h: 1.0, scale: 1.0, maximized: false, fullscreen: false, cell: Cell::default() },
            tabs: Vec::new(),
            active: 0,
            next_id: 0,
            agent: Agent::new(),
            panel: Panel::new(config.agent.panel_width),
            search: None,
            overlay: Overlay::None,
            focus: Focus::Terminal,
            focused: true,
            containers: Vec::new(),
            toast: problem.map(|p| (p, now + 3 * TOAST)),
            zoom: 0.0,
            clipboard: None,
            hits: Vec::new(),
            mouse: None,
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
            redraw_at: None,
            all: std::cell::Cell::new(true),
            scrolls: false,
            started: now,
            exit: false,
            error: None,
            trace: std::env::var_os("AI_TERMINAL_TRACE").is_some(),
            config,
        }
    }

    /// Why the window could not be opened.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn open_window(&mut self, events: &ActiveEventLoop) -> Result<(), String> {
        let c = &self.config.window;
        let mut attributes = Window::default_attributes()
            .with_title("Terminal")
            .with_inner_size(LogicalSize::new(c.width, c.height))
            .with_min_inner_size(LogicalSize::new(360.0, 200.0))
            .with_decorations(false)
            .with_transparent(true)
            .with_name(APP_ID, "ai-terminal");
        if let Some(token) = events.read_token_from_env() {
            // Not for the programs in the terminal.
            startup_notify::reset_activation_token_env();
            attributes = attributes.with_activation_token(token);
        }
        let window = Arc::new(events.create_window(attributes).map_err(|e| e.to_string())?);
        window.set_ime_allowed(true);
        let fonts = self.fonts.take().and_then(|f| f.join().ok()).unwrap_or_else(|| Fonts::find(&self.config.font));
        let text = Text::new(fonts, &self.config.font, window.scale_factor() as f32);
        self.look_at(&window, text.cell);
        // The shell gets going while the graphics driver does.
        let launch = match self.options.command.as_slice() {
            [] => self.shell(),
            argv => Launch::command(argv),
        };
        let cwd = self.options.cwd.take().or_else(|| std::env::current_dir().ok());
        self.open_tab(launch, cwd);
        if self.tabs.is_empty() {
            return Err(self.toast.take().map(|(t, _)| t).unwrap_or_default());
        }
        let gpu = Gpu::new(events, window.clone(), &self.config.gpu, true)?;
        self.clipboard = Some(Clipboard::new(&events.owned_display_handle()));
        self.gpu_name = gpu.name.clone();
        self.win = Some(Win { window, gpu, text, scene: Scene::new() });
        self.look_at_window();
        self.update_title();
        self.redraw();
        Ok(())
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

    fn px(&self, v: f32) -> f32 {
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

    /// The grid's upper left corner.
    pub fn grid_origin(&self) -> (f32, f32) {
        let r = self.terminal_rect();
        (r.x + self.px(1.0), r.y + self.px(2.4))
    }

    fn grid_size(&self) -> Size {
        let (r, cell) = (self.terminal_rect(), self.shape.cell);
        let (x, y) = self.grid_origin();
        Size {
            cols: (((r.right() - x) / cell.w) as usize).clamp(2, 4000),
            rows: (((r.bottom() - y) / cell.h) as usize).clamp(1, 2000),
        }
    }

    pub fn tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn redraw(&self) {
        self.all.set(true);
        self.refresh();
    }

    /// Only the terminal has changed.
    fn refresh(&self) {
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

    // ---- Tabs

    fn shell(&self) -> Launch {
        Launch::shell(&self.config.terminal.shell, self.config.terminal.shell_integration)
    }

    fn cell(&self) -> (u32, u32) {
        (self.shape.cell.w as u32, self.shape.cell.h as u32)
    }

    fn open_tab(&mut self, launch: Launch, cwd: Option<PathBuf>) {
        let id = self.next_id;
        self.next_id += 1;
        let proxy = self.proxy.clone();
        let notify = move |e| drop(proxy.send_event(UserEvent::Session(id, e)));
        let name = launch.name().to_string();
        match Session::start(&self.config.terminal, launch, cwd, self.grid_size(), self.cell(), notify) {
            Ok(session) => {
                let at = (self.active + 1).min(self.tabs.len());
                let tab = Tab { id, session, title: None, last: None, offer: false, running: false, bell: false, view: view::View::new() };
                self.tabs.insert(at, tab);
                self.activate(at);
            }
            Err(e) => self.say(format!("{name}: {e}")),
        }
    }

    fn new_tab(&mut self) {
        let launch = self.shell();
        let cwd = self.cwd();
        self.open_tab(launch, cwd);
    }

    fn cwd(&self) -> Option<PathBuf> {
        self.tab().and_then(|t| t.session.cwd())
    }

    fn activate(&mut self, index: usize) {
        if let Some(old) = self.tab()
            && self.active != index
            && self.focused
        {
            report_focus(old, false);
        }
        self.active = index.min(self.tabs.len().saturating_sub(1));
        self.link = None;
        self.preedit.clear();
        if self.focus == Focus::Terminal && let Some(tab) = self.tab() {
            report_focus(tab, self.focused);
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.bell = false;
        }
        if let Some(s) = &mut self.search {
            // Another terminal, another text.
            s.index = Index::default();
            s.index.look_for(&s.field.text(), s.expression);
        }
        self.panel.attach = None;
        self.fit();
        self.update_title();
        self.redraw();
    }

    /// The active tab as big as its place in the window.
    fn fit(&mut self) {
        let (size, cell) = (self.grid_size(), self.cell());
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.session.resize(size, cell);
        }
    }

    fn update_title(&self) {
        if let (Some(w), Some(t)) = (&self.win, self.tab()) {
            w.window.set_title(&t.title());
        }
    }

    fn index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn close_tab(&mut self, id: u64, ask: bool) {
        let Some(i) = self.index(id) else { return };
        if ask && self.config.terminal.confirm_close && let Some(program) = self.tabs[i].session.busy() {
            self.overlay = Overlay::Confirm(Confirm::Tab(id, program));
            return self.redraw();
        }
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.exit = true;
            return;
        }
        let next = if i < self.active { self.active - 1 } else { self.active };
        self.active = next.min(self.tabs.len() - 1);
        if let Overlay::Overview(s) = &mut self.overlay {
            *s = (*s).min(self.tabs.len() - 1);
        }
        self.activate(self.active);
    }

    fn close_window(&mut self) {
        let busy: Vec<String> = self.tabs.iter().filter_map(|t| t.session.busy()).collect();
        if busy.is_empty() || !self.config.terminal.confirm_close {
            self.exit = true;
        } else {
            self.overlay = Overlay::Confirm(Confirm::Window(busy));
            self.redraw();
        }
    }

    fn new_window(&mut self) {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| "ai-terminal".into()));
        if let Some(cwd) = self.cwd() {
            cmd.arg("--working-directory").arg(cwd);
        }
        self.launch(cmd);
    }

    /// Start a program that has nothing to do with this one.
    fn launch(&mut self, mut cmd: std::process::Command) {
        match cmd.stdin(Stdio::null()).stdout(Stdio::null()).process_group(0).spawn() {
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => self.say(format!("{}: {e}", cmd.get_program().to_string_lossy())),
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
        // The editor may come with arguments of its own ("code --wait").
        let script = r#"for e in "$VISUAL" "$EDITOR" nano vim vi; do
            command -v "${e%% *}" >/dev/null 2>&1 && [ -n "$e" ] && exec $e "$1"
        done; echo "$1"; exit 1"#;
        let argv = ["sh", "-c", script, "config.toml", &path.to_string_lossy()].map(String::from);
        self.open_tab(Launch::command(&argv), None);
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
            Action::Nothing | Action::Titlebar | Action::Resize(_) | Action::Terminal | Action::Scrollbar | Action::PanelEdge => {}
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
                self.open_tab(Launch::command(&["distrobox".into(), "enter".into(), name]), None);
            }
            Action::Tab(id) => {
                if let Some(i) = self.index(id) {
                    self.overlay = Overlay::None;
                    self.activate(i);
                }
            }
            Action::CloseTab(id) => self.close_tab(id, true),
            Action::Overview => {
                self.overlay = match self.overlay {
                    Overlay::Overview(_) => Overlay::None,
                    _ => Overlay::Overview(self.active),
                };
            }
            Action::Copy => self.copy(),
            Action::Paste => {
                if let Some(text) = self.clipboard.as_mut().and_then(Clipboard::paste) {
                    self.paste(text);
                }
            }
            Action::SelectAll => {
                if let Some(tab) = self.tab() {
                    let mut term = tab.session.term.lock();
                    let mut s = Selection::new(SelectionType::Simple, Point::new(term.topmost_line(), 0.into()), Side::Left);
                    s.update(Point::new(term.bottommost_line(), term.last_column()), Side::Right);
                    term.selection = Some(s);
                }
            }
            Action::OpenLink(uri) => {
                let mut cmd = std::process::Command::new("xdg-open");
                cmd.arg(uri);
                self.launch(cmd);
            }
            Action::CopyText(text) => {
                self.clipboard.iter_mut().for_each(|c| c.copy(text.clone()));
                self.say(tr("Kopierat", "Copied"));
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
                self.search = None;
                self.focus(Focus::Terminal);
            }
            Action::Menu(kind) => {
                if kind == MenuKind::New {
                    let proxy = self.proxy.clone();
                    std::thread::spawn(move || drop(proxy.send_event(UserEvent::Containers(shell::containers()))));
                }
                self.overlay = Overlay::Menu(kind, None);
            }
            Action::CloseOverlay => self.overlay = Overlay::None,
            Action::Confirm => match std::mem::replace(&mut self.overlay, Overlay::None) {
                Overlay::Confirm(Confirm::Tab(id, _)) => self.close_tab(id, false),
                Overlay::Confirm(Confirm::Window(_)) => self.exit = true,
                Overlay::Confirm(Confirm::Paste(text)) => self.type_text(&text),
                other => self.overlay = other,
            },
            Action::Help => self.overlay = Overlay::Help,
            Action::Settings => self.open_settings(),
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
            Action::Dismiss => self.tabs.iter_mut().skip(self.active).take(1).for_each(|t| t.offer = false),
            Action::Send => self.send(),
            Action::Stop => self.agent.stop(),
            Action::NewConversation => {
                self.agent.new_conversation();
                self.panel.attach = None;
                self.panel.scroll = 0.0;
                self.focus(Focus::Panel);
            }
            Action::ShowSent(i) => self.agent.toggle(i),
            Action::Attach => {
                if let Some(f) = self.tab().and_then(|t| t.last.as_ref()) {
                    self.panel.attach = Some(!self.panel.attach.unwrap_or(f.failed()));
                }
            }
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

    fn focus(&mut self, focus: Focus) {
        if self.focus != focus {
            if let Some(tab) = self.tab() {
                match (self.focus, focus) {
                    (Focus::Terminal, _) => report_focus(tab, false),
                    (_, Focus::Terminal) => report_focus(tab, self.focused),
                    _ => {}
                }
            }
            self.focus = focus;
            self.preedit.clear();
        }
        self.input_at = Instant::now();
        self.redraw();
    }

    // ---- The agent

    fn open_panel(&mut self) {
        if !self.config.agent.enabled {
            return self.say(tr("Agenten är avstängd i config.toml.", "The agent is turned off in config.toml."));
        }
        self.panel.open = true;
        let proxy = self.proxy.clone();
        self.agent.connect(|| acp::start(move |e| drop(proxy.send_event(UserEvent::Agent(e)))));
        self.focus(Focus::Panel);
        self.fit();
    }

    fn place(&self) -> Place {
        let Some(tab) = self.tab() else { return Place::default() };
        Place { shell: tab.session.launch.name().to_string(), cwd: tab.session.cwd().map(|c| shell::tilde(&c)) }
    }

    /// What is marked, else the last failure, else what the window shows.
    fn explain(&mut self, screen: bool) {
        let Some(tab) = self.tab() else { return };
        let place = self.place();
        let marked = tab.session.term.lock().selection_to_string().filter(|t| !t.trim().is_empty());
        let question = match (marked, tab.last.as_ref().filter(|f| f.failed())) {
            (Some(text), _) if !screen => question::explain_text(&text, true, &place),
            (_, Some(f)) if !screen => question::explain(f, &place),
            _ => question::explain_text(&view::screen_text(&*tab.session.term.lock()), false, &place),
        };
        self.ask(question);
    }

    fn ask(&mut self, question: Question) -> bool {
        self.open_panel();
        if !self.panel.open {
            return false;
        }
        if self.agent.busy() {
            self.say(tr("Agenten arbetar redan. Vänta, eller stoppa den först.", "The agent is already working. Wait, or stop it first."));
            return false;
        }
        self.agent.ask(question);
        self.panel.scroll = 0.0;
        // The conversation has the last command now.
        self.panel.attach = Some(false);
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.offer = false;
        }
        true
    }

    fn send(&mut self) {
        let text = self.panel.field.text();
        if text.trim().is_empty() {
            return;
        }
        let last = self.tab().and_then(|t| t.last.as_ref());
        let question = question::own(&text, self.panel.attached(last), &self.place());
        if self.ask(question) {
            self.panel.field.set("");
        }
    }

    /// A command from the agent onto the command line. Enter is always the
    /// user's own.
    fn insert(&mut self, command: &str) {
        let text = answer::clean(command);
        let Some(tab) = self.tab() else { return };
        let bracketed = tab.mode().contains(TermMode::BRACKETED_PASTE);
        let at_prompt = tab.session.launch.shell && !tab.running && !tab.session.ended && tab.session.busy().is_none();
        if at_prompt && (bracketed || !text.contains('\n')) {
            self.type_text(&text);
            self.focus(Focus::Terminal);
        } else {
            self.clipboard.iter_mut().for_each(|c| c.copy(text.clone()));
            self.say(if at_prompt {
                tr("Kopierat: skalet kan inte ta emot flera rader utan att köra dem.",
                   "Copied: the shell cannot take several lines without running them.")
            } else {
                tr("Kopierat: fliken står inte vid en ledig kommandorad.",
                   "Copied: the tab is not at a free command line.")
            });
        }
    }

    // ---- The terminal

    fn copy(&mut self) {
        let text = match self.focus {
            Focus::Panel => self.panel.field.marked(),
            Focus::Search => self.search.as_ref().and_then(|s| s.field.marked()),
            Focus::Terminal => None,
        };
        let text = text.or_else(|| self.tab().and_then(|t| t.session.term.lock().selection_to_string()));
        if let (Some(text), Some(c)) = (text, &mut self.clipboard) {
            c.copy(text);
        }
    }

    fn paste(&mut self, text: String) {
        let Some(tab) = self.tab() else { return };
        if text.trim_end().contains(['\n', '\r']) && !tab.mode().contains(TermMode::BRACKETED_PASTE) {
            // Every line would run at once.
            self.overlay = Overlay::Confirm(Confirm::Paste(text));
            return self.redraw();
        }
        self.type_text(&text);
    }

    fn type_text(&mut self, text: &str) {
        let Some(tab) = self.tab() else { return };
        let bytes = input::paste(text, tab.mode());
        self.write(bytes);
    }

    /// To the program, from the user.
    fn write(&mut self, bytes: Vec<u8>) {
        let Some(tab) = self.tab() else { return };
        if bytes.is_empty() {
            return;
        }
        {
            let mut term = tab.session.term.lock();
            term.selection = None;
            if term.grid().display_offset() > 0 {
                term.scroll_display(Scroll::Bottom);
            }
        }
        tab.session.write(bytes);
        self.refresh();
    }

    fn scroll(&mut self, scroll: Scroll) {
        if let Some(tab) = self.tab() {
            tab.session.term.lock().scroll_display(scroll);
        }
        self.refresh();
    }

    fn search_edited(&mut self) {
        let (Some(tab), Some(s)) = (self.tabs.get(self.active), &mut self.search) else { return };
        let text = s.field.text();
        s.missing = !s.index.look_for(&text, s.expression);
        if !text.is_empty() && !s.missing {
            tab.session.term.lock().scroll_display(Scroll::Bottom);
            self.search_step(true);
        }
        self.redraw();
    }

    fn search_step(&mut self, older: bool) {
        let (Some(tab), Some(s)) = (self.tabs.get(self.active), &mut self.search) else { return };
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
        if pressed && let Some(action) = self.shortcut(&event) {
            return self.act(action);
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
                    Key::Named(NamedKey::Enter) => self.send(),
                    Key::Named(NamedKey::Escape) => self.focus(Focus::Terminal),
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
        let Key::Named(key) = &event.logical_key else { return };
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
            (Overlay::Confirm(_), NamedKey::Enter) => self.act(Action::Confirm),
            _ => {}
        }
        self.redraw();
    }

    fn shortcut(&mut self, event: &KeyEvent) -> Option<Action> {
        let (ctrl, shift, alt) = (self.mods.control_key(), self.mods.shift_key(), self.mods.alt_key());
        let typed = match &event.logical_key {
            Key::Character(c) => c.to_lowercase(),
            _ => String::new(),
        };
        let in_terminal = self.focus == Focus::Terminal;
        let action = match (ctrl, shift, alt, typed.as_str()) {
            (true, true, false, "t") => Action::NewTab,
            (true, true, false, "n") => Action::NewWindow,
            (true, true, false, "w") => Action::CloseTab(self.tab()?.id),
            (true, true, false, "q") => Action::CloseWindow,
            (true, true, false, "o") => Action::Overview,
            (true, true, false, "f") => Action::Search,
            (true, true, false, "e") => Action::Explain,
            (true, true, false, "c") if in_terminal => Action::Copy,
            (true, true, false, "v") if in_terminal => Action::Paste,
            (true, true, false, "a") => {
                if self.panel.open && self.focus != Focus::Panel {
                    Action::Field
                } else {
                    Action::Panel
                }
            }
            (true, _, false, "+" | "=") => Action::Zoom(1),
            (true, _, false, "-") => Action::Zoom(-1),
            (true, false, false, "0") => Action::Zoom(0),
            (true, false, false, ",") => Action::Settings,
            (false, false, true, n) if matches!(n.as_bytes(), [b'1'..=b'9']) && self.tabs.len() > 1 => {
                let i = usize::from(n.as_bytes()[0] - b'1');
                // 9 is the last one, as in browsers.
                let tab = if i == 8 { self.tabs.last() } else { self.tabs.get(i) };
                Action::Tab(tab?.id)
            }
            _ => {
                let Key::Named(key) = &event.logical_key else { return None };
                return self.named_shortcut(key, ctrl, shift, alt);
            }
        };
        Some(action)
    }

    fn named_shortcut(&mut self, key: &NamedKey, ctrl: bool, shift: bool, alt: bool) -> Option<Action> {
        let n = self.tabs.len();
        let step = match key {
            NamedKey::PageUp => n - 1,
            _ => 1,
        };
        match (ctrl, shift, alt, key) {
            (false, false, false, NamedKey::F11) => Some(Action::Fullscreen),
            (true, false, false, NamedKey::PageUp | NamedKey::PageDown) => {
                Some(Action::Tab(self.tabs[(self.active + step) % n].id))
            }
            (true, true, false, NamedKey::PageUp | NamedKey::PageDown) => {
                let to = (self.active + step) % n;
                let tab = self.tabs.remove(self.active);
                self.tabs.insert(to, tab);
                self.active = to;
                Some(Action::Nothing)
            }
            (false, true, false, NamedKey::Insert) if self.focus == Focus::Terminal => {
                let text = self.clipboard.as_mut()?.marked()?;
                self.paste(text);
                Some(Action::Nothing)
            }
            (true, false, false, NamedKey::Insert) => Some(Action::Copy),
            (false, true, false, _) if self.focus == Focus::Terminal => {
                let scroll = match key {
                    NamedKey::PageUp => Scroll::PageUp,
                    NamedKey::PageDown => Scroll::PageDown,
                    NamedKey::Home => Scroll::Top,
                    NamedKey::End => Scroll::Bottom,
                    _ => return None,
                };
                // Programs that fill the window have no history of ours.
                if self.tab()?.mode().contains(TermMode::ALT_SCREEN) {
                    return None;
                }
                self.scroll(scroll);
                Some(Action::Nothing)
            }
            _ => None,
        }
    }

    fn terminal_key(&mut self, event: &KeyEvent) {
        let Some(tab) = self.tab() else { return };
        if tab.session.ended {
            if event.state == ElementState::Pressed && event.logical_key == Key::Named(NamedKey::Enter) {
                self.close_tab(tab.id, false);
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
        let bytes = input::encode(&press, self.mods, tab.mode());
        if event.state == ElementState::Released {
            // Told to programs that ask for it, but nothing the user typed.
            return tab.session.write(bytes);
        }
        self.write(bytes);
    }

    fn ime(&mut self, event: Ime) {
        let (preedit, commit) = match event {
            Ime::Preedit(text, _) => (text, None),
            Ime::Commit(text) => (String::new(), Some(text)),
            _ => (String::new(), None),
        };
        match self.focus {
            Focus::Terminal => {
                self.preedit = preedit;
                commit.into_iter().for_each(|t| self.write(t.into_bytes()));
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

    fn action_at_mouse(&self) -> Action {
        self.hovered().map_or(Action::Nothing, |i| self.hits[i].action.clone())
    }

    /// The cell under the mouse, and which half of it.
    fn cell_at(&self, x: f32, y: f32) -> (Point<usize>, Side) {
        let Some(tab) = self.tab() else { return (Point::default(), Side::Left) };
        let (ox, oy) = self.grid_origin();
        let (cell, size) = (self.shape.cell, tab.session.size);
        let column = (x - ox) / cell.w;
        let side = if column >= size.cols as f32 || column.fract() > 0.5 { Side::Right } else { Side::Left };
        let line = ((y - oy) / cell.h).max(0.0) as usize;
        (Point::new(line.min(size.rows - 1), (column.max(0.0) as usize).min(size.cols - 1).into()), side)
    }

    /// The program wants the mouse; Shift takes it back.
    fn program_has_mouse(&self) -> bool {
        !self.mods.shift_key() && self.tab().is_some_and(|t| !t.session.ended && t.mode().intersects(TermMode::MOUSE_MODE))
    }

    fn report(&self, button: u8, kind: MouseKind) {
        let (Some(tab), Some((x, y))) = (self.tab(), self.mouse) else { return };
        let (p, _) = self.cell_at(x, y);
        tab.session.write(input::mouse(button, kind, p.column.0, p.line, self.mods, tab.mode()));
    }

    fn moved(&mut self, x: f32, y: f32) {
        let before = self.hovered();
        self.mouse = Some((x, y));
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
                let (p, _) = self.cell_at(x, y);
                let wants = self.tab().is_some_and(|t| t.mode().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION));
                if wants && self.reported != (p.line, p.column.0) {
                    self.reported = (p.line, p.column.0);
                    self.report(button, MouseKind::Move);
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
            Drag::SearchField => {
                if let (Some(w), Some(s)) = (&mut self.win, &mut self.search) {
                    s.field.drag(&mut w.text.fonts, x - s.field_at.x, y - s.field_at.y);
                }
                self.redraw();
            }
            Drag::None if self.action_at_mouse() == Action::Terminal => {
                let (p, _) = self.cell_at(x, y);
                if self.reported != (p.line, p.column.0) {
                    self.reported = (p.line, p.column.0);
                    if self.program_has_mouse() && self.tab().is_some_and(|t| t.mode().contains(TermMode::MOUSE_MOTION)) {
                        self.report(3, MouseKind::Move);
                    }
                }
            }
            Drag::None | Drag::Click(_) => {}
        }
        self.update_link();
        self.update_cursor();
    }

    /// With Ctrl held, a link under the mouse can be opened.
    fn update_link(&mut self) {
        let link = (|| {
            if !self.mods.control_key() || self.action_at_mouse() != Action::Terminal {
                return None;
            }
            let (x, y) = self.mouse?;
            let (p, _) = self.cell_at(x, y);
            let term = self.tab()?.session.term.lock();
            view::link_at(&term, viewport_to_point(term.grid().display_offset(), p))
        })();
        if self.link != link {
            self.link = link;
            self.redraw();
        }
    }

    fn update_cursor(&self) {
        let Some(win) = &self.win else { return };
        use ResizeDirection::*;
        let icon = match (&self.drag, self.action_at_mouse()) {
            (Drag::Panel(_), _) | (_, Action::PanelEdge) => CursorIcon::ColResize,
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
            (_, Action::Terminal) if self.link.is_some() => CursorIcon::Pointer,
            (_, Action::Terminal) if !self.program_has_mouse() => CursorIcon::Text,
            (_, Action::Field | Action::SearchField) => CursorIcon::Text,
            _ => CursorIcon::Default,
        };
        win.window.set_cursor(icon);
    }

    fn select_to(&mut self, x: f32, y: f32) {
        let (p, side) = self.cell_at(x, y);
        if let Some(tab) = self.tab() {
            let mut term = tab.session.term.lock();
            let p = viewport_to_point(term.grid().display_offset(), p);
            if let Some(s) = &mut term.selection {
                s.update(p, side);
            }
        }
        self.refresh();
    }

    /// Where the scrollbar's place is, and its thumb.
    pub fn scrollbar(&self) -> Option<(Rect, Rect)> {
        let r = self.terminal_rect();
        let tab = self.tab()?;
        let term = tab.session.term.lock();
        let (history, rows, offset) = (term.history_size() as f32, term.screen_lines() as f32, term.grid().display_offset() as f32);
        drop(term);
        if history == 0.0 {
            return None;
        }
        let track = Rect::new(r.right() - self.px(12.0), r.y, self.px(12.0), r.h);
        let h = (track.h * rows / (history + rows)).max(self.px(28.0));
        let y = track.y + (track.h - h) * (1.0 - offset / history);
        Some((track, Rect::new(track.x, y, track.w, h)))
    }

    fn drag_scrollbar(&mut self, top: f32) {
        let Some((track, thumb)) = self.scrollbar() else { return };
        let Some(tab) = self.tab() else { return };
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
        let Some((x, y)) = self.mouse else { return };
        let action = self.action_at_mouse();
        let (at, px, py, n) = self.clicks;
        let again = at.elapsed() < Duration::from_millis(400) && (x - px).abs().max((y - py).abs()) < self.px(5.0);
        let clicks = if again && button == MouseButton::Left { n % 3 + 1 } else { 1 };
        self.clicks = (Instant::now(), x, y, clicks);
        match (button, action) {
            (_, Action::Terminal) => self.terminal_pressed(button, x, y, clicks),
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
            (MouseButton::Left, Action::Scrollbar) => {
                let Some((_, thumb)) = self.scrollbar() else { return };
                let grab = if thumb.contains(x, y) { y - thumb.y } else { thumb.h / 2.0 };
                self.drag = Drag::Scrollbar(grab);
                self.drag_scrollbar(y - grab);
            }
            (MouseButton::Left, Action::Field) => {
                self.focus(Focus::Panel);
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
        if button == MouseButton::Left && let Some((uri, _)) = &self.link {
            self.drag = Drag::Click(Action::OpenLink(uri.clone()));
            return;
        }
        if self.program_has_mouse() {
            let n = match button {
                MouseButton::Left => 0,
                MouseButton::Middle => 1,
                MouseButton::Right => 2,
                _ => return,
            };
            self.drag = Drag::Report(n);
            return self.report(n, MouseKind::Press);
        }
        let (p, side) = self.cell_at(x, y);
        let Some(tab) = self.tab() else { return };
        match button {
            MouseButton::Left => {
                let mut term = tab.session.term.lock();
                let p = viewport_to_point(term.grid().display_offset(), p);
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
                let link = view::link_at(&term, viewport_to_point(term.grid().display_offset(), p)).map(|(uri, _)| uri);
                drop(term);
                self.act(Action::Menu(MenuKind::Context(x, y, link)));
            }
            _ => {}
        }
    }

    fn released(&mut self, button: MouseButton) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Click(action) if button == MouseButton::Left => {
                let opens_link = matches!(&action, Action::OpenLink(u) if self.link.as_ref().is_some_and(|(l, _)| l == u));
                if opens_link || self.action_at_mouse() == action {
                    // Choosing something in a menu closes it.
                    if matches!(self.overlay, Overlay::Menu(..)) && !matches!(action, Action::Nothing | Action::Zoom(_)) {
                        self.overlay = Overlay::None;
                    }
                    self.act(action);
                }
            }
            Drag::Select => {
                let text = self.tab().and_then(|t| t.session.term.lock().selection_to_string());
                if let (Some(text), Some(c)) = (text, &mut self.clipboard) {
                    c.mark(text);
                }
            }
            Drag::Report(n) => self.report(n, MouseKind::Release),
            _ => {}
        }
    }

    fn wheel(&mut self, delta: MouseScrollDelta) {
        let cell = self.cell().1 as f32;
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, y) => y * 3.0,
            MouseScrollDelta::PixelDelta(p) => p.y as f32 / cell,
        };
        let action = self.action_at_mouse();
        if matches!(action, Action::Transcript | Action::Insert(_) | Action::CopyText(_) | Action::ShowSent(_) | Action::Answer(_) | Action::Explain | Action::ExplainScreen)
            && matches!(self.overlay, Overlay::None)
        {
            self.panel.scroll_by(lines * cell);
            return self.redraw();
        }
        if !matches!(action, Action::Terminal | Action::Scrollbar) {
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
        let Some(tab) = self.tab().filter(|_| n != 0) else { return };
        let mode = tab.mode();
        if self.program_has_mouse() {
            // One report per notch, as other terminals do.
            for _ in 0..(n.unsigned_abs() as usize).div_ceil(3) {
                self.report(if n > 0 { 64 } else { 65 }, MouseKind::Press);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !self.mods.shift_key() {
            let start = if mode.contains(TermMode::APP_CURSOR) { "\x1bO" } else { "\x1b[" };
            let key = format!("{start}{}", if n > 0 { 'A' } else { 'B' });
            tab.session.write(key.repeat(n.unsigned_abs() as usize).into_bytes());
        } else {
            self.scroll(Scroll::Delta(n));
        }
    }

    // ---- What happens elsewhere

    fn session_event(&mut self, id: u64, event: SessionEvent) {
        let Some(i) = self.index(id) else { return };
        let active = i == self.active;
        let tab = &mut self.tabs[i];
        match event {
            SessionEvent::Wakeup => {
                if active || matches!(self.overlay, Overlay::Overview(_)) {
                    let next = self.drawn_at + FRAME;
                    if Instant::now() >= next {
                        self.refresh();
                    } else {
                        self.redraw_at.get_or_insert(next);
                    }
                }
            }
            SessionEvent::Title(title) => {
                tab.title = title;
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
            SessionEvent::ColorRequest(n, format) => {
                let [r, g, b, _] = self.theme.index(n, tab.session.term.lock().colors()).0;
                tab.session.write(format(Rgb { r, g, b }).into_bytes());
            }
            SessionEvent::CommandStarted => {
                tab.running = true;
                tab.offer = false;
                self.redraw();
            }
            SessionEvent::CommandEnded(finished) => {
                tab.running = false;
                tab.offer = finished.failed() && self.config.agent.enabled && self.config.agent.offer_help;
                tab.last = Some(finished);
                if active {
                    self.panel.attach = None;
                }
                self.redraw();
            }
            SessionEvent::Notify { .. } | SessionEvent::Progress(_) => {}
            SessionEvent::Exited { stay } => {
                tab.session.ended = true;
                if stay { self.redraw() } else { self.close_tab(id, false) }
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
                self.say(tr("Agenten vill ha ditt godkännande.", "The agent wants your approval."));
            }
            if !self.focused {
                self.win.iter().for_each(|w| w.window.request_user_attention(Some(UserAttentionType::Informational)));
            }
        }
        self.redraw();
    }

    // ---- Drawing and time

    fn draw(&mut self, events: &ActiveEventLoop) {
        self.redraw_at = None;
        self.drawn_at = Instant::now();
        self.look_at_window();
        if let Some(tab) = self.tab() {
            tab.session.drawing();
        }
        if matches!(self.overlay, Overlay::Overview(_)) {
            self.tabs.iter().for_each(|t| t.session.drawing());
        }
        // The scrollbar comes and goes with the history.
        let all = self.all.take() || self.scrollbar().is_some() != self.scrolls || matches!(self.overlay, Overlay::Overview(_));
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
            win.gpu.upload(uploads.into_iter().flatten());
            self.win = Some(win);
            if fitted {
                break;
            }
        }
        let at = match (&self.focus, &self.search) {
            (Focus::Panel, _) => self.panel.cursor_at,
            (Focus::Search, Some(s)) => s.cursor_at,
            _ => self.cursor_at,
        };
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
                match Gpu::new(events, win.window.clone(), &self.config.gpu, false) {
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
            Focus::Terminal => self.tab().is_some_and(|t| t.session.term.lock().cursor_style().blinking),
            _ => true,
        };
        let blink = (blinks && self.focused && since < BLINK_FOR + BLINK).then(|| {
            let n = since.as_millis() / BLINK.as_millis() + 1;
            self.input_at + BLINK * n as u32
        });
        let beat = (self.panel.open && self.agent.busy()).then(|| {
            let n = self.started.elapsed().as_millis() / BEAT.as_millis() + 1;
            self.started + BEAT * n as u32
        });
        let autoscroll = (self.drag == Drag::Select && self.outside() != 0).then(|| now + AUTOSCROLL);
        [blink, beat, autoscroll, self.redraw_at, self.toast.as_ref().map(|(_, t)| *t)].into_iter().flatten().min()
    }

    /// Lines to scroll while marking text past the edge of the window.
    fn outside(&self) -> i32 {
        let Some((_, y)) = self.mouse else { return 0 };
        let r = self.terminal_rect();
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
        if self.toast.as_ref().is_some_and(|(_, t)| *t <= Instant::now()) {
            self.toast = None;
            self.redraw();
        }
        // The panel and the search field have cursors of their own.
        if self.focus != Focus::Terminal || self.agent.busy() {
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

fn report_focus(tab: &Tab, focused: bool) {
    if tab.mode().contains(TermMode::FOCUS_IN_OUT) {
        tab.session.write(if focused { &b"\x1b[I"[..] } else { &b"\x1b[O"[..] });
    }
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
            UserEvent::Agent(e) => self.agent_event(e),
            UserEvent::Containers(names) => {
                self.containers = names;
                self.redraw();
            }
        }
    }

    fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::RedrawRequested => self.draw(events),
            WindowEvent::CloseRequested => self.close_window(),
            WindowEvent::Resized(size) => {
                self.win.iter_mut().for_each(|w| w.gpu.resize(size.width, size.height));
                self.look_at_window();
                self.fit();
                self.redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => self.set_font_size(),
            WindowEvent::Focused(focused) => {
                self.focused = focused;
                self.input_at = Instant::now();
                if self.focus == Focus::Terminal && let Some(tab) = self.tab() {
                    report_focus(tab, focused);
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
        if self.exit {
            events.exit();
        }
        events.set_control_flow(match self.next_change() {
            Some(t) => ControlFlow::WaitUntil(t),
            None => ControlFlow::Wait,
        });
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        // Before the event loop and its connection to the screen.
        self.tabs.clear();
        self.clipboard = None;
        self.win = None;
    }
}

/// An entry in a menu. None as action: a line between.
pub struct Item {
    pub label: String,
    pub keys: &'static str,
    pub action: Option<Action>,
}

impl App {
    pub fn menu(&self, kind: &MenuKind) -> Vec<Item> {
        let item = |label: &str, keys: &'static str, action| Item { label: label.into(), keys, action: Some(action) };
        let line = || Item { label: String::new(), keys: "", action: None };
        let agent = self.config.agent.enabled;
        let mut out = Vec::new();
        match kind {
            MenuKind::New => {
                out.push(item(tr("Ny flik", "New tab"), "Ctrl+Shift+T", Action::NewTab));
                out.push(item(tr("Nytt fönster", "New window"), "Ctrl+Shift+N", Action::NewWindow));
                if !self.containers.is_empty() {
                    out.push(line());
                    out.extend(self.containers.iter().map(|c| item(c, "distrobox", Action::Container(c.clone()))));
                }
            }
            MenuKind::Main => {
                out.push(item(tr("Större text", "Larger text"), "Ctrl++", Action::Zoom(1)));
                out.push(item(tr("Mindre text", "Smaller text"), "Ctrl+-", Action::Zoom(-1)));
                out.push(item(tr("Vanlig storlek", "Normal size"), "Ctrl+0", Action::Zoom(0)));
                out.push(line());
                out.push(item(tr("Sök", "Search"), "Ctrl+Shift+F", Action::Search));
                out.push(item(tr("Markera allt", "Select all"), "", Action::SelectAll));
                if agent {
                    out.push(item(tr("Förklara", "Explain"), "Ctrl+Shift+E", Action::Explain));
                }
                out.push(line());
                out.push(item(tr("Helskärm", "Full screen"), "F11", Action::Fullscreen));
                out.push(item(tr("Inställningar", "Settings"), "Ctrl+,", Action::Settings));
                out.push(item(tr("Kortkommandon", "Keyboard shortcuts"), "", Action::Help));
            }
            MenuKind::Context(_, _, link) => {
                if let Some(uri) = link {
                    out.push(item(tr("Öppna länken", "Open link"), "Ctrl+klick", Action::OpenLink(uri.clone())));
                    out.push(item(tr("Kopiera länken", "Copy link"), "", Action::CopyText(uri.clone())));
                    out.push(line());
                }
                let marked = self.tab().is_some_and(|t| t.session.term.lock().selection.as_ref().is_some_and(|s| !s.is_empty()));
                if marked {
                    out.push(item(tr("Kopiera", "Copy"), "Ctrl+Shift+C", Action::Copy));
                }
                out.push(item(tr("Klistra in", "Paste"), "Ctrl+Shift+V", Action::Paste));
                if agent {
                    out.push(line());
                    let label = if marked { tr("Förklara markeringen", "Explain selection") } else { tr("Förklara", "Explain") };
                    out.push(item(label, "Ctrl+Shift+E", Action::Explain));
                }
            }
        }
        out
    }

    /// Heading, text, and what the button that goes on says.
    pub fn confirmation(&self, c: &Confirm) -> (String, String, &'static str) {
        match c {
            Confirm::Tab(_, program) => (
                tr("Stäng fliken?", "Close the tab?").into(),
                if sv() { format!("{program} körs och avslutas då.") } else { format!("{program} is running and will be ended.") },
                tr("Stäng", "Close"),
            ),
            Confirm::Window(programs) => {
                let mut names = programs.clone();
                names.sort();
                names.dedup();
                let names = names.join(", ");
                (
                    tr("Stäng fönstret?", "Close the window?").into(),
                    if sv() { format!("Program körs och avslutas då: {names}.") } else { format!("Programs are running and will be ended: {names}.") },
                    tr("Stäng", "Close"),
                )
            }
            Confirm::Paste(text) => (
                tr("Klistra in flera rader?", "Paste several lines?").into(),
                format!(
                    "{}\n\n{}",
                    tr("Programmet i terminalen kan köra varje rad direkt.", "The program in the terminal may run each line at once."),
                    text.lines().take(8).map(|l| question::first_line(l, 80)).collect::<Vec<_>>().join("\n")
                ),
                tr("Klistra in", "Paste"),
            ),
        }
    }
}
