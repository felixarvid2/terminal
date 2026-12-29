//! From the PTY's bytes to alacritty_terminal's grid.
//!
//! alacritty_terminal is fed by the parser in the vte crate, one character at
//! a time. Most of what programs write is plain text and a handful of simple
//! sequences (colours, cursor movements), and those are carried out right
//! here: text is copied into the grid a row at a time. Everything else goes
//! to vte, one whole sequence at a time, so that vte is always between two
//! sequences when it is not in use. The test `the_same_as_vte` holds the two
//! ways against each other.
//!
//! On the way past, the sequences that alacritty_terminal does not know are
//! taken care of: the shell's marks (marks.rs), notifications and progress,
//! synchronized updates, and a few questions.

use std::{
    borrow::Cow,
    ops::{Deref, DerefMut},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::EventListener,
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point},
    selection::{Selection, SelectionType},
    term::{Config, Term, TermMode, cell::{Cell, Flags}},
    vte::ansi::{Attr, CharsetIndex, ClearMode, Color, CursorStyle, Handler, KeyboardModes, KeyboardModesApplyBehavior, LineClearMode, NamedColor, Processor, Rgb, StandardCharset, Timeout},
};

use unicode_width::UnicodeWidthChar;

use crate::{
    blocks::{self, Blocks, Places},
    marks::{self, Mark},
    pictures::{Pictures, Reader, Request, UNFINISHED, is_sixel},
};

mod snapshot;

/// The longest text that a program may put on the clipboard.
pub const MAX_COPY: usize = 32 * 1024;
/// Longer sequences than this are left out: room for that text as base64.
pub const MAX_OSC: usize = MAX_COPY / 3 * 4 + 64;
/// A sequence that has not ended by now never will.
const MAX_CSI: usize = 4096;
/// When nothing more has come of a picture for so long, it never will.
const GIVE_UP: Duration = Duration::from_secs(30);
/// A program that began a synchronized update and never ended it.
const SYNC: Duration = Duration::from_millis(150);
/// Lines of history beyond what was asked for, so that the history never is
/// full and every line that leaves the screen can be counted.
const SLACK: usize = 1000;
/// Lines that may scroll, besides a whole screen, before anyone counts them.
const STEP: usize = 256;
/// Keyboard modes, or titles, that a program can put aside. With no room for
/// one more, alacritty_terminal ends the program.
const ASIDE: usize = 1000;

/// What comes out besides the text on the screen.
#[derive(Debug, PartialEq)]
pub enum Piece<'a> {
    /// These bytes have been carried out.
    Bytes(&'a [u8]),
    Mark(Mark),
    Notify { title: Option<String>, body: String },
    Progress(Progress),
    /// An answer to the program.
    Reply(Cow<'static, str>),
    /// The program asked to be told about its size: do so at once.
    TellSize,
    /// It asked how many pixels a cell has.
    TellCell,
}

/// OSC 9;4: how far a program has come.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Progress {
    None,
    Normal(u8),
    Error(u8),
    /// Working, but nobody knows how long.
    Busy,
    Paused(u8),
}

/// The terminal, and how far its text has moved. Every line has a number that
/// it keeps when it scrolls into the history.
pub struct Screen<T> {
    pub term: Term<T>,
    /// The number of the oldest line in the history.
    base: u64,
    /// The size of the history when it was last looked at.
    history: usize,
    limit: usize,
    /// How many times the lines have been cut up anew, for another width.
    pub reflows: u64,
    pub blocks: Blocks,
    /// In the middle of a synchronized update: not to be shown.
    pub held: bool,
    pub touched: Touched,
    /// Only some of the lines scroll (DECSTBM), or so it may be.
    /// Then which: the first, and the one after the last.
    pub margins: Option<(i32, i32)>,
    pub pictures: Pictures,
    /// While a program has the other screen: where the blocks were, and
    /// whether the size has changed since.
    under: Option<(Places, bool)>,
    /// The keyboard modes that programs have put on top of each other: on the
    /// main screen, and on the other one.
    keyboard: [Vec<u8>; 2],
    /// The cursor's look when programs say nothing about it.
    usual_cursor: CursorStyle,
    /// So many bytes from the program so far: a place in the log.
    pub carried: u64,
}

/// What has been written to since the window last looked.
#[derive(Default)]
pub struct Touched {
    /// Anywhere: alacritty_terminal knows more.
    pub all: bool,
    /// Otherwise only these lines, from and to. The others may have moved,
    /// but they have kept their numbers.
    pub lines: Option<(u64, u64)>,
}

impl<T> Deref for Screen<T> {
    type Target = Term<T>;
    fn deref(&self) -> &Term<T> {
        &self.term
    }
}

impl<T> DerefMut for Screen<T> {
    fn deref_mut(&mut self) -> &mut Term<T> {
        &mut self.term
    }
}

impl<T: EventListener> Screen<T> {
    /// What to ask alacritty_terminal for, for a history of this many lines.
    pub fn history_for(limit: usize) -> usize {
        if limit == 0 { 0 } else { limit + SLACK }
    }

    pub fn new(term: Term<T>, limit: usize) -> Self {
        Self {
            base: 0, history: 0, limit, reflows: 0, blocks: Blocks::default(), held: false, touched: Touched::default(), margins: None, pictures: Pictures::default(), under: None,
            keyboard: Default::default(), usual_cursor: term.cursor_style(), carried: 0, term,
        }
    }

    pub fn set_options(&mut self, config: Config, limit: usize) {
        self.settle();
        self.touched.all = true;
        self.limit = limit;
        if limit == 0 {
            // The lines have no numbers any more.
            self.pictures.clear_main();
        }
        self.usual_cursor = config.default_cursor_style;
        self.term.set_options(config);
        self.settle();
    }

