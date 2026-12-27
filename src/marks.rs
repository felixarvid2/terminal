//! Where commands start and end, from the shell's OSC 133 marks (see
//! shell/), and what they printed.
//!
//!   OSC 133;A   the prompt starts
//!   OSC 133;B   the prompt ends, the command line starts
//!   OSC 133;C   the command runs (cmdline=… is what was typed)
//!   OSC 133;D;N the command ended with exit status N
//!   OSC 133;ait-server, ait-dir and ait-home   where the shell is (ssh.rs)
//!
//! stream.rs finds them among the bytes from the PTY.

use alacritty_terminal::vte::{Params, Parser, Perform};

use crate::pack::{Reader, Writer};

const HEAD: usize = 16 * 1024;
const TAIL: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    PromptStart,
    PromptEnd,
    /// `unsure`: the shell did not store a new history entry, so `command`
    /// is the previous one. Either the same command again, or one typed with
    /// a leading space to keep it out of the history.
    CommandStart { command: Option<String>, unsure: bool },
    CommandEnd { status: Option<i32> },
    /// Ours (ssh.rs): from now on it is the shell on a server that says so.
    Server { server: String, shell: String },
    /// The directory on the server.
    Directory(String),
    /// ssh has ended.
    Home,
}

/// What follows "133;".
pub fn parse(osc: &[u8]) -> Option<Mark> {
    let text = String::from_utf8_lossy(osc);
    let mut parts = text.split(';');
    match parts.next()? {
        "A" => Some(Mark::PromptStart),
        "B" => Some(Mark::PromptEnd),
        "C" => {
            let (mut command, mut unsure) = (None, false);
            for part in parts {
                match part.split_once('=') {
                    // cmdline_url: fish 4 and others write the same encoding.
                    Some(("cmdline" | "cmdline_url", v)) => command = Some(decode(v)),
                    Some(("unsure", v)) => unsure = v == "1",
                    _ => {}
                }
            }
            Some(Mark::CommandStart { command, unsure })
        }
        "ait-server" => {
            let mut get = |key: &str| Some(decode(parts.next()?.strip_prefix(key)?.strip_prefix('=')?));
            Some(Mark::Server { server: get("server")?, shell: get("shell")? })
        }
        "ait-dir" => Some(Mark::Directory(decode(parts.next()?))),
        "ait-home" => Some(Mark::Home),
        "D" => Some(Mark::CommandEnd { status: parts.next().and_then(|s| s.parse().ok()) }),
        _ => None,
    }
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What a command printed: the beginning and the end of it, however much it was.
#[derive(Default)]
pub struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: usize,
}

impl Capture {
    pub fn push(&mut self, mut bytes: &[u8]) {
        let room = HEAD - self.head.len();
        let n = room.min(bytes.len());
        self.head.extend_from_slice(&bytes[..n]);
        bytes = &bytes[n..];
        if bytes.len() > TAIL {
            self.dropped += bytes.len() - TAIL;
            bytes = &bytes[bytes.len() - TAIL..];
        }
        let over = (self.tail.len() + bytes.len()).saturating_sub(TAIL);
        self.tail.drain(..over);
        self.dropped += over;
        self.tail.extend(bytes);
    }

    pub fn save(&self, w: &mut Writer) {
        let (a, b) = self.tail.as_slices();
        w.bytes(&self.head);
        w.bytes(&[a, b].concat());
        w.number(self.dropped);
    }

    pub fn load(r: &mut Reader) -> Option<Self> {
        let out = Self { head: r.bytes()?.to_vec(), tail: r.bytes()?.to_vec().into(), dropped: r.number()? };
        (out.head.len() <= HEAD).then_some(out)
    }

    pub fn text(&self) -> String {
        let (a, b) = self.tail.as_slices();
        if self.dropped == 0 {
            return plain(&[&self.head, a, b].concat());
        }
        // The cut can be in the middle of a line, a character or a sequence:
        // start the tail at its next line.
        let tail = [a, b].concat();
        let start = tail.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        format!("{}\n[…]\n{}", plain(&self.head), plain(&tail[start..]))
    }
}

