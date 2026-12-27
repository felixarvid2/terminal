//! What the window says, in the user's language. The program is written in
//! English; lang/ has the other languages, and so may
//! ~/.config/ai-terminal/languages/.

use std::{collections::HashMap, fmt::Display, sync::OnceLock};

/// The languages in the program itself.
const LANGUAGES: [(&str, &str); 1] = [("sv", include_str!("../lang/sv.toml"))];

type Words = HashMap<String, &'static str>;

/// A text from the program, as the user reads it.
pub fn tr(english: &'static str) -> &'static str {
    static WORDS: OnceLock<Words> = OnceLock::new();
    WORDS.get_or_init(|| language().map(|l| load(&l)).unwrap_or_default()).get(english).copied().unwrap_or(english)
}

/// The same with {names} in it, and what takes their places.
pub fn fill(english: &'static str, with: &[(&str, &dyn Display)]) -> String {
    put_in(tr(english), with)
}

fn put_in(text: &str, with: &[(&str, &dyn Display)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let found = rest.find('}').and_then(|j| Some((j, with.iter().find(|(name, _)| *name == &rest[1..j])?.1)));
        match found {
            Some((j, value)) => {
                out += &value.to_string();
                rest = &rest[j + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// "sv_SE" or "sv". None: English, or nothing at all.
fn language() -> Option<String> {
    let all = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))?;
    let name = all.split(['.', '@']).next()?;
    let known = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with("en") && name != "C" && name != "POSIX";
    known.then(|| name.to_string())
}

/// The wider language first, so that pt_BR only needs what differs from pt.
fn load(language: &str) -> Words {
    let mut out = Words::new();
    let wide = language.split('_').next().unwrap_or(language);
    let names = if wide == language { vec![language] } else { vec![wide, language] };
    for name in names {
        let mine = crate::config::path().map(|p| p.with_file_name("languages").join(format!("{name}.toml")));
        let built_in = LANGUAGES.iter().find(|(l, _)| *l == name).map(|(_, text)| text.to_string());
        for (text, path) in [(built_in, None), (mine.as_ref().and_then(|p| std::fs::read_to_string(p).ok()), mine.as_ref())] {
            match text.map(|t| toml::from_str::<HashMap<String, String>>(&t)) {
                // They are needed for as long as the program runs.
                Some(Ok(words)) => out.extend(words.into_iter().filter(|(_, w)| !w.is_empty()).map(|(k, w)| (k, &*w.leak()))),
                Some(Err(e)) => eprintln!("ai-terminal: {}: {e}", path.map_or_else(String::new, |p| p.display().to_string())),
                None => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_filled_in_once() {
        assert_eq!(put_in("{a} and {b}{", &[("a", &"{b}"), ("b", &2)]), "{b} and 2{");
        assert_eq!(put_in("{c} {", &[("a", &1)]), "{c} {");
    }

    /// Every text in the code, without the \ that lets it go on on the next line.
    fn texts() -> Vec<String> {
        let calls = regex::Regex::new(r#"(?s)\b(?:tr|fill)\(\s*(?:if [^{"]*\{ )?("(?:[^"\\]|\\.)*")(?: \} else \{ ("(?:[^"\\]|\\.)*") \})?|\bcommand\("[^"]*", ("(?:[^"\\]|\\.)*")|r"[^"]*",\s*("(?:[^"\\]|\\.)*")\),|const HELP: &str = ("(?:[^"\\]|\\.)*")"#).unwrap();
        let next_line = regex::Regex::new(r"\\\n\s*").unwrap();
        let mut dirs = vec![std::path::PathBuf::from("src")];
        let mut out = Vec::new();
        while let Some(dir) = dirs.pop() {
            for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
                if f.is_dir() {
                    dirs.push(f);
                } else if !f.ends_with("words.rs") {
                    let code = std::fs::read_to_string(&f).unwrap();
                    let code = code.split("#[cfg(test)]\nmod tests").next().unwrap();
                    for c in calls.captures_iter(code) {
                        for text in c.iter().skip(1).flatten() {
                            let text = next_line.replace_all(text.as_str(), "").replace('\n', "\\n");
                            out.push(toml::from_str::<HashMap<String, String>>(&format!("a = {text}")).unwrap().remove("a").unwrap());
                        }
                    }
                }
            }
        }
        out
    }

    #[test]
    fn every_text_is_translated() {
        let used = texts();
        assert!(used.len() > 150, "{}", used.len());
        let name = regex::Regex::new(r"\{\w+\}").unwrap();
        for (language, file) in LANGUAGES {
            let words: HashMap<String, String> = toml::from_str(file).unwrap();
            for text in &used {
                assert!(words.contains_key(text), "lang/{language}.toml lacks {text:?}");
            }
            for (text, word) in &words {
                assert!(used.contains(text), "lang/{language}.toml: nothing says {text:?}");
                let names = |t: &str| {
                    let mut all: Vec<_> = name.find_iter(t).map(|m| m.as_str().to_string()).collect();
                    all.sort();
                    all
                };
                assert_eq!(names(text), names(word), "lang/{language}.toml: {text:?}");
            }
        }
    }
}
