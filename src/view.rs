//! Drawing a terminal's grid, and finding things in it: links and words.

use std::{ops::RangeInclusive, sync::LazyLock};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::{Column, Direction, Line, Point},
    term::{
        Term,
        cell::{Cell, Flags},
        search::{Match, RegexIter, RegexSearch},
    },
    vte::ansi::CursorShape,
};
use regex::Regex;

use crate::{
    gfx::{Rect, Scene},
    text::Text,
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
}

struct Paint {
    fg: Rgba,
    /// None: the terminal's own background shows.
    bg: Option<Rgba>,
}

/// The grid with its upper left corner at x, y. Returns where the cursor is.
pub fn draw<T: EventListener>(scene: &mut Scene, text: &mut Text, term: &Term<T>, theme: &Theme, x: f32, y: f32, look: &Look) -> Option<Rect> {
    let content = term.renderable_content();
    let (offset, selection, colors) = (content.display_offset as i32, content.selection, content.colors);
    let cell = text.cell;
    let place = |p: Point| (x + p.column.0 as f32 * cell.w, y + (p.line.0 + offset) as f32 * cell.h);

    let cursor = content.cursor;
    let shape = match cursor.shape {
        CursorShape::Hidden => None,
        _ if !look.focused => Some(CursorShape::HollowBlock),
        _ if !look.cursor_on => None,
        shape => Some(shape),
    };
    let cursor_color = theme.index(alacritty_terminal::vte::ansi::NamedColor::Cursor as usize, colors);

    let paint = |c: &Cell, p: Point| {
        let mut fg = theme.color(c.fg, colors);
        let mut bg = theme.color(c.bg, colors);
        if c.flags.contains(Flags::DIM) {
            fg = theme.dim(fg);
        }
        let mut solid = bg != theme.background;
        if c.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            solid = true;
        }
        if c.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        if selection.is_some_and(|s| s.contains(p)) {
            (bg, solid) = (theme.selection, true);
        } else if look.current.as_ref().is_some_and(|m| m.contains(&p)) {
            (fg, bg, solid) = (theme::CRUST, theme::PEACH, true);
        } else if look.matches.iter().any(|m| m.contains(&p)) {
            (fg, bg, solid) = (theme::CRUST, theme::YELLOW, true);
        }
        if shape == Some(CursorShape::Block) && p == cursor.point {
            (fg, bg, solid) = (theme.background, cursor_color, true);
        }
        Paint { fg, bg: solid.then_some(bg) }
    };

    // All backgrounds first: a glyph may reach into its neighbour's cell.
    let mut run: Option<(Rect, Rgba)> = None;
    for c in term.grid().display_iter() {
        let (cx, cy) = place(c.point);
        let bg = paint(c.cell, c.point).bg;
        match (&mut run, bg) {
            (Some((r, color)), Some(bg)) if *color == bg && r.y == cy && r.right() == cx => r.w += cell.w,
            (_, bg) => {
                if let Some((r, color)) = run.take() {
                    scene.rect(r, color);
                }
                run = bg.map(|bg| (Rect::new(cx, cy, cell.w, cell.h), bg));
            }
        }
    }
    if let Some((r, color)) = run {
        scene.rect(r, color);
    }

    for c in term.grid().display_iter() {
        let flags = c.flags;
        if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            continue;
        }
        let linked = look.link.as_ref().is_some_and(|m| m.contains(&c.point));
        let lined = linked || c.hyperlink().is_some() || flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
        if matches!(c.c, ' ' | '\t' | '\0') && !lined {
            continue;
        }
        let (cx, cy) = place(c.point);
        let fg = paint(c.cell, c.point).fg;
        let wide = flags.contains(Flags::WIDE_CHAR);
        if !matches!(c.c, ' ' | '\t' | '\0') {
            text.draw_cell(scene, cx, cy, c.c, c.zerowidth().unwrap_or(&[]), flags.contains(Flags::BOLD), flags.contains(Flags::ITALIC), wide, fg);
        }
        if lined {
            let color = c.underline_color().map_or(fg, |u| theme.color(u, colors));
            let w = if wide { 2.0 * cell.w } else { cell.w };
            let mut flags = flags;
            if linked {
                flags.insert(Flags::UNDERLINE);
            } else if c.hyperlink().is_some() && !flags.intersects(Flags::ALL_UNDERLINES) {
                flags.insert(Flags::DOTTED_UNDERLINE);
            }
            underline(scene, &cell, cx, cy, w, flags, color, fg);
        }
    }

    let (cx, cy) = place(cursor.point);
    let w = if term.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR) { 2.0 * cell.w } else { cell.w };
    let r = Rect::new(cx, cy, w, cell.h);
    let thick = cell.line.max((cell.w / 6.0).round());
    match shape {
        Some(CursorShape::Beam) => scene.rect(Rect { w: thick, ..r }, cursor_color),
        Some(CursorShape::Underline) => scene.rect(Rect { y: r.bottom() - thick, h: thick, ..r }, cursor_color),
        Some(CursorShape::HollowBlock) => scene.bordered(r, 0.0, cursor_color.alpha(0.0), cursor_color, cell.line),
        _ => {}
    }
    Some(r)
}

