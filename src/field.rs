//! A text field: the question to the agent, and the words to search for.

use cosmic_text::{Action as Do, Attrs, Buffer, BufferLine, Cursor, Edit, Editor, Family, FontSystem, Metrics, Motion, Selection, Shaping, Wrap};
use winit::{
    event::KeyEvent,
    keyboard::{Key, ModifiersState, NamedKey},
};

use crate::{
    clipboard::Clipboard,
    gfx::Rect,
    text::{Span, Text, UI},
    theme,
    ui::Ui,
};

pub struct Field {
    editor: Editor<'static>,
    lines: bool,
    /// How far it is scrolled, and how far it can be.
    scroll: (f32, f32),
    most: f32,
    /// The cursor has moved: it is to be seen.
    follow: bool,
    /// What an input method is about to write.
    pub preedit: String,
    /// How many fonts were open when it was last fitted.
    fonts: usize,
}

#[derive(Debug, PartialEq)]
pub enum Did {
    Edited,
    Moved,
    Nothing,
}

impl Field {
    pub fn new(lines: bool) -> Self {
        let mut buffer = Buffer::new_empty(Metrics::new(15.0, 20.0));
        buffer.set_wrap(if lines { Wrap::WordOrGlyph } else { Wrap::None });
        buffer.set_text("", &Attrs::new().family(Family::Name(UI)), Shaping::Advanced, None);
        Self { editor: Editor::new(buffer), lines, scroll: (0.0, 0.0), most: 0.0, follow: true, preedit: String::new(), fonts: 0 }
    }

    pub fn text(&self) -> String {
        self.editor.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
    }

    /// The lines, and where in them the marking begins and the cursor is:
    /// which line, and how many bytes into it.
    pub fn for_reader(&self) -> (Vec<String>, [(usize, usize); 2]) {
        let place = |c: Cursor| (c.line, c.index);
        let cursor = self.editor.cursor();
        let anchor = match self.editor.selection() {
            Selection::None => cursor,
            Selection::Normal(c) | Selection::Line(c) | Selection::Word(c) => c,
        };
        let lines: Vec<_> = self.editor.with_buffer(|b| b.lines.iter().map(|l| l.text().to_string()).collect());
        (if lines.is_empty() { vec![String::new()] } else { lines }, [place(anchor), place(cursor)])
    }

    pub fn is_empty(&self) -> bool {
        self.editor.with_buffer(|b| b.lines.iter().all(|l| l.text().is_empty()) && b.lines.len() < 2)
    }

    pub fn set(&mut self, text: &str) {
        let attrs = Attrs::new().family(Family::Name(UI));
        self.editor.with_buffer_mut(|b| b.set_text(text, &attrs, Shaping::Advanced, None));
        self.editor.set_selection(Selection::None);
        self.editor.set_cursor(Cursor::new(0, 0));
        self.follow = true;
    }

    pub fn unmark(&mut self) {
        self.editor.set_selection(Selection::None);
    }

    /// Whether there was anything to scroll.
    pub fn scroll_by(&mut self, pixels: f32) -> bool {
        self.follow = false;
        self.scroll.1 = (self.scroll.1 - pixels).clamp(0.0, self.most);
        self.most > 0.0
    }

    pub fn select_all(&mut self) {
        let end = self.editor.with_buffer(|b| Cursor::new(b.lines.len().max(1) - 1, b.lines.last().map_or(0, |l| l.text().len())));
        self.editor.set_selection(Selection::Normal(Cursor::new(0, 0)));
        self.editor.set_cursor(end);
    }

