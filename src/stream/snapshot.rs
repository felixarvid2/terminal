//! A whole terminal as bytes, and back: the text with its history, the
//! cursors, the modes, the commands and the pictures. What a program writes
//! afterwards has the same effect on both. For log.rs.

use std::collections::HashMap;

use alacritty_terminal::{
    event::EventListener,
    grid::{Cursor, Dimensions, Grid, GridCell},
    index::{Column, Line, Point},
    term::{
        TermMode,
        color::COUNT,
        cell::{Cell, Flags, Hyperlink},
        packed::{Parts, character},
    },
    vte::ansi::{
        CharsetIndex, Color, CursorShape, CursorStyle, Handler, KeyboardModes, KeyboardModesApplyBehavior, NamedColor, NamedMode, NamedPrivateMode, Rgb,
        StandardCharset, TabulationClearMode,
    },
};

use super::{Screen, Stream};
use crate::{
    blocks::{Blocks, Places},
    pack::{Reader, Writer},
    pictures::Pictures,
};

const NAMED: [NamedColor; 29] = {
    use NamedColor::*;
    [
        Black, Red, Green, Yellow, Blue, Magenta, Cyan, White, BrightBlack, BrightRed, BrightGreen, BrightYellow, BrightBlue, BrightMagenta, BrightCyan,
        BrightWhite, Foreground, Background, Cursor, DimBlack, DimRed, DimGreen, DimYellow, DimBlue, DimMagenta, DimCyan, DimWhite, BrightForeground,
        DimForeground,
    ]
};
const SETS: [CharsetIndex; 4] = [CharsetIndex::G0, CharsetIndex::G1, CharsetIndex::G2, CharsetIndex::G3];
const SHAPES: [CursorShape; 5] = [CursorShape::Block, CursorShape::Underline, CursorShape::Beam, CursorShape::HollowBlock, CursorShape::Hidden];
/// Modes that are the same whatever order they are set in. ORIGIN moves the
/// cursor, so that comes before it.
const MODES: [(TermMode, NamedPrivateMode); 13] = [
    (TermMode::SHOW_CURSOR, NamedPrivateMode::ShowCursor),
    (TermMode::APP_CURSOR, NamedPrivateMode::CursorKeys),
    (TermMode::MOUSE_REPORT_CLICK, NamedPrivateMode::ReportMouseClicks),
    (TermMode::MOUSE_DRAG, NamedPrivateMode::ReportCellMouseMotion),
    (TermMode::MOUSE_MOTION, NamedPrivateMode::ReportAllMouseMotion),
    (TermMode::BRACKETED_PASTE, NamedPrivateMode::BracketedPaste),
    (TermMode::SGR_MOUSE, NamedPrivateMode::SgrMouse),
    (TermMode::UTF8_MOUSE, NamedPrivateMode::Utf8Mouse),
    (TermMode::LINE_WRAP, NamedPrivateMode::LineWrap),
    (TermMode::ORIGIN, NamedPrivateMode::Origin),
    (TermMode::FOCUS_IN_OUT, NamedPrivateMode::ReportFocusInOut),
    (TermMode::ALTERNATE_SCROLL, NamedPrivateMode::AlternateScroll),
    (TermMode::URGENCY_HINTS, NamedPrivateMode::UrgencyHints),
];
/// No screen is larger (tabs.rs).
const LARGEST: usize = 10_000;

fn write_color(w: &mut Writer, color: Color) {
    match color {
        Color::Named(n) => w.byte(NAMED.iter().position(|c| *c == n).unwrap_or(16) as u8),
        Color::Indexed(i) => w.0.extend([100, i]),
        Color::Spec(c) => w.0.extend([101, c.r, c.g, c.b]),
    }
}

/// A number of its own for each.
fn code(color: Color) -> u32 {
    match color {
        Color::Named(n) => 1 << 24 | n as u32,
        Color::Indexed(i) => 2 << 24 | u32::from(i),
        Color::Spec(c) => u32::from_be_bytes([0, c.r, c.g, c.b]),
    }
}

fn read_color(r: &mut Reader) -> Option<Color> {
    Some(match r.byte()? {
        100 => Color::Indexed(r.byte()?),
        101 => Color::Spec(read_rgb(r)?),
        n => Color::Named(*NAMED.get(usize::from(n))?),
    })
}

fn read_rgb(r: &mut Reader) -> Option<Rgb> {
    Some(Rgb { r: r.byte()?, g: r.byte()?, b: r.byte()? })
}

