//! Everything the window can do by name, and which keys do it. The names are
//! what [keys] in config.toml is written with.

use std::collections::BTreeMap;

use winit::keyboard::{Key, ModifiersState, NamedKey};

use crate::{
    layout::Way,
    ui::{Action, MenuKind},
    words::tr,
};

/// When a key is ours. Otherwise it belongs to the program in the terminal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Need {
    Nothing,
    /// The keyboard is in the terminal.
    Terminal,
    /// And there is a history: the program does not fill the window.
    History,
    /// More than one tab.
    Tabs,
    /// More than one pane in the tab.
    Panes,
    Agent,
}

pub struct Command {
    pub name: &'static str,
    says: &'static str,
    keys: &'static [&'static str],
    pub need: Need,
    pub action: Action,
}

const fn command(name: &'static str, says: &'static str, keys: &'static [&'static str], need: Need, action: Action) -> Command {
    Command { name, says, keys, need, action }
}

pub static COMMANDS: &[Command] = {
    use Action as A;
    use Need::{Agent, History, Nothing, Panes, Tabs, Terminal};
    &[
        command("new-tab", "New tab", &["ctrl+shift+t"], Nothing, A::NewTab),
        command("new-window", "New window", &["ctrl+shift+n"], Nothing, A::NewWindow),
        command("split-right", "Split: new pane to the right", &["ctrl+shift+d"], Nothing, A::Split(true)),
        command("split-down", "Split: new pane below", &["ctrl+shift+alt+d"], Nothing, A::Split(false)),
        command("close", "Close the pane or the tab", &["ctrl+shift+w"], Nothing, A::Close),
        command("close-window", "Close the window", &["ctrl+shift+q"], Nothing, A::CloseWindow),
        command("leave-window", "Close the window, and let the programs go on", &[], Nothing, A::LeaveWindow),
        command("leave-tab", "Close the tab, and let the programs go on", &[], Nothing, A::ToBackground),
        command("background", "Show what goes on in the background", &[], Nothing, A::Background),
        command("end-background", "End something that goes on in the background", &[], Nothing, A::EndBackground),
        command("tab-to-new-window", "Move the tab to a new window", &[], Nothing, A::TabToNewWindow),
        command("tab-to-window", "Move the tab to another window", &[], Nothing, A::TabToWindow),
        command("restart", "Start the window anew, and let the programs go on", &[], Nothing, A::Restart),
        command("reopen-tab", "Reopen the last closed tab", &["ctrl+shift+alt+t"], Nothing, A::Reopen),
        command("rename-tab", "Rename the tab", &[], Nothing, A::Rename),
        command("save-set", "Save the tabs, panes and commands under a name", &[], Nothing, A::SaveSet),
        command("open-set", "Open saved tabs", &[], Nothing, A::OpenSet),
        command("previous-tab", "Previous tab", &["ctrl+pageup"], Nothing, A::StepTab(-1)),
        command("next-tab", "Next tab", &["ctrl+pagedown"], Nothing, A::StepTab(1)),
        command("move-tab-left", "Move the tab to the left", &["ctrl+shift+pageup"], Nothing, A::MoveTab(-1)),
        command("move-tab-right", "Move the tab to the right", &["ctrl+shift+pagedown"], Nothing, A::MoveTab(1)),
        command("tab-1", "Tab 1", &["alt+1"], Tabs, A::NthTab(0)),
        command("tab-2", "Tab 2", &["alt+2"], Tabs, A::NthTab(1)),
        command("tab-3", "Tab 3", &["alt+3"], Tabs, A::NthTab(2)),
        command("tab-4", "Tab 4", &["alt+4"], Tabs, A::NthTab(3)),
        command("tab-5", "Tab 5", &["alt+5"], Tabs, A::NthTab(4)),
        command("tab-6", "Tab 6", &["alt+6"], Tabs, A::NthTab(5)),
        command("tab-7", "Tab 7", &["alt+7"], Tabs, A::NthTab(6)),
        command("tab-8", "Tab 8", &["alt+8"], Tabs, A::NthTab(7)),
        // As in browsers.
        command("last-tab", "The last tab", &["alt+9"], Tabs, A::NthTab(usize::MAX)),
        command("overview", "Overview of the tabs", &["ctrl+shift+o"], Nothing, A::Overview),
        command("pane-left", "Go to the pane to the left", &["ctrl+shift+left"], Panes, A::ToPane(Way::Left)),
        command("pane-right", "Go to the pane to the right", &["ctrl+shift+right"], Panes, A::ToPane(Way::Right)),
        command("pane-up", "Go to the pane above", &["ctrl+shift+up"], Panes, A::ToPane(Way::Up)),
        command("pane-down", "Go to the pane below", &["ctrl+shift+down"], Panes, A::ToPane(Way::Down)),
        command("grow-left", "Move the pane's edge to the left", &["ctrl+shift+alt+left"], Panes, A::Grow(Way::Left)),
        command("grow-right", "Move the pane's edge to the right", &["ctrl+shift+alt+right"], Panes, A::Grow(Way::Right)),
        command("grow-up", "Move the pane's edge up", &["ctrl+shift+alt+up"], Panes, A::Grow(Way::Up)),
        command("grow-down", "Move the pane's edge down", &["ctrl+shift+alt+down"], Panes, A::Grow(Way::Down)),
        command("zoom-pane", "Show only this pane, or all again", &["ctrl+shift+z"], Panes, A::ZoomPane),
        command("even-panes", "Make the panes the same size", &[], Panes, A::EvenPanes),
        command("broadcast", "Type in all the tab's panes at once", &[], Panes, A::Broadcast),
        command("server-tab", "Same server: new tab", &[], Nothing, A::OnServer(None)),
        command("server-right", "Same server: new pane to the right", &[], Nothing, A::OnServer(Some(true))),
        command("server-down", "Same server: new pane below", &[], Nothing, A::OnServer(Some(false))),
        command("copy", "Copy", &["ctrl+shift+c", "ctrl+insert"], Nothing, A::Copy),
        command("paste", "Paste", &["ctrl+shift+v"], Terminal, A::Paste),
        command("paste-selection", "Paste the selection", &["shift+insert"], Terminal, A::PasteMarked),
        command("select-all", "Select all", &[], Nothing, A::SelectAll),
        command("search", "Search", &["ctrl+shift+f"], Nothing, A::Search),
        command("hints", "Pick a link, path or hash with the keys", &["ctrl+shift+space"], Nothing, A::Hints),
        command("copy-mode", "Select text with the keys", &["ctrl+shift+x"], Nothing, A::CopyMode),
        command("previous-command", "Go to the previous command", &["alt+pageup"], History, A::StepCommand(true)),
        command("next-command", "Go to the next command", &["alt+pagedown"], History, A::StepCommand(false)),
        command("copy-output", "Copy what the last command printed", &["ctrl+shift+alt+c"], Nothing, A::CopyOutput),
        command("open-history", "Show everything in a pager", &["ctrl+shift+h"], Nothing, A::OpenHistory),
        command("clear", "Clear the screen and the history", &["ctrl+shift+k"], Terminal, A::Clear),
        command("page-up", "Scroll back a page", &["shift+pageup"], History, A::Scroll(Way::Up)),
        command("page-down", "Scroll forward a page", &["shift+pagedown"], History, A::Scroll(Way::Down)),
        command("top", "Go to the beginning of the history", &["shift+home"], History, A::Scroll(Way::Left)),
        command("bottom", "Go to the end", &["shift+end"], History, A::Scroll(Way::Right)),
        command("larger-text", "Larger text", &["ctrl++", "ctrl+="], Nothing, A::Zoom(1)),
        command("smaller-text", "Smaller text", &["ctrl+-"], Nothing, A::Zoom(-1)),
        command("normal-text", "Normal text size", &["ctrl+0"], Nothing, A::Zoom(0)),
        command("explain", "Explain the selection or the last error", &["ctrl+shift+e"], Agent, A::Explain),
        command("explain-screen", "Explain what is on the screen", &[], Agent, A::ExplainScreen),
        command("agent", "The agent", &["ctrl+shift+a"], Agent, A::ToggleAgent),
        command("new-conversation", "New conversation with the agent", &[], Agent, A::NewConversation),
        command("commands", "All commands", &["ctrl+shift+p"], Nothing, A::Palette),
        command("full-screen", "Full screen", &["f11"], Nothing, A::Fullscreen),
        command("settings", "Settings", &["ctrl+,"], Nothing, A::Settings),
        command("settings-file", "Open config.toml", &[], Nothing, A::SettingsFile),
        command("buttons", "Go among the buttons with the keys", &["ctrl+shift+b"], Nothing, A::Buttons),
        command("menu", "The main menu", &[], Nothing, A::Menu(MenuKind::Main)),
        command("help", "Keyboard shortcuts", &[], Nothing, A::Help),
    ]
};