    pub fn alternate(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn resize_to(&mut self, size: impl Dimensions) {
        if (size.columns(), size.screen_lines()) == (self.columns(), self.screen_lines()) {
            // alacritty_terminal does nothing then: the margins are left.
            return;
        }
        self.settle();
        self.reflows += 1;
        (self.touched.all, self.margins) = (true, None);
        if self.alternate() {
            // The text moves up so that the cursor stays.
            let up = self.term.grid().cursor.point.line.0 + 1 - size.screen_lines() as i32;
            self.pictures.move_other(up.max(0).into());
        }
        self.term.resize(size);
        if !self.alternate() {
            self.history = self.term.history_size();
        } else if let Some((_, resized)) = &mut self.under {
            *resized = true;
        }
        self.trim();
    }

    /// The window has just been emptied. This time all of it.
    fn empty(&mut self) {
        let empty = Cell { bg: self.term.grid().cursor.template.bg, ..Cell::default() };
        let columns = self.term.columns();
        for line in 0..self.term.screen_lines() as i32 {
            self.term.grid_mut()[Line(line)][Column(0)..Column(columns)].fill(empty.clone());
        }
    }

    /// Call before and after anything that may throw lines away.
    fn settle(&mut self) {
        if self.alternate() {
            return;
        }
        let now = self.term.history_size();
        if now < self.history {
            self.base += (self.history - now) as u64;
            self.pictures.forget_before(self.base);
        }
        self.history = now;
    }

    /// Away with the history, and with what is on the screen if that is asked
    /// for too.
    pub fn clear(&mut self, all: bool) {
        if self.alternate() {
            return;
        }
        self.settle();
        self.touched.all = true;
        if all {
            self.term.clear_screen(ClearMode::All);
            self.term.goto(0, 0);
            self.settle();
            self.cleared();
        }
        self.settle();
        self.term.clear_screen(ClearMode::Saved);
        self.settle();
    }

    /// Room in the history before it is full.
    pub fn trim(&mut self) {
        // Before it is full: the next step may scroll many lines.
        if self.limit != 0 && self.term.history_size() + self.term.screen_lines() + STEP >= self.limit + SLACK {
            self.settle();
            if self.history > self.limit {
                // What is selected must not be among the lines that go.
                let gone = |s: &Selection| s.to_range(&self.term).is_none_or(|r| r.start.line.0 < -(self.limit as i32));
                if self.term.selection.as_ref().is_some_and(gone) {
                    self.term.selection = None;
                }
                self.term.grid_mut().update_history(self.limit);
                self.settle();
                self.term.grid_mut().update_history(self.limit + SLACK);
            }
        }
    }

    /// Something is written at the cursor.
    fn touch(&mut self) {
        let line = self.id(self.term.grid().cursor.point.line);
        let lines = self.touched.lines.get_or_insert((line, line));
        *lines = (lines.0.min(line), lines.1.max(line));
    }

    /// Something that may write at the cursor, move it to the next line and
    /// scroll.
    pub fn step(&mut self, act: impl FnOnce(&mut Term<T>)) {
        let before = self.term.grid().cursor.point.line;
        self.touch();
        if self.term.grid().cursor.point.column <= 1 && let Some(lines) = &mut self.touched.lines {
            // A wide character here may have left a mark at the end of the
            // row above.
            lines.0 = lines.0.saturating_sub(1);
        }
        act(&mut self.term);
        self.touch();
        // Where lines disappear when they scroll, their numbers say nothing.
        if (self.margins.is_some() || self.limit == 0 || self.alternate()) && self.term.grid().cursor.point.line <= before {
            self.touched.all = true;
            self.keep_view();
        }
    }

    /// alacritty_terminal lets the view slide past the end of the history
    /// when only some of the lines scroll.
    fn keep_view(&mut self) {
        if self.term.grid().display_offset() > self.term.history_size() {
            self.term.scroll_display(Scroll::Delta(0));
        }
    }

    /// alacritty_terminal's, but for two mistakes in it: where a wide
    /// character has gone to the next row, it takes one from the row above
    /// instead, and it loses rows that begin with half of one.
    pub fn bounds_to_string(&self, from: Point, to: Point) -> String {
        let (last, grid) = (self.last_column(), self.grid());
        let half = |line: Line| grid[line][Column(0)].flags.contains(Flags::WIDE_CHAR_SPACER);
        let (mut out, mut from) = (String::new(), from);
        for line in (from.line.0..=to.line.0).map(Line).filter(|l| half(*l)) {
            if line > from.line {
                out += &self.term.bounds_to_string(from, Point::new(line - 1i32, last));
                if !grid[line - 1i32][last].flags.contains(Flags::WRAPLINE) {
                    out.push('\n');
                }
                from = Point::new(line, Column(0));
            }
            from.column = from.column.max(Column(1));
        }
        if from.line == to.line && from.column > to.column {
            return out;
        }
        if to.column < last || !grid[to].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            return out + &self.term.bounds_to_string(from, to);
        }
        if from != to {
            out += &self.term.bounds_to_string(from, Point::new(to.line, last - 1));
        }
        if to.line < self.bottommost_line() {
            out.push(grid[to.line + 1i32][Column(0)].c);
        }
        out
    }

    pub fn selection_to_string(&self) -> Option<String> {
        let selection = self.term.selection.as_ref()?;
        let range = selection.to_range(&self.term)?;
        let (start, end) = (range.start, range.end);
        Some(match selection.ty {
            SelectionType::Block => {
                let rows = (start.line.0..=end.line.0).map(|line| {
                    self.bounds_to_string(Point::new(Line(line), start.column), Point::new(Line(line), end.column)).trim_end().to_string()
                });
                rows.collect::<Vec<_>>().join("\n")
            }
            SelectionType::Lines => self.bounds_to_string(start, end) + "\n",
            _ => self.bounds_to_string(start, end),
        })
    }

    /// CSI > u and < u: a program puts its keyboard mode on top of the others,
    /// and takes it away. True: there is nothing left to do. We must never think
    /// that there are fewer of them than there are.
    fn keyboard_mode(&mut self, sequence: &[u8]) -> bool {
        let other = usize::from(self.alternate());
        let modes = &mut self.keyboard[other];
        match argument(sequence) {
            Some((Some(b'>'), mode)) => {
                let mode = KeyboardModes::from_bits_truncate(mode as u8);
                if modes.len() >= ASIDE {
                    Handler::set_keyboard_mode(&mut self.term, mode, KeyboardModesApplyBehavior::Replace);
                    return true;
                }
                modes.push(mode.bits());
            }
            Some((Some(b'<'), n)) => modes.truncate(modes.len().saturating_sub(n.max(1).into())),
            None => return true,
            _ => {}
        }
        false
    }

    /// Whether the lines have numbers that can be relied upon.
    pub fn counts(&self) -> bool {
        self.limit > 0 && !self.alternate()
    }

    /// The number of a line on the main screen.
    pub fn id(&self, line: Line) -> u64 {
        (self.base as i64 + self.term.history_size() as i64 + i64::from(line.0)) as u64
    }

    /// Where the line with this number is, if it is still there.
    pub fn line(&self, id: u64) -> Option<Line> {
        let line = id as i64 - self.base as i64 - self.term.history_size() as i64;
        (id >= self.base && line < self.term.screen_lines() as i64).then_some(Line(line as i32))
    }
}

/// Inside a string sequence, which may be long and come in many parts.
#[derive(Clone, Copy, PartialEq)]
enum Text {
    Osc,
    /// Sixel, among others. It and the rest end with ST only.
    Dcs,
    /// kitty's pictures.
    Apc,
    /// SOS and PM.
    Other,
}

pub struct Stream {
    vte: Processor,
    /// The beginning of a sequence, or of a character, that was cut off.
    carry: Vec<u8>,
    string: Option<Text>,
    osc: Vec<u8>,
    /// What there is of a picture.
    long: Vec<u8>,
    /// There was too much of it, or it took too long: the rest is left out.
    void: bool,
    /// When the last of it came.
    grew: Instant,
    reader: Reader,
    /// All of one has come: `feed` stops so that it can be unpacked while
    /// the window goes on.
    pub picture: Option<Request>,
    /// For REP, which repeats it.
    last: Option<char>,
    /// Characters that take one cell each, for `characters`: only kept so that
    /// there is room for them.
    simple: Vec<char>,
    /// The window's title, and those that programs have put aside.
    title: Option<String>,
    titles: Vec<Option<String>>,
    /// The program is drawing: show nothing until it is done, or until then.
    pub sync: Option<Instant>,
    /// It was done just now, and there was more.
    pub done: bool,
    /// Modes of ours.
    pub tell_size: bool,
    pub tell_theme: bool,
    /// How many times a program has said that it does not take pastes (2004).
    pub taken_back: u32,
    /// The colours are light.
    pub light: bool,
}

enum End {
    /// Not in these bytes.
    Open,
    /// After this many bytes.
    At(usize),
    /// Another ESC begins there: this one is void.
    Cut(usize),
}

impl Stream {
    pub fn new() -> Self {
        Self {
            vte: Processor::new(), carry: Vec::new(), string: None, osc: Vec::new(), long: Vec::new(), void: false, grew: Instant::now(), reader: Reader::default(), picture: None, last: None, simple: Vec::new(), title: None,
            titles: Vec::new(), sync: None, done: false, tell_size: false, tell_theme: false, taken_back: 0, light: false,
        }
    }

    /// Carries out the bytes, up to the end of a synchronized update. Returns
    /// how many it took.
    pub fn feed<T: EventListener>(&mut self, screen: &mut Screen<T>, bytes: &[u8], mut on: impl FnMut(&mut Screen<T>, Piece)) -> usize {
        (self.done, self.picture) = (false, None);
        if self.carry.is_empty() {
            return self.run(screen, bytes, &mut on);
        }
        let kept = std::mem::take(&mut self.carry);
        let all = [&kept[..], bytes].concat();
        let used = self.run(screen, &all, &mut on);
        // All of what was kept is used whenever anything is.
        used.saturating_sub(kept.len())
    }

