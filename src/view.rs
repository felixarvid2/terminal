//! Drawing a terminal's grid, and finding things in it: links and words.

use std::{cell::RefCell, ops::RangeInclusive, rc::Rc, sync::LazyLock, time::Instant};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{
        Term, TermDamage, TermMode,
        cell::{Cell, Flags},
        color::Colors,
        search::Match,
    },
    vte::ansi::{Color, CursorShape, NamedColor},
};
use regex::Regex;

use crate::{
    agent::answer::shown,
    gfx::{self, Grid, Rect, Scene, Sprite},
    pictures::{self, Holder, Shown},
    stream::Screen,
    text::{BOLD, ITALIC, Text, WIDE},
    theme::{self, Rgba, Theme},
};

/// What a grid looks like just now, besides its text.
#[derive(Default)]
pub struct Look {
    pub focused: bool,
    /// Not in the dark half of a blink.
    pub cursor_on: bool,
    pub matches: Vec<Match>,
    pub current: Option<Match>,
    pub link: Option<Match>,
    /// The cursor of the copy mode, which is shown instead of the program's.
    pub marker: Option<Point>,
}

/// Something that lies on top of a cell: a line, or what is left of a glyph.
#[derive(Clone, PartialEq)]
enum Extra {
    /// Over so many cells from a column on.
    Line { column: usize, count: usize, flags: Flags, color: Rgba, fg: Rgba },
    Glyph { column: usize, sprite: Sprite, x: f32, y: f32, color: Rgba },
}

/// Why columns look different than their cells say.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    Match,
    Current,
    Selected,
    Link,
    Cursor,
}

/// A terminal as it was last drawn. Only rows that have changed are made anew.
pub struct View {
    grid: Rc<RefCell<Grid>>,
    extras: Vec<Vec<Extra>>,
    /// The cells of each row that show pictures.
    holders: Vec<Vec<Holder>>,
    pictures: Vec<Shown>,
    /// When a picture that moves is to change.
    pub next_frame: Option<Instant>,
    /// The columns of each row that are marked, in the order they are drawn.
    marks: Vec<Vec<(Mark, usize, usize)>>,
    cursor: Option<CursorShape>,
    /// Its row, its column, and whether it is two cells wide.
    cursor_at: Option<(usize, usize, bool)>,
    cursor_color: Rgba,
    /// The glyphs' generation and the size.
    made_for: (u64, usize, usize),
    /// The number of the line in the first row.
    top: u64,
    /// Room to make a row in.
    row: Vec<gfx::Cell>,
}

impl View {
    pub fn new() -> Self {
        Self {
            grid: Rc::default(), extras: Vec::new(), holders: Vec::new(), pictures: Vec::new(), next_frame: None, marks: Vec::new(), cursor: None, cursor_at: None, cursor_color: theme::now().title,
            made_for: (u64::MAX, 0, 0), top: 0, row: Vec::new(),
        }
    }