impl Command {
    pub fn label(&self) -> &'static str {
        tr(self.says)
    }

    /// In English too, for those who look for that.
    pub fn words(&self) -> [&'static str; 3] {
        [self.label(), self.says, self.name]
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Press {
    Typed(String),
    Named(NamedKey),
}

#[derive(Debug, Clone, PartialEq)]
struct Chord {
    mods: ModifiersState,
    press: Press,
}

const NAMED: [(&str, NamedKey, &str); 13] = [
    ("pageup", NamedKey::PageUp, "PgUp"),
    ("pagedown", NamedKey::PageDown, "PgDn"),
    ("home", NamedKey::Home, "Home"),
    ("end", NamedKey::End, "End"),
    ("left", NamedKey::ArrowLeft, "←"),
    ("right", NamedKey::ArrowRight, "→"),
    ("up", NamedKey::ArrowUp, "↑"),
    ("down", NamedKey::ArrowDown, "↓"),
    ("insert", NamedKey::Insert, "Insert"),
    ("delete", NamedKey::Delete, "Delete"),
    ("enter", NamedKey::Enter, "Enter"),
    ("tab", NamedKey::Tab, "Tab"),
    ("space", NamedKey::Space, "Space"),
];

const F: [NamedKey; 12] = [
    NamedKey::F1, NamedKey::F2, NamedKey::F3, NamedKey::F4, NamedKey::F5, NamedKey::F6,
    NamedKey::F7, NamedKey::F8, NamedKey::F9, NamedKey::F10, NamedKey::F11, NamedKey::F12,
];

const MODS: [(&str, ModifiersState, &str); 4] = [
    ("ctrl", ModifiersState::CONTROL, "Ctrl"),
    ("shift", ModifiersState::SHIFT, "Shift"),
    ("alt", ModifiersState::ALT, "Alt"),
    ("super", ModifiersState::SUPER, "Super"),
];

impl Chord {
    fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        // The key itself may be a plus.
        let (mods, key) = match text.strip_suffix('+') {
            Some(before) => (before.trim_end_matches('+'), "+"),
            None => text.rsplit_once('+').unwrap_or(("", &text)),
        };
        let mut state = ModifiersState::empty();
        for m in mods.split('+').map(str::trim).filter(|m| !m.is_empty()) {
            state |= MODS.iter().find(|(name, ..)| *name == m)?.1;
        }
        let key = key.trim();
        let press = if let Some((_, k, _)) = NAMED.iter().find(|(name, ..)| *name == key) {
            Press::Named(*k)
        } else if let Some(k) = key.strip_prefix('f').and_then(|n| n.parse::<usize>().ok()).and_then(|n| F.get(n.wrapping_sub(1))) {
            Press::Named(*k)
        } else if key.chars().count() == 1 {
            Press::Typed(key.into())
        } else {
            return None;
        };
        // One key alone is what is typed into programs.
        let alone = (state - ModifiersState::SHIFT).is_empty();
        let ours = matches!(&press, Press::Named(k) if F.contains(k) || (!state.is_empty() && !matches!(k, NamedKey::Tab | NamedKey::Enter | NamedKey::Space)));
        (!alone || ours).then_some(Self { mods: state, press })
    }

    /// Whether the same keys on the keyboard give both.
    fn same(&self, other: &Self) -> bool {
        match &other.press {
            Press::Named(k) => self.is(other.mods, &Key::Named(*k)),
            Press::Typed(k) => self.is(other.mods, &Key::Character(k.as_str().into())),
        }
    }

    fn is(&self, mods: ModifiersState, key: &Key) -> bool {
        match (&self.press, key) {
            (Press::Named(k), Key::Named(n)) => k == n && self.mods == mods,
            (Press::Typed(k), Key::Character(c)) => {
                // Which signs need Shift is up to the keyboard.
                let sign = !k.chars().all(char::is_alphabetic);
                let shift = if sign { ModifiersState::SHIFT } else { ModifiersState::empty() };
                *k == c.to_lowercase() && self.mods - shift == mods - shift
            }
            _ => false,
        }
    }

    fn key(&self) -> String {
        match &self.press {
            Press::Typed(c) => c.to_uppercase(),
            Press::Named(k) => match F.iter().position(|f| f == k) {
                Some(n) => format!("F{}", n + 1),
                None => NAMED.iter().find(|(_, n, _)| n == k).map_or("", |(.., label)| label).into(),
            },
        }
    }

    fn mods(&self) -> String {
        MODS.iter().filter(|(_, m, _)| self.mods.contains(*m)).map(|(.., label)| format!("{label}+")).collect()
    }
}