    fn run<T: EventListener>(&mut self, screen: &mut Screen<T>, bytes: &[u8], on: &mut impl FnMut(&mut Screen<T>, Piece)) -> usize {
        // What has been carried out but not told yet begins at `told`.
        let (mut at, mut told) = (0, 0);
        while at < bytes.len() {
            let rest = &bytes[at..];
            if self.string.is_some() {
                let large = matches!(self.string, Some(Text::Dcs | Text::Apc));
                let (used, ended) = self.string(screen, rest);
                at += used;
                if large {
                    // Not text: nobody needs to be told.
                    told = at;
                }
                if ended.is_none() {
                    self.carry.push(0x1b);
                    break;
                }
                if self.picture.is_some() {
                    return at;
                }
                if ended == Some(true) && let Some(piece) = self.ours() {
                    on(screen, Piece::Bytes(&bytes[told..at]));
                    told = at;
                    on(screen, piece);
                }
                continue;
            }
            match rest[0] {
                0x20..=0x7e => {
                    let n = plain(rest);
                    self.last = Some(rest[n - 1] as char);
                    write(screen, &rest[..n]);
                    at += n;
                }
                b'\n' | 0x0b | 0x0c => {
                    screen.line_feed();
                    screen.trim();
                    at += 1;
                }
                b'\r' => {
                    screen.term.carriage_return();
                    at += 1;
                }
                0x1b => match end(rest) {
                    End::Open => {
                        if rest.len() > MAX_CSI {
                            // Not a sequence. CAN takes vte out of it.
                            self.other(screen, rest);
                            self.other(screen, b"\x18");
                            at = bytes.len();
                            break;
                        }
                        self.carry.extend_from_slice(rest);
                        break;
                    }
                    End::Cut(n) => {
                        // Control characters in it count all the same.
                        self.other(screen, &rest[..n]);
                        self.other(screen, b"\x18");
                        at += n;
                    }
                    End::At(n) => {
                        let sequence = &rest[..n];
                        at += n;
                        let kind = kind(sequence).unwrap_or(1);
                        match sequence[kind] {
                            b']' | b'P' | b'X' | b'^' | b'_' if n == kind + 1 => {
                                self.string = Some(match sequence[kind] {
                                    b']' => Text::Osc,
                                    b'P' => Text::Dcs,
                                    b'_' => Text::Apc,
                                    _ => Text::Other,
                                });
                                self.osc.clear();
                                self.long.clear();
                                self.void = false;
                                if matches!(self.string, Some(Text::Dcs | Text::Apc)) {
                                    on(screen, Piece::Bytes(&bytes[told..at - n]));
                                    told = at;
                                }
                                self.other(screen, sequence);
                            }
                            b'[' if kind == 1 => {
                                if let Some(piece) = self.csi(screen, sequence) {
                                    on(screen, Piece::Bytes(&bytes[told..at]));
                                    told = at;
                                    on(screen, piece);
                                }
                                if self.done && at < bytes.len() {
                                    break;
                                }
                            }
                            _ => {
                                if sequence == b"\x1bc" {
                                    (self.sync, self.tell_size, self.tell_theme) = (None, false, false);
                                    screen.margins = None;
                                    screen.blocks.clear();
                                    screen.pictures.clear();
                                    screen.keyboard = Default::default();
                                    (self.title, self.titles) = (None, Vec::new());
                                    self.reader = Reader::default();
                                }
                                // Not those that choose a character set.
                                if let [_, action] = sequence {
                                    screen.before(*action, false, |default| default);
                                }
                                self.other(screen, sequence);
                                if sequence == b"\x1bc" {
                                    screen.empty();
                                }
                            }
                        }
                    }
                },
                b'\t' => {
                    // After the last column it is a new line.
                    let wraps = screen.grid().cursor.input_needs_wrap;
                    screen.moving(wraps && screen.mode().contains(TermMode::LINE_WRAP), |term| term.put_tab(1));
                    at += 1;
                }
                0x08 => {
                    screen.term.backspace();
                    at += 1;
                }
                0x07 => {
                    screen.term.bell();
                    at += 1;
                }
                0x0e | 0x0f => {
                    screen.term.set_active_charset(if rest[0] == 0x0e { CharsetIndex::G1 } else { CharsetIndex::G0 });
                    at += 1;
                }
                // Other control characters mean nothing.
                0x00..=0x1f => at += 1,
                0x7f => {
                    self.last = Some('\x7f');
                    at += 1;
                }
                0x80.. => match self.characters(screen, rest) {
                    0 => {
                        self.carry.extend_from_slice(rest);
                        break;
                    }
                    n => at += n,
                },
            }
        }
        if told < at {
            on(screen, Piece::Bytes(&bytes[told..at]));
        }
        at + self.carry.len()
    }

    /// Text with characters beyond ASCII. 0: the only one is not whole yet.
    fn characters<T: EventListener>(&mut self, screen: &mut Screen<T>, bytes: &[u8]) -> usize {
        const PART: usize = 256;
        let part = &bytes[..bytes.len().min(PART)];
        let n = part.iter().position(|b| *b < 0x20 || *b == 0x7f).unwrap_or(part.len());
        let (good, bad) = match std::str::from_utf8(&part[..n]) {
            Ok(text) => (text, None),
            // SAFETY: from_utf8 has just said that they are valid up to there.
            Err(e) => (unsafe { std::str::from_utf8_unchecked(&part[..e.valid_up_to()]) }, Some(e.error_len())),
        };
        let mut simple = std::mem::take(&mut self.simple);
        for c in good.chars() {
            if ('\u{80}'..'\u{a0}').contains(&c) {
                // Control characters, which mean nothing.
                continue;
            }
            self.last = Some(c);
            if narrow(c) || c.width() == Some(1) {
                simple.push(c);
            } else {
                write(screen, &simple);
                simple.clear();
                screen.input(c);
            }
        }
        write(screen, &simple);
        simple.clear();
        self.simple = simple;
        let wrong = match bad {
            None => 0,
            // It may go on in the next bytes.
            Some(None) if n == part.len() => 0,
            Some(len) => {
                let len = len.unwrap_or(n - good.len());
                if len > 1 || part[good.len()] > 0x9f {
                    self.last = Some('\u{fffd}');
                    screen.input('\u{fffd}');
                }
                len
            }
        };
        // Lines leave the screen when the text wraps, too.
        screen.trim();
        good.len() + wrong
    }

    /// More of what may be a picture. Vte would only throw it away.
    fn long(&mut self, inside: &[u8]) {
        self.grew = Instant::now();
        if self.void {
            return;
        }
        if self.long.len() + inside.len() + self.reader.held() <= UNFINISHED {
            return self.long.extend_from_slice(inside);
        }
        self.void = true;
        self.reader.refuse();
        // What it is called, for the answer.
        let name = self.long.iter().take(MAX_CSI).position(|b| *b == b';').unwrap_or(0);
        self.long = self.long[..name].to_vec();
    }

    /// When to give up a picture of which only a part has come.
    pub fn gives_up(&self) -> Option<Instant> {
        (!self.long.is_empty() || !self.reader.at_rest()).then(|| self.grew + GIVE_UP)
    }

    /// The memory back.
    pub fn give_up(&mut self) {
        (self.long, self.void, self.reader) = (Vec::new(), true, Reader::default());
    }

    /// A part of a string sequence: how much of it, and whether it ended.
    /// None: it does so if a backslash comes next.
    fn string<T: EventListener>(&mut self, screen: &mut Screen<T>, bytes: &[u8]) -> (usize, Option<bool>) {
        let osc = self.string == Some(Text::Osc);
        let end = bytes.iter().position(|b| matches!(b, 0x1b | 0x18 | 0x1a) || (osc && *b == 0x07));
        let inside = &bytes[..end.unwrap_or(bytes.len())];
        if osc && self.osc.len() < MAX_OSC {
            self.osc.extend_from_slice(&inside[..inside.len().min(MAX_OSC - self.osc.len())]);
        }
        match self.string {
            Some(Text::Dcs) if is_sixel(&self.long) => self.long(inside),
            Some(Text::Apc) if self.long.first().is_none_or(|b| *b == b'G') => self.long(inside),
            // Kept until it has ended, and it is known how long it is.
            Some(Text::Dcs | Text::Apc | Text::Osc) => {}
            _ => self.other(screen, inside),
        }
        let Some(end) = end else { return (bytes.len(), Some(false)) };
        if bytes[end] == 0x1b && end + 1 == bytes.len() {
            return (end, None);
        }
        if osc && self.osc.len() < MAX_OSC {
            let whole = std::mem::take(&mut self.osc);
            self.other(screen, &whole);
            self.osc = whole;
        }
        let after = match (bytes[end], bytes.get(end + 1)) {
            (0x1b, Some(b'\\')) => 2,
            (0x07, _) => 1,
            // It ends here all the same, but it is no sequence of ours.
            (0x1b, _) => {
                self.osc.clear();
                self.long.clear();
                0
            }
            _ => {
                self.osc.clear();
                self.long.clear();
                1
            }
        };
        match self.string {
            Some(Text::Dcs) if !self.void && !self.long.is_empty() => self.picture = Reader::sixel(std::mem::take(&mut self.long)),
            Some(Text::Apc) if self.long.first() == Some(&b'G') => {
                self.picture = self.reader.graphics(&self.long[1..], !self.void);
                self.long.clear();
            }
            _ => self.long = Vec::new(),
        }
        let drawn = matches!(self.string, Some(Text::Other)) || self.picture.is_some();
        self.string = None;
        // Those that say what is where, not what it looks like: titles,
        // links, notifications, the shell's marks.
        let kind = self.osc.split(|b| *b == b';').next().unwrap_or_default();
        screen.touched.all |= drawn || osc && !matches!(kind, b"0" | b"1" | b"2" | b"7" | b"8" | b"9" | b"52" | b"99" | b"133" | b"777");
        self.other(screen, if bytes[end] == 0x1b { b"\x1b\\" } else { &bytes[end..=end] });
        (end + after, Some(true))
    }

