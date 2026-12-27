//! Sets of tabs that the user has given a name: which panes there are, in
//! which directories, and the commands that run in them. A file for each in
//! ~/.config/ai-terminal/sets/, written so that it can be changed by hand.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

use serde::Deserialize;

use crate::{
    config,
    saved::{Place, Tab},
    shell,
    words::tr,
};

/// More panes than this is a mistake.
const MOST: usize = 100;

/// A pane, or several beside or below each other.
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Node {
    /// Of a tab.
    name: Option<String>,
    cwd: Option<String>,
    command: Option<String>,
    beside: Option<Vec<Node>>,
    below: Option<Vec<Node>>,
    /// How much of two the first one gets.
    part: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    #[serde(default)]
    tab: Vec<Node>,
}

/// None: it cannot be the name of a file, or the file would not be found.
fn path(name: &str) -> Option<PathBuf> {
    let fine = !name.is_empty() && name.len() <= 100 && !name.starts_with('.') && !name.contains(|c: char| c == '/' || c.is_control());
    fine.then(|| Some(config::path()?.with_file_name("sets").join(format!("{name}.toml"))))?
}

fn path_or(name: &str) -> Result<PathBuf, String> {
    path(name).ok_or_else(|| tr("A set needs a name, without / and not with a dot first.").into())
}

/// All of them, in order.
pub fn names() -> Vec<String> {
    let Some(files) = path("x").and_then(|p| fs::read_dir(p.parent()?).ok()) else { return Vec::new() };
    let name = |f: fs::DirEntry| f.file_name().to_str()?.strip_suffix(".toml").filter(|n| path(n).is_some()).map(str::to_string);
    let mut out: Vec<String> = files.flatten().filter_map(name).collect();
    out.sort_by_cached_key(|n| n.to_lowercase());
    out
}

pub fn exists(name: &str) -> Result<bool, String> {
    Ok(path_or(name)?.exists())
}

pub fn read(name: &str) -> Result<Vec<Tab>, String> {
    let path = path_or(name)?;
    let failed = |e: String| format!("{}: {e}", shell::tilde(&path));
    parse(&fs::read_to_string(&path).map_err(|e| failed(e.to_string()))?).map_err(failed)
}

pub fn write(name: &str, tabs: &[Tab]) -> Result<(), String> {
    let path = path_or(name)?;
    let failed = |e: std::io::Error| format!("{}: {e}", shell::tilde(&path));
    fs::create_dir_all(path.with_file_name("")).map_err(failed)?;
    let new = path.with_extension("new");
    // What runs in the panes is nobody else's business.
    let mut file = OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&new).map_err(failed)?;
    file.write_all(written(name, tabs).as_bytes()).map_err(failed)?;
    drop(file);
    fs::rename(new, &path).map_err(failed)
}

fn parse(text: &str) -> Result<Vec<Tab>, String> {
    let set: Set = toml::from_str(text).map_err(|e| config::said(&e, text))?;
    let tab = |mut n: Node| Ok(Tab { name: n.name.take().filter(|n| !n.trim().is_empty()), panes: n.place()?, active: 0, zoomed: false });
    let tabs = set.tab.into_iter().map(tab).collect::<Result<Vec<_>, &str>>()?;
    match tabs.iter().map(|t| t.panes.count()).sum() {
        0 => Err(tr("There are no tabs in it.").into()),
        1..=MOST => Ok(tabs),
        _ => Err(tr("There are too many panes in it.").into()),
    }
}

impl Node {
    fn place(self) -> Result<Place, &'static str> {
        let (beside, halves) = match (self.beside, self.below) {
            (None, None) if self.part.is_none() => return Ok(Place::Pane { cwd: self.cwd, command: self.command, key: None }),
            (Some(all), None) => (true, all),
            (None, Some(all)) => (false, all),
            _ => return Err(tr("Panes are either beside each other or below each other.")),
        };
        if self.cwd.is_some() || self.command.is_some() {
            return Err(tr("cwd and command belong to one pane, not to several."));
        }
        if halves.len() < 2 || self.part.is_some() && halves.len() > 2 {
            return Err(tr("There are to be two panes or more, and part is for two."));
        }
        if halves.iter().any(|h| h.name.is_some()) {
            return Err(tr("Only tabs have names."));
        }
        // More than two are the same size: the first one, and the rest.
        let count = halves.len();
        let mut all = halves.into_iter().map(Self::place).collect::<Result<Vec<_>, _>>()?.into_iter().rev();
        let mut rest = all.next().ok_or("")?;
        for (n, place) in all.enumerate() {
            let part = self.part.filter(|_| count == 2).unwrap_or(1.0 / (n + 2) as f32);
            rest = Place::Fork { beside, part, halves: Box::new([place, rest]) };
        }
        Ok(rest)
    }
}

fn written(name: &str, tabs: &[Tab]) -> String {
    let mut out = format!(
        "# {}\n# {} ai-terminal --set {}\n",
        tr("Opened with the command open-set. What is written after command runs then."),
        tr("Or:"),
        shell::line([name]),
    );
    for tab in tabs {
        out += "\n[[tab]]\n";
        if let Some(name) = &tab.name {
            out += &format!("name = {}\n", string(name));
        }
        for (key, value) in fields(&tab.panes, 0) {
            out += &format!("{key} = {value}\n");
        }
    }
    out
}

