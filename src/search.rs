//! Searching the terminal's text.
//!
//! The text is copied out of the grid once, when the search begins, and after
//! that only lines that are new are added. A search is then a search in one
//! long string, and all the hits are known: how many they are, and which of
//! them can be seen.

use alacritty_terminal::{
    event::EventListener,
    grid::{Dimensions, Row},
    index::{Column, Line, Point},
    term::{
        cell::{Cell, Flags, LineLength},
        packed::{Parts, character},
        search::Match,
    },
};
use regex::{Regex, RegexBuilder};

use crate::stream::Screen;

/// More hits than this are not shown at once.
const SHOWN: usize = 5000;

#[derive(Default)]
pub struct Index {
    text: String,
    /// Where in the text each row begins.
    rows: Vec<usize>,
    /// The number of the first row (see `Screen::id`).
    first: u64,
    /// So many of the rows are in the history, where they never change.
    settled: usize,
    /// The rows were cut up in this way, on this screen.
    made_for: Option<(u64, bool)>,
    regex: Option<Regex>,
    /// Where the hits begin and end.
    hits: Vec<(usize, usize)>,
    /// The hits before this are all known.
    searched: usize,
    /// Hits before this have left the history.
    gone: usize,
    current: Option<usize>,
}

/// The other half of a wide character: not a character of its own.
const SPACER: Flags = Flags::WIDE_CHAR_SPACER.union(Flags::LEADING_WIDE_CHAR_SPACER);

/// The characters of a row, and which column each is in.
fn characters(cells: &[Cell]) -> impl Iterator<Item = (usize, char)> {
    cells.iter().enumerate().filter(move |(_, c)| !c.flags.intersects(SPACER)).flat_map(|(i, c)| {
        let first = if matches!(c.c, '\t' | '\0') { ' ' } else { c.c };
        let more = if c.extra.is_some() { c.zerowidth().unwrap_or(&[]) } else { &[] };
        std::iter::once((i, first)).chain(more.iter().map(move |c| (i, *c)))
    })
}

/// A row as it is searched.
fn add_row(text: &mut String, row: &Row<Cell>) {
    if row.last().is_some_and(|c| c.flags.contains(Flags::WRAPLINE)) {
        text.extend(characters(&row[..]).map(|(_, c)| c));
    } else {
        text.extend(characters(&row[..row.line_length()]).map(|(_, c)| c));
        text.push('\n');
    }
}

/// The same for one that is packed, without unpacking it.
fn add_packed(out: &mut String, parts: &Parts, i: usize) {
    let row = parts.row(i);
    let flags = |look: &usize| parts.looks[*look].2;
    let special = row.runs.iter().any(|(_, look)| flags(look).intersects(SPACER | Flags::WRAPLINE));
    if !special && let Ok(text) = std::str::from_utf8(row.text) {
        let from = out.len();
        out.push_str(text);
        if text.contains(['\t', '\0']) {
            out.truncate(from);
            out.extend(text.chars().map(|c| if matches!(c, '\t' | '\0') { ' ' } else { c }));
        }
        out.push('\n');
        return;
    }
    let last = row.runs.iter().rfind(|(count, _)| *count > 0);
    let wraps = last.is_some_and(|(_, look)| flags(look).contains(Flags::WRAPLINE));
    let (mut text, mut left) = (row.text, row.characters);
    for (count, look) in row.runs {
        for _ in 0..*count {
            let c = if left > 0 {
                let (c, length) = character(text);
                (text, left) = (&text[length..], left - 1);
                c
            } else if wraps {
                ' '
            } else {
                break;
            };
            if !flags(look).intersects(SPACER) {
                out.push(if matches!(c, '\t' | '\0') { ' ' } else { c });
            }
        }
    }
    if !wraps {
        out.push('\n');
    }
}