    /// Looks at the terminal, and at its rows that are not as they were.
    pub fn update<T: EventListener>(&mut self, screen: &mut Screen<T>, text: &mut Text, theme: &Theme, look: &Look) {
        let (columns, rows) = (screen.columns(), screen.screen_lines());
        let made_for = (text.generation, columns, rows);
        let anew = self.made_for != made_for;
        if screen.held && !anew {
            // The program is in the middle of a picture: the last one stays.
            return;
        }
        if anew {
            self.made_for = made_for;
            self.grid.borrow_mut().resize(columns, rows);
            self.extras = vec![Vec::new(); rows];
            self.holders = vec![Vec::new(); rows];
            self.marks = vec![Vec::new(); rows];
            self.row = vec![gfx::Cell::default(); columns];
        }
        let mut damaged = vec![anew; rows];
        let top = screen.id(Line(-(screen.grid().display_offset() as i32)));
        let moved = top as i64 - std::mem::replace(&mut self.top, top) as i64;
        let touched = std::mem::take(&mut screen.touched);
        let row = |line: u64| line.saturating_sub(top).min(rows as u64) as usize;
        if touched.all {
            match screen.term.damage() {
                TermDamage::Full => damaged.fill(true),
                TermDamage::Partial(lines) => lines.for_each(|l| damaged[l.line] = true),
            }
            // alacritty_terminal says nothing of the end of the row above a
            // wide character that something is written over.
            if let Some((from, to)) = touched.lines {
                damaged[row(from)..row(to + 1)].fill(true);
            }
        } else if moved.unsigned_abs() >= rows as u64 {
            damaged.fill(true);
        } else {
            // Most rows are as they were, only somewhere else.
            let new = moved.unsigned_abs() as usize;
            if moved > 0 {
                self.extras.rotate_left(new);
                self.holders.rotate_left(new);
                self.marks.rotate_left(new);
                damaged[rows - new..].fill(true);
            } else {
                self.extras.rotate_right(new);
                self.holders.rotate_right(new);
                self.marks.rotate_right(new);
                damaged[..new].fill(true);
            }
            self.grid.borrow_mut().scroll(moved);
            if let Some((from, to)) = touched.lines {
                damaged[row(from)..row(to + 1)].fill(true);
            }
        }
        screen.term.reset_damage();

        let term = &screen.term;
        let (offset, colors) = (term.grid().display_offset() as i32, term.colors());
        let selection = term.selection.as_ref().and_then(|s| s.to_range(term));
        let shape = match term.cursor_style().shape {
            _ if look.marker.is_some() => Some(if look.focused { CursorShape::Block } else { CursorShape::HollowBlock }),
            CursorShape::Hidden => None,
            _ if !term.mode().contains(TermMode::SHOW_CURSOR) => None,
            _ if !look.focused => Some(CursorShape::HollowBlock),
            _ if !look.cursor_on => None,
            shape => Some(shape),
        };
        let mut at = look.marker.unwrap_or(term.grid().cursor.point);
        if term.grid()[at].flags.contains(Flags::WIDE_CHAR_SPACER) && at.column > 0 {
            at.column -= 1;
        }
        let wide = term.grid()[at].flags.contains(Flags::WIDE_CHAR);
        let cursor_row = usize::try_from(at.line.0 + offset).ok().filter(|r| *r < rows);
        self.cursor_color = theme.index(NamedColor::Cursor as usize, colors);
        self.cursor = shape;
        self.cursor_at = cursor_row.map(|row| (row, at.column.0, wide));

        // Which columns of a line lie between two points.
        let last = columns - 1;
        let between = |line: Line, from: Point, to: Point| {
            (from.line <= line && line <= to.line)
                .then(|| (if from.line == line { from.column.0 } else { 0 }, if to.line == line { to.column.0 } else { last }))
        };
        let mut matches = &look.matches[..];
        let mut marks = Vec::new();
        #[allow(clippy::needless_range_loop)]
        for row in 0..rows {
            let line = Line(row as i32 - offset);
            marks.clear();
            while matches.first().is_some_and(|m| m.end().line < line) {
                matches = &matches[1..];
            }
            for m in matches.iter().take_while(|m| m.start().line <= line) {
                marks.extend(between(line, *m.start(), *m.end()).map(|(a, b)| (Mark::Match, a, b)));
            }
            marks.extend(look.current.as_ref().and_then(|m| between(line, *m.start(), *m.end())).map(|(a, b)| (Mark::Current, a, b)));
            if let Some(s) = selection {
                let part = if s.is_block { (s.start.line..=s.end.line).contains(&line).then_some((s.start.column.0, s.end.column.0)) } else { between(line, s.start, s.end) };
                marks.extend(part.map(|(a, b)| (Mark::Selected, a, b)));
            }
            marks.extend(look.link.as_ref().and_then(|m| between(line, *m.start(), *m.end())).map(|(a, b)| (Mark::Link, a, b)));
            if shape == Some(CursorShape::Block) && cursor_row == Some(row) {
                marks.push((Mark::Cursor, at.column.0, at.column.0 + usize::from(wide)));
            }
            if marks != self.marks[row] {
                self.marks[row].clone_from(&marks);
                damaged[row] = true;
            }
            if damaged[row] {
                self.make_row(row, &term.grid()[line][..], colors, text, theme);
            }
        }
        let seen = self.holders.iter().flatten();
        self.next_frame = screen.pictures.play(screen.alternate(), top, rows, seen, Instant::now());
        let holders = self.holders.iter().enumerate().flat_map(|(row, all)| all.iter().map(move |h| (row, h)));
        self.pictures = screen.pictures.shown(screen.alternate(), top, rows, holders);
        // Rows of the history that somebody has read since the last time.
        screen.grid_mut().settle();
    }