fn fields(place: &Place, depth: usize) -> Vec<(&'static str, String)> {
    match place {
        Place::Pane { cwd, command, .. } => {
            let text = |key, s: &Option<String>| s.as_ref().map(|s| (key, string(s)));
            [text("cwd", cwd), text("command", command)].into_iter().flatten().collect()
        }
        Place::Fork { beside, part, halves } => {
            let indent = "  ".repeat(depth + 1);
            let inner = |half: &Place| {
                let all: Vec<String> = fields(half, depth + 1).into_iter().map(|(k, v)| format!("{k} = {v}")).collect();
                if all.is_empty() { format!("{indent}{{}},\n") } else { format!("{indent}{{ {} }},\n", all.join(", ")) }
            };
            let list = format!("[\n{}{}{}]", inner(&halves[0]), inner(&halves[1]), "  ".repeat(depth));
            let part = ((part - 0.5).abs() > 0.004).then(|| ("part", format!("{part:.2}")));
            part.into_iter().chain([(if *beside { "beside" } else { "below" }, list)]).collect()
        }
    }
}

/// On one line, whatever there is in it.
fn string(text: &str) -> String {
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c if c.is_control() => out += &format!("\\u{:04X}", u32::from(c)),
            c => out.push(c),
        }
    }
    out + "\""
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(cwd: &str, command: Option<&str>) -> Place {
        Place::Pane { cwd: Some(cwd.into()), command: command.map(Into::into), key: None }
    }

    fn fork(beside: bool, part: f32, halves: [Place; 2]) -> Place {
        Place::Fork { beside, part, halves: Box::new(halves) }
    }

    fn tab(name: Option<&str>, panes: Place) -> Tab {
        Tab { name: name.map(Into::into), panes, active: 0, zoomed: false }
    }

    #[test]
    fn there_and_back() {
        let tabs = vec![
            tab(None, Place::Pane { cwd: None, command: None, key: None }),
            tab(Some("koden \"här\""), fork(true, 0.25, [pane("~/a\\b", Some("printf 'å\\n'\n\tdone \x1b")), fork(false, 0.5, [pane("/b", None), Place::Pane { cwd: None, command: None, key: None }])])),
        ];
        let text = written("my set", &tabs);
        assert_eq!(parse(&text), Ok(tabs), "{text}");
        assert!(text.contains("--set 'my set'\n"), "{text}");
        crate::chance::rounds(200, |mut dice| {
            fn any(dice: &mut crate::chance::Dice, depth: usize) -> Place {
                let word = |dice: &mut crate::chance::Dice| (dice.roll(3) > 0).then(|| (0..dice.roll(6)).map(|_| ['a', '"', '\\', '\n', '#', 'å', '\'', '\0', '=', '}', '\r'][dice.roll(11)]).collect::<String>());
                match dice.roll(if depth < 5 { 3 } else { 1 }) {
                    0 => Place::Pane { cwd: word(dice), command: word(dice), key: None },
                    n => fork(n == 1, [0.5, 0.25, 0.75][dice.roll(3)], [any(dice, depth + 1), any(dice, depth + 1)]),
                }
            }
            let tabs: Vec<Tab> = (0..1 + dice.roll(3)).map(|_| tab(None, any(&mut dice, 0))).collect();
            let text = written("x", &tabs);
            assert_eq!(parse(&text), Ok(tabs), "{text}");
        });
    }

    #[test]
    fn by_hand() {
        let three = parse("[[tab]]\nbeside = [{ cwd = '~' }, { command = 'top' }, {}]\n").unwrap();
        let Place::Fork { beside: true, part, halves } = &three[0].panes else { panic!("{three:?}") };
        assert!((part - 1.0 / 3.0).abs() < 0.001);
        assert!(matches!(&halves[1], Place::Fork { part: 0.5, .. }), "{three:?}");
        for (wrong, says) in [
            ("", "no tabs"),
            ("[[tab]]\ncomand = 'x'", "comand"),
            ("[[tab]]\nbeside = [{}]", "two panes"),
            ("[[tab]]\npart = 0.3", "either"),
            ("[[tab]]\nbeside = [{}, {}]\nbelow = [{}, {}]", "either"),
            ("[[tab]]\ncwd = '/'\nbelow = [{}, {}]", "one pane"),
            ("[[tab]]\nbelow = [{ name = 'x' }, {}]", "Only tabs"),
            ("[[tab]]\npart = 0.2\nbelow = [{}, {}, {}]", "two panes"),
            (&"[[tab]]\n".repeat(101), "too many"),
        ] {
            let said = parse(wrong).unwrap_err();
            assert!(said.contains(says), "{wrong:?}: {said}");
        }
    }

    #[test]
    fn names_of_files() {
        for wrong in ["", "../x", ".x", "a/b", "a\nb", &"x".repeat(101)] {
            assert!(path(wrong).is_none(), "{wrong:?}");
        }
        assert!(path("Min kod 2").is_none_or(|p| p.ends_with("ai-terminal/sets/Min kod 2.toml")));
    }
}