/// Whether two cells differ in nothing but their characters.
fn alike(a: &Cell, b: &Cell) -> bool {
    a.fg == b.fg && a.bg == b.bg && a.flags == b.flags && a.extra == b.extra
}

/// Cells with the same colours and flags, and their numbers.
type Alike = Vec<(usize, Cell)>;

/// The cells' looks, which are few: each is written once.
#[derive(Default)]
struct Looks {
    /// By their colours and flags.
    known: HashMap<(u32, u32, Flags), Alike>,
    count: usize,
    last: Option<(usize, Cell)>,
}

impl Looks {
    /// Its number, and the look itself if nobody has seen it before.
    fn write(&mut self, w: &mut Writer, cell: &Cell) -> usize {
        if let Some((n, last)) = &self.last && alike(last, cell) {
            w.number(*n);
            return *n;
        }
        let same = self.known.entry((code(cell.fg), code(cell.bg), cell.flags)).or_default();
        if let Some(found) = same.iter().rev().take(16).find(|(_, c)| c.extra == cell.extra) {
            self.last = Some(found.clone());
            w.number(found.0);
            return found.0;
        }
        let n = self.count;
        w.number(n);
        same.push((n, cell.clone()));
        self.last = Some((n, cell.clone()));
        self.count += 1;
        write_look(w, cell);
        n
    }
}

fn write_look(w: &mut Writer, cell: &Cell) {
    write_color(w, cell.fg);
    write_color(w, cell.bg);
    w.number(cell.flags.bits());
    w.maybe(cell.extra.as_ref(), |w, _| {
        w.text(&cell.zerowidth().unwrap_or_default().iter().collect::<String>());
        w.maybe(cell.underline_color(), write_color);
        w.maybe(cell.hyperlink(), |w, link| {
            w.text(link.id());
            w.text(link.uri());
        });
    });
}

fn read_look(r: &mut Reader) -> Option<Cell> {
    let mut cell = Cell { fg: read_color(r)?, bg: read_color(r)?, flags: Flags::from_bits_truncate(r.number()?), ..Default::default() };
    r.maybe(|r| {
        let (more, underline) = (r.text()?, r.maybe(read_color)?);
        let link = r.maybe(|r| Some(Hyperlink::new(Some(r.text()?), r.text()?.to_string())))?;
        more.chars().for_each(|c| cell.push_zerowidth(c));
        cell.set_underline_color(underline);
        cell.set_hyperlink(link);
        // There may be nothing in it.
        cell.extra.get_or_insert_default();
        Some(())
    })?;
    Some(cell)
}

/// All rows, the oldest first.
fn write_rows(w: &mut Writer, grid: &mut Grid<Cell>) {
    grid.settle_all();
    let mut looks = Looks::default();
    w.number(grid.history_size());
    let mut line = -(grid.history_size() as i32);
    for (packed, used) in grid.packed() {
        match packed.parts() {
            // They need not become cells to be written.
            Some(parts) => write_packed(w, &mut looks, &parts, used),
            None => {
                let mut place = Default::default();
                for i in 0..packed.rows() {
                    let row = <Cell as GridCell>::unpack(packed, &mut place);
                    if i >= packed.rows() - used {
                        write_row(w, &mut looks, &row[..]);
                    }
                }
            }
        }
        line += used as i32;
    }
    for line in line..grid.screen_lines() as i32 {
        write_row(w, &mut looks, &grid[Line(line)][Column(0)..Column(grid.columns())]);
    }
}

fn write_row(w: &mut Writer, looks: &mut Looks, row: &[Cell]) {
    let empty = Cell::default();
    let used = row.iter().rposition(|c| *c != empty).map_or(0, |i| i + 1);
    let mut rest = &row[..used];
    while let Some(first) = rest.first() {
        let n = rest.iter().position(|c| !alike(c, first)).unwrap_or(rest.len());
        w.number(n);
        looks.write(w, first);
        for c in &rest[..n] {
            // Most of them are ASCII.
            w.number(c.c as u32);
        }
        rest = &rest[n..];
    }
    w.byte(0);
}