    fn make_row(&mut self, row: usize, cells: &[Cell], colors: &Colors, text: &mut Text, theme: &Theme) {
        let (mut extras, mut holders) = (Vec::new(), Vec::new());
        let marks = &self.marks[row][..];
        let slot = self.grid.borrow().slot(row) as u16;
        for (column, (c, out)) in cells.iter().zip(&mut self.row).enumerate() {
            let flags = c.flags;
            let mut fg = theme.color(c.fg, colors);
            let mut bg = theme.color(c.bg, colors);
            let mut solid = bg != theme.background;
            let mut linked = false;
            if flags.intersects(Flags::DIM | Flags::INVERSE | Flags::HIDDEN) {
                if flags.contains(Flags::DIM) {
                    fg = theme.dim(fg);
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                    solid = true;
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg;
                }
            }
            for (mark, from, to) in marks {
                if !(*from..=*to).contains(&column) {
                    continue;
                }
                match mark {
                    Mark::Match => (fg, bg, solid) = (theme::now().found_text, theme::now().found, true),
                    Mark::Current => (fg, bg, solid) = (theme::now().found_text, theme::now().found_current, true),
                    Mark::Selected => (bg, solid) = (theme.selection, true),
                    Mark::Link => linked = true,
                    Mark::Cursor => (fg, bg, solid) = (theme.background, self.cursor_color, true),
                }
            }
            // Not lines and blocks: they may be meant to be hard to see.
            if theme.contrast > 1.0 && !matches!(c.c, '\u{2500}'..='\u{259f}' | '\u{e000}'..='\u{f8ff}') && !flags.contains(Flags::HIDDEN) {
                fg = theme.readable(fg, if solid { bg } else { theme.background });
            }
            let at = [column as u16, slot];
            let bg = if solid { bg.0 } else { [0; 4] };
            *out = gfx::Cell { at, bg, fg: fg.0, ..Default::default() };
            if c.extra.is_none() && !linked && matches!(c.c, ' ' | '\t' | '\0') && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                continue;
            }
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            if c.c == pictures::HOLDER {
                hold(&mut holders, column, c);
                continue;
            }
            let wide = flags.contains(Flags::WIDE_CHAR);
            if !matches!(c.c, ' ' | '\t' | '\0') {
                let style = style(flags) | if wide { WIDE } else { 0 };
                let glyph = text.cell_glyph(c.c, c.zerowidth().unwrap_or(&[]), style);
                (out.uv, out.offset, out.kind) = (glyph.uv, glyph.offset, glyph.kind);
                extras.extend(glyph.more.iter().map(|&(sprite, x, y)| Extra::Glyph { column, sprite, x, y, color: fg }));
            }
            let hyperlink = c.extra.is_some() && c.hyperlink().is_some();
            if linked || hyperlink || flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                let color = c.underline_color().map_or(fg, |u| theme.color(u, colors));
                let mut flags = flags & (Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
                if linked {
                    flags.insert(Flags::UNDERLINE);
                } else if hyperlink && !flags.intersects(Flags::ALL_UNDERLINES) {
                    flags.insert(Flags::DOTTED_UNDERLINE);
                }
                let more = if wide { 2 } else { 1 };
                match extras.last_mut() {
                    // One long line rather than many short ones.
                    Some(Extra::Line { column: from, count, flags: f, color: c, fg: g }) if (*f, *c, *g) == (flags, color, fg) && *from + *count == column => *count += more,
                    _ => extras.push(Extra::Line { column, count: more, flags, color, fg }),
                }
            }
        }
        if text.ligatures {
            ligatures(cells, marks, text, &mut self.row, &mut extras);
        }
        let mut grid = self.grid.borrow_mut();
        grid.set(row, &self.row);
        // `Live` is compared as a whole: nothing to tell about these.
        self.extras[row] = extras;
        self.holders[row] = holders;
    }

    /// The terminal with its upper left corner at x, y.
    pub fn draw(&self, scene: &mut Scene, cell: &crate::text::Cell, x: f32, y: f32) {
        scene.grid(&self.grid, x, y, (cell.w, cell.h));
        for p in &self.pictures {
            let [px, py, w, h] = p.at;
            // On whole pixels, like the text.
            let r = Rect::new(x + px * cell.w, y + py * cell.h, w * cell.w, h * cell.h);
            let (left, top) = (r.x.round(), r.y.round());
            scene.picture(p, Rect::new(left, top, r.right().round() - left, r.bottom().round() - top));
        }
        let place = |column: usize, row: usize| (x + column as f32 * cell.w, y + row as f32 * cell.h);
        for (row, extras) in self.extras.iter().enumerate() {
            for extra in extras {
                match extra {
                    Extra::Line { column, count, flags, color, fg } => {
                        let (cx, cy) = place(*column, row);
                        underline(scene, cell, cx, cy, *count, *flags, *color, *fg);
                    }
                    Extra::Glyph { column, sprite, x, y, color } => {
                        let (cx, cy) = place(*column, row);
                        scene.sprite(sprite, cx + x, cy + y, *color);
                    }
                }
            }
        }
        let (Some(shape), Some(r)) = (self.cursor, self.cursor_at(cell, x, y)) else { return };
        let thick = cell.line.max((cell.w / 6.0).round());
        match shape {
            CursorShape::Beam => scene.rect(Rect { w: thick, ..r }, self.cursor_color),
            CursorShape::Underline => scene.rect(Rect { y: r.bottom() - thick, h: thick, ..r }, self.cursor_color),
            CursorShape::HollowBlock => scene.bordered(r, 0.0, self.cursor_color.alpha(0.0), self.cursor_color, cell.line),
            _ => {}
        }
    }

    /// Where the cursor is, whether it shows or not.
    pub fn cursor_at(&self, cell: &crate::text::Cell, x: f32, y: f32) -> Option<Rect> {
        let (row, column, wide) = self.cursor_at?;
        let w = if wide { 2.0 * cell.w } else { cell.w };
        Some(Rect::new(x + column as f32 * cell.w, y + row as f32 * cell.h, w, cell.h))
    }
}

