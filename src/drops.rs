//! What is dragged here from another program, such as files from the file
//! manager. winit tells of files in X11, and clipboard.rs of the rest in
//! Wayland.

/// The kinds that are of use, the best first.
pub const KINDS: &[&str] = &[FILES, "text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING"];
const FILES: &str = "text/uri-list";

#[derive(Debug, PartialEq)]
pub enum What {
    /// Addresses, one on each line.
    Files(String),
    Text(String),
    TooMuch,
}

impl What {
    /// `content`: None if there was too much of it.
    pub fn new(kind: &str, content: Option<Vec<u8>>) -> Self {
        let Some(content) = content else { return Self::TooMuch };
        let text = String::from_utf8_lossy(&content).into_owned();
        // Browsers give a link as text. As a word it cannot be anything more.
        if kind == FILES || is_link(&text) { Self::Files(text) } else { Self::Text(text) }
    }
}

/// One address on the web, and nothing else.
fn is_link(text: &str) -> bool {
    let text = text.trim();
    ["http://", "https://", "ftp://"].iter().any(|s| text.starts_with(s)) && !text.contains(char::is_whitespace)
}

/// The files in a list of addresses. What is not on this computer stays an
/// address.
pub fn files(list: &str) -> Vec<Vec<u8>> {
    let lines = list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    let computer = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    lines.map(|l| path(l, computer.trim()).unwrap_or_else(|| l.into())).collect()
}

/// `file:///a%20b`, `file://computer/a` and `file:/a`. None: it is something
/// else, or on another computer than this one.
fn path(address: &str, computer: &str) -> Option<Vec<u8>> {
    let rest = address.strip_prefix("file:")?;
    let path = match rest.strip_prefix("//") {
        Some(r) => {
            let (host, path) = r.split_at(r.find('/')?);
            if !["", "localhost", computer].iter().any(|h| h.eq_ignore_ascii_case(host)) {
                return None;
            }
            path
        }
        None => rest,
    };
    let hex = |b: Option<&u8>| b.and_then(|b| char::from(*b).to_digit(16));
    let (mut out, bytes, mut i) = (Vec::new(), path.as_bytes(), 0);
    while let Some(b) = bytes.get(i) {
        match (b, hex(bytes.get(i + 1)), hex(bytes.get(i + 2))) {
            (b'%', Some(a), Some(b)) => {
                out.push((a * 16 + b) as u8);
                i += 3;
            }
            _ => {
                out.push(*b);
                i += 1;
            }
        }
    }
    Some(out)
}

/// As one word on a command line. None: it cannot be typed. A control
/// character is a key to the program, and Enter is the user's own.
pub fn word(name: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(name).ok().filter(|n| !n.is_empty() && !n.contains(char::is_control))?;
    let plain = |c: char| c.is_alphanumeric() || "/._-+:@%,".contains(c);
    Some(if name.chars().all(plain) && !name.starts_with('-') { name.into() } else { quoted(name) })
}

/// The same word in every shell. A backslash stands outside the single quotes:
/// inside them it means something in fish.
fn quoted(name: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let list = "# from the file manager\r\nfile:///home/f/a%20b%C3%A5.txt\r\nfile://dator/tmp/x\r\nfile://LOCALHOST/tmp/z\r\nfile:/y%2\r\nsftp://web1/etc\r\n\r\n";
        let got: Vec<String> = files(list).into_iter().map(|f| String::from_utf8(f).unwrap()).collect();
        assert_eq!(got, ["/home/f/a bå.txt", "file://dator/tmp/x", "/tmp/z", "/y%2", "sftp://web1/etc"]);
        assert!(files("\n#\n").is_empty());
        assert_eq!(path("file://Dator/tmp/x", "dator").as_deref(), Some(&b"/tmp/x"[..]));
        assert_eq!(path("file://dator/tmp/x", ""), None);
    }

    #[test]
    fn links_and_text() {
        let text = |t: &str| What::new("text/plain", Some(t.into()));
        assert_eq!(text("https://a.b/?q=$(id);id\n"), What::Files("https://a.b/?q=$(id);id\n".into()));
        for t in ["https://a.b och mer", "https://a.b\nid", "se https://a.b", "id"] {
            assert_eq!(text(t), What::Text(t.into()));
        }
        assert_eq!(What::new(FILES, None), What::TooMuch);
    }

    /// What the shells here make of the words, which must be the names.
    #[test]
    fn the_same_in_every_shell() {
        let names = [r"\", r"end\", r"\'", r"a\'; echo x #", r"a\\'; echo x #", r"'\''", "''", "a'!!'b", "$(id)", "`id`", "~", "=ls", "{a,b}", "https://a.b/?q=$(id);id"];
        let line = names.map(|n| word(n.as_bytes()).unwrap()).join(" ");
        for shell in ["sh", "bash", "zsh", "fish"] {
            let Ok(out) = std::process::Command::new(shell).args(["-c", &format!("printf '%s\\n' {line}")]).output() else { continue };
            assert_eq!(String::from_utf8_lossy(&out.stdout).lines().collect::<Vec<_>>(), names, "{shell}");
        }
    }

    #[test]
    fn words() {
        for (name, typed) in [
            ("/home/f/räksmörgås.txt", "/home/f/räksmörgås.txt"),
            ("/tmp/a b", "'/tmp/a b'"),
            ("/tmp/it's; rm $HOME", r"'/tmp/it'\''s; rm $HOME'"),
            ("-rf", "'-rf'"),
            ("/tmp/~*?", "'/tmp/~*?'"),
            (r"/tmp/a\'; id #", r"'/tmp/a'\\''\''; id #'"),
        ] {
            assert_eq!(word(name.as_bytes()).as_deref(), Some(typed));
        }
        // Nothing that would press a key.
        for name in [&b"/tmp/a\nreboot"[..], b"/tmp/a\rreboot", b"/tmp/\x1b[A", "/tmp/\u{9b}A".as_bytes(), b"/tmp/\xff", b""] {
            assert_eq!(word(name), None, "{name:?}");
        }
    }
}