/// The same for the last `used` rows in a small room.
fn write_packed(w: &mut Writer, looks: &mut Looks, parts: &Parts, used: usize) {
    let cells: Vec<_> = parts.looks.iter().map(|(fg, bg, flags)| Cell { fg: *fg, bg: *bg, flags: *flags, ..Cell::default() }).collect();
    let empty = Cell::default();
    // Their numbers in what is written.
    let mut numbers = vec![None; cells.len()];
    for row in (parts.rows() - used..parts.rows()).map(|i| parts.row(i)) {
        let (mut text, mut left) = (row.text, row.characters);
        let last = row.runs.len().max(1) - 1;
        for (i, (count, look)) in row.runs.iter().enumerate() {
            let letters = left.min(*count);
            // Spaces that look like nothing need not be there.
            let n = if i == last && cells[*look] == empty { letters } else { *count };
            if n == 0 {
                break;
            }
            w.number(n);
            match numbers[*look] {
                Some(known) => w.number(known),
                None => numbers[*look] = Some(looks.write(w, &cells[*look])),
            }
            if row.ascii {
                let (now, rest) = text.split_at(letters);
                w.0.extend_from_slice(now);
                text = rest;
            } else {
                for _ in 0..letters {
                    let (c, length) = character(text);
                    w.number(c as u32);
                    text = &text[length..];
                }
            }
            w.0.resize(w.0.len() + n - letters, b' ');
            left -= letters;
        }
        w.byte(0);
    }
}

fn read_rows(r: &mut Reader, grid: &mut Grid<Cell>, most: usize) -> Option<()> {
    let (columns, lines) = (grid.columns(), grid.screen_lines() as i32);
    let history: usize = r.number()?;
    if history > most {
        return None;
    }
    let mut looks: Vec<Cell> = Vec::new();
    for i in 0..history + lines as usize {
        let line = Line((i as i32 - history as i32).max(0));
        let mut at = 0;
        loop {
            let n: usize = r.number()?;
            if n == 0 {
                break;
            }
            let look: usize = r.number()?;
            if look == looks.len() {
                looks.push(read_look(r)?);
            }
            let look = looks.get(look)?;
            if n > columns - at {
                return None;
            }
            for cell in &mut grid[line][Column(at)..Column(at + n)] {
                *cell = Cell { c: char::from_u32(r.number()?)?, ..look.clone() };
            }
            at += n;
        }
        if i >= history {
            // An empty screen may have a colour.
            grid[line][Column(at)..Column(columns)].fill(Cell::default());
        }
        if i < history {
            grid.scroll_up(&(Line(0)..Line(lines)), 1);
        }
    }
    Some(())
}

fn write_cursor(w: &mut Writer, cursor: &Cursor<Cell>) {
    w.number(cursor.point.line.0 as u32);
    w.number(cursor.point.column.0);
    w.number(cursor.template.c as u32);
    write_look(w, &cursor.template);
    SETS.into_iter().for_each(|i| w.flag(cursor.charsets[i] != StandardCharset::Ascii));
    w.flag(cursor.input_needs_wrap);
}

fn read_cursor(r: &mut Reader, grid: &Grid<Cell>) -> Option<Cursor<Cell>> {
    let point = Point::new(Line(r.number()?), Column(r.number()?));
    if point.line.0 >= grid.screen_lines() as i32 || point.column.0 >= grid.columns() {
        return None;
    }
    let c = char::from_u32(r.number()?)?;
    let mut cursor = Cursor { point, template: Cell { c, ..read_look(r)? }, ..Default::default() };
    for i in SETS {
        cursor.charsets[i] = if r.flag()? { StandardCharset::SpecialCharacterAndLineDrawing } else { StandardCharset::Ascii };
    }
    cursor.input_needs_wrap = r.flag()?;
    Some(cursor)
}

fn write_grid(w: &mut Writer, grid: &mut Grid<Cell>) {
    write_rows(w, grid);
    write_cursor(w, &grid.cursor);
    write_cursor(w, &grid.saved_cursor);
}

fn read_grid(r: &mut Reader, grid: &mut Grid<Cell>, most: usize) -> Option<()> {
    // What scrolls in would have the colour of the cursor.
    grid.cursor = Cursor::default();
    read_rows(r, grid, most)?;
    grid.cursor = read_cursor(r, grid)?;
    grid.saved_cursor = read_cursor(r, grid)?;
    Some(())
}