fn style(flags: Flags) -> u8 {
    let bold = if flags.contains(Flags::BOLD) { BOLD } else { 0 };
    bold | if flags.contains(Flags::ITALIC) { ITALIC } else { 0 }
}

/// Puts one sign in the place of several, where the font has it.
fn ligatures(cells: &[Cell], marks: &[(Mark, usize, usize)], text: &mut Text, row: &mut [gfx::Cell], extras: &mut Vec<Extra>) {
    let mut from = 0;
    while from < cells.len() {
        let to = join(cells, from, marks).max(from + 1);
        if to > from + 1 && !cells[from].flags.contains(Flags::HIDDEN) {
            let run: String = cells[from..to].iter().map(|c| c.c).collect();
            if let Some(glyphs) = text.ligature(&run, style(cells[from].flags)) {
                for out in &mut row[from..to] {
                    *out = gfx::Cell { at: out.at, bg: out.bg, fg: out.fg, ..Default::default() };
                }
                extras.extend(glyphs.iter().map(|&(at, (sprite, x, y))| {
                    let column = from + at;
                    Extra::Glyph { column, sprite, x, y, color: Rgba(row[column].fg) }
                }));
            }
        }
        from = to;
    }
}

/// Up to where the characters from a column on may be one sign (=>, !=): they
/// look the same, and neither the cursor nor a selection ends among them.
fn join(cells: &[Cell], from: usize, marks: &[(Mark, usize, usize)]) -> usize {
    let first = &cells[from];
    let same = |(i, c): &(usize, &Cell)| {
        matches!(c.c, '!'..='/' | ':'..='@' | '['..='`' | '{'..='~')
            && (c.fg, c.bg, c.flags & !Flags::WRAPLINE) == (first.fg, first.bg, first.flags & !Flags::WRAPLINE)
            && c.extra.is_none()
            && (*i == from || !marks.iter().any(|(_, a, b)| a == i || b + 1 == *i))
    };
    cells.iter().enumerate().skip(from).take(32).take_while(same).last().map_or(from, |(i, _)| i + 1)
}

