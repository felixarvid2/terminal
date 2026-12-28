//! Rows of cells in a small room, for the history. (New in ai-terminal: see
//! CHANGES.md.)
//!
//! Most rows are some text in a few colours, and nothing after it. So: how
//! long the text is, how many cells in turn have the same look, and then the
//! text itself, as UTF-8. What the looks are is written once for all rows.
//! 0 cells: all that are left of the row. So it need not be written anew when
//! only the empty part of it becomes longer or shorter.

use std::sync::Arc;

use super::cell::{Cell, CellExtra, Flags};
use crate::grid::Row;
use crate::index::Column;
use crate::vte::ansi::Color;

/// Text colour, background, and the rest.
pub type Look = (Color, Color, Flags);

#[derive(Clone, Debug)]
pub struct Packed {
    looks: Box<[Look]>,
    bytes: Box<[u8]>,
    /// What few cells have, and in which row and column.
    extras: Box<[(u32, u32, Arc<CellExtra>)]>,
    columns: u32,
    rows: u32,
    /// With so many columns or more, every row is as it is now with something
    /// empty after it. None: a row has a colour to the end, or goes on in the
    /// next one.
    needs: Option<u32>,
}

#[inline]
fn look(cell: &Cell) -> Look {
    (cell.fg, cell.bg, cell.flags)
}

/// A colour as a number of its own.
#[inline(always)]
fn code(c: Color) -> u32 {
    match c {
        Color::Named(n) => n as u32,
        Color::Indexed(i) => 1 << 24 | u32::from(i),
        Color::Spec(c) => 2 << 24 | u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b),
    }
}

/// Seven bits in each byte, the lowest first.
#[inline]
fn number(out: &mut Vec<u8>, mut n: usize) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

#[inline]
fn read(bytes: &mut &[u8]) -> usize {
    let (mut n, mut shift) = (0, 0);
    loop {
        let b = bytes[0];
        *bytes = &bytes[1..];
        n |= usize::from(b & 0x7f) << shift;
        if b < 0x80 {
            return n;
        }
        shift += 7;
    }
}

/// The looks so far. One may be there twice: it is only looked for in one
/// place.
struct Looks {
    all: Vec<Look>,
    /// Number and code.
    places: [(u32, Code); 64],
}

/// A look as numbers, which are quicker to compare.
type Code = (u32, u32, u16);

impl Looks {
    #[inline]
    fn find(&mut self, look: Look, code: Code) -> usize {
        let hash = code.0.wrapping_mul(31).wrapping_add(code.1).wrapping_mul(31).wrapping_add(code.2.into());
        let place = &mut self.places[(hash.wrapping_mul(0x9e37_79b1) >> 26) as usize];
        if place.1 != code {
            *place = (self.all.len() as u32, code);
            self.all.push(look);
        }
        place.0 as usize
    }
}

/// A character, without a call for each: these are many.
#[inline]
fn utf8(out: &mut Vec<u8>, c: char) {
    let n = c as u32;
    let more = |shift: u32| 0x80 | (n >> shift & 0x3f) as u8;
    match n {
        0..0x80 => out.push(n as u8),
        0x80..0x800 => out.extend([0xc0 | (n >> 6) as u8, more(0)]),
        0x800..0x1_0000 => out.extend([0xe0 | (n >> 12) as u8, more(6), more(0)]),
        _ => out.extend([0xf0 | (n >> 18) as u8, more(12), more(6), more(0)]),
    }
}

pub fn pack<'a>(rows: impl Iterator<Item = &'a Row<Cell>>) -> Packed {
    // Colours are never this large.
    let mut looks = Looks { all: Vec::with_capacity(8), places: [(0, (u32::MAX, 0, 0)); 64] };
    let (mut bytes, mut extras) = (Vec::with_capacity(8192), Vec::new());
    let (mut columns, mut count) = (0, 0);
    let empty = look(&Cell::default());
    let mut needs = Some(0);
    for row in rows {
        columns = row.len();
        // After these they are all alike.
        let cells = row.occupied();
        let text = cells.iter().rposition(|c| c.c != ' ').map_or(0, |i| i + 1);
        let (all, more) = cells.iter().fold((0, false), |(all, more), c| (all | c.c as u32, more | c.extra.is_some()));
        let ascii = all < 0x80;
        number(&mut bytes, text << 1 | usize::from(ascii));
        let tail = look(row.last().expect("not empty"));
        let mut at = 0;
        loop {
            let this = if at < columns { look(&row[Column(at)]) } else { tail };
            let (fg, bg, flags) = (code(this.0), code(this.1), this.2.bits());
            // Without a branch for each of the three.
            let other = |c: &Cell| (code(c.fg) ^ fg) | (code(c.bg) ^ bg) | u32::from(c.flags.bits() ^ flags) != 0;
            let rest = cells.get(at..).unwrap_or_default();
            let end = at + rest.iter().position(other).unwrap_or(rest.len());
            let last = end >= cells.len() && tail == this;
            number(&mut bytes, if last { 0 } else { end - at });
            number(&mut bytes, looks.find(this, (fg, bg, flags)));
            if last {
                break;
            }
            at = end;
        }
        // What is at `at` and after it looks the same.
        needs = needs.filter(|_| tail == empty).map(|n: usize| n.max(at).max(text));
        if ascii {
            bytes.extend(cells[..text].iter().map(|c| c.c as u8));
        } else {
            cells[..text].iter().for_each(|c| utf8(&mut bytes, c.c));
        }
        for (i, cell) in cells.iter().enumerate().filter(|_| more) {
            if let Some(extra) = &cell.extra {
                extras.push((count, i as u32, extra.clone()));
                needs = needs.map(|n| n.max(i + 1));
            }
        }
        count += 1;
    }
    let needs = needs.filter(|_| looks.all.iter().all(|l| !l.2.contains(Flags::WRAPLINE))).map(|n| n as u32);
    Packed { looks: looks.all.into(), bytes: bytes.into(), extras: extras.into(), columns: columns as u32, rows: count, needs }
}

