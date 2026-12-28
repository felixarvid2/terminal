//! Where the rows are. (Written anew for ai-terminal: see CHANGES.md.)
//!
//! The rows on the screen, and a few that have just left it, lie as cells in
//! a ring. Rows further up are packed, `BLOCK` at a time, which takes a
//! small part of the room. One that is looked at is unpacked together with
//! the others in its block, and stays so until `settle`.

use std::cell::OnceCell;
use std::collections::VecDeque;
use std::ops::{Index, IndexMut};

use super::{GridCell, Row};
use crate::index::Line;

/// Rows that are packed together. There may be fewer in some blocks, after the
/// width has changed.
pub(super) const BLOCK: usize = 64;

/// Rows of the history. The last one written comes first.
#[derive(Clone, Debug)]
struct Block<T: GridCell> {
    packed: T::Packed,
    /// The same, while somebody looks at them.
    rows: OnceCell<Vec<Row<T>>>,
    /// Somebody may have written to them: `packed` is old.
    changed: bool,
    len: usize,
    /// The number of its oldest row. They are counted from one that may be
    /// long gone.
    from: usize,
}

impl<T: GridCell> Block<T> {
    fn new<'a>(rows: impl ExactSizeIterator<Item = &'a Row<T>>, from: usize) -> Self
    where
        T: 'a,
    {
        let len = rows.len();
        Self { packed: T::pack(rows), rows: OnceCell::new(), changed: false, len, from }
    }

    fn rows(&self) -> &Vec<Row<T>> {
        self.rows.get_or_init(|| T::unpack(&self.packed))
    }

    fn into_rows(mut self) -> Vec<Row<T>> {
        self.rows.take().unwrap_or_else(|| T::unpack(&self.packed))
    }
}

#[derive(Clone, Debug)]
pub struct Storage<T: GridCell> {
    /// The ring.
    inner: Vec<Row<T>>,

    /// The lowest row's place in the ring. The one above it comes next.
    zero: usize,

    /// Rows in the ring that are in use, from `zero`: at least those on the
    /// screen.
    near: usize,

    /// The rest of the history, the last block first.
    old: VecDeque<Block<T>>,

    /// The number of the row that comes after those in `old`.
    end: usize,

    /// Rows in `old`. The oldest block may have some that are gone.
    far: usize,

    /// Number of visible lines.
    visible_lines: usize,
}

impl<T: GridCell + PartialEq> PartialEq for Storage<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && (0..self.len()).all(|i| self.row(i) == other.row(i))
    }
}

impl<T: GridCell> Storage<T> {
    pub fn with_capacity(visible_lines: usize, columns: usize) -> Storage<T>
    where
        T: Default,
    {
        let inner = (0..visible_lines).map(|_| Row::new(columns)).collect();
        Storage { inner, zero: 0, near: visible_lines, old: VecDeque::new(), end: 0, far: 0, visible_lines }
    }

    /// Rows in use, on the screen and in the history.
    #[inline]
    pub fn len(&self) -> usize {
        self.near + self.far
    }

    /// Where a row is in the ring, counted from the lowest.
    #[inline]
    fn place(&self, from_bottom: usize) -> usize {
        debug_assert!(from_bottom < self.inner.len());
        let at = self.zero + from_bottom;
        if at >= self.inner.len() { at - self.inner.len() } else { at }
    }

    /// Counted from the lowest.
    #[inline]
    fn row(&self, from_bottom: usize) -> &Row<T> {
        if from_bottom < self.near {
            return &self.inner[self.place(from_bottom)];
        }
        let (block, at) = self.find(from_bottom);
        &self.old[block].rows()[at]
    }

    /// Which block, and where in it.
    #[inline]
    fn find(&self, from_bottom: usize) -> (usize, usize) {
        let at = from_bottom - self.near;
        debug_assert!(at < self.far);
        let number = self.end - 1 - at;
        let mut block = at / BLOCK;
        if self.old[block].from > number {
            // Some of those after it are short.
            block = self.old.partition_point(|b| b.from > number);
        }
        (block, self.old[block].from + self.old[block].len - 1 - number)
    }

    #[inline]
    fn from_bottom(&self, line: Line) -> usize {
        debug_assert!(line.0 < self.visible_lines as i32);
        (self.visible_lines as i32 - 1 - line.0) as usize
    }

    /// Everything moves up, and there is room for so many rows below. What
    /// is in them is old. There will be at most `most` rows, the oldest go.
    pub fn advance(&mut self, count: usize, columns: usize, most: usize)
    where
        T: Default,
    {
        self.shrink_lines((self.len() + count).saturating_sub(most).min(self.len()));
        while self.near + count > self.inner.len() {
            if self.near >= self.visible_lines + BLOCK {
                self.pack();
                continue;
            }
            // The one that is last in the ring comes before the first.
            self.inner.rotate_left(self.zero);
            self.zero = 0;
            let more = (self.near + count - self.inner.len()).max(BLOCK / 4);
            self.inner.reserve_exact(more);
            self.inner.extend((0..more).map(|_| Row::new(columns)));
        }
        let len = self.inner.len();
        self.zero = (self.zero + len - count) % len;
        self.near += count;
    }

