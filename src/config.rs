//! ~/.config/ai-terminal/config.toml. A missing file means all defaults, and
//! so does a broken one, with a message in the window.

use std::{collections::BTreeMap, env, path::PathBuf};

use serde::Deserialize;

use crate::words::tr;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font: Font,
    pub terminal: Terminal,
    pub window: Window,
    pub gpu: Gpu,
    pub agent: AgentConfig,
    pub colors: Colors,
    /// "ctrl+shift+g" = "search" (keys.rs).
    pub keys: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Font {
    pub family: String,
    /// In points, as in GNOME: 11 is 14.7 logical pixels.
    pub size: f32,
    /// 1.0 is the font's own line height.
    pub line_height: f32,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    Block,
    Beam,
    Underline,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Terminal {
    /// Empty: $SHELL.
    pub shell: Vec<String>,
    pub scrollback: usize,
    pub cursor: CursorShape,
    pub cursor_blink: bool,
    pub shell_integration: bool,
    /// Ask before closing a tab where a program is running.
    pub confirm_close: bool,
    /// Programs may put text on the clipboard (OSC 52). They can never read it.
    pub clipboard_write: bool,
    /// What is marked goes to the clipboard at once.
    pub copy_on_select: bool,
    /// Tell when a command that took this many seconds is done, unless it can
    /// be seen. 0: never.
    pub notify_after: u64,
    /// Whose output it is, when that is scrolled out of sight.
    pub command_on_top: bool,
    /// The least contrast between text and its background, 1 to 21. 1: as
    /// the program wants it.
    pub minimum_contrast: f32,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    pub corner_radius: f32,
    /// Of the terminal's background: 1.0 is solid.
    pub opacity: f32,
    /// While you type.
    pub hide_mouse: bool,
    /// The tabs that were open the last time.
    pub restore_tabs: bool,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Gpu {
    /// "auto" (the card that has the screen), or part of a card's name.
    pub card: String,
    /// "auto", "vulkan" or "gl".
    pub api: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentConfig {
    pub enabled: bool,
    /// Offer an explanation when a command fails. Nothing is sent until you
    /// ask for it.
    pub offer_help: bool,
    pub panel_width: f32,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Colors {
    pub background: Option<String>,
    pub foreground: Option<String>,
    pub cursor: Option<String>,
    pub selection: Option<String>,
    /// The 16 ANSI colours.
    pub palette: Vec<String>,
}

impl Default for Font {
    fn default() -> Self {
        Self { family: "Ubuntu Sans Mono".into(), size: 11.0, line_height: 1.0 }
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            shell: Vec::new(),
            scrollback: 10_000,
            cursor: CursorShape::Block,
            cursor_blink: false,
            shell_integration: true,
            confirm_close: true,
            clipboard_write: true,
            copy_on_select: false,
            notify_after: 10,
            command_on_top: true,
            minimum_contrast: 1.0,
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Self { width: 1100.0, height: 700.0, corner_radius: 12.0, opacity: 1.0, hide_mouse: true, restore_tabs: false }
    }
}

impl Default for Gpu {
    fn default() -> Self {
        Self { card: "auto".into(), api: "auto".into() }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self { enabled: true, offer_help: true, panel_width: 400.0 }
    }
}

pub fn path() -> Option<PathBuf> {
    let dir = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config")))?;
    Some(dir.join("ai-terminal/config.toml"))
}

/// The configuration, and what was wrong with it if something was.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = path() else { return Default::default() };
    match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => (Config::default(), Some(format!("{}: {e}", path.display()))),
        Ok(text) => match parse(&text) {
            Ok(c) => (c, None),
            Err(e) => (
                Config::default(),
                Some(format!("{} {e}", tr("Fel i config.toml, så standardinställningarna gäller.",
                                          "Error in config.toml, so the defaults are used."))),
            ),
        },
    }
}

/// Tells when the file has been written, in a thread that sleeps until then.
/// False: there is no directory to look in yet.
pub fn watch(tell: impl Fn() + Send + 'static) -> bool {
    use rustix::{
        fs::inotify::{self, CreateFlags, WatchFlags},
        io::Errno,
    };
    let Some(path) = path() else { return false };
    let Ok(fd) = inotify::init(CreateFlags::CLOEXEC) else { return false };
    // The file may be a link to one that is kept somewhere else.
    let mut names = Vec::new();
    for p in [Some(path.clone()), path.canonicalize().ok()].into_iter().flatten() {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { continue };
        // Editors write a new file and move it into place, or write in the old one.
        if inotify::add_watch(&fd, dir, WatchFlags::CLOSE_WRITE | WatchFlags::MOVED_TO).is_ok() {
            names.push(name.to_owned());
        }
    }
    if names.is_empty() {
        return false;
    }
    let look = move || {
        let mut buf = [std::mem::MaybeUninit::uninit(); 4096];
        let mut events = inotify::Reader::new(fd, &mut buf);
        loop {
            match events.next() {
                Ok(e) if e.file_name().is_some_and(|n| names.iter().any(|name| name.as_encoded_bytes() == n.to_bytes())) => tell(),
                Ok(_) | Err(Errno::INTR) => {}
                Err(_) => return,
            }
        }
    };
    std::thread::Builder::new().name("config".into()).spawn(look).is_ok()
}

fn parse(text: &str) -> Result<Config, String> {
    let mut c: Config = toml::from_str(text).map_err(|e| {
        let line = e.span().map(|s| text[..s.start].matches('\n').count() + 1);
        match line {
            Some(n) => format!("{} {n}: {}", tr("Rad", "Line"), e.message()),
            None => e.message().to_string(),
        }
    })?;
    c.font.size = c.font.size.clamp(5.0, 60.0);
    c.font.line_height = c.font.line_height.clamp(0.8, 3.0);
    c.window.width = c.window.width.clamp(360.0, 10_000.0);
    c.window.height = c.window.height.clamp(240.0, 10_000.0);
    c.window.corner_radius = c.window.corner_radius.clamp(0.0, 40.0);
    c.window.opacity = c.window.opacity.clamp(0.1, 1.0);
    c.agent.panel_width = c.agent.panel_width.clamp(280.0, 1200.0);
    c.terminal.minimum_contrast = c.terminal.minimum_contrast.clamp(1.0, 21.0);
    crate::keys::Keys::new(&c.keys)?;
    c.terminal.scrollback = c.terminal.scrollback.min(1_000_000);
    if !matches!(c.colors.palette.len(), 0 | 16) {
        return Err(format!("[colors] palette: 16, {} {}", tr("inte", "not"), c.colors.palette.len()));
    }
    for color in [&c.colors.background, &c.colors.foreground, &c.colors.cursor, &c.colors.selection]
        .into_iter()
        .flatten()
        .chain(&c.colors.palette)
    {
        if crate::theme::hex(color).is_none() {
            return Err(format!("[colors] {color:?}: #rrggbb"));
        }
    }
    Ok(c)
}

/// The file as it is written the first time it is opened from the menu.
pub const EXAMPLE: &str = include_str!("../packaging/config.toml");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_is_the_defaults() {
        assert_eq!(parse(EXAMPLE).unwrap(), Config::default());
        // And with every setting uncommented it is still a valid file.
        let on: String = EXAMPLE
            .lines()
            .map(|l| match l.strip_prefix("#") {
                Some(r) if r.contains(" = ") && !r.starts_with(' ') => format!("{r}\n"),
                _ => format!("{l}\n"),
            })
            .collect();
        let c = parse(&on).unwrap();
        assert_eq!(c.colors.palette.len(), 16);
        assert_eq!(Config { colors: Colors::default(), ..c }, Config::default());
    }

    #[test]
    fn errors_name_the_line() {
        assert!(parse("[font]\nsize = 'stor'\n").unwrap_err().contains("2:"));
        assert!(parse("[font]\nsise = 3\n").is_err());
        assert!(parse("[colors]\npalette = ['#000000']\n").is_err());
        assert!(parse("[colors]\nbackground = 'blå'\n").is_err());
        assert_eq!(parse("[font]\nsize = 1000\n").unwrap().font.size, 60.0);
    }
}