    pub fn insert(&mut self, text: &str) {
        let text: String = text
            .replace("\r\n", "\n")
            .chars()
            .map(|c| if c == '\n' && !self.lines || c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        self.editor.delete_selection();
        self.editor.insert_string(&text, None);
        self.follow = true;
    }

    /// Enter and Escape are for the owner.
    pub fn key(&mut self, fonts: &mut FontSystem, event: &KeyEvent, mods: ModifiersState, clipboard: &mut Clipboard) -> Did {
        let (ctrl, shift) = (mods.control_key(), mods.shift_key());
        self.follow = true;
        let mut motion = |m: Motion| {
            match (shift, self.editor.selection()) {
                (true, Selection::None) => self.editor.set_selection(Selection::Normal(self.editor.cursor())),
                (false, _) => self.editor.set_selection(Selection::None),
                _ => {}
            }
            self.editor.action(fonts, Do::Motion(m));
            Did::Moved
        };
        match &event.logical_key {
            Key::Named(NamedKey::ArrowLeft) => return motion(if ctrl { Motion::LeftWord } else { Motion::Left }),
            Key::Named(NamedKey::ArrowRight) => return motion(if ctrl { Motion::RightWord } else { Motion::Right }),
            Key::Named(NamedKey::ArrowUp) => return motion(Motion::Up),
            Key::Named(NamedKey::ArrowDown) => return motion(Motion::Down),
            Key::Named(NamedKey::Home) => return motion(if ctrl { Motion::BufferStart } else { Motion::Home }),
            Key::Named(NamedKey::End) => return motion(if ctrl { Motion::BufferEnd } else { Motion::End }),
            Key::Named(key @ (NamedKey::Backspace | NamedKey::Delete)) => {
                if !self.editor.delete_selection() {
                    let back = *key == NamedKey::Backspace;
                    if ctrl {
                        let from = self.editor.cursor();
                        self.editor.action(fonts, Do::Motion(if back { Motion::LeftWord } else { Motion::RightWord }));
                        self.editor.set_selection(Selection::Normal(from));
                        self.editor.delete_selection();
                    } else {
                        self.editor.action(fonts, if back { Do::Backspace } else { Do::Delete });
                    }
                }
                return Did::Edited;
            }
            Key::Character(c) if ctrl && !mods.alt_key() => match c.to_lowercase().as_str() {
                "a" => {
                    self.select_all();
                    return Did::Moved;
                }
                "c" | "x" => {
                    let Some(text) = self.editor.copy_selection() else { return Did::Nothing };
                    clipboard.copy(text);
                    return if c.eq_ignore_ascii_case("x") && self.editor.delete_selection() { Did::Edited } else { Did::Nothing };
                }
                "v" => {
                    let Some(text) = clipboard.paste() else { return Did::Nothing };
                    self.insert(&text);
                    return Did::Edited;
                }
                _ => return Did::Nothing,
            },
            _ => {}
        }
        match &event.text {
            Some(t) if !mods.super_key() && !t.is_empty() && !t.chars().any(char::is_control) => {
                self.insert(t);
                Did::Edited
            }
            _ => Did::Nothing,
        }
    }

    /// The width in, the height out, in pixels.
    pub fn fit(&mut self, text: &mut Text, size: f32, width: f32) -> f32 {
        let fonts = text.open(&self.text());
        if std::mem::replace(&mut self.fonts, fonts) != fonts {
            self.editor.with_buffer_mut(|b| b.lines.iter_mut().for_each(BufferLine::reset_shaping));
        }
        let line = (size * 1.35).round();
        let lines = self.lines;
        self.editor.with_buffer_mut(|b| {
            b.set_metrics(Metrics::new(size, line));
            b.set_size(lines.then_some(width.max(1.0)), None);
        });
        self.editor.shape_as_needed(&mut text.fonts, false);
        self.editor.with_buffer(|b| b.layout_runs().map(|r| r.line_top + r.line_height).fold(line, f32::max))
    }

    /// Draws in a rectangle that is wide enough by fit(). Where the cursor is.
    pub fn draw(&mut self, ui: &mut Ui, r: Rect, focused: bool, cursor_on: bool, hint: &str) -> Rect {
        let line = self.editor.with_buffer(|b| b.metrics().line_height);
        let size = self.editor.with_buffer(|b| b.metrics().font_size);
        let cursor = self.editor.cursor();
        let (cx, cy) = self.editor.with_buffer(|b| {
            b.layout_runs()
                .filter(|run| run.line_i == cursor.line)
                .filter_map(|run| Some((run.cursor_position(&cursor)?, run.line_top)))
                .last()
                .unwrap_or((0.0, 0.0))
        });
        // Whatever does not fit is scrolled so that the cursor is seen.
        let height = self.editor.with_buffer(|b| b.layout_runs().map(|r| r.line_top + r.line_height).fold(line, f32::max));
        self.most = (height - r.h).max(0.0);
        let mut dy = self.scroll.1;
        if self.follow {
            dy = dy.min(cy).max(cy + line - r.h);
        }
        self.scroll = ((cx + ui.s(2.0) - r.w).max(0.0).round(), dy.clamp(0.0, self.most).round());
        let (x, y) = ((r.x - self.scroll.0).round(), (r.y - self.scroll.1).round());
        ui.scene.push_clip(r);
        if self.is_empty() && self.preedit.is_empty() {
            let x = r.x + ui.s(3.0);
            ui.label(Rect::new(x, r.y, r.w, line), 0.0, size / ui.scale, Span::new(hint, theme::now().dim.alpha(0.8)));
        }
        let marked = self.editor.selection_bounds().filter(|_| focused);
        self.editor.with_buffer(|b| ui.text.draw_buffer(ui.scene, b, x, y, theme::now().text, marked));
        let mut at = Rect::new(x + cx, y + cy, ui.s(1.5).max(1.0), line);
        if focused && !self.preedit.is_empty() {
            let w = ui.width(size / ui.scale, Span::new(&self.preedit, theme::now().text));
            let p = Rect::new(at.x, at.y, w, line);
            ui.scene.rect(p, theme::now().surface_high);
            ui.label(Rect::new(p.x, p.y, p.w + 2.0, p.h), 0.0, size / ui.scale, Span::new(&self.preedit, theme::now().text));
            at.x += w;
        }
        if focused && cursor_on {
            ui.scene.rect(at.round(), theme::now().text);
        }
        ui.scene.pop_clip();
        at
    }

    /// The mouse, relative to the field's upper left corner.
    pub fn press(&mut self, fonts: &mut FontSystem, x: f32, y: f32, clicks: u8) {
        self.follow = true;
        let (x, y) = ((x + self.scroll.0) as i32, (y + self.scroll.1) as i32);
        self.editor.action(fonts, match clicks {
            1 => Do::Click { x, y },
            2 => Do::DoubleClick { x, y },
            _ => Do::TripleClick { x, y },
        });
    }

    pub fn drag(&mut self, fonts: &mut FontSystem, x: f32, y: f32) {
        self.follow = true;
        self.editor.action(fonts, Do::Drag { x: (x + self.scroll.0) as i32, y: (y + self.scroll.1) as i32 });
    }

    pub fn marked(&self) -> Option<String> {
        self.editor.copy_selection().filter(|t| !t.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_line_stays_one_line() {
        let mut f = Field::new(false);
        f.insert("a\nb\tc\x1b");
        assert_eq!(f.text(), "a b c");
        f.select_all();
        f.insert("ny");
        assert_eq!(f.text(), "ny");
        let mut f = Field::new(true);
        assert!(f.is_empty());
        f.insert("a\r\nb");
        assert_eq!(f.text(), "a\nb");
        f.set("");
        assert!(f.is_empty());
    }
}