    /// The oldest rows in the ring go to the history.
    fn pack(&mut self) {
        self.near -= BLOCK;
        let block = Block::new((self.near..self.near + BLOCK).map(|i| &self.inner[self.place(i)]), self.end);
        self.old.push_front(block);
        self.end += BLOCK;
        self.far += BLOCK;
    }

    /// So many rows more on the screen. They come from the history while
    /// there is any, and then they are new.
    pub fn grow_visible_lines(&mut self, next: usize, columns: usize)
    where
        T: Default,
    {
        while self.near < next && let Some(block) = self.old.pop_front() {
            self.inner.rotate_left(self.zero);
            self.zero = 0;
            self.inner.truncate(self.near);
            self.end = block.from;
            let mut rows = block.into_rows();
            rows.truncate(self.far);
            self.far -= rows.len();
            self.near += rows.len();
            self.inner.append(&mut rows);
        }
        self.visible_lines = next;
        if self.near < next {
            self.advance(next - self.near, columns, next);
        }
    }

    /// Away with the lowest rows, and with their places on the screen.
    pub fn drop_visible_lines(&mut self, count: usize) {
        self.zero = self.place(count);
        self.near -= count;
        self.visible_lines -= count;
    }

    /// Away with the oldest rows.
    #[inline]
    pub fn shrink_lines(&mut self, shrinkage: usize) {
        let far = shrinkage.min(self.far);
        if far > 0 {
            self.far -= far;
            let first = self.end - self.far;
            while self.old.back().is_some_and(|b| b.from + b.len <= first) {
                self.old.pop_back();
            }
        }
        self.near -= shrinkage - far;
    }

    /// Rows that are not in use are not kept for later.
    pub fn truncate(&mut self) {
        self.inner.rotate_left(self.zero);
        self.zero = 0;
        self.inner.truncate(self.near);
        self.inner.shrink_to_fit();
        self.old.shrink_to_fit();
    }

    /// Packs what was unpacked for somebody to look at, but for the blocks
    /// with rows from `from` to `to`, counted from the lowest.
    pub fn settle(&mut self, from: usize, to: usize) {
        let (from, to) = (from.saturating_sub(self.near), to.saturating_sub(self.near));
        for block in &mut self.old {
            let first = self.end - block.from - block.len;
            let seen = to > first && from < first + block.len;
            if !seen && let Some(rows) = block.rows.take() && block.changed {
                *block = Block::new(rows.iter(), block.from);
            }
        }
    }

    /// The history that is packed, the oldest rows first: some of them, and
    /// how many are in use. In each the oldest row comes last. Those that
    /// somebody has written to since are not up to date before `settle`.
    pub fn packed(&self) -> impl Iterator<Item = (&T::Packed, usize)> {
        let first = self.end - self.far;
        self.old.iter().rev().map(move |b| (&b.packed, (b.from + b.len - first).min(b.len)))
    }

    /// So many rows, from this one and up, are lines of their own. There may be
    /// more: this only looks at what is known without unpacking anything.
    pub fn whole_lines(&self, line: Line) -> usize {
        let from_bottom = self.from_bottom(line);
        if from_bottom < self.near || from_bottom >= self.len() {
            return 0;
        }
        let (block, at) = self.find(from_bottom);
        let block = &self.old[block];
        let whole = !block.changed && T::whole_lines(&block.packed);
        if whole { (block.len - at).min(self.len() - from_bottom) } else { 0 }
    }

    /// Both on the screen.
    #[inline]
    pub fn swap(&mut self, a: Line, b: Line) {
        let (a, b) = (self.place(self.from_bottom(a)), self.place(self.from_bottom(b)));
        self.inner.swap(a, b);
    }

    /// Everything on the screen moves down, where there is no history. What
    /// is in the uppermost rows is old.
    pub fn rotate_down(&mut self, count: usize) {
        debug_assert_eq!(self.far, 0);
        self.zero = (self.zero + count) % self.inner.len();
    }

    /// All rows, the oldest first. Nothing is left.
    pub fn take_all(&mut self) -> Rows<T> {
        self.truncate();
        let rows = Rows { near: std::mem::take(&mut self.inner), old: std::mem::take(&mut self.old), first: self.end - self.far, far: self.far, block: Vec::new() };
        (self.near, self.far) = (0, 0);
        rows
    }

