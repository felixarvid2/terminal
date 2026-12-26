//! What went wrong when the program ended by itself: a file on this computer
//! that the user is told about the next time. It is never sent anywhere.

use std::{
    backtrace::Backtrace,
    fmt::Write as _,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

use crate::{saved, words::tr};

/// The path of a report that the user has not been told about.
const UNSEEN: &str = "crashed";
/// Older ones are removed.
const KEEP: usize = 5;

/// The graphics card, once it is known.
static CARD: OnceLock<String> = OnceLock::new();

pub fn card(name: &str) {
    let _ = CARD.set(name.to_string());
}

/// Every thread that panics leaves a report. In a release that ends the
/// program, and this runs before.
pub fn install() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        let thread = std::thread::current();
        let what = format!("{info}\n\nThread: {}\n\n{}", thread.name().unwrap_or("?"), Backtrace::force_capture());
        report(&what);
    }));
}

/// Leaves a report, and says where on stderr.
pub fn report(what: &str) {
    let Some(dir) = saved::dir() else { return };
    match write(&dir, what) {
        Ok(path) => eprintln!("ai-terminal: {}", path.display()),
        Err(e) => eprintln!("ai-terminal: {}: {e}", dir.display()),
    }
}

/// The report from the last time, if the user has not heard of it yet.
pub fn unseen() -> Option<PathBuf> {
    unseen_in(&saved::dir()?)
}

fn write(dir: &Path, what: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let path = dir.join(format!("crash-{:013}-{}.txt", now.as_millis(), std::process::id()));
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "?".into());
    let mut text = String::new();
    let _ = writeln!(text, "{}\n", tr(
        "Rapporten finns bara på den här datorn. Den kan innehålla text från terminalen: läs den innan du visar den för någon.",
        "This report is only on this computer. It may have text from the terminal in it: read it before you show it to anyone."));
    let _ = writeln!(text, "ai-terminal {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(text, "Unix time: {}", now.as_secs());
    let _ = writeln!(text, "Session: {}, {}", env("XDG_SESSION_TYPE"), env("XDG_CURRENT_DESKTOP"));
    let _ = writeln!(text, "Graphics: {}\n", CARD.get().map_or("?", String::as_str));
    text.push_str(what);
    text.push('\n');
    // Nobody else on the computer may read it.
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(text.as_bytes())?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(dir.join(UNSEEN))?
        .write_all(path.as_os_str().as_encoded_bytes())?;
    let old = reports(dir);
    old.iter().take(old.len().saturating_sub(KEEP)).for_each(|p| drop(fs::remove_file(p)));
    Ok(path)
}

/// The oldest first.
fn reports(dir: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt"));
    let mut all: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(ours).collect();
    all.sort();
    all
}

fn unseen_in(dir: &Path) -> Option<PathBuf> {
    let mark = dir.join(UNSEEN);
    let path = PathBuf::from(fs::read_to_string(&mark).ok()?);
    fs::remove_file(mark).ok()?;
    path.exists().then_some(path)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn told_once_and_not_kept_for_ever() {
        let dir = std::env::temp_dir().join(format!("ai-terminal-crash-{}", std::process::id()));
        assert_eq!(unseen_in(&dir), None);
        let path = write(&dir, "index out of bounds").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("index out of bounds") && text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(unseen_in(&dir), Some(path.clone()));
        assert_eq!(unseen_in(&dir), None);

        // Older ones go, and nothing else in the directory does.
        fs::remove_file(path).unwrap();
        fs::write(dir.join("tabs.json"), "{}").unwrap();
        (0..KEEP + 3).for_each(|n| fs::write(dir.join(format!("crash-{n:013}-1.txt")), "").unwrap());
        let last = write(&dir, "again").unwrap();
        let left = reports(&dir);
        assert_eq!((left.len(), left.last()), (KEEP, Some(&last)));
        assert!(dir.join("tabs.json").exists());

        // Removed before the user was told.
        fs::remove_file(last).unwrap();
        assert_eq!(unseen_in(&dir), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