impl Index {
    /// Small letters stand for large ones too. False: not a valid expression.
    pub fn look_for(&mut self, text: &str, expression: bool) -> bool {
        self.hits.clear();
        (self.searched, self.current) = (0, None);
        let pattern = if expression { text.to_string() } else { regex::escape(text) };
        let build = || RegexBuilder::new(&pattern).multi_line(true).case_insensitive(!text.chars().any(char::is_uppercase)).build();
        let made = (!text.is_empty()).then(build);
        let good = !matches!(made, Some(Err(_)));
        self.regex = made.and_then(Result::ok);
        good
    }

    /// Takes in what is new on the screen.
    pub fn refresh<T: EventListener>(&mut self, screen: &Screen<T>) {
        let made_for = Some((screen.reflows, screen.alternate()));
        let top = screen.id(screen.topmost_line());
        if self.made_for != made_for || self.first + (self.settled as u64) < top || self.first > top {
            self.made_for = made_for;
            self.text.clear();
            self.rows.clear();
            self.hits.clear();
            (self.first, self.settled, self.searched, self.current) = (top, 0, 0, None);
        }
        let old = (top - self.first) as usize;
        if old > self.settled / 2 {
            self.forget(old);
        }
        // What was on the screen may be something else by now.
        if let Some(start) = self.rows.get(self.settled) {
            self.text.truncate(*start);
            self.rows.truncate(self.settled);
        }
        let grid = screen.grid();
        let mut line = screen.line(self.first + self.rows.len() as u64).unwrap_or(Line(grid.screen_lines() as i32));
        while line <= grid.bottommost_line() {
            if let Some((packed, from)) = grid.packed_at(line) && let Some(parts) = packed.parts() {
                for i in from..parts.rows() {
                    self.rows.push(self.text.len());
                    add_packed(&mut self.text, &parts, i);
                    line += 1;
                }
                continue;
            }
            self.rows.push(self.text.len());
            add_row(&mut self.text, &grid[line]);
            line += 1;
        }
        self.settled = (screen.id(Line(0)) - self.first) as usize;
        self.gone = self.rows[(top - self.first) as usize];

        self.hits.truncate(self.hits.partition_point(|(start, _)| *start < self.searched));
        if let Some(regex) = &self.regex {
            let new = regex.find_iter(&self.text[self.searched..]).filter(|m| !m.is_empty());
            self.hits.extend(new.map(|m| (self.searched + m.start(), self.searched + m.end())));
        }
        // From the beginning of the line that the screen begins in.
        let on_screen = self.rows.get(self.settled).copied().unwrap_or(self.text.len());
        self.searched = self.text[..on_screen].rfind('\n').map_or(0, |n| n + 1);
        if self.current.is_some_and(|c| c < self.gone || self.hits.binary_search_by_key(&c, |h| h.0).is_err()) {
            self.current = None;
        }
    }

    /// The first rows have left the history.
    fn forget(&mut self, rows: usize) {
        let Some(&bytes) = self.rows.get(rows).filter(|b| **b <= self.searched) else {
            // In the middle of one very long line: begin again next time.
            self.made_for = None;
            return;
        };
        self.text.drain(..bytes);
        self.rows.drain(..rows);
        self.rows.iter_mut().for_each(|r| *r -= bytes);
        self.hits.retain_mut(|h| {
            let keep = h.0 >= bytes;
            (h.0, h.1) = (h.0.saturating_sub(bytes), h.1.saturating_sub(bytes));
            keep
        });
        self.first += rows as u64;
        self.settled -= rows;
        self.searched -= bytes;
        self.current = self.current.and_then(|c| c.checked_sub(bytes));
    }

    /// The hits that are left, as places in `hits`.
    fn first_hit(&self) -> usize {
        self.hits.partition_point(|h| h.0 < self.gone)
    }

    /// Which hit is chosen, counted from the top, and how many there are.
    pub fn count(&self) -> (Option<usize>, usize) {
        let first = self.first_hit();
        let current = self.current.and_then(|c| self.hits.binary_search_by_key(&c, |h| h.0).ok());
        (current.map(|i| i + 1 - first), self.hits.len() - first)
    }

