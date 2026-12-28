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
use crate::vte::ansi::{Color, NamedColor};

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

/// What a cell looks like that nobody has written to.
const EMPTY: Look = (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background), Flags::empty());

#[inline]
fn look(cell: &Cell) -> Look {
    (cell.fg, cell.bg, cell.flags)
}

#[inline]
fn codes(look: &Look) -> Code {
    (code(look.0), code(look.1), look.2.bits())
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

    /// Those from this number on.
    fn forget(&mut self, from: usize) {
        if self.all.len() > from {
            self.all.truncate(from);
            self.places.iter_mut().filter(|p| p.0 as usize >= from).for_each(|p| *p = (0, (u32::MAX, 0, 0)));
        }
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

/// Packs rows, one after the other.
pub struct Packer {
    looks: Looks,
    bytes: Vec<u8>,
    extras: Vec<(u32, u32, Arc<CellExtra>)>,
    columns: usize,
    rows: u32,
    needs: Option<usize>,
}

impl Default for Packer {
    fn default() -> Self {
        // Colours are never as large as this one.
        let looks = Looks { all: Vec::with_capacity(8), places: [(0, (u32::MAX, 0, 0)); 64] };
        Self { looks, bytes: Vec::with_capacity(8192), extras: Vec::new(), columns: 0, rows: 0, needs: Some(0) }
    }
}

impl Packer {
    /// They must all have the same length.
    pub(super) fn add(&mut self, row: &Row<Cell>) {
        let (columns, bytes) = (row.len(), &mut self.bytes);
        self.columns = columns;
        // After these they are all alike.
        let cells = row.occupied();
        let text = cells.iter().rposition(|c| c.c != ' ').map_or(0, |i| i + 1);
        let (all, more) = cells.iter().fold((0, false), |(all, more), c| (all | c.c as u32, more | c.extra.is_some()));
        let ascii = all < 0x80;
        number(bytes, text << 1 | usize::from(ascii));
        let tail = look(row.last().expect("not empty"));
        let mut at = 0;
        loop {
            let this = if at < columns { look(&row[Column(at)]) } else { tail };
            let (fg, bg, flags) = codes(&this);
            // Without a branch for each of the three.
            let other = |c: &Cell| (code(c.fg) ^ fg) | (code(c.bg) ^ bg) | u32::from(c.flags.bits() ^ flags) != 0;
            let rest = cells.get(at..).unwrap_or_default();
            let end = at + rest.iter().position(other).unwrap_or(rest.len());
            let last = end >= cells.len() && tail == this;
            number(bytes, if last { 0 } else { end - at });
            number(bytes, self.looks.find(this, (fg, bg, flags)));
            if last {
                break;
            }
            at = end;
        }
        // What is at `at` and after it looks the same.
        self.needs = self.needs.filter(|_| tail == EMPTY).map(|n| n.max(at).max(text));
        if ascii {
            bytes.extend(cells[..text].iter().map(|c| c.c as u8));
        } else {
            cells[..text].iter().for_each(|c| utf8(bytes, c.c));
        }
        for (i, cell) in cells.iter().enumerate().filter(|_| more) {
            if let Some(extra) = &cell.extra {
                self.extras.push((self.rows, i as u32, extra.clone()));
                self.needs = self.needs.map(|n| n.max(i + 1));
            }
        }
        self.rows += 1;
    }

    /// The next row of `from`, with another width, if nothing in it has to go
    /// to another row for that. False: nothing has changed.
    pub(super) fn copy(&mut self, from: &Packed, place: &mut Place, columns: usize) -> bool {
        let (before, mut bytes) = ((self.bytes.len(), self.looks.all.len()), &from.bytes[place.byte..]);
        let head = read(&mut bytes);
        number(&mut self.bytes, head);
        let (text, mut at) = (head >> 1, 0);
        let mut fits = true;
        loop {
            let (count, this) = (read(&mut bytes), from.looks[read(&mut bytes)]);
            number(&mut self.bytes, count);
            number(&mut self.bytes, self.looks.find(this, codes(&this)));
            fits &= !this.2.contains(Flags::WRAPLINE);
            at += count;
            if count == 0 {
                fits &= this == EMPTY;
                break;
            }
        }
        let extras = from.extras[place.extra..].iter().take_while(|(row, ..)| *row == place.row).count();
        let extras = &from.extras[place.extra..place.extra + extras];
        let needs = at.max(text).max(extras.last().map_or(0, |(_, at, _)| *at as usize + 1));
        if !fits || needs > columns {
            self.bytes.truncate(before.0);
            self.looks.forget(before.1);
            return false;
        }
        let (letters, rest) = bytes.split_at(length(bytes, head));
        self.bytes.extend_from_slice(letters);
        self.extras.extend(extras.iter().map(|(_, at, extra)| (self.rows, *at, extra.clone())));
        self.needs = self.needs.map(|n| n.max(needs));
        self.columns = columns;
        self.rows += 1;
        *place = Place { byte: from.bytes.len() - rest.len(), extra: place.extra + extras.len(), row: place.row + 1 };
        true
    }

    pub(super) fn finish(self) -> Packed {
        let whole = self.looks.all.iter().all(|l| !l.2.contains(Flags::WRAPLINE));
        let needs = self.needs.filter(|_| whole).map(|n| n as u32);
        // Copies, as large as they need to be. Making the others smaller where
        // they are would leave holes between them that nothing fits in.
        let (looks, bytes) = (Box::from(&self.looks.all[..]), Box::from(&self.bytes[..]));
        Packed { looks, bytes, extras: self.extras.into(), columns: self.columns as u32, rows: self.rows, needs }
    }
}

/// Where a row begins.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place {
    byte: usize,
    extra: usize,
    row: u32,
}

/// How many bytes the text has, after its head and the looks.
#[inline]
fn length(bytes: &[u8], head: usize) -> usize {
    let characters = head >> 1;
    if head & 1 == 1 { characters } else { (0..characters).fold(0, |at, _| at + character(&bytes[at..]).1) }
}

/// The row at `place`, which moves on to the next one.
pub(super) fn unpack(packed: &Packed, place: &mut Place) -> Row<Cell> {
    let columns = packed.columns as usize;
    let mut bytes = &packed.bytes[place.byte..];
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
    while let Some((row, at, extra)) = packed.extras.get(place.extra) && *row == place.row {
        cells[*at as usize].extra = Some(extra.clone());
        place.extra += 1;
    }
    (place.byte, place.row) = (packed.bytes.len() - bytes.len(), place.row + 1);
    Row::from_vec(cells, columns)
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

    pub fn rows(&self) -> usize {
        self.rows as usize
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
            let (text, rest) = bytes.split_at(length(bytes, head));
            out.rows.push((first, out.runs.len(), characters, ascii, text));
            bytes = rest;
        }
        Some(out)
    }
}

impl Parts<'_> {
    pub fn rows(&self) -> usize {
        self.rows.len()
    }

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