    /// To vte, which is in the same state afterwards as before: between two
    /// sequences, or inside a string.
    fn other<T: EventListener>(&mut self, screen: &mut Screen<T>, bytes: &[u8]) {
        screen.settle();
        if bytes.starts_with(b"\x1b[") && bytes.ends_with(b"r") {
            let rows = screen.screen_lines() as i32;
            if let Some(n) = Numbers::read(&bytes[2..bytes.len() - 1]) {
                let (top, bottom) = (i32::from(n.or(0, 1)), if n.or(1, 0) == 0 { rows } else { n.or(1, 0).into() });
                if top < bottom {
                    let region = ((top - 1).min(rows), bottom.min(rows));
                    screen.margins = (region != (0, rows)).then_some(region);
                }
            } else if bytes[2] != b'?' {
                // Written in some odd way: it may be anything.
                screen.margins = Some((0, rows));
            }
        }
        screen.touched.all |= self.string.is_none() && !harmless(bytes);
        if bytes.ends_with(b"u") && bytes.starts_with(b"\x1b[") && screen.keyboard_mode(bytes) {
            return;
        }
        if bytes.ends_with(b"t") && bytes.starts_with(b"\x1b[") && self.title_aside(bytes) {
            return;
        }
        let away = screen.alternate();
        if !away && let [0x1b, b'[', b'?', .., b'h'] = bytes && !harmless(bytes) {
            screen.under = Some((blocks::places(screen), false));
            screen.pictures.clear_other();
        }
        self.vte.advance(&mut screen.term, bytes);
        if let [0x1b, b'[', b'?', modes @ .., b'h' | b'l'] = bytes && modes.split(|b| *b == b';').any(|m| m.iter().skip_while(|b| **b == b'0').eq(b"3")) {
            // DECCOLM: everything is empty, and all of it scrolls.
            // (alacritty_terminal leaves a single row as it is.)
            if screen.screen_lines() > 1 {
                screen.margins = None;
            }
            screen.cleared();
        }
        if self.vte.sync_timeout().pending_timeout() {
            // Written in some odd way. Synchronized updates are not left to
            // vte: it would keep everything to itself from now on.
            self.vte.stop_sync(&mut screen.term);
        }
        screen.keep_view();
        if !away && screen.alternate() {
            screen.empty();
        }
        if away && !screen.alternate() && let Some((places, true)) = screen.under.take() {
            screen.history = screen.term.history_size();
            blocks::put(screen, places);
        }
        screen.settle();
        screen.trim();
    }

    /// CSI 22 t and 23 t: puts the title aside, and takes it back. True:
    /// there is no room for one more.
    fn title_aside(&mut self, sequence: &[u8]) -> bool {
        match argument(sequence) {
            Some((None, 22)) if self.titles.len() >= ASIDE => return true,
            Some((None, 22)) => self.titles.push(self.title.clone()),
            Some((None, 23)) => {
                if let Some(title) = self.titles.pop() {
                    self.title = title;
                }
            }
            _ => {}
        }
        false
    }

    /// CSI: colours, movements and the like.
    fn csi<T: EventListener>(&mut self, screen: &mut Screen<T>, sequence: &[u8]) -> Option<Piece<'static>> {
        let (action, body) = (sequence[sequence.len() - 1], &sequence[2..sequence.len() - 1]);
        let Some(numbers) = Numbers::read(body) else { return self.rare(screen, sequence, body, action) };
        let first = numbers.or(0, 1);
        if matches!(action, b'K' | b'J' | b'X' | b'P' | b'@') {
            screen.touch();
        }
        screen.before(action, true, |default| numbers.or(0, default));
        let term = &mut screen.term;
        match action {
            b'm' => colors(term, numbers.all()),
            b'H' | b'f' => term.goto(i32::from(first) - 1, usize::from(numbers.or(1, 1)) - 1),
            b'A' => term.move_up(first.into()),
            b'B' => term.move_down(first.into()),
            b'C' => term.move_forward(first.into()),
            b'D' => term.move_backward(first.into()),
            b'G' => term.goto_col(usize::from(first) - 1),
            b'd' => term.goto_line(i32::from(first) - 1),
            b'K' => match numbers.all()[0] {
                0 => term.clear_line(LineClearMode::Right),
                1 => term.clear_line(LineClearMode::Left),
                2 => term.clear_line(LineClearMode::All),
                _ => {}
            },
            b'J' if numbers.all()[0] == 2 => {
                self.other(screen, sequence);
                screen.cleared();
            }
            b't' if body == b"16" => return Some(Piece::TellCell),
            // DA1: a VT220 with sixel and colours.
            b'c' if matches!(body, b"" | b"0") => return Some(Piece::Reply("\x1b[?62;4;22c".into())),
            b'J' if numbers.all()[0] == 0 => {
                term.clear_screen(ClearMode::Below);
                let last = screen.id(screen.bottommost_line());
                screen.touched.lines.iter_mut().for_each(|l| l.1 = l.1.max(last));
            }
            b'X' => term.erase_chars(first.into()),
            b'P' => term.delete_chars(first.into()),
            b'@' => term.insert_blank(first.into()),
            // vte has not seen the character.
            b'b' => {
                // More than fills the screen makes no difference.
                let most = (screen.columns() * screen.screen_lines()).max(1000);
                for _ in 0..if self.last.is_some() { usize::from(first).min(most) } else { 0 } {
                    screen.input(self.last.unwrap_or(' '));
                    screen.trim();
                }
            }
            _ => self.other(screen, sequence),
        }
        None
    }

    fn rare<T: EventListener>(&mut self, screen: &mut Screen<T>, sequence: &[u8], body: &[u8], action: u8) -> Option<Piece<'static>> {
        match (body, action) {
            // XTSMGRAPHICS: how many colours sixel can have, and how large it
            // can be.
            ([b'?', numbers @ ..], b'S') => {
                let all = Numbers::read(numbers)?;
                let answer = match (all.or(0, 0), all.or(1, 0)) {
                    (1, 1..=4) => "\x1b[?1;0;256S",
                    (2, 1 | 4) => "\x1b[?2;0;5000;5000S",
                    (kind, _) => return Some(Piece::Reply(format!("\x1b[?{kind};1S").into())),
                };
                return Some(Piece::Reply(answer.into()));
            }
            (b">" | b">0", b'q') => {
                return Some(Piece::Reply(concat!("\x1bP>|ai-terminal ", env!("CARGO_PKG_VERSION"), "\x1b\\").into()));
            }
            // This program's colours, whatever the desktop's are.
            (b"?996", b'n') => return Some(Piece::Reply(scheme(self.light).into())),
            ([b'?', numbers @ .., b'$'], b'p') => {
                let on = match numbers {
                    b"2026" => self.sync.is_some(),
                    b"2031" => self.tell_theme,
                    b"2048" => self.tell_size,
                    _ => {
                        self.other(screen, sequence);
                        return None;
                    }
                };
                let mode = String::from_utf8_lossy(numbers);
                return Some(Piece::Reply(format!("\x1b[?{mode};{}$y", if on { 1 } else { 2 }).into()));
            }
            ([b'?', numbers @ ..], b'h' | b'l') => {
                let (on, mut out, mut theirs) = (action == b'h', None, Vec::new());
                for number in numbers.split(|b| *b == b';') {
                    let zeros = number.iter().take_while(|b| **b == b'0').count();
                    match &number[zeros..] {
                        b"2026" => {
                            self.done = !on && self.sync.is_some();
                            self.sync = on.then(|| Instant::now() + SYNC);
                        }
                        b"2031" => self.tell_theme = on,
                        b"2048" => {
                            self.tell_size = on;
                            out = on.then_some(Piece::TellSize);
                        }
                        _ => {
                            self.taken_back = self.taken_back.wrapping_add(u32::from(!on && number.ends_with(b"2004")));
                            theirs.push(number);
                        }
                    }
                }
                if !theirs.is_empty() {
                    let sequence = [b"\x1b[?", &theirs.join(&b';')[..], &[action]].concat();
                    self.other(screen, &sequence);
                }
                return out;
            }
            _ => self.other(screen, sequence),
        }
        None
    }

    /// An OSC sequence has ended: what it says, if it is one of ours.
    fn ours(&mut self) -> Option<Piece<'static>> {
        let osc = std::mem::take(&mut self.osc);
        if osc.len() >= MAX_OSC {
            return None;
        }
        let (kind, rest) = osc.split_at(osc.iter().position(|b| *b == b';')?);
        let rest = &rest[1..];
        let text = |b: &[u8]| -> String { String::from_utf8_lossy(b).chars().filter(|c| !c.is_control()).take(300).collect() };
        match kind {
            b"0" | b"2" => {
                // As vte reads it.
                let parts = rest.split(|b| *b == b';').filter_map(|p| std::str::from_utf8(p).ok());
                self.title = Some(parts.collect::<Vec<_>>().join(";").trim().to_owned());
                None
            }
            b"133" => marks::parse(rest).map(Piece::Mark),
            b"9" if rest == b"4" || rest.starts_with(b"4;") => progress(rest),
            // ConEmu's other commands have numbers too.
            b"9" if rest.len() > 1 && rest[0].is_ascii_digit() && rest.contains(&b';') => None,
            b"9" => Some(Piece::Notify { title: None, body: text(rest) }),
            b"777" => {
                let mut parts = rest.strip_prefix(b"notify;")?.splitn(2, |b| *b == b';');
                let (title, body) = (text(parts.next()?), text(parts.next().unwrap_or_default()));
                Some(if body.is_empty() { Piece::Notify { title: None, body: title } } else { Piece::Notify { title: Some(title), body } })
            }
            // kitty's: the simple ones, in one part and in the clear.
            b"99" => {
                let (about, body) = rest.split_at(rest.iter().position(|b| *b == b';')?);
                let simple = about.split(|b| *b == b':').all(|p| !matches!(p, b"d=0" | b"e=1") && (!p.starts_with(b"p=") || matches!(p, b"p=title" | b"p=body")));
                (simple && body.len() > 1).then(|| Piece::Notify { title: None, body: text(&body[1..]) })
            }
            _ => None,
        }
        .filter(|p| !matches!(p, Piece::Notify { body, .. } if body.trim().is_empty()))
    }
}