/// A cell where a program wants a part of a picture.
fn hold(holders: &mut Vec<Holder>, column: usize, c: &Cell) {
    let number = |c: Color| match c {
        Color::Indexed(n) => n.into(),
        Color::Spec(rgb) => u32::from(rgb.r) << 16 | u32::from(rgb.g) << 8 | u32::from(rgb.b),
        Color::Named(_) => 0,
    };
    let colors = (number(c.fg), c.underline_color().map_or(0, number));
    let new = Holder::read(column, colors, c.zerowidth().unwrap_or(&[]), holders.last());
    match holders.last_mut() {
        Some(last) if last.joins(&new) => last.count += 1,
        _ => holders.push(new),
    }
}

#[allow(clippy::too_many_arguments)]
fn underline(scene: &mut Scene, cell: &crate::text::Cell, x: f32, y: f32, count: usize, flags: Flags, color: Rgba, fg: Rgba) {
    let (line, w) = (cell.line, count as f32 * cell.w);
    let at = y + cell.underline;
    if flags.contains(Flags::UNDERCURL) {
        // Room for the wave: up into the cell when the line lies low.
        let h = (cell.h / 6.0).round().max(4.0 * line).min(cell.h);
        scene.wave(Rect::new(x, (at + line - h / 2.0).min(y + cell.h - h), w, h), line, cell.w, color);
    } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
        let second = (at + 2.0 * line).min(y + cell.h - line);
        scene.rect(Rect::new(x, second - 2.0 * line, w, line), color);
        scene.rect(Rect::new(x, second, w, line), color);
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        // On even places in the window, so that the cells join up.
        let step = 2.0 * line;
        let mut dot = (x / step).ceil() * step;
        while dot < x + w {
            scene.rect(Rect::new(dot, at, line, line), color);
            dot += step;
        }
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        let part = (cell.w / 4.0).round().max(1.0);
        for x in (0..count).map(|i| x + i as f32 * cell.w) {
            scene.rect(Rect::new(x, at, part, line), color);
            scene.rect(Rect::new(x + cell.w - part, at, part, line), color);
        }
    } else if flags.contains(Flags::UNDERLINE) {
        scene.rect(Rect::new(x, at, w, line), color);
    }
    if flags.contains(Flags::STRIKEOUT) {
        scene.rect(Rect::new(x, y + cell.strikeout, w, line), fg);
    }
}

static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:https?://|mailto:)[^\s<>"'`{}|\\^\x00-\x1f\x7f-\x9f]+"#).unwrap());

/// An address that may be opened: nothing but web pages and mail, whatever a
/// program says a link leads to.
fn allowed(uri: &str) -> bool {
    LINK.find(uri).is_some_and(|m| m.range() == (0..uri.len()))
}

/// An address as it is shown before it is opened. Characters that hide or turn
/// the text are numbers, and letters in the name of a computer that may look
/// like others are written as the network has them (xn--…), as browsers do.
pub fn address(uri: &str) -> String {
    let start = uri.find("://").map(|i| i + 3).or_else(|| uri.find(':').map(|i| i + 1)).unwrap_or(0);
    let end = uri[start..].find(['/', '?', '#']).map_or(uri.len(), |i| start + i);
    let host = uri[start..end].rfind('@').map_or(start, |i| start + i + 1);
    let plain = |c: char| c.is_ascii() || matches!(c, 'à'..='ö' | 'ø'..='ÿ' | 'À'..='Ö' | 'Ø'..='Þ' | 'ß');
    let name = |label: &str| if label.chars().all(plain) { label.to_string() } else { format!("xn--{}", punycode(&label.to_lowercase())) };
    let names = uri[host..end].split('.').map(name).collect::<Vec<_>>().join(".");
    shown(&format!("{}{names}{}", &uri[..host], &uri[end..]))
}

