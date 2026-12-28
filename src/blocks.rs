//! The commands in a terminal: where each prompt, command line and output is.
//! Lines are known by their numbers (`Screen::id`), which stay the same when
//! the text scrolls.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{Term, cell::Flags},
};

use crate::{
    pack::{Reader, Writer},
    stream::Screen,
};

/// More commands than this are forgotten, the oldest first.
const MOST: usize = 5000;

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// The line where the prompt starts.
    pub prompt: u64,
    /// The line and the column where the command line starts.
    pub input: Option<(u64, usize)>,
    /// The first line of the output, once the command runs.
    pub output: Option<u64>,
    /// The line after the last one of the output.
    pub end: Option<u64>,
    pub status: Option<i32>,
    pub started: Instant,
    pub took: Duration,
}

impl Block {
    pub fn failed(&self) -> bool {
        // 130: the user pressed Ctrl+C.
        self.status.is_some_and(|s| s != 0 && s != 130)
    }
}

#[derive(Default)]
pub struct Blocks {
    all: VecDeque<Block>,
    /// What time it was, when the bytes are read once more (log.rs).
    pub clock: Option<Instant>,
}

impl Blocks {
    pub fn all(&self) -> impl DoubleEndedIterator<Item = &Block> {
        self.all.iter()
    }

    pub fn last(&self) -> Option<&Block> {
        self.all.back()
    }

    /// The last command that has ended.
    pub fn finished(&self) -> Option<&Block> {
        self.all.iter().rev().find(|b| b.end.is_some())
    }

    /// The block that a line belongs to.
    pub fn at(&self, line: u64) -> Option<&Block> {
        self.all.partition_point(|b| b.prompt <= line).checked_sub(1).map(|i| &self.all[i])
    }

    /// The nearest prompt above a line, or below it.
    pub fn prompt(&self, line: u64, above: bool) -> Option<u64> {
        let i = self.all.partition_point(|b| if above { b.prompt < line } else { b.prompt <= line });
        if above { i.checked_sub(1).map(|i| self.all[i].prompt) } else { self.all.get(i).map(|b| b.prompt) }
    }

    pub fn prompt_starts(&mut self, line: u64, oldest: u64) {
        // The screen may have been cleared, or the prompt written anew.
        while self.all.back().is_some_and(|b| b.prompt >= line) {
            self.all.pop_back();
        }
        while self.all.len() >= MOST || self.all.front().is_some_and(|b| b.end.unwrap_or(b.prompt) < oldest) {
            self.all.pop_front();
        }
        self.all.push_back(Block { prompt: line, input: None, output: None, end: None, status: None, started: self.now(), took: Duration::ZERO });
    }

    pub fn input_starts(&mut self, line: u64, column: usize) {
        if let Some(b) = self.all.back_mut().filter(|b| b.output.is_none()) {
            b.input = Some((line, column));
        }
    }

    fn now(&self) -> Instant {
        self.clock.unwrap_or_else(Instant::now)
    }

    pub fn output_starts(&mut self, line: u64) {
        let now = self.now();
        if let Some(b) = self.all.back_mut().filter(|b| b.output.is_none()) {
            (b.output, b.started) = (Some(line), now);
        }
    }

    pub fn ends(&mut self, line: u64, status: Option<i32>) {
        let now = self.now();
        if let Some(b) = self.all.back_mut().filter(|b| b.output.is_some() && b.end.is_none()) {
            (b.end, b.status, b.took) = (Some(line), status, now.saturating_duration_since(b.started));
        }
    }

    pub fn clear(&mut self) {
        self.all.clear();
    }

    pub fn save(&self, w: &mut Writer) {
        w.list(self.all.iter(), |w, b| {
            w.number(b.prompt);
            w.maybe(b.input, |w, (line, column)| {
                w.number(line);
                w.number(column);
            });
            w.maybe(b.output, Writer::number);
            w.maybe(b.end, Writer::number);
            w.maybe(b.status, |w, s| w.signed(s.into()));
            w.number(since_1970(b.started));
            w.number(b.took.as_millis());
        });
    }

    pub fn load(r: &mut Reader) -> Option<Self> {
        let all = r.list(|r| {
            Some(Block {
                prompt: r.number()?,
                input: r.maybe(|r| Some((r.number()?, r.number()?)))?,
                output: r.maybe(Reader::number)?,
                end: r.maybe(Reader::number)?,
                status: r.maybe(|r| r.signed()?.try_into().ok())?,
                started: instant(r.number()?),
                took: Duration::from_millis(r.number()?),
            })
        })?;
        Some(Self { all: all.into(), clock: None })
    }
}

/// The clock on the wall, in milliseconds. That is what another process has too.
pub fn since_1970(at: Instant) -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    now.saturating_sub(at.elapsed()).as_millis() as u64
}

pub fn instant(since_1970: u64) -> Instant {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let at = Instant::now();
    at.checked_sub(now.saturating_sub(Duration::from_millis(since_1970))).unwrap_or(at)
}

/// A place in the text, however wide the terminal is: how many whole lines
/// (which may be wrapped over several rows) above the cursor's, and how far
/// into the line.
type Place = (usize, usize);

/// Where everything that belongs to the text is.
#[derive(Default)]
pub struct Places {
    /// The prompt, the command line, the output and its last row.
    blocks: Vec<[Option<Place>; 4]>,
    /// Which it is, its place, and how far below the cursor that is.
    pictures: Vec<(u64, Option<Place>, i32)>,
}

