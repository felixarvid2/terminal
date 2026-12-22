//! Where commands start and end, from the shell's OSC 133 marks (see
//! shell/), and what they printed.
//!
//!   OSC 133;A   the prompt starts
//!   OSC 133;B   the prompt ends, the command line starts
//!   OSC 133;C   the command runs (cmdline=… is what was typed)
//!   OSC 133;D;N the command ended with exit status N
//!
//! alacritty_terminal skips these sequences, so the bytes from the PTY pass
//! through `Scanner` on their way to it.

use alacritty_terminal::vte::{Params, Parser, Perform};

/// Longer sequences than this are not ours (inline images and the like).
const MAX_OSC: usize = 32 * 1024;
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
}

#[derive(Debug, PartialEq)]
pub enum Piece<'a> {
    Bytes(&'a [u8]),
    Mark(Mark),
}

#[derive(Default, Clone, Copy, PartialEq)]
enum State {
    #[default]
    Ground,
    Escape,
    Osc,
    OscEscape,
}

/// Finds OSC 133 in a byte stream cut anywhere. Every byte is passed on, in
/// order; a mark comes right after the bytes of its sequence.
#[derive(Default)]
pub struct Scanner {
    state: State,
    osc: Vec<u8>,
}

impl Scanner {
    pub fn feed(&mut self, bytes: &[u8], mut out: impl FnMut(Piece)) {
        let mut from = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let mut done = false;
            self.state = match (self.state, b) {
                (State::Ground, 0x1b) => State::Escape,
                (State::Ground, _) => State::Ground,
                (State::Escape, b']') => {
                    self.osc.clear();
                    State::Osc
                }
                (State::Escape, 0x1b) => State::Escape,
                (State::Escape, _) => State::Ground,
                (State::Osc, 0x07) => {
                    done = true;
                    State::Ground
                }
                (State::Osc, 0x1b) => State::OscEscape,
                // CAN and SUB abort a sequence.
                (State::Osc, 0x18 | 0x1a) => State::Ground,
                (State::Osc, _) => {
                    if self.osc.len() < MAX_OSC {
                        self.osc.push(b);
                    }
                    State::Osc
                }
                (State::OscEscape, b'\\') => {
                    done = true;
                    State::Ground
                }
                (State::OscEscape, b']') => {
                    self.osc.clear();
                    State::Osc
                }
                (State::OscEscape, 0x1b) => State::Escape,
                (State::OscEscape, _) => State::Ground,
            };
            if done && let Some(mark) = parse(&self.osc) {
                out(Piece::Bytes(&bytes[from..=i]));
                out(Piece::Mark(mark));
                from = i + 1;
            }
        }
        if from < bytes.len() {
            out(Piece::Bytes(&bytes[from..]));
        }
    }
}

fn parse(osc: &[u8]) -> Option<Mark> {
    if osc.len() >= MAX_OSC {
        return None;
    }
    let text = String::from_utf8_lossy(osc.strip_prefix(b"133;")?);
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

    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<Mark>) {
        let (mut bytes, mut marks) = (Vec::new(), Vec::new());
        let mut s = Scanner::default();
        for c in chunks {
            s.feed(c, |p| match p {
                Piece::Bytes(b) => bytes.extend_from_slice(b),
                Piece::Mark(m) => marks.push(m),
            });
        }
        (bytes, marks)
    }

    #[test]
    fn finds_marks_and_passes_every_byte_on() {
        let input: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x1b\\ls\r\n\x1b]133;C;cmdline=ls%20-l%3B;unsure=1\x07x\x1b]133;D;2\x07";
        let expected = vec![
            Mark::PromptStart,
            Mark::PromptEnd,
            Mark::CommandStart { command: Some("ls -l;".into()), unsure: true },
            Mark::CommandEnd { status: Some(2) },
        ];
        let (bytes, marks) = run(&[input]);
        assert_eq!(bytes, input);
        assert_eq!(marks, expected);
        // Cut at every possible place.
        for i in 0..input.len() {
            let (bytes, marks) = run(&[&input[..i], &input[i..]]);
            assert_eq!(bytes, input, "cut at {i}");
            assert_eq!(marks, expected, "cut at {i}");
        }
    }

    #[test]
    fn output_belongs_between_the_marks() {
        let mut s = Scanner::default();
        let mut seen = Vec::new();
        s.feed(b"\x1b]133;C\x07out\x1b]133;D;0\x07", |p| {
            seen.push(match p {
                Piece::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
                Piece::Mark(m) => format!("{m:?}"),
            });
        });
        assert_eq!(seen.len(), 4);
        assert_eq!(seen[2], "out\x1b]133;D;0\x07");
    }

    #[test]
    fn other_sequences_are_no_marks() {
        let (_, marks) = run(&[b"\x1b]0;title\x07\x1b]133;Z\x07\x1b]8;;http://x\x1b\\\x1b[31m]133;A\x07"]);
        assert!(marks.is_empty());
        let mut long = b"\x1b]133;C;cmdline=".to_vec();
        long.extend(std::iter::repeat_n(b'a', MAX_OSC));
        long.push(7);
        assert!(run(&[&long]).1.is_empty());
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