    /// New ones.
    pub fn replace(&mut self, mut new: Builder<T>)
    where
        T: Default,
    {
        new.unpack_last(new.keep);
        (self.near, self.far, self.end, self.zero) = (new.near.len(), new.far, new.far, 0);
        self.inner = Vec::from(new.near);
        // The lowest is the last of them.
        self.inner.reverse();
        self.inner.shrink_to_fit();
        self.old = new.old;
    }
}

/// Out of the storage, the oldest first.
pub struct Rows<T: GridCell> {
    near: Vec<Row<T>>,
    old: VecDeque<Block<T>>,
    /// The number of the oldest one.
    first: usize,
    far: usize,
    /// What is left of the block that is being read.
    block: Vec<Row<T>>,
}

impl<T: GridCell> Rows<T> {
    pub fn len(&self) -> usize {
        self.near.len() + self.far
    }

    /// The next rows go to `to` as they are, as many as need nothing but some
    /// empty cells more or fewer.
    pub fn move_whole(&mut self, to: &mut Builder<T>)
    where
        T: Default,
    {
        while self.block.is_empty()
            && let Some(block) = self.old.back_mut()
            && block.from >= self.first
            // Short ones get company.
            && block.len >= BLOCK / 4
            && !block.changed
            && T::set_columns(&mut block.packed, to.columns)
            && let Some(mut block) = self.old.pop_back()
        {
            self.far -= block.len;
            block.rows.take();
            to.push_block(block);
        }
    }
}

impl<T: GridCell> Iterator for Rows<T> {
    type Item = Row<T>;

    fn next(&mut self) -> Option<Row<T>> {
        if self.far == 0 {
            return self.near.pop();
        }
        if self.block.is_empty() {
            let block = self.old.pop_back()?;
            let used = block.from + block.len - self.first;
            self.block = block.into_rows();
            self.block.truncate(used);
        }
        self.far -= 1;
        self.block.pop()
    }
}

/// Into a new storage, the oldest first. A row that is followed by another
/// one is made as long as they all are.
pub struct Builder<T: GridCell> {
    /// The oldest first.
    near: VecDeque<Row<T>>,
    old: VecDeque<Block<T>>,
    /// Rows in `old`.
    far: usize,
    keep: usize,
    columns: usize,
}

impl<T: GridCell + Default> Builder<T> {
    pub fn new(visible_lines: usize, columns: usize) -> Self {
        Self { near: VecDeque::new(), old: VecDeque::new(), far: 0, keep: visible_lines, columns }
    }

    pub fn len(&self) -> usize {
        self.near.len() + self.far
    }

    pub fn last_mut(&mut self) -> Option<&mut Row<T>> {
        self.near.back_mut()
    }

    pub fn push(&mut self, row: Row<T>) {
        self.finish_last();
        if self.near.len() >= self.keep + BLOCK {
            self.pack(BLOCK);
        }
        self.near.push_back(row);
    }

    /// The oldest ones that are not packed.
    fn pack(&mut self, count: usize) {
        self.old.push_front(Block::new(self.near.range(..count).rev(), self.far));
        self.near.drain(..count);
        self.far += count;
    }

    fn push_block(&mut self, mut block: Block<T>) {
        self.finish_last();
        while !self.near.is_empty() {
            self.pack(self.near.len().min(BLOCK));
        }
        block.from = self.far;
        self.far += block.len;
        self.old.push_front(block);
    }

    /// At least so many are not packed, if there are.
    fn unpack_last(&mut self, count: usize) {
        while self.near.len() < count && let Some(block) = self.old.pop_front() {
            self.far -= block.len;
            block.into_rows().into_iter().for_each(|row| self.near.push_front(row));
        }
    }

    pub fn finish_last(&mut self) {
        let columns = self.columns;
        if let Some(row) = self.near.back_mut() {
            row.grow(columns);
            row.all_occupied();
        }
    }

    /// Away with the last ones.
    pub fn drop_last(&mut self, count: usize) {
        self.unpack_last(count);
        self.near.truncate(self.near.len() - count);
    }
}

impl<T: GridCell> Index<Line> for Storage<T> {
    type Output = Row<T>;

    #[inline]
    fn index(&self, line: Line) -> &Row<T> {
        self.row(self.from_bottom(line))
    }
}

impl<T: GridCell> IndexMut<Line> for Storage<T> {
    #[inline]
    fn index_mut(&mut self, line: Line) -> &mut Row<T> {
        let from_bottom = self.from_bottom(line);
        if from_bottom < self.near {
            let at = self.place(from_bottom);
            return &mut self.inner[at];
        }
        let (block, at) = self.find(from_bottom);
        let block = &mut self.old[block];
        block.rows();
        block.changed = true;
        &mut block.rows.get_mut().expect("just unpacked")[at]
    }
}