impl Places {
    pub fn save(&self, w: &mut Writer) {
        let place = |w: &mut Writer, p: Option<Place>| {
            w.maybe(p, |w, (n, offset)| {
                w.number(n);
                w.number(offset);
            });
        };
        w.list(self.blocks.iter(), |w, b| b.iter().for_each(|p| place(w, *p)));
        w.list(self.pictures.iter(), |w, (key, p, below)| {
            w.number(*key);
            place(w, *p);
            w.signed((*below).into());
        });
    }

    pub fn load(r: &mut Reader) -> Option<Self> {
        let place = |r: &mut Reader| r.maybe(|r| Some((r.number()?, r.number()?)));
        Some(Self {
            blocks: r.list(|r| Some([place(r)?, place(r)?, place(r)?, place(r)?]))?,
            pictures: r.list(|r| Some((r.number()?, place(r)?, r.signed()?.try_into().ok()?)))?,
        })
    }
}

fn wraps<T>(term: &Term<T>, line: i32) -> bool {
    term.grid()[Line(line)][term.last_column()].flags.contains(Flags::WRAPLINE)
}

/// The first row of each whole line, from the cursor's and up.
pub fn starts<T>(term: &Term<T>) -> Vec<i32> {
    let (top, mut line) = (term.topmost_line().0, term.grid().cursor.point.line.0);
    let mut out = Vec::with_capacity((line - top + 1) as usize);
    while line > top {
        // Many at a time, where they need not be unpacked.
        let known = term.grid().whole_lines(Line(line - 1)) as i32;
        if known > 0 {
            out.extend((line - known + 1..=line).rev());
        } else if !wraps(term, line - 1) {
            out.push(line);
        }
        line -= known.max(1);
    }
    out.push(top);
    out
}

/// Another size, where the lines are wrapped in other places: the blocks
/// follow their text.
pub fn resize<T: EventListener, D: Dimensions>(screen: &mut Screen<T>, size: D) {
    if screen.columns() == size.columns() && screen.screen_lines() == size.screen_lines() {
        return;
    }
    // What is under the other screen finds its way when that is left.
    let places = (!screen.alternate()).then(|| places(screen));
    screen.resize_to(size);
    if let Some(p) = places {
        put(screen, p);
    }
}

/// Where the blocks and the pictures are, in terms that another size does not change.
pub fn places<T: EventListener>(screen: &Screen<T>) -> Places {
    if screen.blocks.all.is_empty() && screen.pictures.starts().next().is_none() {
        return Places::default();
    }
    let columns = screen.columns();
    let first_rows = starts(&screen.term);
    let place = |id: u64, column: usize| {
        let line = screen.line(id)?.0.min(screen.grid().cursor.point.line.0);
        let n = first_rows.partition_point(|first| *first > line);
        Some((n, (line - first_rows.get(n)?) as usize * columns + column))
    };
    let of = |b: &Block| {
        let last = b.end.and_then(|e| place(e.checked_sub(1)?, columns - 1));
        [place(b.prompt, 0), b.input.and_then(|(l, c)| place(l, c)), b.output.and_then(|l| place(l, 0)), last]
    };
    let cursor = screen.id(screen.grid().cursor.point.line);
    let pictures = screen.pictures.starts().map(|(key, l)| (key, place(l, 0), l.saturating_sub(cursor) as i32)).collect();
    Places { blocks: screen.blocks.all.iter().map(of).collect(), pictures }
}

/// The blocks and the pictures to their places.
pub fn put<T: EventListener>(screen: &mut Screen<T>, places: Places) {
    if places.blocks.is_empty() && places.pictures.is_empty() {
        return;
    }
    let columns = screen.columns();
    let first_rows = starts(&screen.term);
    let find = |place: Option<Place>| {
        let (n, offset) = place?;
        // Not past the end of the line.
        let last = if n == 0 { screen.grid().cursor.point.line.0 } else { first_rows.get(n - 1)? - 1 };
        let row = (first_rows.get(n)? + (offset / columns) as i32).min(last);
        Some((screen.id(Line(row)), offset % columns))
    };
    // What has left the history: before everything.
    let lines: HashMap<_, _> =
        places.pictures.into_iter().map(|(key, p, below)| (key, find(p).map_or(i64::MIN / 2, |(line, _)| line as i64 + i64::from(below)))).collect();
    let found: Vec<_> = places.blocks.into_iter().map(|p| p.map(|p| find(p).unwrap_or((0, 0)))).collect();
    for (b, [prompt, input, output, last]) in screen.blocks.all.iter_mut().zip(found) {
        b.prompt = prompt.0;
        b.input = b.input.map(|_| input);
        b.output = b.output.map(|_| output.0);
        b.end = b.end.map(|_| last.0 + 1);
    }
    screen.pictures.lines().for_each(|(key, l)| *l = lines.get(&key).copied().unwrap_or(*l));
    let oldest = screen.id(screen.topmost_line());
    screen.blocks.all.retain(|b| b.prompt >= oldest);
    screen.pictures.forget_before(oldest);
}

/// What a command printed.
pub fn output<T: EventListener>(screen: &Screen<T>, block: &Block) -> Option<String> {
    let (from, to) = range(screen, block)?;
    Some(screen.bounds_to_string(from, to))
}

/// From where to where a command's output is. Up to the cursor, if it still runs.
pub fn range<T: EventListener>(screen: &Screen<T>, block: &Block) -> Option<(Point, Point)> {
    let oldest = screen.id(screen.topmost_line());
    let from = screen.line(block.output?.max(oldest))?;
    let to = match block.end {
        // The last row, for there may be none after it.
        Some(end) => screen.line(end.checked_sub(1)?)? + 1,
        None => screen.grid().cursor.point.line + 1,
    };
    (to > from).then(|| (Point::new(from, Column(0)), Point::new(to - 1, screen.last_column())))
}