pub struct Keys(Vec<(Chord, usize)>);

impl Keys {
    /// The usual ones, and what the user wants instead: `"ctrl+shift+g" =
    /// "search"`, or `"none"` to leave a key to the programs.
    pub fn new(wanted: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut all: Vec<(Chord, usize)> = Vec::new();
        for (i, c) in COMMANDS.iter().enumerate() {
            all.extend(c.keys.iter().filter_map(|k| Some((Chord::parse(k)?, i))));
        }
        for (keys, name) in wanted {
            let chord = Chord::parse(keys).ok_or_else(|| format!("[keys] {keys:?}: {}", tr("not a key to use")))?;
            all.retain(|(c, _)| !c.same(&chord));
            if name != "none" {
                let i = COMMANDS.iter().position(|c| c.name == name);
                let i = i.ok_or_else(|| format!("[keys] {name:?}: {}", tr("there is no such command")))?;
                // First: it is the one that menus show.
                all.insert(0, (chord, i));
            }
        }
        Ok(Self(all))
    }

    pub fn usual() -> Self {
        Self::new(&BTreeMap::new()).unwrap_or(Self(Vec::new()))
    }

    pub fn find(&self, mods: ModifiersState, key: &Key) -> Option<&'static Command> {
        self.0.iter().find(|(c, _)| c.is(mods, key)).map(|(_, i)| &COMMANDS[*i])
    }

    fn chord(&self, name: &str) -> Option<&Chord> {
        self.0.iter().find(|(_, i)| COMMANDS[*i].name == name).map(|(c, _)| c)
    }

    /// As it is written in menus.
    pub fn show(&self, name: &str) -> String {
        self.chord(name).map(|c| c.mods() + &c.key()).unwrap_or_default()
    }

    /// Every command: its name, its keys and what it does.
    pub fn list(&self) -> String {
        let mut out = String::new();
        for (i, c) in COMMANDS.iter().enumerate() {
            let keys: Vec<_> = self.0.iter().filter(|(_, n)| *n == i).map(|(c, _)| c.mods() + &c.key()).collect();
            out += &format!("{:<18}{:<27}{}\n", c.name, keys.join(", "), c.label());
        }
        out
    }

    /// Several at once: "Ctrl+Shift+T / N".
    pub fn show_all(&self, names: &[&str]) -> String {
        let mut out = String::new();
        let mut before = None;
        for c in names.iter().filter_map(|n| self.chord(n)) {
            if !out.is_empty() {
                out += " / ";
            }
            let mods = c.mods();
            if before.as_ref() != Some(&mods) {
                out += &mods;
            }
            out += &c.key();
            before = Some(mods);
        }
        out
    }
}

