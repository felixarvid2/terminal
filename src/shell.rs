//! What to run in a tab, and the shell integration that tells where commands
//! start and end (shell/, read by marks.rs).

use std::{
    env, fs, io,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use serde::{Deserialize, Serialize};

use crate::ssh::{self, Call};

pub const BASH: &str = include_str!("../shell/bash.sh");
pub const ZSH: &str = include_str!("../shell/zshenv.zsh");
pub const FISH: &str = include_str!("../shell/fish.fish");

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// A shell, rather than a program given with -e: closing it is no loss
    /// while it waits at its prompt.
    pub shell: bool,
    /// To be typed at its first prompt.
    #[serde(skip)]
    pub first: Option<String>,
    /// It tells when it has a prompt.
    tells: bool,
}

/// The words as they are written in a shell.
pub fn line<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> String {
    let plain = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_=+:,./@%".contains(c));
    let word = |w: &str| if plain(w) { w.to_string() } else { quoted(w) };
    words.into_iter().map(|w| word(w.as_ref())).collect::<Vec<_>>().join(" ")
}

/// The same word in every shell. A backslash stands outside the single quotes:
/// inside them it means something in fish.
pub fn quoted(name: &str) -> String {
    let mut out = String::from("'");
    for c in name.chars() {
        match c {
            '\'' => out += r"'\''",
            '\\' => out += r"'\\'",
            c => out.push(c),
        }
    }
    out + "'"
}

impl Launch {
    /// The program given with -e.
    pub fn command(argv: &[String]) -> Self {
        Self { program: argv[0].clone(), args: argv[1..].to_vec(), ..Default::default() }
    }

    /// The configured shell, or $SHELL.
    pub fn shell(configured: &[String], integrate: bool) -> Self {
        let (program, args) = match configured {
            [program, args @ ..] => (program.clone(), args.to_vec()),
            [] => {
                let shell = env::var("SHELL").ok().filter(|s| !s.is_empty());
                (shell.unwrap_or_else(|| "/bin/sh".into()), Vec::new())
            }
        };
        let plain = Self { program, args, shell: true, ..Default::default() };
        if !integrate {
            return plain;
        }
        // Without the files the shell still works, only without the marks.
        match write_scripts() {
            Ok(dir) => plain.integrated(&dir, env::var("ZDOTDIR").ok()),
            Err(e) => {
                eprintln!("ai-terminal: no shell integration: {e}");
                plain
            }
        }
    }

    pub fn name(&self) -> &str {
        if self.args.first().is_some_and(|a| a == "--ssh") {
            return "ssh";
        }
        self.program.rsplit('/').next().unwrap_or(&self.program)
    }

    /// Lets the shell's `ssh` start the shells on servers in the same way.
    pub fn with_ssh(mut self) -> Self {
        if let Ok(exe) = env::current_exe() {
            self.env.push(("AIT_SSH".into(), exe.to_string_lossy().into_owned()));
        }
        self
    }

    /// The same, with this at its first prompt.
    pub fn with_first(self, first: Option<String>) -> Self {
        Self { first, ..self }
    }

    pub fn tells(&self) -> bool {
        self.tells
    }

    /// Another shell on the server of a pane.
    pub fn on_server(call: &Call, directory: Option<String>, integrate: bool) -> Self {
        let plain = Self { program: "ssh".into(), args: call.again(), ..Default::default() };
        match env::current_exe() {
            Ok(exe) if integrate => Self {
                program: exe.to_string_lossy().into_owned(),
                args: ["--ssh".into()].into_iter().chain(plain.args).collect(),
                env: directory.map(|d| (ssh::DIRECTORY.into(), d)).into_iter().collect(),
                ..Default::default()
            },
            _ => plain,
        }
    }

    fn integrated(mut self, dir: &Path, zdotdir: Option<String>) -> Self {
        let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
        self.tells = true;
        match self.name() {
            // --rcfile only counts for an interactive shell that is no login
            // shell; arguments of the user's own may say otherwise.
            "bash" if self.args.is_empty() => self.args = vec!["--rcfile".into(), at("bash.sh")],
            "zsh" => {
                if let Some(z) = zdotdir {
                    self.env.push(("AIT_ZDOTDIR".into(), z));
                }
                self.env.push(("ZDOTDIR".into(), at("zsh")));
            }
            "fish" => self.args.extend(["--init-command".into(), format!("source '{}'", at("fish.fish"))]),
            _ => self.tells = false,
        }
        self
    }
}