/// RFC 3492, for a name of at most a few hundred characters.
fn punycode(label: &str) -> String {
    let mut out: String = label.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (128_u32, 0_u32, 72_u32, basic);
    let total = label.chars().count() as u32;
    while done < total {
        let next = label.chars().map(u32::from).filter(|c| *c >= n).min().unwrap_or(n);
        delta = delta.saturating_add((next - n).saturating_mul(done + 1));
        n = next;
        for c in label.chars().map(u32::from) {
            if c < n {
                delta = delta.saturating_add(1);
            }
            if c != n {
                continue;
            }
            let (mut q, mut k) = (delta, 36_u32);
            loop {
                let t = k.saturating_sub(bias).clamp(1, 26);
                let digit = if q < t { q } else { t + (q - t) % (36 - t) };
                out.push(char::from(if digit < 26 { b'a' + digit as u8 } else { b'0' + (digit - 26) as u8 }));
                if q < t {
                    break;
                }
                q = (q - t) / (36 - t);
                k += 36;
            }
            let mut d = if done == basic { delta / 700 } else { delta / 2 };
            d += d / (done + 1);
            let mut k = 0;
            while d > 455 {
                d /= 35;
                k += 36;
            }
            bias = k + 36 * d / (d + 38);
            (delta, done) = (0, done + 1);
        }
        delta = delta.saturating_add(1);
        n += 1;
    }
    out
}

/// The link at a place: one the program marked (OSC 8), or an address in the text.
pub fn link_at<T>(term: &Term<T>, point: Point) -> Option<(String, Match)> {
    let grid = term.grid();
    if let Some(link) = grid[point].hyperlink() {
        let same = |p: Point| grid[p].hyperlink().as_ref() == Some(&link);
        let (mut from, mut to) = (point, point);
        while from.column > 0 && same(Point::new(from.line, from.column - 1)) {
            from.column -= 1;
        }
        while to.column < grid.last_column() && same(Point::new(to.line, to.column + 1)) {
            to.column += 1;
        }
        return allowed(link.uri()).then(|| (link.uri().to_string(), from..=to));
    }
    // The whole line, over the places where it was wrapped: at most 20 rows
    // each way.
    let wraps = |line: Line| grid[line][grid.last_column()].flags.contains(Flags::WRAPLINE);
    let (mut first, mut last) = (point.line, point.line);
    while first > grid.topmost_line() && point.line - first < 20 && wraps(first - 1) {
        first -= 1;
    }
    while last < grid.bottommost_line() && last - point.line < 20 && wraps(last) {
        last += 1;
    }
    let (mut text, mut points) = (String::new(), Vec::new());
    for line in first.0..=last.0 {
        for column in 0..grid.columns() {
            let p = Point::new(Line(line), Column(column));
            let c = grid[p].c;
            text.push(c);
            points.extend(std::iter::repeat_n(p, c.len_utf8()));
        }
    }
    links(&text).find_map(|m| {
        let range: RangeInclusive<Point> = points[m.start]..=points[m.end - 1];
        range.contains(&point).then(|| (text[m].to_string(), range))
    })
}

/// Where there are links in a text.
pub fn links(text: &str) -> impl Iterator<Item = std::ops::Range<usize>> {
    LINK.find_iter(text).map(|m| m.start()..m.start() + without_punctuation(m.as_str()).len())
}

/// What stands around an address in a sentence is not a part of it.
fn without_punctuation(mut uri: &str) -> &str {
    loop {
        let unbalanced = |open: char, close: char| uri.ends_with(close) && uri.matches(close).count() > uri.matches(open).count();
        if uri.ends_with(['.', ',', ';', ':', '!', '?', '*']) || unbalanced('(', ')') || unbalanced('[', ']') {
            uri = &uri[..uri.len() - 1];
        } else {
            return uri;
        }
    }
}