impl Stream {
    /// Between two sequences, with nothing half done.
    pub fn at_rest(&self) -> bool {
        self.carry.is_empty() && self.string.is_none() && self.picture.is_none() && self.sync.is_none() && self.reader.at_rest()
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Only `at_rest`.
    fn save<T: EventListener>(&self, screen: &Screen<T>, w: &mut Writer) {
        w.maybe(self.last, |w, c| w.number(c as u32));
        // SO may have come inside another sequence: only the terminal knows.
        w.flag(screen.term.active_charset() == CharsetIndex::G1);
        w.flag(self.tell_size);
        w.flag(self.tell_theme);
        w.list(self.titles.iter(), |w, t| w.maybe(t.as_deref(), Writer::text));
        w.maybe(self.title(), Writer::text);
    }

    fn load<T: EventListener>(r: &mut Reader, screen: &mut Screen<T>) -> Option<Self> {
        let mut out = Self::new();
        out.last = r.maybe(|r| char::from_u32(r.number()?))?;
        if r.flag()? {
            screen.term.set_active_charset(CharsetIndex::G1);
        }
        (out.tell_size, out.tell_theme) = (r.flag()?, r.flag()?);
        let title = |r: &mut Reader| r.maybe(|r| r.text().map(String::from));
        out.titles = r.list(title)?;
        out.title = title(r)?;
        for t in &out.titles {
            screen.term.set_title(t.clone());
            screen.term.push_title();
        }
        screen.term.set_title(out.title.clone());
        Some(out)
    }
}

impl<T: EventListener> Screen<T> {
    /// Where the text would stop for a tab. Only alacritty_terminal knows, so
    /// ask it: backwards, from outside the last column.
    fn tab_stops(&mut self) -> Vec<usize> {
        let grid = self.term.grid_mut();
        let (cursor, mut at) = (grid.cursor.clone(), grid.columns());
        let mut stops = Vec::new();
        while at > 0 {
            self.term.grid_mut().cursor.point.column = Column(at);
            self.term.move_backward_tabs(1);
            let next = self.term.grid().cursor.point.column.0;
            if next == at {
                break;
            }
            stops.push(next);
            at = next;
        }
        self.term.grid_mut().cursor = cursor;
        stops
    }

    /// Everything about the terminal, and about what has read its bytes so
    /// far, which must be `at_rest`. Nothing changes that can be seen.
    pub fn save(&mut self, stream: &Stream, w: &mut Writer) {
        self.settle();
        let (selection, mode, other) = (self.term.selection.take(), *self.term.mode(), self.alternate());
        w.number(self.columns());
        w.number(self.screen_lines());
        w.number(self.limit);
        w.number(self.base);
        w.number(self.history);
        w.number(mode.bits());
        self.keyboard.iter().for_each(|k| w.bytes(k));
        let above = other.then(|| {
            let above = self.term.grid().clone();
            self.term.swap_alt();
            // Going back below makes them the same, as it did the first time.
            let grid = self.term.grid_mut();
            grid.saved_cursor = grid.cursor.clone();
            above
        });
        write_grid(w, self.term.grid_mut());
        self.blocks.save(w);
        self.pictures.save(w);
        if let Some(mut above) = above {
            // Back again: that one is made empty, and the cursor goes along.
            self.term.swap_alt();
            write_grid(w, &mut above);
            *self.term.grid_mut() = above;
        } else {
            self.on_the_other(|grid| write_cursor(w, &grid.saved_cursor));
        }
        self.set_keys(mode);
        self.touched.all = true;
        w.maybe(self.under.as_ref().filter(|_| other), |w, (places, resized)| {
            places.save(w);
            w.flag(*resized);
        });
        w.maybe(self.margins, |w, (from, to)| {
            w.number(from as u32);
            w.number(to as u32);
        });
        w.list(self.tab_stops().into_iter(), Writer::number);
        let colors: Vec<_> = (0..COUNT).filter_map(|i| Some((i, self.term.colors()[i]?))).collect();
        w.list(colors.into_iter(), |w, (i, c)| {
            w.number(i);
            w.0.extend([c.r, c.g, c.b]);
        });
        let style = self.term.cursor_style();
        w.maybe((style != self.usual_cursor).then_some(style), |w, s| {
            w.byte(SHAPES.iter().position(|x| *x == s.shape).unwrap_or(0) as u8);
            w.flag(s.blinking);
        });
        stream.save(self, w);
        self.term.selection = selection;
        self.term.grid_mut().settle();
    }

