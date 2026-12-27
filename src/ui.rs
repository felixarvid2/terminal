//! Widgets. The window is drawn anew every time, and what can be clicked is
//! noted on the way; the last one drawn is on top.

use std::borrow::Cow;

use winit::window::ResizeDirection;

use crate::{
    agent::Choice,
    gfx::{Rect, Scene},
    icons::Icon,
    layout::{Divider, Way},
    text::{Fit, POINT, Span, Text},
    theme::{self, Rgba},
    words::tr,
};

/// Logical pixels: 11 points, as the terminal's own text.
pub const NORMAL: f32 = 11.0 * POINT;
pub const SMALL: f32 = 13.0;

#[derive(Debug, Clone, PartialEq)]
pub enum MenuKind {
    New,
    Main,
    /// Right click in the terminal: where, over which link, and in which
    /// command's output (a line of it).
    Context { x: f32, y: f32, link: Option<String>, output: Option<u64> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Something that is only in the way of what is behind it.
    Nothing,
    // The window
    Titlebar,
    Resize(ResizeDirection),
    Minimize,
    Maximize,
    Fullscreen,
    CloseWindow,
    NewWindow,
    // Tabs
    NewTab,
    Container(String),
    Tab(u64),
    CloseTab(u64),
    /// The pane in use, or the tab if it is the only one.
    Close,
    Reopen,
    Rename,
    StepTab(i8),
    MoveTab(i8),
    NthTab(usize),
    Overview,
    // Panes
    /// Beside the one in use, or below it.
    Split(bool),
    /// On the pane's server: in a new tab, or beside the pane or below it.
    OnServer(Option<bool>),
    /// Asks for the name, or which one.
    SaveSet,
    OpenSet,
    OpenNamed(String),
    // What goes on without a window
    /// The tab, or all of the window.
    ToBackground,
    LeaveWindow,
    /// Asks which one.
    Background,
    EndBackground,
    Resume(u64),
    EndLeft(u64),
    /// Asks which window.
    TabToWindow,
    TabToNewWindow,
    MoveTo(u64),
    /// The same tabs in a new window, of the version that is installed now.
    Restart,
    ToPane(Way),
    Grow(Way),
    ZoomPane,
    EvenPanes,
    Broadcast,
    Divider(Divider),
    // The terminal
    Terminal(u64),
    Scrollbar(u64),
    PasteMarked,
    Hints,
    CopyMode,
    /// To the command before the first line that is seen, or after it.
    StepCommand(bool),
    ToLine(u64, u64),
    CopyOutput,
    CopyOutputAt(u64),
    SelectOutputAt(u64),
    OpenHistory,
    Clear,
    /// A page up or down, or to the beginning (left) or the end (right).
    Scroll(Way),
    Copy,
    Paste,
    SelectAll,
    OpenLink(String),
    CopyText(String),
    Zoom(i8),
    Search,
    SearchField,
    SearchOlder,
    SearchNewer,
    SearchExpression,
    CloseSearch,
    // Menus and dialogs
    Menu(MenuKind),
    CloseOverlay,
    Confirm,
    /// What it is about may go on in the background.
    KeepRunning,
    Help,
    Settings,
    /// config.toml in an editor.
    SettingsFile,
    /// The row in the settings, and which way: 0 is the other one, or the next.
    Set(usize, i8),
    /// The buttons, with the keyboard.
    Buttons,
    Palette,
    PaletteField,
    Pick(usize),
    // The agent
    Panel,
    /// Opens it, goes to it, or closes it.
    ToggleAgent,
    PanelEdge,
    Transcript,
    Field,
    Explain,
    ExplainScreen,
    Dismiss,
    Send,
    Stop,
    NewConversation,
    ShowSent(usize),
    /// Send this command along, or not.
    Attach(u64),
    MoreCommands,
    /// Show what would be sent before it is, or go back.
    Review,
    StopReview,
    Insert(String),
    Answer(Choice),
}

impl Action {
    /// What a button is called when there is only a picture on it.
    pub fn name(&self) -> Option<&'static str> {
        Some(match self {
            Action::NewTab => tr("New tab"),
            Action::Menu(MenuKind::New) => tr("More that is new"),
            Action::Menu(MenuKind::Main) => tr("The main menu"),
            Action::Panel => tr("The agent"),
            Action::Overview => tr("Overview of the tabs"),
            Action::Minimize => tr("Minimize"),
            Action::Maximize => tr("Maximize"),
            Action::CloseWindow => tr("Close the window"),
            Action::CloseTab(_) => tr("Close the tab"),
            Action::CloseSearch => tr("Stop searching"),
            Action::SearchOlder => tr("The hit before"),
            Action::SearchNewer => tr("The hit after"),
            Action::SearchExpression => tr("Regular expression"),
            Action::SearchField => tr("Search the terminal"),
            Action::Dismiss => tr("No, thank you"),
            Action::NewConversation => tr("New conversation with the agent"),
            Action::Field => tr("The question to the agent"),
            Action::Send => tr("Send"),
            Action::Stop => tr("Stop the agent"),
            Action::Review => tr("See what will be sent"),
            Action::StopReview => tr("Back to the question"),
            Action::MoreCommands => tr("More commands to include"),
            Action::ShowSent(_) => tr("Show what was sent"),
            _ => return None,
        })
    }
}

/// Something that can be clicked, and most often reached with the keyboard.
pub struct Hit {
    pub rect: Rect,
    pub action: Action,
    /// What it says, unless its action says so.
    says: Cow<'static, str>,
}