/// What the window shows.
pub fn screen_text<T: EventListener>(term: &Term<T>) -> String {
    let first = Line(-(term.grid().display_offset() as i32));
    let text = term.bounds_to_string(Point::new(first, Column(0)), Point::new(first + term.screen_lines() - 1, term.last_column()));
    text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{config, session::Size};
    use alacritty_terminal::{event::VoidListener, grid::Scroll, term::Config, vte::ansi::Processor};

    pub fn term(cols: usize, text: &str) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &Size { cols, rows: 5 }, VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut t, text.as_bytes());
        t
    }

    #[test]
    fn addresses_say_where_they_go() {
        for same in ["https://x.se/a?b=c@d", "https://bob@x.se/", "https://räksmörgås.se/å", "mailto:bob@x.se", "http://[::1]:80/"] {
            assert_eq!(address(same), same);
        }
        assert_eq!(address("https://\u{430}pple.com/"), "https://xn--pple-43d.com/");
        assert_eq!(address("https://google.com@\u{430}pple.com:80?x"), "https://google.com@xn--pple-43d.com:80?x");
        assert_eq!(address("mailto:bob@\u{430}pple.com"), "mailto:bob@xn--pple-43d.com");
        assert_eq!(address("https://a.b/\u{202e}gnp.exe"), "https://a.b/<U+202E>gnp.exe");
        // From RFC 3492.
        assert_eq!(punycode("他们为什么不说中文"), "ihqwcrb4cv8a8dqg056pqjye");
        assert_eq!(punycode("bücher"), "bcher-kva");
    }

    fn link(t: &Term<VoidListener>, line: i32, column: usize) -> Option<String> {
        link_at(t, Point::new(Line(line), Column(column))).map(|(uri, _)| uri)
    }

    fn drawn(screen: &mut crate::stream::Screen<VoidListener>) -> View {
        let font = config::Config::default().font;
        let mut text = Text::new(crate::text::Fonts::new(&font), &font, 1.0);
        let mut view = View::new();
        view.update(screen, &mut text, &Theme::new(&Default::default()), &Look { focused: true, cursor_on: true, ..Default::default() });
        view
    }

    #[test]
    fn characters_that_may_be_one() {
        let t = term(20, "a => b \x1b[31m!\x1b[32m= ==");
        let row = &t.grid()[Line(0)][..];
        let to = |from, marks: &[_]| join(row, from, marks);
        assert_eq!((to(0, &[]), to(2, &[])), (0, 4));
        // Not over two colours.
        assert_eq!((to(7, &[]), to(8, &[])), (8, 9));
        // Not under the cursor, nor where a selection ends.
        assert_eq!((to(2, &[(Mark::Cursor, 3, 3)]), to(2, &[(Mark::Selected, 0, 2)]), to(2, &[(Mark::Selected, 0, 9)])), (3, 3, 4));

        // The terminal's own font has none of them.
        let font = config::Font { ligatures: true, ..config::Config::default().font };
        let mut text = Text::new(crate::text::Fonts::new(&font), &font, 1.0);
        assert!(text.ligature("=>", 0).is_none());
        // Fira Code does, where it is installed (tests/window.py has it).
        let font = config::Font { family: "Fira Code".into(), ..font };
        let mut text = Text::new(crate::text::Fonts::new(&font), &font, 1.0);
        if let Some(glyphs) = text.ligature("=>", 0) {
            assert!(!glyphs.is_empty() && glyphs.iter().all(|(at, _)| *at < 2));
            assert!(text.ligature(",a", 0).is_none());
        }
    }

    #[test]
    fn half_a_character_under_the_cursor() {
        use crate::stream::{Stream, tests::{feed, screen}};
        let (mut s, mut stream) = (screen(40, 5), Stream::new());
        feed(&mut stream, &mut s, "日\r\x1b[P".as_bytes());
        assert_eq!(drawn(&mut s).cursor_at, Some((0, 0, false)));
        feed(&mut stream, &mut s, "\r\n日\x1b[D".as_bytes());
        assert_eq!(drawn(&mut s).cursor_at, Some((1, 0, true)));
    }

    #[test]
    fn scrolled_up_while_some_lines_scroll() {
        use crate::stream::{Stream, tests::{feed, screen}};
        let (mut s, mut stream) = (screen(10, 8), Stream::new());
        feed(&mut stream, &mut s, &b"x\r\n".repeat(20));
        s.scroll_display(Scroll::Delta(3));
        feed(&mut stream, &mut s, &b"\x1b[5;1H\x1b[M".repeat(200));
        assert!(s.grid().display_offset() <= s.history_size());
        drawn(&mut s);
        feed(&mut stream, &mut s, &[&b"\x1b[3;6r\x1b[6;1H"[..], &b"\n".repeat(200)].concat());
        assert!(s.grid().display_offset() <= s.history_size());
        drawn(&mut s);
    }

    /// Making only what has changed gives the same picture as making it all.
    #[test]
    fn nothing_is_missed() {
        use crate::stream::{Stream, tests::{anything, feed, screen}};
        let theme = Theme::new(&Default::default());
        let font = config::Config::default().font;
        let mut text = Text::new(crate::text::Fonts::new(&font), &font, 1.0);
        crate::chance::rounds(150, |mut dice| {
            let (mut screen, mut stream) = (screen(2 + dice.roll(30), 1 + dice.roll(12)), Stream::new());
            let mut view = View::new();
            let mut last = Vec::new();
            // Every other time the history is about to be shortened.
            feed(&mut stream, &mut screen, &b"a\r\n".repeat(if dice.roll(2) == 0 { 700 + dice.roll(80) } else { 0 }));
            for turn in 0..60 {
                let mut bytes = Vec::new();
                for _ in 0..dice.roll(8) {
                    bytes.extend(if dice.roll(3) == 0 { b"ab\x1b[32mc\r\nd".to_vec() } else { anything(&mut dice) });
                }
                feed(&mut stream, &mut screen, &bytes);
                match dice.roll(12) {
                    0 => screen.scroll_display(Scroll::Delta(dice.roll(9) as i32 - 3)),
                    1 => screen.scroll_display(Scroll::Bottom),
                    2 => screen.resize_to(Size { cols: 2 + dice.roll(30), rows: 1 + dice.roll(12) }),
                    3 => screen.clear(dice.roll(2) == 0),
                    _ => {}
                }
                let look = Look { focused: dice.roll(4) > 0, cursor_on: true, ..Default::default() };
                view.update(&mut screen, &mut text, &theme, &look);
                let mut fresh = View::new();
                fresh.update(&mut screen, &mut text, &theme, &look);
                let at = format!("turn {turn}, {} after {}", bytes.escape_ascii(), last.escape_ascii());
                assert!(view.grid.borrow().shown() == fresh.grid.borrow().shown(), "{at}");
                assert!(view.extras == fresh.extras && view.marks == fresh.marks && view.cursor_at == fresh.cursor_at, "{at}");
                last = bytes;
            }
        });
    }

    #[test]
    fn links() {
        let t = term(20, "å (se https://example.com/en/lång_(väg)).\r\nhttps");
        assert_eq!(link(&t, 0, 8).as_deref(), Some("https://example.com/en/lång_(väg)"));
        assert_eq!(link(&t, 1, 2).as_deref(), Some("https://example.com/en/lång_(väg)"));
        assert_eq!(link(&t, 0, 3), None);
        assert_eq!(link(&t, 3, 0), None);
        // OSC 8, with an address that is not for browsers.
        let t = term(40, "\x1b]8;;https://a.se/x\x07text\x1b]8;;\x07 \x1b]8;;file:///etc/passwd\x07fil\x1b]8;;\x07");
        assert_eq!(link(&t, 0, 1).as_deref(), Some("https://a.se/x"));
        assert_eq!(link(&t, 0, 6), None);
    }

    #[test]
    fn the_text_on_the_screen() {
        assert_eq!(screen_text(&term(20, "$ make\r\nfel  \r\n")), "$ make\nfel");
    }
}