/// The sign that a CSI sequence begins with, if it does, and its first number.
/// None: vte may read it in some other way.
fn argument(sequence: &[u8]) -> Option<(Option<u8>, u16)> {
    // Control characters in it do not count.
    let mut inside = sequence[2..sequence.len() - 1].iter().copied().filter(|b| (0x20..0x7f).contains(b)).peekable();
    let sign = inside.next_if(|b| (b'<'..=b'?').contains(b));
    let rest: Vec<u8> = inside.collect();
    let known = rest.len() < 16 && rest.iter().all(|b| matches!(b, b'0'..=b'9' | b';'));
    let number = rest.iter().take_while(|b| b.is_ascii_digit()).fold(0_u16, |n, b| n.saturating_mul(10).saturating_add(u16::from(b - b'0')));
    known.then_some((sign, number))
}

/// Whether the colours are dark (1) or light (2).
pub fn scheme(light: bool) -> &'static str {
    if light { "\x1b[?997;2n" } else { "\x1b[?997;1n" }
}

fn progress(rest: &[u8]) -> Option<Piece<'static>> {
    let mut numbers = rest.split(|b| *b == b';').skip(1).map(|n| std::str::from_utf8(n).ok()?.parse::<u8>().ok());
    let state = numbers.next().flatten()?;
    let percent = numbers.next().flatten().unwrap_or(0).min(100);
    Some(Piece::Progress(match state {
        0 => Progress::None,
        1 => Progress::Normal(percent),
        2 => Progress::Error(percent),
        3 => Progress::Busy,
        4 => Progress::Paused(percent),
        _ => return None,
    }))
}

/// The numbers in a sequence that has nothing but numbers in it.
struct Numbers {
    list: [u16; 16],
    count: usize,
}

impl Numbers {
    fn read(body: &[u8]) -> Option<Self> {
        let mut out = Self { list: [0; 16], count: 1 };
        for b in body {
            match b {
                b'0'..=b'9' => {
                    let n = &mut out.list[out.count - 1];
                    *n = n.saturating_mul(10).saturating_add(u16::from(b - b'0'));
                }
                b';' if out.count < out.list.len() => out.count += 1,
                _ => return None,
            }
        }
        Some(out)
    }

    fn all(&self) -> &[u16] {
        &self.list[..self.count]
    }

    /// 0 is the same as nothing.
    fn or(&self, i: usize, default: u16) -> u16 {
        self.all().get(i).copied().filter(|n| *n != 0).unwrap_or(default)
    }
}

/// Sequences that change nothing that is on the screen: questions, cursors,
/// and modes that programs switch all the time.
fn harmless(sequence: &[u8]) -> bool {
    // Control characters inside a sequence are carried out as well.
    if sequence.iter().skip(1).any(|b| *b < 0x20) {
        return false;
    }
    match sequence {
        // Strings are judged by what is in them.
        [0x1b, b'7' | b'8' | b'=' | b'>' | b'('..=b'+' | b']' | b'\\', ..] | [0x07 | 0x18] => true,
        [0x1b, b'[', b'?', numbers @ .., b'h' | b'l'] => numbers.split(|b| *b == b';').all(|n| {
            matches!(n, b"1" | b"7" | b"12" | b"25" | b"1000" | b"1002" | b"1003" | b"1004" | b"1005" | b"1006" | b"1007" | b"2004")
        }),
        [0x1b, b'[', .., b'n' | b'c' | b'q' | b'u' | b't' | b'r' | b'm'] => true,
        _ => false,
    }
}

/// Where the byte is that says what kind of sequence it is: control characters
/// may come before it.
fn kind(bytes: &[u8]) -> Option<usize> {
    (1..bytes.len()).find(|i| (0x20..0x7f).contains(&bytes[*i]) || matches!(bytes[*i], 0x18 | 0x1a | 0x1b))
}

fn end(bytes: &[u8]) -> End {
    let Some(at) = kind(bytes) else { return End::Open };
    let from = match bytes[at] {
        // Inside a string there are other rules.
        b']' | b'P' | b'X' | b'^' | b'_' => return End::At(at + 1),
        b'[' => at + 1,
        _ => at,
    };
    let last = if from > at { 0x40..=0x7e } else { 0x30..=0x7e };
    for (i, b) in bytes.iter().enumerate().skip(from) {
        match b {
            0x1b => return End::Cut(i),
            0x18 | 0x1a => return End::At(i + 1),
            b if last.contains(b) => return End::At(i + 1),
            _ => {}
        }
    }
    End::Open
}

/// How many of the bytes are printable ASCII.
fn plain(bytes: &[u8]) -> usize {
    let printable = |b: &u8| (0x20..0x7f).contains(b);
    // Sixteen at a time, without a branch for each: the compiler makes one
    // instruction of it.
    let (blocks, _) = bytes.as_chunks::<16>();
    let whole = 16 * blocks.iter().take_while(|b| b.iter().fold(true, |all, b| all & (b.wrapping_sub(0x20) < 0x5f))).count();
    whole + bytes[whole..].iter().take_while(|b| printable(b)).count()
}