/// Terminal output as plain text: escape sequences gone, and lines that were
/// drawn over (progress bars) as they looked in the end.
pub fn plain(bytes: &[u8]) -> String {
    let mut page = Page { rows: vec![Vec::new()], row: 0, col: 0 };
    Parser::new().advance(&mut page, bytes);
    let mut out = String::new();
    for row in &page.rows {
        let line: String = row.iter().collect();
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out.trim_matches('\n').to_string()
}

struct Page {
    rows: Vec<Vec<char>>,
    row: usize,
    col: usize,
}

/// No terminal is this wide; a sequence asking for more is broken or hostile.
const MAX_COL: usize = 4096;
/// Rows a sequence may skip downwards at once.
const MAX_DOWN: usize = 512;

impl Page {
    fn down(&mut self, n: usize) {
        self.row += n.min(MAX_DOWN);
        if self.row >= self.rows.len() {
            self.rows.resize(self.row + 1, Vec::new());
        }
    }
}

impl Perform for Page {
    fn print(&mut self, c: char) {
        // DEL and the like, which no terminal shows.
        if c.is_control() {
            return;
        }
        let row = &mut self.rows[self.row];
        if self.col >= row.len() {
            row.resize(self.col, ' ');
            row.push(c);
        } else {
            row[self.col] = c;
        }
        self.col += 1;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.down(1),
            b'\r' => self.col = 0,
            0x08 => self.col = self.col.saturating_sub(1),
            b'\t' => self.col = ((self.col / 8 + 1) * 8).min(MAX_COL),
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, _: &[u8], _: bool, action: char) {
        let first = params.iter().next().and_then(|p| p.first().copied()).unwrap_or(0) as usize;
        let n = first.max(1);
        match action {
            'A' | 'F' => {
                self.row = self.row.saturating_sub(n);
                if action == 'F' {
                    self.col = 0;
                }
            }
            'B' | 'E' => {
                self.down(n);
                if action == 'E' {
                    self.col = 0;
                }
            }
            'C' => self.col = (self.col + n).min(MAX_COL),
            'D' => self.col = self.col.saturating_sub(n),
            'G' => self.col = (n - 1).min(MAX_COL),
            'K' => {
                let row = &mut self.rows[self.row];
                match first {
                    0 => row.truncate(self.col),
                    1 => row.iter_mut().take(self.col + 1).for_each(|c| *c = ' '),
                    _ => row.clear(),
                }
            }
            'J' if first == 0 => {
                self.rows[self.row].truncate(self.col);
                self.rows.truncate(self.row + 1);
            }
            'J' if first >= 2 => {
                self.rows = vec![Vec::new()];
                (self.row, self.col) = (0, 0);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_understood() {
        assert_eq!(parse(b"A;cl=line"), Some(Mark::PromptStart));
        assert_eq!(parse(b"B"), Some(Mark::PromptEnd));
        assert_eq!(parse(b"C;cmdline=ls%20-l%3B;unsure=1"), Some(Mark::CommandStart { command: Some("ls -l;".into()), unsure: true }));
        assert_eq!(parse(b"D;2"), Some(Mark::CommandEnd { status: Some(2) }));
        assert_eq!(parse(b"Z"), None);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(decode("a%0Ab%25"), "a\nb%");
        assert_eq!(decode("100% å%"), "100% å%");
    }

    #[test]
    fn plain_text() {
        assert_eq!(plain(b"\x1b[31mfel\x1b[0m: \x1b]0;t\x07x\r\n"), "fel: x");
        assert_eq!(plain("10 %\r50 %\r100 % klart\r\n".as_bytes()), "100 % klart");
        assert_eq!(plain(b"ab\x08c"), "ac");
        assert_eq!(plain(b"lang rad\r\x1b[Kkort"), "kort");
        // Two lines redrawn in place, as cargo and docker do.
        assert_eq!(plain(b"a 1\r\nb 1\r\n\x1b[2Aa 2\r\nb 2\r\n"), "a 2\nb 2");
        assert_eq!(plain(b"gammalt\r\n\x1b[H\x1b[2Jnytt"), "nytt");
    }

    #[test]
    fn hostile_sequences_stay_small() {
        let mut page = Page { rows: vec![Vec::new()], row: 0, col: 0 };
        Parser::new().advance(&mut page, b"\x1b[65535B\x1b[65535C\x1b[65535C\x1b[65535Cx");
        assert!(page.rows.len() <= MAX_DOWN + 1);
        assert!(page.rows.last().unwrap().len() <= MAX_COL + 1);
    }

    #[test]
    fn capture_keeps_both_ends() {
        let mut c = Capture::default();
        c.push(b"first\r\n");
        for i in 0..20_000 {
            c.push(format!("line {i}\r\n").as_bytes());
        }
        c.push(b"last\r\n");
        let text = c.text();
        assert!(text.starts_with("first\nline 0\n"));
        assert!(text.contains("\n[…]\nline "));
        assert!(text.ends_with("line 19999\nlast"));
        assert!(text.len() < HEAD + TAIL);

        let mut big = Capture::default();
        big.push(&vec![b'x'; HEAD + 3 * TAIL]);
        assert_eq!(big.tail.len(), TAIL);
        assert_eq!(big.dropped, 2 * TAIL);
    }
}