/// The scripts are in the program; the shells need them as files.
fn write_scripts() -> io::Result<PathBuf> {
    let absolute = |k: &str| env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute("XDG_RUNTIME_DIR")
        .or_else(|| absolute("XDG_CACHE_HOME"))
        .or_else(|| Some(absolute("HOME")?.join(".cache")))
        .ok_or_else(|| io::Error::other("neither XDG_RUNTIME_DIR nor HOME is set"))?;
    let dir = base.join("ai-terminal");
    write_scripts_in(&dir)?;
    Ok(dir)
}

fn write_scripts_in(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("zsh"))?;
    for (name, text) in [("bash.sh", BASH), ("zsh/.zshenv", ZSH), ("fish.fish", FISH)] {
        let path = dir.join(name);
        if fs::read_to_string(&path).is_ok_and(|old| old == text) {
            continue;
        }
        // A shell that starts at the same time must not read half a file.
        static NTH: AtomicU32 = AtomicU32::new(0);
        let new = path.with_extension(format!("new{}-{}", std::process::id(), NTH.fetch_add(1, Ordering::Relaxed)));
        fs::write(&new, text)?;
        fs::rename(&new, &path)?;
    }
    Ok(())
}

/// Containers from distrobox, for the menu beside the new-tab button.
pub fn containers() -> Vec<String> {
    let Ok(out) = std::process::Command::new("distrobox").args(["list", "--no-color"]).output() else {
        return Vec::new();
    };
    parse_containers(&String::from_utf8_lossy(&out.stdout))
}

/// ID | NAME | STATUS | IMAGE, after a heading.
fn parse_containers(table: &str) -> Vec<String> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| l.split('|').nth(1))
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// And back again.
pub fn untilde(path: &str) -> PathBuf {
    let rest = path.strip_prefix('~').filter(|r| r.is_empty() || r.starts_with('/'));
    match rest.zip(env::var_os("HOME")) {
        Some((rest, home)) => Path::new(&home).join(rest.trim_start_matches('/')),
        None => path.into(),
    }
}

/// A path with ~ for the home directory.
pub fn tilde(path: &Path) -> String {
    match env::var_os("HOME").and_then(|h| path.strip_prefix(&h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(program: &str, args: &[&str]) -> Launch {
        Launch { program: program.into(), args: args.iter().map(|s| s.to_string()).collect(), shell: true, ..Default::default() }
    }

    #[test]
    fn integration_per_shell() {
        let dir = Path::new("/run/x");
        assert_eq!(sh("/bin/bash", &[]).integrated(dir, None).args, ["--rcfile", "/run/x/bash.sh"]);
        assert_eq!(sh("/bin/bash", &["-l"]).integrated(dir, None).args, ["-l"]);
        let z = sh("zsh", &[]).integrated(dir, Some("/z".into()));
        assert_eq!(z.env, [("AIT_ZDOTDIR".into(), "/z".into()), ("ZDOTDIR".into(), "/run/x/zsh".into())]);
        assert_eq!(sh("/usr/bin/fish", &[]).integrated(dir, None).args[0], "--init-command");
        assert_eq!(sh("/bin/dash", &[]).integrated(dir, None), sh("/bin/dash", &[]));
    }

    #[test]
    fn lines_of_words() {
        assert_eq!(line(["ssh", "-p", "22", "--", "me@web1", "it's", "", "a;b", "å"]), r"ssh -p 22 -- me@web1 'it'\''s' '' 'a;b' 'å'");
        assert_eq!(line(["ssh", r"a\'; id #"]), r"ssh 'a'\\''\''; id #'");
        assert_eq!(untilde("/a/~"), Path::new("/a/~"));
        assert_eq!(untilde("~x"), Path::new("~x"));
        if let Some(home) = env::var_os("HOME") {
            assert_eq!((untilde("~"), untilde("~/a b")), (PathBuf::from(&home), Path::new(&home).join("a b")));
        }
    }

    #[test]
    fn distrobox_table() {
        let table = "ID           | NAME                 | STATUS             | IMAGE\n\
                     d3c1         | ubuntu               | Up 3 hours         | docker.io/library/ubuntu:24.04\n";
        assert_eq!(parse_containers(table), ["ubuntu"]);
        assert!(parse_containers("").is_empty());
    }
}