    /// The other screen keeps the place that a program saved there, also
    /// while it is not shown. Its text and its cursor it does not keep.
    fn on_the_other(&mut self, act: impl FnOnce(&mut Grid<Cell>)) {
        let saved = self.term.grid().saved_cursor.clone();
        self.term.swap_alt();
        act(self.term.grid_mut());
        self.term.swap_alt();
        self.term.grid_mut().saved_cursor = saved;
    }

    /// What the program wants to know about the keys, which need not be what
    /// lies on top of the pile.
    fn set_keys(&mut self, mode: TermMode) {
        // The same bits, further up.
        let keys = KeyboardModes::from_bits_truncate((mode.bits() >> 18) as u8);
        Handler::set_keyboard_mode(&mut self.term, keys, KeyboardModesApplyBehavior::Replace);
    }

    fn push_keys(&mut self, other: bool) {
        for k in &self.keyboard[usize::from(other)] {
            self.term.push_keyboard_mode(KeyboardModes::from_bits_truncate(*k));
        }
    }

    /// What `save` has written. `make`: a new terminal with so many columns,
    /// rows and lines of history. None: that is not what it is.
    pub fn load(r: &mut Reader, make: impl FnOnce(usize, usize, usize) -> Self) -> Option<(Self, Stream)> {
        let (columns, rows, limit): (usize, usize, usize) = (r.number()?, r.number()?, r.number()?);
        if !(1..=LARGEST).contains(&columns) || !(1..=LARGEST).contains(&rows) {
            return None;
        }
        let mut screen = make(columns, rows, limit);
        let (base, history, mode) = (r.number()?, r.number()?, TermMode::from_bits_truncate(r.number()?));
        let other = mode.contains(TermMode::ALT_SCREEN);
        screen.keyboard = [r.bytes()?.to_vec(), r.bytes()?.to_vec()];
        screen.push_keys(false);
        read_grid(r, screen.term.grid_mut(), Self::history_for(limit))?;
        screen.blocks = Blocks::load(r)?;
        screen.pictures = Pictures::load(r)?;
        if other {
            screen.term.swap_alt();
            screen.push_keys(true);
        }
        // Modes, margins and tab stops move the cursor.
        let mut above = other.then(|| screen.term.grid().clone());
        if let Some(above) = &mut above {
            read_grid(r, above, 0)?;
        } else {
            let saved = read_cursor(r, screen.term.grid())?;
            screen.on_the_other(|grid| grid.saved_cursor = saved);
        }
        let above = above.unwrap_or_else(|| screen.term.grid().clone());
        screen.under = r.maybe(|r| Some((Places::load(r)?, r.flag()?)))?;
        screen.set_modes(mode);
        screen.margins = r.maybe(|r| Some((r.number()?, r.number()?)))?;
        if let Some((from, to)) = screen.margins {
            // Below the last row there are none that scroll. Said in this way
            // the terminal believes it.
            screen.term.set_scrolling_region(from as usize + 1, Some((to as usize).max(from as usize + 2)));
        }
        screen.term.clear_tabs(TabulationClearMode::All);
        for stop in r.list(Reader::number::<usize>)? {
            screen.term.grid_mut().cursor.point.column = Column(stop.min(columns - 1));
            screen.term.set_horizontal_tabstop();
        }
        for (i, c) in r.list(|r| Some((r.number::<usize>()?, read_rgb(r)?)))? {
            if i < COUNT {
                screen.term.set_color(i, c);
            }
        }
        let style = r.maybe(|r| Some(CursorStyle { shape: *SHAPES.get(usize::from(r.byte()?))?, blinking: r.flag()? }))?;
        if style.is_some() {
            screen.term.set_cursor_style(style);
        }
        let stream = Stream::load(r, &mut screen)?;
        *screen.term.grid_mut() = above;
        (screen.base, screen.history, screen.touched.all) = (base, history, true);
        Some((screen, stream))
    }

    fn set_modes(&mut self, mode: TermMode) {
        for (flag, private) in MODES {
            // Those that take others away are not taken away themselves.
            if mode.contains(flag) {
                self.term.set_private_mode(private.into());
            } else if self.term.mode().contains(flag) {
                self.term.unset_private_mode(private.into());
            }
        }
        for (flag, named) in [(TermMode::INSERT, NamedMode::Insert), (TermMode::LINE_FEED_NEW_LINE, NamedMode::LineFeedNewLine)] {
            if mode.contains(flag) {
                self.term.set_mode(named.into());
            }
        }
        if mode.contains(TermMode::APP_KEYPAD) {
            self.term.set_keypad_application_mode();
        }
        self.set_keys(mode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        chance,
        stream::tests::{LIMIT, anything, feed, screen},
    };
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term, test::TermSize},
    };