/// How well something fits what has been typed: its letters, in that order.
/// None: not at all. Higher is better.
pub fn fits(typed: &str, text: &str) -> Option<i32> {
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0;
    for word in typed.to_lowercase().split_whitespace() {
        // As one piece, best at the beginning of a word; else spread out.
        let word: Vec<char> = word.chars().collect();
        let starts = |i: usize| i == 0 || !text[i - 1].is_alphanumeric();
        let whole = (0..text.len()).filter(|i| text[*i..].starts_with(&word)).map(|i| if starts(i) { 100 - i.min(50) as i32 } else { 40 }).max();
        score += match whole {
            Some(s) => s,
            None => {
                let (mut at, mut s) = (0, 0);
                for c in &word {
                    let i = at + text[at..].iter().position(|t| t == c)?;
                    s += if starts(i) { 6 } else if i == at { 3 } else { -2 };
                    at = i + 1;
                }
                s.min(39)
            }
        };
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(wanted: &[(&str, &str)]) -> Result<Keys, String> {
        Keys::new(&wanted.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())
    }

    fn name(k: &Keys, mods: ModifiersState, key: Key) -> Option<&'static str> {
        k.find(mods, &key).map(|c| c.name)
    }

    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const SHIFT: ModifiersState = ModifiersState::SHIFT;

    #[test]
    fn the_usual_ones() {
        let k = keys(&[]).unwrap();
        let typed = |c: &str| Key::Character(c.into());
        assert_eq!(k.0.len(), COMMANDS.iter().map(|c| c.keys.len()).sum::<usize>(), "all are understood");
        assert_eq!(name(&k, CTRL | SHIFT, typed("T")), Some("new-tab"));
        assert_eq!(name(&k, CTRL, typed("t")), None);
        // Plus and equals, with or without Shift.
        assert_eq!(name(&k, CTRL, typed("+")), Some("larger-text"));
        assert_eq!(name(&k, CTRL | SHIFT, typed("=")), Some("larger-text"));
        assert_eq!(name(&k, SHIFT, Key::Named(NamedKey::PageUp)), Some("page-up"));
        assert_eq!(name(&k, ModifiersState::empty(), Key::Named(NamedKey::F11)), Some("full-screen"));
        assert_eq!(name(&k, ModifiersState::ALT, typed("9")), Some("last-tab"));
        assert_eq!(k.show("larger-text"), "Ctrl++");
        assert_eq!(k.show_all(&["new-tab", "new-window", "tab-1"]), "Ctrl+Shift+T / N / Alt+1");
        // No two commands with the same keys or name.
        for (i, (c, n)) in k.0.iter().enumerate() {
            assert!(k.0[i + 1..].iter().all(|(o, _)| o != c), "{}", COMMANDS[*n].name);
        }
        let mut names: Vec<_> = COMMANDS.iter().map(|c| c.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), COMMANDS.len());
    }

    /// What it promises to keep must be there, and nothing be left out.
    #[test]
    fn the_handbook_has_them_all() {
        let book = include_str!("../docs/handbook.md");
        // One row for eight of them.
        let book = book.replace("| `tab-1` … `tab-8` |", &(1..=8).map(|i| format!("| `tab-{i}` |\n")).collect::<String>());
        let names = book.lines().filter_map(|l| l.strip_prefix("| `")?.split_once("` |")).map(|(n, _)| n);
        let names: Vec<_> = names.skip_while(|n| *n != COMMANDS[0].name).collect();
        assert_eq!(names, COMMANDS.iter().map(|c| c.name).collect::<Vec<_>>());
    }

    #[test]
    fn the_users_own() {
        let k = keys(&[("Ctrl+Shift+T", "search"), ("ctrl+shift+n", "none"), ("ctrl+shift+=", "none"), ("super+enter", "new-tab")]).unwrap();
        assert_eq!(name(&k, CTRL | SHIFT, Key::Character("T".into())), Some("search"));
        assert_eq!(name(&k, CTRL | SHIFT, Key::Character("N".into())), None);
        // The same key, whether it needs Shift or not.
        assert_eq!(name(&k, CTRL, Key::Character("=".into())), None);
        assert_eq!((k.show("new-tab").as_str(), k.show("search").as_str()), ("Super+Enter", "Ctrl+Shift+T"));
        for (key, command) in [("a", "search"), ("shift+a", "search"), ("enter", "search"), ("ctrl+nosuch", "search"), ("hyper+a", "search"), ("ctrl+a", "nosuch"), ("", "search")] {
            assert!(keys(&[(key, command)]).is_err(), "{key} {command}");
        }
    }

    #[test]
    fn looking_for_a_command() {
        let best = |typed: &str| {
            let score = |c: &&Command| fits(typed, c.says);
            COMMANDS.iter().rev().filter(|c| score(c).is_some()).max_by_key(score).map(|c| c.name)
        };
        assert_eq!(best("sear"), Some("search"));
        assert_eq!(best("new below"), Some("split-down"));
        assert_eq!(best("pane right split"), Some("split-right"));
        assert_eq!(best("fscr"), Some("full-screen"));
        assert_eq!(best("xyzzy"), None);
    }
}
