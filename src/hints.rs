//! Links, paths, hashes and addresses on the screen, each with a letter or
//! two: type them to open it or to copy it.

use std::{ops::RangeInclusive, sync::LazyLock};

use alacritty_terminal::{
    grid::Dimensions,
    index::{Column, Line, Point},
    term::{Term, cell::Flags},
};
use regex::Regex;
use winit::keyboard::{Key, NamedKey};

use crate::{
    app::{App, Focus},
    gfx::Rect,
    text::Span,
    theme,
    ui::{Action, SMALL, Ui},
    view,
    words::tr,
};

const LETTERS: &[u8; 26] = b"asdfghjklqwertyuiopzxcvbnm";

/// Besides links: UUIDs, hashes, IP addresses, and paths (with a line number,
/// as compilers write them).
static WORTH_IT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
        r"|\b(?:sha256:)?[0-9a-f]{7,64}\b",
        r"|\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?:/[0-9]{1,2}|:[0-9]{1,5})?\b",
        r"|(?:~|\.{1,2})?/[\w.@%+~-]+(?:/[\w.@%+~-]+)*/?(?::[0-9]+)*",
        r"|\b[\w.@%+~-]+(?:/[\w.@%+~-]+)+/?(?::[0-9]+)*",
        r"|\b[\w-]+\.[A-Za-z]\w{0,7}:[0-9]+(?::[0-9]+)?",
    ))
    .unwrap()
});

#[derive(Debug, PartialEq)]
pub struct Hint {
    label: String,
    text: String,
    place: RangeInclusive<Point>,
    link: bool,
}

pub struct Hints {
    all: Vec<Hint>,
    typed: String,
}

/// Everything worth choosing on the screen, from the bottom up.
fn find<T>(term: &Term<T>) -> Vec<Hint> {
    let grid = term.grid();
    let first = Line(-(grid.display_offset() as i32));
    let last = first + term.screen_lines() - 1;
    let mut found: Vec<Hint> = Vec::new();
    let mut line = first;
    while line <= last {
        // A whole line, over the rows that it was wrapped to.
        let (mut text, mut points) = (String::new(), Vec::new());
        loop {
            for column in (0..grid.columns()).map(Column) {
                let cell = &grid[line][column];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    text.push(if cell.c == '\t' { ' ' } else { cell.c });
                    points.extend(std::iter::repeat_n(Point::new(line, column), cell.c.len_utf8()));
                }
            }
            let wraps = grid[line][grid.last_column()].flags.contains(Flags::WRAPLINE);
            line += 1;
            if !wraps || line > last {
                break;
            }
        }
        let mut taken = 0..0;
        let links = view::links(&text).map(|m| (m, true));
        let others = WORTH_IT.find_iter(&text).map(|m| (m.range(), false));
        let mut all: Vec<_> = links.chain(others).collect();
        all.sort_by_key(|(r, link)| (r.start, !link));
        for (r, link) in all {
            // A number is no hash.
            let piece = text[r.clone()].trim_end_matches(['.', ':']);
            let number = !link && piece.len() < 20 && piece.bytes().all(|b| b.is_ascii_digit());
            if r.start < taken.end || number || piece.len() < 3 {
                continue;
            }
            taken = r.clone();
            found.push(Hint { label: String::new(), text: piece.into(), place: points[r.start]..=points[r.start + piece.len() - 1], link });
        }
    }
    found.reverse();
    // The same text has the same letters everywhere.
    let mut texts: Vec<String> = Vec::new();
    for h in &found {
        if !texts.contains(&h.text) {
            texts.push(h.text.clone());
        }
    }
    let n = LETTERS.len();
    texts.truncate(n * n);
    let label = |i: usize| -> String {
        let letters = if texts.len() <= n { vec![i] } else { vec![i / n, i % n] };
        letters.into_iter().map(|l| LETTERS[l] as char).collect()
    };
    found.retain_mut(|h| {
        let i = texts.iter().position(|t| *t == h.text);
        h.label = i.map(label).unwrap_or_default();
        i.is_some()
    });
    found
}

impl App {
    pub fn open_hints(&mut self) {
        let Some(pane) = self.pane() else { return };
        let all = find(&pane.session.term.lock());
        if all.is_empty() {
            return self.say(tr("Här finns inga länkar, sökvägar eller hashar.", "There are no links, paths or hashes here."));
        }
        self.focus(Focus::Terminal);
        self.toast = None;
        self.hints = Some(Hints { all, typed: String::new() });
    }