    pub fn make(columns: usize, rows: usize, limit: usize) -> Screen<VoidListener> {
        let config = Config { scrolling_history: Screen::<VoidListener>::history_for(limit), kitty_keyboard: true, ..Default::default() };
        Screen::new(Term::new(config, &TermSize::new(columns, rows), VoidListener), limit)
    }

    fn saved(screen: &mut Screen<VoidListener>, stream: &Stream) -> Vec<u8> {
        let mut w = Writer::default();
        screen.save(stream, &mut w);
        w.0
    }

    fn same(a: &[u8], b: &[u8], what: &str) {
        if let Some(i) = (0..a.len().max(b.len())).find(|i| a.get(*i) != b.get(*i)) {
            let near = |x: &[u8]| x[i.saturating_sub(20).min(x.len())..(i + 12).min(x.len())].to_vec();
            panic!("{what}: at {i} of {}:\n{:?}\n{:?}", a.len(), near(a), near(b));
        }
    }

    /// Rows of the history are the same when they have been packed, also
    /// those that somebody has written to since, and they can be written
    /// down without being unpacked.
    #[test]
    fn history_in_a_small_room() {
        chance::rounds(150, |mut dice| {
            let (columns, mut stream) = (2 + dice.roll(40), Stream::new());
            let mut s = make(columns, 1 + dice.roll(8), 1000);
            while s.grid().history_size() < 300 {
                feed(&mut stream, &mut s, &(0..40).flat_map(|_| anything(&mut dice)).collect::<Vec<u8>>());
                // Out of strings, the other screen and the margins.
                feed(&mut stream, &mut s, b"\x18\x1b\\\x1b[?2026l\x1b[?1049l\x1b[r\x1b[99B\r\n\n\n");
                feed(&mut stream, &mut s, &b"\r\n".repeat(dice.roll(20)));
            }
            let grid = s.grid_mut();
            for _ in 0..dice.roll(5) {
                let line = Line(-1 - dice.roll(grid.history_size()) as i32);
                grid[line][Column(dice.roll(columns))].c = 'å';
            }
            let all = |grid: &Grid<Cell>| -> Vec<Vec<Cell>> {
                (-(grid.history_size() as i32)..grid.screen_lines() as i32).map(|l| grid[Line(l)][..].to_vec()).collect()
            };
            let before = all(grid);
            grid.settle_all();
            assert!(grid.packed().map(|(_, used)| used).sum::<usize>() > 100);
            assert!(before == all(grid));

            // The first row of each line, as if nothing was packed.
            let term = &s.term;
            let (top, cursor) = (term.topmost_line().0, term.grid().cursor.point.line.0);
            let wraps = |l: i32| term.grid()[Line(l)][term.last_column()].flags.contains(Flags::WRAPLINE);
            let known = crate::blocks::starts(term);
            assert!(known.into_iter().eq((top..=cursor).rev().filter(|l| *l == top || !wraps(l - 1))));

            let (mut one, mut other, mut looks) = (Writer::default(), Writer::default(), Looks::default());
            write_rows(&mut one, s.grid_mut());
            other.number(s.grid().history_size());
            before.iter().for_each(|row| write_row(&mut other, &mut looks, row));
            same(&one.0, &other.0, "rows");

            // Another width: once with rows that stay packed, once with rows
            // that somebody may have written to.
            let mut slow = s.grid().clone();
            for _ in 0..4 {
                (-(slow.history_size() as i32)..0).for_each(|l| slow[Line(l)][Column(0)].flags |= Flags::empty());
                let (lines, columns) = (1 + dice.roll(10), 2 + dice.roll(60));
                s.grid_mut().resize(true, lines, columns);
                slow.resize(true, lines, columns);
                assert!(all(s.grid_mut()) == all(&mut slow));
                assert_eq!(s.grid().cursor.point, slow.cursor.point);
            }
        });
    }