#[allow(clippy::too_many_arguments)]
fn underline(scene: &mut Scene, cell: &crate::text::Cell, x: f32, y: f32, w: f32, flags: Flags, color: Rgba, fg: Rgba) {
    let line = cell.line;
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
        scene.rect(Rect::new(x, at, part, line), color);
        scene.rect(Rect::new(x + w - part, at, part, line), color);
    } else if flags.contains(Flags::UNDERLINE) {
        scene.rect(Rect::new(x, at, w, line), color);
    }
    if flags.contains(Flags::STRIKEOUT) {
        scene.rect(Rect::new(x, y + cell.strikeout, w, line), fg);
    }
}

fn first_visible<T>(term: &Term<T>) -> Line {
    Line(-(term.grid().display_offset() as i32))
}

/// The hits that can be seen.
pub fn visible_matches<T>(term: &Term<T>, search: &mut RegexSearch) -> Vec<Match> {
    // Including lines that begin above the window, but no more than a few:
    // one line can be the whole history.
    let first = first_visible(term);
    let start = term.line_search_left(Point::new(first, Column(0))).max(Point::new(first - 100, Column(0)));
    let start = start.max(Point::new(term.topmost_line(), Column(0)));
    let end = Point::new(first + term.screen_lines() - 1, term.last_column());
    RegexIter::new(start, end, Direction::Right, term, search)
        .take_while(|m| *m.start() <= end)
        .filter(|m| m.end().line >= first)
        .take(2000)
        .collect()
}

/// The next hit, older (up) or newer, from the current one or from the bottom
/// of what is seen. Around the ends.
pub fn next_match<T>(term: &Term<T>, search: &mut RegexSearch, current: Option<&Match>, older: bool) -> Option<Match> {
    use alacritty_terminal::index::Boundary;
    let bottom = Point::new(first_visible(term) + term.screen_lines() - 1, term.last_column());
    let (origin, direction, side) = match (current, older) {
        (None, _) => (bottom, Direction::Left, Direction::Right),
        (Some(m), true) => (m.start().sub(term, Boundary::None, 1), Direction::Left, Direction::Right),
        (Some(m), false) => (m.end().add(term, Boundary::None, 1), Direction::Right, Direction::Left),
    };
    term.search_next(search, origin, direction, side, None)
}

static LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?:https?://|mailto:)[^\s<>"'`{}|\\^\x00-\x1f\x7f-\x9f]+"#).unwrap());

/// An address that may be opened: nothing but web pages and mail, whatever a
/// program says a link leads to.
fn allowed(uri: &str) -> bool {
    LINK.find(uri).is_some_and(|m| m.range() == (0..uri.len()))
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
    LINK.find_iter(&text).find_map(|m| {
        let uri = without_punctuation(m.as_str());
        let range: RangeInclusive<Point> = points[m.start()]..=points[m.start() + uri.len() - 1];
        range.contains(&point).then(|| (uri.to_string(), range))
    })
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
    let first = first_visible(term);
    let text = term.bounds_to_string(Point::new(first, Column(0)), Point::new(first + term.screen_lines() - 1, term.last_column()));
    text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim_matches('\n').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Size;
    use alacritty_terminal::{event::VoidListener, term::Config, vte::ansi::Processor};

    fn term(cols: usize, text: &str) -> Term<VoidListener> {
        let mut t = Term::new(Config::default(), &Size { cols, rows: 5 }, VoidListener);
        Processor::<alacritty_terminal::vte::ansi::StdSyncHandler>::new().advance(&mut t, text.as_bytes());
        t
    }

    fn link(t: &Term<VoidListener>, line: i32, column: usize) -> Option<String> {
        link_at(t, Point::new(Line(line), Column(column))).map(|(uri, _)| uri)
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
    fn searching() {
        let t = term(20, "ett\r\ntvå\r\nEtt\r\nfyra\r\nfem\r\nsex\r\nett");
        let mut s = RegexSearch::new("ett").unwrap();
        // Two have scrolled out of sight.
        assert_eq!(visible_matches(&t, &mut s).len(), 2);
        let last = next_match(&t, &mut s, None, true).unwrap();
        assert_eq!(last.start().line, Line(4));
        let older = next_match(&t, &mut s, Some(&last), true).unwrap();
        assert_eq!(older.start().line, Line(0));
        let oldest = next_match(&t, &mut s, Some(&older), true).unwrap();
        assert_eq!(oldest.start().line, Line(-2));
        assert_eq!(next_match(&t, &mut s, Some(&oldest), false), Some(older));
        assert_eq!(next_match(&t, &mut s, Some(&oldest), true), Some(last));
    }

    #[test]
    fn the_text_on_the_screen() {
        assert_eq!(screen_text(&term(20, "$ make\r\nfel  \r\n")), "$ make\nfel");
    }
}
