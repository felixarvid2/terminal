//! The commands in a terminal: where each prompt, command line and output is.
//! Lines are known by their numbers (`Screen::id`), which stay the same when
//! the text scrolls.

use std::{
    collections::{HashMap, VecDeque},
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{Term, cell::Flags},
};

use crate::stream::Screen;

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
pub struct Blocks(VecDeque<Block>);

impl Blocks {
    pub fn all(&self) -> impl DoubleEndedIterator<Item = &Block> {
        self.0.iter()
    }

    pub fn last(&self) -> Option<&Block> {
        self.0.back()
    }

    /// The last command that has ended.
    pub fn finished(&self) -> Option<&Block> {
        self.0.iter().rev().find(|b| b.end.is_some())
    }

    /// The block that a line belongs to.
    pub fn at(&self, line: u64) -> Option<&Block> {
        self.0.partition_point(|b| b.prompt <= line).checked_sub(1).map(|i| &self.0[i])
    }

    /// The nearest prompt above a line, or below it.
    pub fn prompt(&self, line: u64, above: bool) -> Option<u64> {
        let i = self.0.partition_point(|b| if above { b.prompt < line } else { b.prompt <= line });
        if above { i.checked_sub(1).map(|i| self.0[i].prompt) } else { self.0.get(i).map(|b| b.prompt) }
    }

    pub fn prompt_starts(&mut self, line: u64, oldest: u64) {
        // The screen may have been cleared, or the prompt written anew.
        while self.0.back().is_some_and(|b| b.prompt >= line) {
            self.0.pop_back();
        }
        while self.0.len() >= MOST || self.0.front().is_some_and(|b| b.end.unwrap_or(b.prompt) < oldest) {
            self.0.pop_front();
        }
        self.0.push_back(Block { prompt: line, input: None, output: None, end: None, status: None, started: Instant::now(), took: Duration::ZERO });
    }

    pub fn input_starts(&mut self, line: u64, column: usize) {
        if let Some(b) = self.0.back_mut().filter(|b| b.output.is_none()) {
            b.input = Some((line, column));
        }
    }

    pub fn output_starts(&mut self, line: u64) {
        if let Some(b) = self.0.back_mut().filter(|b| b.output.is_none()) {
            (b.output, b.started) = (Some(line), Instant::now());
        }
    }

    pub fn ends(&mut self, line: u64, status: Option<i32>) {
        if let Some(b) = self.0.back_mut().filter(|b| b.output.is_some() && b.end.is_none()) {
            (b.end, b.status, b.took) = (Some(line), status, b.started.elapsed());
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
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

fn wraps<T>(term: &Term<T>, line: i32) -> bool {
    term.grid()[Line(line)][term.last_column()].flags.contains(Flags::WRAPLINE)
}

/// The first row of each whole line, from the cursor's and up.
fn starts<T>(term: &Term<T>) -> impl Iterator<Item = i32> {
    let top = term.topmost_line().0;
    (top..=term.grid().cursor.point.line.0).rev().filter(move |l| *l == top || !wraps(term, l - 1))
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
    if screen.blocks.0.is_empty() && screen.pictures.starts().next().is_none() {
        return Places::default();
    }
    let columns = screen.columns();
    let first_rows: Vec<i32> = starts(&screen.term).collect();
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
    Places { blocks: screen.blocks.0.iter().map(of).collect(), pictures }
}

/// The blocks and the pictures to their places.
pub fn put<T: EventListener>(screen: &mut Screen<T>, places: Places) {
    if places.blocks.is_empty() && places.pictures.is_empty() {
        return;
    }
    let columns = screen.columns();
    let first_rows: Vec<i32> = starts(&screen.term).collect();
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
    for (b, [prompt, input, output, last]) in screen.blocks.0.iter_mut().zip(found) {
        b.prompt = prompt.0;
        b.input = b.input.map(|_| input);
        b.output = b.output.map(|_| output.0);
        b.end = b.end.map(|_| last.0 + 1);
    }
    screen.pictures.lines().for_each(|(key, l)| *l = lines.get(&key).copied().unwrap_or(*l));
    let oldest = screen.id(screen.topmost_line());
    screen.blocks.0.retain(|b| b.prompt >= oldest);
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