    /// The other character set, also when it was chosen in the middle of
    /// another sequence.
    #[test]
    fn lines_go_on_as_lines() {
        for (before, after) in [("\x0e", '─'), ("\x1b[\x0e1m", '─'), ("\x1b\x0e7", '─'), ("\x0e\x1b[\x0f1m", 'q'), ("\x0e\x1bc\x1b)0", 'q')] {
            let (mut a, mut one) = (screen(20, 5), Stream::new());
            feed(&mut one, &mut a, format!("\x1b)0{before}").as_bytes());
            let first = saved(&mut a, &one);
            let (mut b, mut other) = Screen::load(&mut Reader(&first), make).unwrap();
            feed(&mut one, &mut a, b"q");
            feed(&mut other, &mut b, b"q");
            let c = |s: &Screen<VoidListener>| s.grid()[Line(0)][Column(0)].c;
            assert_eq!((c(&a), c(&b)), (after, after), "{before:?}");
        }
    }

    /// The same bytes have the same effect on a terminal and on a copy of it.
    #[test]
    fn goes_on_as_if_nothing_had_happened() {
        chance::rounds(400, |mut dice| {
            let (mut a, mut one) = (screen(2 + dice.roll(30), 1 + dice.roll(8)), Stream::new());
            assert_eq!(LIMIT, 50);
            for _ in 0..dice.roll(6) {
                let bytes: Vec<u8> = (0..dice.roll(80)).flat_map(|_| anything(&mut dice)).collect();
                feed(&mut one, &mut a, &bytes);
                if dice.roll(3) == 0 {
                    let size = TermSize::new(2 + dice.roll(30), 1 + dice.roll(8));
                    crate::blocks::resize(&mut a, size);
                }
            }
            // Out of whatever it was in the middle of.
            feed(&mut one, &mut a, b"\x18\x1b\\\x1b[?2026l");
            assert!(one.at_rest());
            let before = (format!("{:?}", a.grid()), *a.mode(), a.first());
            let first = saved(&mut a, &one);
            assert_eq!(before, (format!("{:?}", a.grid()), *a.mode(), a.first()), "saving changed it");
            let (mut b, mut other) = Screen::load(&mut Reader(&first), make).expect("not what was saved");
            let show = |s: &Screen<VoidListener>| (*s.mode(), s.grid().cursor.clone(), s.first(), s.margins);
            assert_eq!(show(&a), show(&b));
            same(&first, &saved(&mut b, &other), "another copy");
            for i in 0..4 {
                // One piece at a time, to see which one it is.
                let mut said = String::new();
                for piece in (0..dice.roll(40)).map(|_| anything(&mut dice)).collect::<Vec<_>>() {
                    assert_eq!(feed(&mut one, &mut a, &piece), feed(&mut other, &mut b, &piece));
                    said += &format!("{:?} ", String::from_utf8_lossy(&piece));
                    if one.at_rest() {
                        same(&saved(&mut a, &one), &saved(&mut b, &other), &format!("{i}: {said}"));
                    }
                }
                let bytes = *b"\x18\x1b\\\x1b[?2026l";
                assert_eq!(feed(&mut one, &mut a, &bytes), feed(&mut other, &mut b, &bytes));
                if dice.roll(3) == 0 {
                    let (columns, rows) = (2 + dice.roll(30), 1 + dice.roll(8));
                    crate::blocks::resize(&mut a, TermSize::new(columns, rows));
                    crate::blocks::resize(&mut b, TermSize::new(columns, rows));
                }
                assert_eq!(show(&a), show(&b), "{i}: {:?}", String::from_utf8_lossy(&bytes));
                same(&saved(&mut a, &one), &saved(&mut b, &other), &format!("{i}: {:?}", String::from_utf8_lossy(&bytes)));
            }
        });
    }

    /// Whatever is in the bytes, nothing falls over.
    #[test]
    fn broken_ones() {
        let (mut a, mut one) = (screen(20, 5), Stream::new());
        feed(&mut one, &mut a, "hej\r\n\x1b[31;58:5:3må\x1b]8;;http://a.b\x1b\\日本\x1b]133;A\x07\x1b[?1049h\x1b[>5uq".as_bytes());
        let good = saved(&mut a, &one);
        assert!(Screen::load(&mut Reader(&good), make).is_some());
        for n in 0..good.len() {
            assert!(Screen::load(&mut Reader(&good[..n]), make).is_none());
        }
        chance::rounds(3000, |mut dice| {
            let mut bad = good.clone();
            for _ in 0..1 + dice.roll(3) {
                let at = 2 + dice.roll(bad.len() - 2);
                bad[at] = dice.roll(256) as u8;
            }
            Screen::load(&mut Reader(&bad), |c, r, _| make(c.min(500), r.min(500), LIMIT));
        });
    }
}
