//! Rows of cells in a small room, for the history. (New in ai-terminal: see
//! CHANGES.md.)
//!
//! Most rows are some text in a few colours, and nothing after it. So: how
//! long the text is, how many cells in turn have the same look, and then the
//! text itself, as UTF-8. What the looks are is written once for all rows.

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
    /// What few cells have, and which: counted from the first one of all.
    extras: Box<[(u32, Arc<CellExtra>)]>,
    columns: u32,
    rows: u32,
}

#[inline]
fn look(cell: &Cell) -> Look {
    (cell.fg, cell.bg, cell.flags)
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
    places: [u16; 64],
}

impl Looks {
    fn find(&mut self, look: Look) -> usize {
        let code = |c: Color| match c {
            Color::Named(n) => n as u32,
            Color::Indexed(i) => u32::from(i) + 7,
            Color::Spec(c) => u32::from_be_bytes([0, c.r, c.g, c.b]),
        };
        let hash = code(look.0).wrapping_mul(31).wrapping_add(code(look.1)).wrapping_mul(31).wrapping_add(look.2.bits().into());
        let place = (hash.wrapping_mul(0x9e37_79b1) >> 26) as usize;
        let known = usize::from(self.places[place]);
        if self.all.get(known) == Some(&look) {
            return known;
        }
        self.all.push(look);
        let new = self.all.len() - 1;
        if let Ok(n) = u16::try_from(new) {
            self.places[place] = n;
        }
        new
    }
}

pub fn pack<'a>(rows: impl Iterator<Item = &'a Row<Cell>>) -> Packed {
    let mut looks = Looks { all: Vec::with_capacity(8), places: [0; 64] };
    let (mut bytes, mut extras) = (Vec::with_capacity(8192), Vec::new());
    let (mut columns, mut count) = (0, 0);
    for row in rows {
        let first = count * row.len();
        (columns, count) = (row.len(), count + 1);
        // After these they are all alike.
        let cells = row.occupied();
        let text = cells.iter().rposition(|c| c.c != ' ').map_or(0, |i| i + 1);
        let ascii = cells[..text].iter().fold(0, |all, c| all | c.c as u32) < 0x80;
        number(&mut bytes, text << 1 | usize::from(ascii));
        let mut at = 0;
        while at < columns {
            let this = look(&row[Column(at)]);
            let run = cells.get(at..).unwrap_or_default().iter().take_while(|c| look(c) == this).count();
            let mut end = at + run;
            if end >= cells.len() && look(row.last().expect("not empty")) == this {
                end = columns;
            }
            number(&mut bytes, end - at);
            number(&mut bytes, looks.find(this));
            at = end;
        }
        if ascii {
            bytes.extend(cells[..text].iter().map(|c| c.c as u8));
        } else {
            for c in &cells[..text] {
                bytes.extend_from_slice(c.c.encode_utf8(&mut [0; 4]).as_bytes());
            }
        }
        for (i, cell) in cells.iter().enumerate() {
            if let Some(extra) = &cell.extra {
                extras.push(((first + i) as u32, extra.clone()));
            }
        }
    }
    Packed { looks: looks.all.into(), bytes: bytes.into(), extras: extras.into(), columns: columns as u32, rows: count as u32 }
}

pub fn unpack(packed: &Packed) -> Vec<Row<Cell>> {
    let columns = packed.columns as usize;
    let (mut bytes, mut extras) = (&packed.bytes[..], packed.extras.iter().peekable());
    let mut rows = Vec::with_capacity(packed.rows as usize);
    for row in 0..packed.rows as usize {
        let mut cells: Vec<Cell> = Vec::with_capacity(columns);
        let head = read(&mut bytes);
        let (text, ascii) = (head >> 1, head & 1 == 1);
        while cells.len() < columns {
            let end = cells.len() + read(&mut bytes);
            let (fg, bg, flags) = packed.looks[read(&mut bytes)];
            cells.resize(end, Cell { fg, bg, flags, ..Cell::default() });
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
        while let Some((at, extra)) = extras.next_if(|(at, _)| (*at as usize) < (row + 1) * columns) {
            cells[*at as usize - row * columns].extra = Some(extra.clone());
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
            while at < self.columns as usize {
                let count = read(&mut bytes);
                out.runs.push((count, read(&mut bytes)));
                at += count;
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