/// The common ones without looking them up: letters with accents, Greek,
/// Cyrillic, and lines for boxes.
fn narrow(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{ae}'..='\u{2ff}' | '\u{370}'..='\u{377}' | '\u{38e}'..='\u{482}' | '\u{2500}'..='\u{259f}')
}

/// Characters that take one cell each, at the cursor, as `Term::input` would
/// write them.
fn write<T: EventListener, C: Copy + Into<char>>(screen: &mut Screen<T>, mut text: &[C]) {
    const WIDE: Flags = Flags::WIDE_CHAR.union(Flags::WIDE_CHAR_SPACER);
    let mode = *screen.term.mode();
    let cursor = &screen.term.grid().cursor;
    let sets = &cursor.charsets;
    let simple = !mode.contains(TermMode::INSERT)
        && mode.contains(TermMode::LINE_WRAP)
        && cursor.template.extra.is_none()
        && [CharsetIndex::G0, CharsetIndex::G1, CharsetIndex::G2, CharsetIndex::G3].into_iter().all(|i| sets[i] == StandardCharset::Ascii);
    if !simple {
        for c in text {
            screen.input((*c).into());
            screen.trim();
        }
        return;
    }
    if !text.is_empty() {
        screen.touch();
    }
    while !text.is_empty() {
        let grid = screen.term.grid_mut();
        let (point, columns) = (grid.cursor.point, grid.columns());
        let n = text.len().min(columns - point.column.0);
        let (fg, bg, flags) = (grid.cursor.template.fg, grid.cursor.template.bg, grid.cursor.template.flags);
        let wraps = grid.cursor.input_needs_wrap;
        let cells = &mut grid[point.line][point.column..point.column + n];
        // Nothing in them that must be let go of, and no halves of wide ones.
        let (mut wide, mut more) = (false, false);
        for c in &*cells {
            wide |= c.flags.intersects(WIDE);
            more |= c.extra.is_some();
        }
        if wraps || wide {
            // The first one: to the next line, or over half of a wide one.
            screen.input(text[0].into());
            text = &text[1..];
            screen.trim();
            continue;
        }
        if more {
            cells.iter_mut().for_each(|c| c.extra = None);
        }
        for (cell, c) in cells.iter_mut().zip(text) {
            // SAFETY: a valid place, and what is overwritten without being
            // dropped has nothing to drop: `extra` is None.
            unsafe { std::ptr::write(cell, Cell { c: (*c).into(), fg, bg, flags, extra: None }) };
        }
        if point.column + n < columns {
            grid.cursor.point.column += n;
        } else {
            grid.cursor.point.column = Column(columns - 1);
            grid.cursor.input_needs_wrap = true;
        }
        screen.written(point.line.0..point.line.0 + 1, point.column.0..point.column.0 + n);
        text = &text[n..];
    }
}

/// SGR.
fn colors<T: EventListener>(term: &mut Term<T>, numbers: &[u16]) {
    use NamedColor as N;
    const PALE: [N; 8] = [N::Black, N::Red, N::Green, N::Yellow, N::Blue, N::Magenta, N::Cyan, N::White];
    const BRIGHT: [N; 8] = [
        N::BrightBlack, N::BrightRed, N::BrightGreen, N::BrightYellow, N::BrightBlue, N::BrightMagenta, N::BrightCyan, N::BrightWhite,
    ];
    let mut numbers = numbers.iter().copied();
    while let Some(n) = numbers.next() {
        let digit = usize::from(n % 10);
        let attribute = match n {
            0 => Attr::Reset,
            1 => Attr::Bold,
            2 => Attr::Dim,
            3 => Attr::Italic,
            4 => Attr::Underline,
            7 => Attr::Reverse,
            8 => Attr::Hidden,
            9 => Attr::Strike,
            21 => Attr::CancelBold,
            22 => Attr::CancelBoldDim,
            23 => Attr::CancelItalic,
            24 => Attr::CancelUnderline,
            27 => Attr::CancelReverse,
            28 => Attr::CancelHidden,
            29 => Attr::CancelStrike,
            30..=37 => Attr::Foreground(Color::Named(PALE[digit])),
            39 => Attr::Foreground(Color::Named(N::Foreground)),
            40..=47 => Attr::Background(Color::Named(PALE[digit])),
            49 => Attr::Background(Color::Named(N::Background)),
            90..=97 => Attr::Foreground(Color::Named(BRIGHT[digit])),
            100..=107 => Attr::Background(Color::Named(BRIGHT[digit])),
            59 => Attr::UnderlineColor(None),
            38 | 48 | 58 => {
                let Some(color) = color(&mut numbers) else { continue };
                match n {
                    38 => Attr::Foreground(color),
                    48 => Attr::Background(color),
                    _ => Attr::UnderlineColor(Some(color)),
                }
            }
            _ => continue,
        };
        term.terminal_attribute(attribute);
    }
}