impl Hit {
    pub fn new(rect: Rect, action: Action, says: impl Into<Cow<'static, str>>) -> Self {
        Self { rect, action, says: says.into() }
    }

    /// None: not a button but a surface, such as the terminal itself.
    pub fn name(&self) -> Option<&str> {
        if self.says.is_empty() { self.action.name() } else { Some(&self.says) }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Plain,
    Strong,
    Danger,
}

pub struct Ui<'a> {
    pub scene: &'a mut Scene,
    pub text: &'a mut Text,
    pub hits: &'a mut Vec<Hit>,
    pub scale: f32,
    /// None: the mouse is elsewhere, or over something on top.
    pub mouse: Option<(f32, f32)>,
}

impl Ui<'_> {
    /// Whole pixels from logical ones.
    pub fn s(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    pub fn hover(&self, r: Rect) -> bool {
        self.mouse.is_some_and(|(x, y)| r.contains(x, y) && self.scene.clip().contains(x, y))
    }

    pub fn hit(&mut self, r: Rect, action: Action) {
        self.named(r, action, "");
    }

    pub fn named(&mut self, r: Rect, action: Action, says: impl Into<Cow<'static, str>>) {
        let c = self.scene.clip();
        let (x, y) = (r.x.max(c.x), r.y.max(c.y));
        let rect = Rect::new(x, y, r.right().min(c.right()) - x, r.bottom().min(c.bottom()) - y);
        if rect.w > 0.0 && rect.h > 0.0 {
            self.hits.push(Hit::new(rect, action, says));
        }
    }

    /// One line, cut if it does not fit. Its width.
    pub fn label(&mut self, r: Rect, align: f32, size: f32, span: Span) -> f32 {
        let size = size * self.scale;
        let l = self.text.layout(&[span], size, (size * 1.3).round(), Fit::Cut(r.w));
        self.text.draw(self.scene, &l, r.x + (r.w - l.w) * align, r.y + (r.h - l.h) / 2.0);
        l.w
    }

    pub fn width(&mut self, size: f32, span: Span) -> f32 {
        let size = size * self.scale;
        self.text.layout(&[span], size, (size * 1.3).round(), Fit::Free).w
    }

    /// Text over as many lines as it takes. Its height.
    pub fn wrapped(&mut self, x: f32, y: f32, w: f32, size: f32, spans: &[Span]) -> f32 {
        let size = size * self.scale;
        let l = self.text.layout(spans, size, (size * 1.4).round(), Fit::Wrap(w));
        self.text.draw(self.scene, &l, x, y);
        l.h
    }

    pub fn icon(&mut self, icon: Icon, r: Rect, size: f32, color: Rgba) {
        let (x, y) = r.center();
        let size = self.s(size);
        self.text.icon(self.scene, icon, x, y, size, color);
    }

    /// `on`: what it opens is open.
    pub fn icon_button(&mut self, icon: Icon, r: Rect, size: f32, on: bool, action: Action) {
        let hover = self.hover(r);
        if on || hover {
            let shade = theme::now().title.alpha(if on { 0.14 } else { 0.08 });
            let radius = self.s(7.0);
            self.scene.rounded(r, radius, shade);
        }
        self.icon(icon, r, size, if on || hover { theme::now().title } else { theme::now().icon });
        self.hit(r, action);
    }

    /// Around what the keyboard is at.
    pub fn ring(&mut self, r: Rect) {
        let (out, radius, line) = (self.s(3.0), self.s(9.0), self.s(2.0));
        let color = theme::now().blue;
        self.scene.bordered(r.inset(-out, -out), radius, color.alpha(0.0), color, line);
    }

    pub fn button_width(&mut self, label: &str) -> f32 {
        self.width(SMALL, Span::new(label, theme::now().text).weight(500)) + self.s(24.0)
    }

    pub fn button(&mut self, r: Rect, label: &str, look: Look, action: Action) {
        let (back, front) = match look {
            Look::Plain => (theme::now().surface, theme::now().text),
            Look::Strong => (theme::now().blue, theme::now().on_color),
            Look::Danger => (theme::now().red, theme::now().on_color),
        };
        let back = if self.hover(r) { theme::now().lit(back) } else { back };
        let radius = self.s(7.0);
        self.scene.rounded(r, radius, back);
        self.label(r, 0.5, SMALL, Span::new(label, front).weight(500));
        self.named(r, action, label.to_string());
    }

    /// A box that lies on top of the window.
    pub fn popup(&mut self, r: Rect) {
        let (radius, reach, line) = (self.s(12.0), self.s(18.0), self.s(1.0));
        self.scene.shadow(r, radius, reach);
        self.scene.bordered(r, radius, theme::now().popup, theme::now().surface_high, line);
        self.hit(r, Action::Nothing);
    }

    pub fn close_circle(&mut self, x: f32, y: f32, color: Rgba, icon: Icon, action: Action) {
        let r = self.s(8.0);
        let near = Rect::new(x - self.s(15.0), 0.0, self.s(30.0), 2.0 * y);
        let hover = self.hover(near);
        self.scene.circle(x, y, 8.0 * self.scale, color);
        if hover {
            self.icon(icon, Rect::new(x - r, y - r, 2.0 * r, 2.0 * r), 12.0, theme::now().found_text.alpha(0.75));
        }
        self.hit(near, action);
    }
}
