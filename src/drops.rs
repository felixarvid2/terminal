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
}

impl What {
    pub fn new(kind: &str, content: Vec<u8>) -> Self {
        let text = String::from_utf8_lossy(&content).into_owned();
        if kind == FILES { Self::Files(text) } else { Self::Text(text) }
    }
}

/// The files in a list of addresses. What is not on this computer stays an
/// address.
pub fn files(list: &str) -> Vec<Vec<u8>> {
    let lines = list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
    lines.map(|l| path(l).unwrap_or_else(|| l.into())).collect()
}

/// `file:///a%20b`, `file://computer/a` and `file:/a`.
fn path(address: &str) -> Option<Vec<u8>> {
    let rest = address.strip_prefix("file:")?;
    let path = match rest.strip_prefix("//") {
        Some(r) => &r[r.find('/')?..],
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
    Some(if name.chars().all(plain) && !name.starts_with('-') { name.into() } else { crate::ssh::quoted(name) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let list = "# from the file manager\r\nfile:///home/f/a%20b%C3%A5.txt\r\nfile://dator/tmp/x\r\nfile:/y%2\r\nsftp://web1/etc\r\n\r\n";
        let got: Vec<String> = files(list).into_iter().map(|f| String::from_utf8(f).unwrap()).collect();
        assert_eq!(got, ["/home/f/a bå.txt", "/tmp/x", "/y%2", "sftp://web1/etc"]);
        assert!(files("\n#\n").is_empty());
    }

    #[test]
    fn words() {
        for (name, typed) in [
            ("/home/f/räksmörgås.txt", "/home/f/räksmörgås.txt"),
            ("/tmp/a b", "'/tmp/a b'"),
            ("/tmp/it's; rm $HOME", r"'/tmp/it'\''s; rm $HOME'"),
            ("-rf", "'-rf'"),
            ("/tmp/~*?", "'/tmp/~*?'"),
        ] {
            assert_eq!(word(name.as_bytes()).as_deref(), Some(typed));
        }
        // Nothing that would press a key.
        for name in [&b"/tmp/a\nreboot"[..], b"/tmp/a\rreboot", b"/tmp/\x1b[A", "/tmp/\u{9b}A".as_bytes(), b"/tmp/\xff", b""] {
            assert_eq!(word(name), None, "{name:?}");
        }
    }
}