fn color(numbers: &mut impl Iterator<Item = u16>) -> Option<Color> {
    let mut byte = || u8::try_from(numbers.next()?).ok();
    match byte()? {
        2 => Some(Color::Spec(Rgb { r: byte()?, g: byte()?, b: byte()? })),
        5 => Some(Color::Indexed(byte()?)),
        _ => None,
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use alacritty_terminal::{
        event::VoidListener,
        index::Side,
        term::{self, TermDamage, test::TermSize},
    };

    pub const LIMIT: usize = 50;

    pub fn screen(cols: usize, rows: usize) -> Screen<VoidListener> {
        let config = term::Config { scrolling_history: Screen::<VoidListener>::history_for(LIMIT), kitty_keyboard: true, ..Default::default() };
        Screen::new(Term::new(config, &TermSize::new(cols, rows), VoidListener), LIMIT)
    }

    pub fn feed(stream: &mut Stream, screen: &mut Screen<VoidListener>, mut bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let n = stream.feed(screen, bytes, |_, p| out.push(match p {
                Piece::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
                p => format!("{p:?}"),
            }));
            bytes = &bytes[n..];
        }
        out
    }

    #[test]
    fn a_picture_without_an_end_takes_little_room() {
        let part = vec![b'A'; 1 << 20];
        for start in ["\x1bPq", "\x1b_Gi=7,a=T,f=32,s=9,v=9;"] {
            let (mut stream, mut s) = (Stream::new(), screen(20, 3));
            feed(&mut stream, &mut s, start.as_bytes());
            for n in 0..100 {
                feed(&mut stream, &mut s, &part);
                assert!(stream.long.capacity() <= if n < 48 { 2 * UNFINISHED } else { MAX_CSI }, "{start:?} {n}");
            }
            let n = stream.feed(&mut s, b"\x1b\\hej", |_, _| {});
            // Only kitty's have an answer.
            let answer = stream.picture.take().and_then(|r| s.picture(r.unpack(), (10, 20)));
            assert_eq!(answer.as_deref(), start.contains('G').then_some("\x1b_Gi=7;EFBIG:too much data\x1b\\"));
            feed(&mut stream, &mut s, &b"\x1b\\hej"[n..]);
            assert_eq!(s.grid()[Point::new(Line(0), Column(0))].c, 'h');
            assert!(stream.at_rest() && stream.gives_up().is_none());
        }
        // In many parts, each of them whole.
        let (mut stream, mut s) = (Stream::new(), screen(20, 3));
        for _ in 0..100 {
            feed(&mut stream, &mut s, &[b"\x1b_Gi=7,m=1;", &part[..], b"\x1b\\"].concat());
            assert!(stream.reader.held() + stream.long.len() <= UNFINISHED);
        }
        assert_eq!(stream.reader.held(), 0);
    }

    #[test]
    fn a_picture_that_never_comes_is_given_up() {
        for start in ["\x1bPq~~~", "\x1b_Gi=7,f=32;AAAA", "\x1b_Gi=7,f=32,m=1;AAAA\x1b\\"] {
            let (mut stream, mut s) = (Stream::new(), screen(20, 3));
            assert_eq!(stream.gives_up(), None);
            feed(&mut stream, &mut s, start.as_bytes());
            assert!(stream.gives_up().is_some_and(|t| t > Instant::now()));
            stream.give_up();
            assert_eq!((stream.gives_up(), stream.long.capacity(), stream.reader.held()), (None, 0, 0));
            // The rest may come all the same, and is not text.
            let rest = if start.ends_with('\\') { "\x1b_Gm=0;AAAA" } else { "AAAA" };
            feed(&mut stream, &mut s, rest.as_bytes());
            stream.feed(&mut s, b"\x1b\\", |_, _| {});
            assert_eq!(stream.picture.take().and_then(|r| s.picture(r.unpack(), (10, 20))), None);
            feed(&mut stream, &mut s, b"hej");
            assert_eq!(s.grid()[Point::new(Line(0), Column(0))].c, 'h');
            assert!(stream.at_rest());
            // The next one is as usual.
            stream.feed(&mut s, b"\x1b_Gi=8,a=q,f=32,s=1,v=1;AAAAAA==\x1b\\", |_, _| {});
            assert_eq!(stream.picture.take().and_then(|r| s.picture(r.unpack(), (10, 20))).as_deref(), Some("\x1b_Gi=8;OK\x1b\\"));
        }
    }

    #[test]
    fn a_sequence_without_an_end_takes_no_room() {
        let (mut stream, mut s) = (Stream::new(), screen(20, 3));
        feed(&mut stream, &mut s, b"\x1b]52;c;");
        for _ in 0..100 {
            feed(&mut stream, &mut s, &[b'A'; 4096]);
        }
        assert!(stream.osc.len() <= MAX_OSC);
        // It is left out, and what comes after it is as usual.
        feed(&mut stream, &mut s, b"\x07\x1b]8;;http://a.b\x1b");
        feed(&mut stream, &mut s, b"\\hej");
        let cell = &s.grid()[Point::new(Line(0), Column(0))];
        assert_eq!((cell.c, cell.hyperlink().map(|h| h.uri().to_string())), ('h', Some("http://a.b".into())));
    }

    pub struct Dice(pub u64);

    impl Dice {
        pub fn roll(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n as u64) as usize
        }
    }

    /// Whatever a program can think of.
    pub fn anything(dice: &mut Dice) -> Vec<u8> {
        const PARTS: [&str; 40] = [
            "hej", "a longer piece of text that may wrap around", "\r\n", "\n", "\r", "\t", "\x08", "\x1b[31m", "\x1b[0m", "\x1b[1;38;5;200m",
            "\x1b[48;2;1;2;3m", "\x1b[4:3m", "\x1b[58:2::1:2:3m", "\x1b[K", "\x1b[1K", "\x1b[2J", "\x1b[H", "日本語", "e\u{301}", "👍🏽",
            "\x1b(0qqq\x1b(B", "\x0eabc\x0f", "\x1b[4h", "\x1b[4l", "\x1b[?7l", "\x1b[?7h", "\x1b[?1049h", "\x1b[?1049l", "\x1b]0;title\x07",
            "\x1b]8;id=x;http://a.b\x1b\\", "\x1b]8;;\x1b\\", "\x1bM", "\x1b7", "\x1b8", "\x1b[5b", "\u{85}\u{a0}", "\x1bP+q544e\x1b\\", "\x1b_Gi=1;AAAA\x1b\\",
            "\x1b[3J", "\x1bc",
        ];
        match dice.roll(10) {
            0 => {
                let (a, b) = (dice.roll(12), dice.roll(30));
                let last = b"HfABCDGdJKXP@LMrSTEFsuIZgh`ae"[dice.roll(29)] as char;
                format!("\x1b[{a};{b}{last}").into_bytes()
            }
            1 => vec![dice.roll(256) as u8],
            2 => format!("\x1b[{}m", dice.roll(110)).into_bytes(),
            3 if dice.roll(2) == 0 => b"\x1b\n[31mq\x1b\x07]0;x\x07r\x1b\r\n(0s\x1b\x7f_t\x1b\\u\x1b\x01\x18v".to_vec(),
            3 => b"\x1b[3\x1b[1mx\x1b[\x0a1Cy\x1b[2\x18z\x1b]0;half\x1b[1mk\xc3(\xe2\x82".to_vec(),
            _ => PARTS[if dice.roll(30) == 0 { dice.roll(40) } else { dice.roll(38) }].as_bytes().to_vec(),
        }
    }

    /// Coloured rows are emptied after the window has become wider too, on
    /// both screens.
    #[test]
    fn no_colours_are_left() {
        for before in ["\x1b[41m\x1b[2J\x1b[m", "\x1b[?1049h\x1b[41m\x1b[2J\x1b[m"] {
            for after in ["\x1b[2J", "\x1b[?1049l\x1b[?1049h", "\x1bc", "\n\n\n\n\n\n\n\n\n\n"] {
                let (mut screen, mut stream) = (screen(10, 4), Stream::new());
                feed(&mut stream, &mut screen, before.as_bytes());
                blocks::resize(&mut screen, TermSize::new(20, 4));
                feed(&mut stream, &mut screen, after.as_bytes());
                for line in 0..4 {
                    assert!(screen.grid()[Line(line)][..].iter().all(|c| *c == Cell::default()), "{before:?} {after:?} {line}");
                }
            }
        }
    }

    /// alacritty_terminal takes from the titles when there is no room for more
    /// keyboard modes, and there may be none.
    #[test]
    fn keyboard_modes_without_end() {
        let (mut screen, mut stream) = (screen(20, 5), Stream::new());
        feed(&mut stream, &mut screen, "\x1b[>1u".repeat(5000).as_bytes());
        assert!(screen.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
        // Said in a way that vte does not listen to.
        for odd in ["\x1b[<9!u".into(), format!("\x1b[<9{}u", ";".repeat(40)), "\x1b[<9 u".into()] {
            feed(&mut stream, &mut screen, format!("\x1b[>1u{odd}").repeat(5000).as_bytes());
        }
        feed(&mut stream, &mut screen, b"\x1b[<5000u");
        assert!(!screen.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
    }

    #[test]
    fn selected_lines_that_go() {
        let mut s = screen(10, 3);
        let mut stream = Stream::new();
        feed(&mut stream, &mut s, b"one\r\ntwo\r\n");
        let mut selection = Selection::new(SelectionType::Lines, Point::new(Line(0), Column(0)), Side::Left);
        selection.update(Point::new(Line(1), Column(5)), Side::Right);
        s.selection = Some(selection);
        feed(&mut stream, &mut s, b"x\r\n");
        assert_eq!(s.selection_to_string().unwrap(), "one\ntwo\n");
        for _ in 0..5 {
            feed(&mut stream, &mut s, &b"\n".repeat(500));
            let _ = s.selection_to_string();
        }
        assert!(s.selection.is_none());
    }

    #[test]
    fn text_with_wide_characters() {
        let mut s = screen(5, 4);
        feed(&mut Stream::new(), &mut s, "x\r\nabcd日e\r\n日fg\r\x1b[P".as_bytes());
        let text = |s: &Screen<_>, from: (i32, usize), to: (i32, usize)| s.bounds_to_string(Point::new(Line(from.0), Column(from.1)), Point::new(Line(to.0), Column(to.1)));
        assert_eq!(text(&s, (0, 0), (1, 4)), "x\nabcd日");
        assert_eq!(text(&s, (1, 4), (1, 4)), "日");
        assert_eq!(text(&s, (0, 0), (3, 4)), "x\nabcd日e\nfg");
        assert_eq!(text(&s, (3, 0), (3, 0)), "");
        let mut selection = Selection::new(SelectionType::Block, Point::new(Line(0), Column(1)), Side::Left);
        selection.update(Point::new(Line(2), Column(2)), Side::Right);
        s.selection = Some(selection);
        assert_eq!(s.selection_to_string().unwrap(), "\nbc\n日e");
    }

    #[test]
    fn the_same_as_vte() {
        crate::chance::rounds(400, |mut dice| {
            let (cols, rows) = (2 + dice.roll(30), 1 + dice.roll(12));
            let (mut ours, mut theirs) = (screen(cols, rows), screen(cols, rows));
            let (mut stream, mut vte) = (Stream::new(), Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new());
            let bytes: Vec<u8> = (0..300).flat_map(|_| anything(&mut dice)).collect();
            let mut rest = &bytes[..];
            let mut before = 0;
            while !rest.is_empty() {
                let (now, later) = rest.split_at((1 + dice.roll(60)).min(rest.len()));
                feed(&mut stream, &mut ours, now);
                rest = later;
                // vte 0.15 loses the character after one that is cut in two:
                // it gets everything whole.
                if !stream.carry.is_empty() {
                    continue;
                }
                let done = bytes.len() - rest.len();
                vte.advance(&mut theirs.term, &bytes[before..done]);
                let shown = || format!("{cols}x{rows}, {}", bytes[before..done].escape_ascii());
                assert_eq!(ours.mode(), theirs.mode(), "{}", shown());
                assert_eq!(ours.grid().cursor, theirs.grid().cursor, "{}", shown());
                let lines = ours.history_size().min(theirs.history_size()) as i32;
                assert!(ours.history_size() >= LIMIT.min(theirs.history_size()), "{}", shown());
                for line in -lines..rows as i32 {
                    assert_eq!(ours.grid()[Line(line)], theirs.grid()[Line(line)], "line {line}, {}", shown());
                }
                let damage = |s: &mut Screen<VoidListener>| {
                    let out = match s.term.damage() {
                        TermDamage::Full => None,
                        TermDamage::Partial(lines) => Some(lines.collect::<Vec<_>>()),
                    };
                    s.term.reset_damage();
                    out
                };
                assert_eq!(damage(&mut ours), damage(&mut theirs), "{}", shown());
                before = done;
            }
        });
    }

    #[test]
    fn lines_keep_their_numbers() {
        let (mut screen, mut stream) = (screen(20, 5), Stream::new());
        feed(&mut stream, &mut screen, b"one\r\ntwo\r\n");
        let id = screen.id(Line(1));
        assert_eq!(id, 1);
        for i in 0..40 {
            feed(&mut stream, &mut screen, format!("line {i}\r\n").as_bytes());
        }
        let line = screen.line(id).unwrap();
        assert_eq!(screen.bounds_to_string(Point::new(line, Column(0)), Point::new(line, Column(19))), "two");
        // Far more than the history holds, in one go.
        feed(&mut stream, &mut screen, &b"x\r\n".repeat(5000));
        assert_eq!(screen.line(id), None);
        assert_eq!(screen.id(Line(4)), 5042);
        assert!((LIMIT..=LIMIT + SLACK).contains(&screen.history_size()));
        // Emptied.
        feed(&mut stream, &mut screen, b"\x1b[3Jhere");
        assert_eq!(screen.history_size(), 0);
        assert_eq!(screen.id(Line(4)), 5042);
        // On the other screen nothing happens to them.
        feed(&mut stream, &mut screen, b"\x1b[?1049hfull\r\n\n\n\n\n\n\n\x1b[?1049l");
        assert_eq!(screen.id(Line(4)), 5042);
        feed(&mut stream, &mut screen, b"\x1b[?1049h\x1bc");
        assert_eq!(screen.id(Line(4)), 5042);
    }

    /// Many lines at once, just when the history is about to be full.
    #[test]
    fn no_line_goes_uncounted() {
        for (text, name) in [("日".repeat(6000), "wide"), (format!("\x1b[4h{}", "x".repeat(24_000)), "insert"), (format!("\x1b(0{}", "q".repeat(24_000)), "lines")] {
            let (mut screen, mut stream) = (screen(20, 5), Stream::new());
            feed(&mut stream, &mut screen, text.as_bytes());
            // 20 cells to a line, and the cursor waits at the end of the last.
            let lines = if name == "wide" { 600 } else { 1200 };
            assert_eq!(screen.id(screen.grid().cursor.point.line), lines - 1, "{name}");
        }
        for n in 1000..1060 {
            let (mut screen, mut stream) = (screen(20, 24), Stream::new());
            feed(&mut stream, &mut screen, &b"x\r\n".repeat(n));
            let before = screen.id(Line(23));
            feed(&mut stream, &mut screen, b"\x1b[2J");
            // All but the last, which is empty.
            assert_eq!(screen.id(Line(23)), before + 23, "{n}");
        }
    }

    #[test]
    fn odd_ways_to_begin_an_update() {
        for odd in ["\x1b[?02026h", "\x1b[?2026:1h", "\x1b[?2026\nh", "\x1b[?2026;1h"] {
            let (mut screen, mut stream) = (screen(20, 5), Stream::new());
            feed(&mut stream, &mut screen, format!("{odd}\x1b[?2026l\x1b[?1049h").as_bytes());
            assert!(screen.alternate(), "{odd:?}");
        }
    }

    #[test]
    fn synchronized_updates_end_a_turn() {
        let (mut screen, mut stream) = (screen(20, 5), Stream::new());
        let bytes = b"\x1b[?2026hab\x1b[?2026lcd";
        let n = stream.feed(&mut screen, bytes, |_, _| {});
        assert_eq!(&bytes[n..], b"cd");
        assert!(stream.done && stream.sync.is_none());
        let n = stream.feed(&mut screen, b"\x1b[?25;2026lx", |_, _| {});
        assert_eq!(n, 12);
        assert!(!screen.mode().contains(TermMode::SHOW_CURSOR));
    }

    #[test]
    fn sequences_of_our_own() {
        let said = |bytes: &[u8]| {
            let mut all = Vec::new();
            // Cut everywhere, and whole.
            for cut in 0..bytes.len() {
                let (mut screen, mut stream) = (screen(20, 5), Stream::new());
                let mut out = Vec::new();
                for part in [&bytes[..cut], &bytes[cut..]] {
                    stream.feed(&mut screen, part, |_, p| if !matches!(p, Piece::Bytes(_)) { out.push(format!("{p:?}")) });
                }
                all.push(out);
            }
            all.dedup();
            assert_eq!(all.len(), 1, "{all:?}");
            all.remove(0).join(" ")
        };
        assert_eq!(said(b"\x1b]9;4;1;40\x07"), "Progress(Normal(40))");
        assert_eq!(said(b"\x1b]9;4;3\x1b\\"), "Progress(Busy)");
        assert_eq!(said(b"\x1b]9;4;0;\x1b\\"), "Progress(None)");
        assert_eq!(said(b"\x1b]9;Klar\x07"), r#"Notify { title: None, body: "Klar" }"#);
        assert_eq!(said(b"\x1b]9;2;x\x07"), "");
        assert_eq!(said(b"\x1b]777;notify;Bygget;Klart; nu\x1b\\"), r#"Notify { title: Some("Bygget"), body: "Klart; nu" }"#);
        assert_eq!(said(b"\x1b]99;i=1:d=1;Hej\x1b\\"), r#"Notify { title: None, body: "Hej" }"#);
        assert_eq!(said(b"\x1b]99;i=1:p=close;\x1b\\"), "");
        assert_eq!(said(b"\x1b[?2048h"), "TellSize");
        assert_eq!(said(b"\x1b[?2026$p"), r#"Reply("\u{1b}[?2026;2$y")"#);
        assert_eq!(said(b"\x1b[?996n"), r#"Reply("\u{1b}[?997;1n")"#);
        assert!(said(b"\x1b[>q").contains("ai-terminal"));
        assert_eq!(said(b"\x1b]133;A\x07$ \x1b]133;D;2\x07"), "Mark(PromptStart) Mark(CommandEnd { status: Some(2) })");
        // Cancelled, or cut by another sequence.
        assert_eq!(said(b"\x1b]9;Klar\x18\x1b]9;x\x1b[m"), "");
    }

    #[test]
    fn every_byte_is_told_once() {
        let input = b"\x1b]133;C\x07out \xc3\xa5\x1b[1m!\x1b]133;D;0\x1b\\\r\n";
        for cut in 0..input.len() {
            let (mut screen, mut stream) = (screen(20, 5), Stream::new());
            let mut out = Vec::new();
            for part in [&input[..cut], &input[cut..]] {
                stream.feed(&mut screen, part, |_, p| if let Piece::Bytes(b) = p { out.extend_from_slice(b) });
            }
            assert_eq!(out, input, "cut at {cut}");
        }
    }

    #[test]
    fn plain_text_is_measured_right() {
        for n in 0..40 {
            let mut text = vec![b'~'; n];
            assert_eq!(plain(&text), n);
            text.push(0x7f);
            text.extend([b' '; 20]);
            assert_eq!(plain(&text), n);
        }
    }
}
