//! The commands in a terminal: where each prompt, command line and output is.
//! Lines are known by their numbers (`Screen::id`), which stay the same when
//! the text scrolls.

use std::{
    collections::VecDeque,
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

    fn lines(&mut self) -> impl Iterator<Item = &mut u64> {
        self.0.iter_mut().flat_map(|b| {
            [Some(&mut b.prompt), b.input.as_mut().map(|(l, _)| l), b.output.as_mut(), b.end.as_mut()].into_iter().flatten()
        })
    }
}

/// A place in the text, however wide the terminal is: how many whole lines
/// (which may be wrapped over several rows) above the cursor's, and how far
/// into the line.
type Place = (usize, usize);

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
pub fn resize<T: EventListener, D: Dimensions>(screen: &mut Screen<T>, blocks: &mut Blocks, size: D) {
    let columns = screen.columns();
    if blocks.0.is_empty() || screen.alternate() || columns == size.columns() && screen.screen_lines() == size.screen_lines() {
        return screen.resize_to(size);
    }
    let first_rows: Vec<i32> = starts(&screen.term).collect();
    let places: Vec<Option<Place>> = blocks
        .lines()
        .map(|id| {
            let line = screen.line(*id)?.0.min(screen.grid().cursor.point.line.0);
            let n = first_rows.partition_point(|first| *first > line);
            Some((n, (line - first_rows.get(n)?) as usize * columns))
        })
        .collect();
    screen.resize_to(size);
    let first_rows: Vec<i32> = starts(&screen.term).collect();
    let columns = screen.columns();
    let ids = places.into_iter().map(|place| {
        let (n, offset) = place?;
        Some(screen.id(Line(first_rows.get(n)? + (offset / columns) as i32)))
    });
    // What has left the history: before everything.
    blocks.lines().zip(ids.collect::<Vec<_>>()).for_each(|(line, id)| *line = id.unwrap_or(0));
    let oldest = screen.id(screen.topmost_line());
    blocks.0.retain(|b| b.prompt >= oldest);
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
        Some(end) => screen.line(end)?,
        None => screen.grid().cursor.point.line + 1,
    };
    (to > from).then(|| (Point::new(from, Column(0)), Point::new(to - 1, screen.last_column())))
}