    /// Chooses the next hit, older (up) or newer, from the current one or from
    /// the bottom of what is seen. Around the ends.
    pub fn step<T: EventListener>(&mut self, screen: &Screen<T>, older: bool) -> Option<Match> {
        self.refresh(screen);
        let first = self.first_hit();
        let from = match self.current {
            Some(c) => self.hits.partition_point(|h| h.0 < c + usize::from(!older)),
            None => {
                let bottom = screen.id(screen.bottommost_line() - screen.grid().display_offset()) + 1;
                let end = self.rows.get((bottom - self.first) as usize).copied().unwrap_or(self.text.len());
                self.hits.partition_point(|h| h.0 < end)
            }
        };
        let next = if older {
            if from > first { from - 1 } else { self.hits.len().checked_sub(1)? }
        } else if from < self.hits.len() {
            from
        } else {
            first
        };
        self.current = Some(self.hits.get(next).filter(|_| next >= first)?.0);
        self.current(screen)
    }

    pub fn current<T: EventListener>(&self, screen: &Screen<T>) -> Option<Match> {
        let i = self.hits.binary_search_by_key(&self.current?, |h| h.0).ok()?;
        self.place(screen, self.hits[i])
    }

    /// The hits that can be seen.
    pub fn visible<T: EventListener>(&self, screen: &Screen<T>) -> Vec<Match> {
        let top = (screen.id(Line(-(screen.grid().display_offset() as i32))) - self.first) as usize;
        let start = self.rows.get(top).copied().unwrap_or(0);
        let end = self.rows.get(top + screen.screen_lines()).copied().unwrap_or(self.text.len());
        let hits = &self.hits[self.hits.partition_point(|h| h.1 <= start)..];
        hits.iter().take_while(|h| h.0 < end).take(SHOWN).filter_map(|h| self.place(screen, *h)).collect()
    }

