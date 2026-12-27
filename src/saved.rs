//! The tabs and panes of the last window, for the next one: where they are
//! and in which directories. Not what was run in them, nor what it printed.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};

/// More than this is a mistake.
const MOST: usize = 100;
const FILE: &str = "tabs.json";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Window {
    pub active: usize,
    pub tabs: Vec<Tab>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub name: Option<String>,
    pub panes: Place,
    /// Which of the panes, in the order they come in.
    pub active: usize,
    pub zoomed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Place {
    Fork { beside: bool, part: f32, halves: Box<[Place; 2]> },
    Pane {
        cwd: Option<String>,
        /// Only in the sets that the user has saved: see sets.rs.
        #[serde(skip)]
        command: Option<String>,
        /// The terminal that is there, if the keeper has it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<u64>,
    },
}

impl Place {
    pub fn count(&self) -> usize {
        match self {
            Self::Pane { .. } => 1,
            Self::Fork { halves, .. } => halves.iter().map(Self::count).sum(),
        }
    }

    /// The directory and the command of every pane.
    pub fn each(&mut self, change: &mut impl FnMut(&mut Option<String>, &mut Option<String>)) {
        match self {
            Self::Pane { cwd, command, .. } => change(cwd, command),
            Self::Fork { halves, .. } => halves.iter_mut().for_each(|h| h.each(change)),
        }
    }
}

/// Where the program keeps what the user has not asked to have somewhere else.
pub fn dir() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("ai-terminal"))
}

/// Nobody wants them back.
pub fn forget() {
    // There may be none.
    let _ = dir().map(|d| fs::remove_file(d.join(FILE)));
}

/// The file, for as long as this window is the one that uses it.
pub struct Store {
    path: PathBuf,
    /// Locked until the program ends. Other windows do without.
    _lock: File,
}

impl Store {
    pub fn open() -> Option<Self> {
        Self::open_in(&dir()?)
    }

    fn open_in(dir: &Path) -> Option<Self> {
        fs::create_dir_all(dir).ok()?;
        let lock = OpenOptions::new().create(true).append(true).mode(0o600).open(dir.join("lock")).ok()?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive).ok()?;
        Some(Self { path: dir.join(FILE), _lock: lock })
    }

    pub fn read(&self) -> Option<Window> {
        let window: Window = serde_json::from_slice(&fs::read(&self.path).ok()?).ok()?;
        let panes: usize = window.tabs.iter().map(|t| t.panes.count()).sum();
        (1..=MOST).contains(&panes).then_some(window)
    }

    /// None: there is nothing to come back to.
    pub fn write(&self, window: Option<&Window>) -> io::Result<()> {
        let Some(window) = window else {
            return fs::remove_file(&self.path).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
        };
        // In one step, so that there never is half a file.
        let new = self.path.with_extension("new");
        let mut file = OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&new)?;
        file.write_all(&serde_json::to_vec(window)?)?;
        drop(file);
        fs::rename(new, &self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let dir = std::env::temp_dir().join(format!("ai-terminal-saved-{}", std::process::id()));
        let store = Store::open_in(&dir).unwrap();
        // The other windows leave it alone.
        assert!(Store::open_in(&dir).is_none());
        assert_eq!(store.read(), None);
        let pane = |cwd: &str| Place::Pane { cwd: Some(cwd.into()), command: None, key: None };
        let window = Window {
            active: 1,
            tabs: vec![
                Tab { name: None, panes: Place::Pane { cwd: None, command: None, key: None }, active: 0, zoomed: false },
                Tab {
                    name: Some("två".into()),
                    panes: Place::Fork { beside: true, part: 0.25, halves: Box::new([pane("/a"), Place::Fork { beside: false, part: 0.5, halves: Box::new([pane("/b"), pane("/c")]) }]) },
                    active: 2,
                    zoomed: true,
                },
            ],
        };
        store.write(Some(&window)).unwrap();
        assert_eq!(store.read(), Some(window));
        // Commands are not kept.
        let window = |command: Option<&str>| {
            let panes = Place::Pane { cwd: None, command: command.map(Into::into), key: None };
            Window { active: 0, tabs: vec![Tab { name: None, panes, active: 0, zoomed: false }] }
        };
        store.write(Some(&window(Some("secret")))).unwrap();
        assert_eq!(store.read(), Some(window(None)));
        store.write(None).unwrap();
        store.write(None).unwrap();
        assert_eq!(store.read(), None);
        fs::write(dir.join("tabs.json"), r#"{"active":0,"tabs":[]}"#).unwrap();
        assert_eq!(store.read(), None);
        drop(store);
        assert!(Store::open_in(&dir).is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