    pub fn hint_key(&mut self, key: &Key) {
        let Some(h) = &mut self.hints else { return };
        match key {
            Key::Named(NamedKey::Backspace) => drop(h.typed.pop()),
            Key::Named(NamedKey::Shift | NamedKey::CapsLock) => return,
            Key::Character(c) => {
                h.typed += &c.to_lowercase();
                let left = h.all.iter().filter(|x| x.label.starts_with(&h.typed)).count();
                let chosen = h.all.iter().find(|x| x.label == h.typed).map(|x| (x.text.clone(), x.link));
                if left == 0 {
                    h.typed.clear();
                }
                if let Some((text, link)) = chosen {
                    self.hints = None;
                    // A capital letter: onto the command line.
                    if c.chars().any(char::is_uppercase) {
                        self.type_text(&text);
                    } else {
                        self.act(if link { Action::OpenLink(text) } else { Action::CopyText(text) });
                    }
                }
            }
            _ => self.hints = None,
        }
        self.redraw();
    }

    pub fn draw_hints(&self, ui: &mut Ui) {
        let (Some(h), Some(pane)) = (&self.hints, self.pane()) else { return };
        let r = self.place_of(pane.id);
        let (x, y) = self.origin(r);
        let cell = self.shape.cell;
        let term = pane.session.term.lock();
        let (offset, columns) = (term.grid().display_offset() as i32, term.columns());
        drop(term);
        ui.scene.push_clip(r);
        let at = |p: Point| (x + p.column.0 as f32 * cell.w, y + (p.line.0 + offset) as f32 * cell.h);
        let line = ui.s(2.0);
        for hint in h.all.iter().filter(|x| x.label.starts_with(&h.typed)) {
            let (from, to) = (*hint.place.start(), *hint.place.end());
            for row in from.line.0..=to.line.0 {
                let a = if row == from.line.0 { from.column.0 } else { 0 };
                let b = if row == to.line.0 { to.column.0 } else { columns - 1 };
                let (cx, cy) = at(Point::new(Line(row), Column(a)));
                let w = (b + 1 - a) as f32 * cell.w;
                ui.scene.rect(Rect::new(cx, cy, w, cell.h), theme::now().blue.alpha(0.18));
                ui.scene.rect(Rect::new(cx, cy + cell.h - line, w, line), theme::now().blue);
            }
        }
        for hint in h.all.iter().filter(|x| x.label.starts_with(&h.typed)) {
            let (cx, cy) = at(*hint.place.start());
            let left = &hint.label[h.typed.len()..];
            let span = Span::new(left, theme::now().found_text).mono().weight(700);
            let w = ui.width(SMALL, span.clone()) + ui.s(8.0);
            let bounds = Rect::new(cx, cy, w, cell.h).round();
            let radius = ui.s(4.0);
            ui.scene.rounded(bounds, radius, theme::now().found);
            ui.label(bounds, 0.5, SMALL, span);
        }
        ui.scene.pop_clip();
        let help = tr("Bokstaven öppnar en länk och kopierar annat. Stor bokstav: till kommandoraden. Esc: avbryt.",
                      "The letter opens a link and copies the rest. Capital letter: to the command line. Esc: cancel.");
        let span = Span::new(help, theme::now().title);
        let w = (ui.width(SMALL, span.clone()) + ui.s(26.0)).min(r.w - ui.s(16.0));
        let bounds = Rect::new(r.x + (r.w - w) / 2.0, r.bottom() - ui.s(44.0), w, ui.s(32.0)).round();
        ui.popup(bounds);
        ui.label(bounds.inset(ui.s(12.0), 0.0), 0.5, SMALL, span);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::tests::term;

    fn texts(text: &str) -> Vec<String> {
        find(&term(60, text)).into_iter().map(|h| h.text).collect()
    }

    #[test]
    fn what_is_found() {
        let found = texts("commit 1a2b3c4d5e6f from https://a.se/x/y.html.\r\n --> src/main.rs:12:5: fel i /etc/fstab, 192.168.1.1:80\r\n12345678 och 1.5 a/b main.c:7");
        assert_eq!(found, ["main.c:7", "a/b", "192.168.1.1:80", "/etc/fstab", "src/main.rs:12:5", "https://a.se/x/y.html", "1a2b3c4d5e6f"]);
        assert!(texts("inget här, 42").is_empty());
    }

    #[test]
    fn letters() {
        let all = find(&term(60, "/a/b /c/d /a/b"));
        assert_eq!(all.iter().map(|h| h.label.as_str()).collect::<Vec<_>>(), ["a", "s", "a"]);
        assert_eq!(*all[1].place.start(), Point::new(Line(0), Column(5)));
        // Over two rows.
        let all = find(&term(10, "xx /usr/share/doc"));
        assert_eq!((all[0].text.as_str(), all[0].place.end().line), ("/usr/share/doc", Line(1)));
    }
}