    /// Where a hit is on the screen. None: its beginning has left the history.
    fn place<T: EventListener>(&self, screen: &Screen<T>, (start, end): (usize, usize)) -> Option<Match> {
        let point = |at: usize| {
            let row = self.rows.partition_point(|r| *r <= at) - 1;
            let line = screen.line(self.first + row as u64)?;
            let mut left = at - self.rows[row];
            let (column, _) = characters(&screen.grid()[line][..]).find(|(_, c)| {
                let here = left < c.len_utf8();
                left = left.saturating_sub(c.len_utf8());
                here
            })?;
            Some(Point::new(line, Column(column)))
        };
        let last = self.text[..end].char_indices().next_back()?.0;
        let mut last = point(last)?;
        // Both halves of a wide character.
        if screen.grid()[last].flags.contains(Flags::WIDE_CHAR) {
            last.column += 1;
        }
        Some(point(start)?..=last)
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term},
    };

    use super::*;
    use crate::{session::Size, stream::Stream};

    struct Shell(Screen<VoidListener>, Stream);

    impl Shell {
        fn new(cols: usize, rows: usize, limit: usize) -> Self {
            let config = Config { scrolling_history: Screen::<VoidListener>::history_for(limit), ..Default::default() };
            Self(Screen::new(Term::new(config, &Size { cols, rows }, VoidListener), limit), Stream::new())
        }
        fn write(&mut self, text: &str) {
            assert_eq!(self.1.feed(&mut self.0, text.as_bytes(), |_, _| {}), text.len());
        }
    }

    fn text(screen: &Screen<VoidListener>, m: Match) -> String {
        screen.bounds_to_string(*m.start(), *m.end())
    }

    #[test]
    fn older_and_newer() {
        let mut s = Shell::new(20, 5, 100);
        s.write("ett\r\ntvå\r\nEtt\r\nfyra\r\nfem\r\nsex\r\nett");
        let mut i = Index::default();
        assert!(i.look_for("ett", false));
        let line = |m: Option<Match>| m.map(|m| m.start().line.0);
        assert_eq!(line(i.step(&s.0, true)), Some(4));
        // Two have scrolled out of sight.
        assert_eq!(i.visible(&s.0).len(), 2);
        assert_eq!(i.count(), (Some(3), 3));
        assert_eq!(line(i.step(&s.0, true)), Some(0));
        assert_eq!(line(i.step(&s.0, true)), Some(-2));
        assert_eq!(line(i.step(&s.0, true)), Some(4));
        assert_eq!(line(i.step(&s.0, false)), Some(-2));
        // It stays chosen when there is more text.
        s.write("\r\nett\r\n");
        i.refresh(&s.0);
        assert_eq!((line(i.current(&s.0)), i.count()), (Some(-4), (Some(1), 4)));
        assert!(i.look_for("Ett", false));
        assert_eq!((line(i.step(&s.0, true)), i.count()), (Some(-2), (Some(1), 1)));
        assert!(i.look_for("saknas", false));
        assert_eq!((i.step(&s.0, true), i.count()), (None, (None, 0)));
        assert!(!i.look_for("(", true));
        assert!(i.look_for("^f.*", true));
        assert_eq!(text(&s.0, i.step(&s.0, true).unwrap()), "fem");
        assert_eq!(i.count().1, 2);
    }

    #[test]
    fn wrapped_and_wide() {
        let mut s = Shell::new(10, 4, 100);
        s.write("12345678日本語 e\u{301}x\r\n");
        let mut i = Index::default();
        i.look_for("日本", false);
        let m = i.step(&s.0, true).unwrap();
        assert_eq!((m.start().line.0, m.start().column.0, m.end().line.0, m.end().column.0), (0, 8, 1, 1));
        i.look_for("e\u{301}x", false);
        let m = i.step(&s.0, true).unwrap();
        assert_eq!((m.start().column.0, m.end().column.0), (5, 6));
    }

    /// Whatever happens to the terminal, it finds what a new one finds.
    #[test]
    fn keeps_up() {
        let mut dice = 1u32;
        let mut roll = |n: u32| {
            dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (dice >> 16) % n
        };
        for limit in [0, 40, 3000] {
            let mut s = Shell::new(12, 5, limit);
            let mut old = Index::default();
            old.look_for("ab", false);
            for _ in 0..1500 {
                match roll(40) {
                    0 => s.write("\x1b[3J"),
                    1 => s.write("\x1b[2J\x1b[H"),
                    2 => s.write("\x1b[?1049h"),
                    3 | 4 => s.write("\x1b[?1049l"),
                    5 => s.0.resize_to(Size { cols: 8 + roll(9) as usize, rows: 3 + roll(5) as usize }),
                    6 => s.write("\x1bc"),
                    7 => (0..300).for_each(|_| s.write(["ab x\r\n", "\x1b[31mab\x1b[m\ta日B ab\r\n", "e\u{301}ab\r\n"][roll(20).min(2) as usize])),
                    8 => s.write("\x1b[A\x1b[K"),
                    _ => {
                        let line: String = (0..roll(30)).map(|_| ['a', 'b', 'B', ' ', 'å', '日'][roll(6) as usize]).collect();
                        s.write(&line);
                        s.write(if roll(3) == 0 { "" } else { "\r\n" });
                    }
                }
                if roll(3) == 0 {
                    old.refresh(&s.0);
                    let mut new = Index::default();
                    new.look_for("ab", false);
                    new.refresh(&s.0);
                    assert_eq!(old.text[old.gone..], new.text);
                    let grid = s.0.grid_mut();
                    let mut slowly = String::new();
                    (grid.topmost_line().0..=grid.bottommost_line().0).for_each(|l| add_row(&mut slowly, &grid[Line(l)]));
                    assert_eq!(new.text, slowly);
                    grid.settle();
                    assert_eq!(old.count().1, new.count().1);
                    assert_eq!(old.visible(&s.0), new.visible(&s.0));
                }
            }
        }
    }
}