pub fn unpack(packed: &Packed) -> Vec<Row<Cell>> {
    let columns = packed.columns as usize;
    let (mut bytes, mut extras) = (&packed.bytes[..], packed.extras.iter().peekable());
    let mut rows = Vec::with_capacity(packed.rows as usize);
    for row in 0..packed.rows {
        let mut cells: Vec<Cell> = Vec::with_capacity(columns);
        let head = read(&mut bytes);
        let (text, ascii) = (head >> 1, head & 1 == 1);
        loop {
            let count = read(&mut bytes);
            let (fg, bg, flags) = packed.looks[read(&mut bytes)];
            let end = if count == 0 { columns } else { cells.len() + count };
            cells.resize(end, Cell { fg, bg, flags, ..Cell::default() });
            if count == 0 {
                break;
            }
        }
        if ascii {
            let (now, rest) = bytes.split_at(text);
            cells.iter_mut().zip(now).for_each(|(cell, b)| cell.c = char::from(*b));
            bytes = rest;
        } else {
            for cell in &mut cells[..text] {
                let (c, len) = character(bytes);
                cell.c = c;
                bytes = &bytes[len..];
            }
        }
        while let Some((_, at, extra)) = extras.next_if(|(in_row, ..)| *in_row == row) {
            cells[*at as usize].extra = Some(extra.clone());
        }
        rows.push(Row::from_vec(cells, columns));
    }
    rows
}

/// Packed rows, taken apart but not made into cells.
pub struct Parts<'a> {
    pub looks: &'a [Look],
    /// So many cells of a look, for all rows.
    runs: Vec<(usize, usize)>,
    /// Where a row's runs begin and end, how many characters it has, whether
    /// they are all ASCII, and those as UTF-8.
    rows: Vec<(usize, usize, usize, bool, &'a [u8])>,
}

/// One of them. After the text there are spaces.
pub struct PartsOfRow<'a> {
    /// How many cells, and the number of their look.
    pub runs: &'a [(usize, usize)],
    pub characters: usize,
    pub ascii: bool,
    pub text: &'a [u8],
}

impl Packed {
    pub(super) fn set_columns(&mut self, columns: usize) -> bool {
        let fits = self.needs.is_some_and(|n| n as usize <= columns);
        if fits {
            self.columns = columns as u32;
        }
        fits
    }

    /// Whether no row goes on in the next one. False: maybe.
    pub(super) fn whole_lines(&self) -> bool {
        self.needs.is_some()
    }

    /// None if there is more to some of the cells than a character.
    pub fn parts(&self) -> Option<Parts<'_>> {
        if !self.extras.is_empty() {
            return None;
        }
        let mut bytes = &self.bytes[..];
        let mut out = Parts { looks: &self.looks, runs: Vec::new(), rows: Vec::with_capacity(self.rows as usize) };
        for _ in 0..self.rows {
            let head = read(&mut bytes);
            let (characters, ascii, first) = (head >> 1, head & 1 == 1, out.runs.len());
            let mut at = 0;
            loop {
                let (count, look) = (read(&mut bytes), read(&mut bytes));
                let last = count == 0;
                let count = if last { self.columns as usize - at } else { count };
                out.runs.push((count, look));
                at += count;
                if last {
                    break;
                }
            }
            let length = if ascii { characters } else { (0..characters).fold(0, |at, _| at + character(&bytes[at..]).1) };
            let (text, rest) = bytes.split_at(length);
            out.rows.push((first, out.runs.len(), characters, ascii, text));
            bytes = rest;
        }
        Some(out)
    }
}

impl Parts<'_> {
    pub fn row(&self, i: usize) -> PartsOfRow<'_> {
        let (from, to, characters, ascii, text) = self.rows[i];
        PartsOfRow { runs: &self.runs[from..to], characters, ascii, text }
    }
}

/// The first one, and how many bytes it has.
#[inline]
pub fn character(bytes: &[u8]) -> (char, usize) {
    let more = |i: usize| u32::from(bytes[i] & 0x3f);
    let first = u32::from(bytes[0]);
    let (c, len) = match first {
        0..0x80 => (first, 1),
        0x80..0xe0 => ((first & 0x1f) << 6 | more(1), 2),
        0xe0..0xf0 => ((first & 0x0f) << 12 | more(1) << 6 | more(2), 3),
        _ => ((first & 0x07) << 18 | more(1) << 12 | more(2) << 6 | more(3), 4),
    };
    (char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER), len)
}
