//! What can be done with the commands in a terminal once it is known where
//! each one begins and ends (blocks.rs), and telling the user that they are
//! done.

use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    time::{Duration, Instant},
};

use alacritty_terminal::{
    event::EventListener,
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{TermMode, cell::Flags},
};
use winit::window::UserAttentionType;

use crate::{
    agent::question::{self, Finished},
    app::{APP_ID, App},
    blocks,
    shell::Launch,
    stream::Screen,
    words::{sv, tr},
};

/// At most one notification in this time: a program may ask for thousands.
const QUIET: Duration = Duration::from_secs(1);

impl App {
    /// To the command before the first line that is seen, or after it.
    pub fn step_command(&mut self, older: bool) {
        let Some(pane) = self.pane() else { return };
        let mut screen = pane.session.term.lock();
        let top = screen.id(Line(-(screen.grid().display_offset() as i32)));
        match screen.blocks.prompt(top, older) {
            Some(line) => show(&mut screen, line),
            None if older && screen.blocks.last().is_none() => {
                drop(screen);
                return self.no_commands();
            }
            None => screen.scroll_display(if older { Scroll::Top } else { Scroll::Bottom }),
        }
        drop(screen);
        self.refresh();
    }

    fn no_commands(&mut self) {
        self.say(tr("Skalet har inte berättat var kommandona är (bara bash, zsh och fish gör det).",
                    "The shell has not told where the commands are (only bash, zsh and fish do)."));
    }

    pub fn go_to_line(&mut self, line: u64) {
        if let Some(pane) = self.pane() {
            show(&mut pane.session.term.lock(), line);
        }
        self.refresh();
    }

    /// What the last command printed, or the one that has this line.
    pub fn copy_output(&mut self, line: Option<u64>) {
        let Some(pane) = self.pane() else { return };
        let screen = pane.session.term.lock();
        let block = match line {
            Some(l) => screen.blocks.at(l),
            None => screen.blocks.finished(),
        };
        let found = block.map(|b| (typed(&screen, b), blocks::output(&screen, b)));
        drop(screen);
        match found {
            None => self.no_commands(),
            Some((_, None)) => self.say(tr("Kommandot skrev inget.", "The command printed nothing.")),
            Some((command, Some(text))) => {
                self.clipboard.iter_mut().for_each(|c| c.copy(text.clone()));
                let command = question::first_line(&command.unwrap_or_default(), 50);
                self.say(if sv() { format!("Kopierat: utskriften från {command}") } else { format!("Copied: the output of {command}") });
            }
        }
    }

    pub fn select_output(&mut self, line: u64) {
        if let Some(pane) = self.pane() {
            let mut screen = pane.session.term.lock();
            let range = screen.blocks.at(line).and_then(|b| blocks::range(&screen, b));
            if let Some((from, to)) = range {
                let mut s = Selection::new(SelectionType::Simple, from, Side::Left);
                s.update(to, Side::Right);
                screen.selection = Some(s);
                let text = screen.selection_to_string();
                drop(screen);
                if let (Some(text), Some(c)) = (text, &mut self.clipboard) {
                    c.mark(text);
                }
            }
        }
        self.redraw();
    }

    /// All of the text in the user's pager, in a tab of its own.
    pub fn open_history(&mut self) {
        let Some(pane) = self.pane() else { return };
        let screen = pane.session.term.lock();
        let text = screen.bounds_to_string(Point::new(screen.topmost_line(), Column(0)), Point::new(screen.bottommost_line(), screen.last_column()));
        drop(screen);
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into);
        let path = dir.join(format!("ai-terminal-{}-{}.txt", std::process::id(), self.started.elapsed().as_nanos()));
        // For nobody else to read.
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .and_then(|mut f| f.write_all(text.trim_end().as_bytes()));
        if let Err(e) = written {
            return self.say(format!("{}: {e}", path.display()));
        }
        // The file is gone as soon as it is open.
        let script = r#"exec 3<"$1"; rm -f -- "$1"
            if [ -n "$PAGER" ]; then exec $PAGER <&3; fi
            command -v less >/dev/null 2>&1 && exec less +G <&3
            exec more <&3"#;
        let argv = ["sh", "-c", script, "sh", &path.to_string_lossy()].map(String::from);
        let name = tr("Historik", "History").to_string();
        self.open_tab(Launch::command(&argv), None, Some(name));
    }

    /// Everything but the command line.
    pub fn clear(&mut self) {
        let Some(pane) = self.pane() else { return };
        let at_prompt = pane.at_prompt();
        pane.session.term.lock().clear(at_prompt);
        if at_prompt {
            // The shell writes its prompt anew.
            pane.session.write(&b"\x0c"[..]);
        }
        self.redraw();
    }

    /// Alt and a click on the command line moves the cursor there.
    pub fn clicked_in_prompt(&mut self) {
        let Some(pane) = self.pane().filter(|p| self.mods.alt_key() && p.at_prompt()) else { return };
        let screen = pane.session.term.lock();
        let to = match &screen.selection {
            Some(s) if s.is_empty() => self.mouse.map(|(x, y)| self.point_at(pane, &screen, x, y)),
            _ => None,
        };
        let steps = to.and_then(|to| steps(&screen, to));
        let app = screen.mode().contains(TermMode::APP_CURSOR);
        drop(screen);
        if let Some(n) = steps.filter(|n| *n != 0) {
            let key = format!("\x1b{}{}", if app { 'O' } else { '[' }, if n > 0 { 'C' } else { 'D' });
            pane.session.write(key.repeat(n.unsigned_abs() as usize).into_bytes());
        }
    }

    // ---- Telling

    pub fn notify_finished(&mut self, f: &Finished, took: Duration) {
        let name = f.title();
        let title = match (f.failed(), sv()) {
            (false, true) => format!("Klart: {name}"),
            (false, false) => format!("Done: {name}"),
            (true, true) => format!("Misslyckades: {name}"),
            (true, false) => format!("Failed: {name}"),
        };
        let took = how_long(took);
        let mut body = if sv() { format!("Det tog {took}.") } else { format!("It took {took}.") };
        if let Some(status) = f.status.filter(|s| *s != 0) {
            body += &if sv() { format!(" Kod {status}.") } else { format!(" Status {status}.") };
        }
        self.notify(&title, &body);
    }

    /// Through the desktop's notifications.
    pub fn notify(&mut self, title: &str, body: &str) {
        self.win.iter().for_each(|w| w.window.request_user_attention(Some(UserAttentionType::Informational)));
        if self.notified.is_some_and(|t| t.elapsed() < QUIET) {
            return;
        }
        self.notified = Some(Instant::now());
        let clean = |text: &str| -> String {
            // The body may be read as markup.
            let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
            text.chars().filter(|c| !c.is_control()).take(300).collect()
        };
        let mut cmd = std::process::Command::new("notify-send");
        cmd.arg(format!("--app-name={}", tr("Terminal", "Terminal"))).arg(format!("--icon={APP_ID}"));
        let title: String = title.chars().filter(|c| !c.is_control()).take(100).collect();
        cmd.arg("--").arg(title).arg(clean(body));
        // Without it the window's own way of asking for attention will do.
        self.launch(cmd, false);
    }
}

/// The line at the top of the window, or as near as it gets.
fn show<T: EventListener>(screen: &mut Screen<T>, line: u64) {
    if let Some(at) = screen.line(line) {
        let delta = -at.0 - screen.grid().display_offset() as i32;
        screen.scroll_display(Scroll::Delta(delta));
    }
}

/// The command line of a block.
pub fn typed<T: EventListener>(screen: &Screen<T>, block: &blocks::Block) -> Option<String> {
    let (line, column) = block.input?;
    let (from, to) = (screen.line(line)?, screen.line(block.output?)?);
    let last = screen.last_column();
    (to > from).then(|| screen.bounds_to_string(Point::new(from, Column(column).min(last)), Point::new(to - 1, last)).trim().to_string())
}

/// How many characters the cursor is from a place on the command line. Less
/// than 0: to the left.
fn steps<T: EventListener>(screen: &Screen<T>, to: Point) -> Option<i32> {
    let block = screen.blocks.last().filter(|b| b.output.is_none())?;
    let (line, column) = block.input?;
    let start = Point::new(screen.line(line)?, Column(column).min(screen.last_column()));
    let grid = screen.grid();
    let from = grid.cursor.point;
    let (a, b) = if to < from { (to.max(start), from) } else { (from, to) };
    if to.line < start.line || to.line > screen.bottommost_line() {
        return None;
    }
    // The same line, though it may be wrapped.
    let wraps = |l: Line| grid[l][grid.last_column()].flags.contains(Flags::WRAPLINE);
    if (a.line.0..b.line.0).any(|l| !wraps(Line(l))) {
        return None;
    }
    let mut count = 0;
    let mut p = a;
    // Not past the end of what has been typed.
    let mut typed = 0;
    while p < b {
        let cell = &grid[p];
        if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            count += 1;
            if cell.c != ' ' {
                typed = count;
            }
        }
        p = if p.column < grid.last_column() { Point::new(p.line, p.column + 1) } else { Point::new(p.line + 1, Column(0)) };
    }
    if to >= from {
        // On the last letter's far side at most.
        let on_text = b.line <= screen.bottommost_line() && grid[b].c != ' ';
        return Some(if on_text { count } else { typed });
    }
    Some(-count)
}

/// "3,2 s", "4 min 10 s".
pub fn how_long(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..10 => {
            let text = format!("{:.1} s", d.as_secs_f32());
            if sv() { text.replace('.', ",") } else { text }
        }
        10..60 => format!("{s} s"),
        60..3600 => format!("{} min {} s", s / 60, s % 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, Term},
    };

    use super::*;
    use crate::{marks::Mark, session::Size, stream::{Piece, Stream}};

    /// A shell that has written this, with its marks.
    fn shell(cols: usize, rows: usize, text: &str) -> Screen<VoidListener> {
        let config = Config { scrolling_history: Screen::<VoidListener>::history_for(100), ..Default::default() };
        let mut screen = Screen::new(Term::new(config, &Size { cols, rows }, VoidListener), 100);
        Stream::new().feed(&mut screen, text.as_bytes(), |screen, piece| {
            let cursor = screen.grid().cursor.point;
            let line = screen.id(cursor.line);
            match piece {
                Piece::Mark(Mark::PromptStart) => {
                    let oldest = screen.id(screen.topmost_line());
                    screen.blocks.prompt_starts(line, oldest);
                }
                Piece::Mark(Mark::PromptEnd) => screen.blocks.input_starts(line, cursor.column.0),
                Piece::Mark(Mark::CommandStart { .. }) => screen.blocks.output_starts(line),
                Piece::Mark(Mark::CommandEnd { status }) => screen.blocks.ends(line, status),
                _ => {}
            }
        });
        screen
    }

    const PROMPT: &str = "\x1b]133;A\x07$ \x1b]133;B\x07";

    fn ran(command: &str, output: &str, status: i32) -> String {
        format!("{PROMPT}{command}\r\n\x1b]133;C\x07{output}\x1b]133;D;{status}\x07")
    }

    #[test]
    fn outputs_and_command_lines() {
        let mut s = shell(20, 6, &(ran("ls", "a\r\nb\r\n", 0) + &ran("false", "", 1) + &ran("seq 9", "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n", 0) + PROMPT));
        let all: Vec<_> = s.blocks.all().cloned().collect();
        assert_eq!(all.len(), 4);
        let of = |i: usize| (typed(&s, &all[i]).unwrap(), blocks::output(&s, &all[i]));
        assert_eq!(of(0), ("ls".into(), Some("a\nb".into())));
        assert_eq!(of(1), ("false".into(), None));
        assert!(all[1].failed() && !all[0].failed());
        assert_eq!(of(2).1.unwrap().lines().count(), 9);
        assert_eq!(s.blocks.finished(), Some(&all[2]));
        // Other widths: the blocks follow their text.
        for cols in [3, 40, 7, 20] {
            blocks::resize(&mut s, Size { cols, rows: 6 });
        }
        let same: Vec<_> = s.blocks.all().map(|b| (b.prompt, b.output, b.end)).collect();
        assert_eq!(same.len(), 4);
        let first = s.blocks.all().next().unwrap();
        assert_eq!(blocks::output(&s, first).as_deref(), Some("a\nb"));
        // From one to another.
        let top = |s: &Screen<VoidListener>| s.id(Line(-(s.grid().display_offset() as i32)));
        let above = s.blocks.prompt(top(&s), true).unwrap();
        show(&mut s, above);
        assert_eq!(top(&s), above);
    }

    #[test]
    fn another_size_while_a_program_has_the_other_screen() {
        for (cols, rows) in [(40, 12), (40, 4), (20, 6), (9, 9), (60, 3)] {
            let text: String = (0..8).map(|i| ran(&format!("cmd{i}"), &format!("out {i} which is rather long\r\nmore\r\n"), 0)).collect();
            let mut s = shell(40, 6, &(text + PROMPT + "vim\r\n\x1b]133;C\x07"));
            let mut stream = Stream::new();
            stream.feed(&mut s, b"\x1b[?1049h\x1b[Hfull screen", |_, _| {});
            blocks::resize(&mut s, Size { cols, rows });
            stream.feed(&mut s, b"\r\nmore\x1b[?1049l", |_, _| {});
            assert!(s.blocks.all().count() > 1);
            for b in s.blocks.all().filter(|b| b.end.is_some()) {
                let name = typed(&s, b).unwrap();
                let n = name.strip_prefix("cmd").unwrap();
                assert_eq!(blocks::output(&s, b).unwrap().trim_end(), format!("out {n} which is rather long\nmore"), "{cols}x{rows}");
            }
        }
    }

    #[test]
    fn output_without_an_end_at_the_bottom() {
        let mut s = shell(20, 3, &format!("1\r\n2\r\n{PROMPT}curl\r\n\x1b]133;C\x07{{}}"));
        let end = s.id(s.grid().cursor.point.line) + 1;
        s.blocks.ends(end, Some(0));
        let out = |s: &Screen<VoidListener>| blocks::output(s, s.blocks.last().unwrap());
        assert_eq!(out(&s).as_deref(), Some("{}"));
        blocks::resize(&mut s, Size { cols: 12, rows: 4 });
        assert_eq!(out(&s).as_deref(), Some("{}"));
    }

    #[test]
    fn a_narrow_window_and_a_long_prompt() {
        let mut s = shell(60, 5, &format!("\x1b]133;A\x07{}$ \x1b]133;B\x07ls", "x".repeat(50)));
        blocks::resize(&mut s, Size { cols: 30, rows: 5 });
        assert_eq!(s.blocks.last().unwrap().input.unwrap().1, 22);
        for column in 0..30 {
            steps(&s, Point::new(Line(1), Column(column)));
        }
    }

    #[test]
    fn to_a_place_on_the_command_line() {
        let s = shell(10, 6, &format!("{PROMPT}echo åä日本 xyz\x1b[2D"));
        // "$ echo åä" and "日本 xyz", with the cursor on the y.
        let at = |line, column| steps(&s, Point::new(Line(line), Column(column)));
        assert_eq!(at(1, 6), Some(0));
        assert_eq!(at(1, 7), Some(1));
        assert_eq!(at(1, 9), Some(2));
        assert_eq!(at(1, 0), Some(-4));
        assert_eq!(at(0, 7), Some(-6));
        // Not into the prompt.
        assert_eq!(at(0, 0), at(0, 2));
        let s = shell(10, 6, &(ran("ls", "x\r\n", 0) + PROMPT));
        assert_eq!(steps(&s, Point::new(Line(0), Column(3))), None);
    }

    #[test]
    fn durations() {
        let s = |ms| how_long(Duration::from_millis(ms));
        assert_eq!((s(12_345).as_str(), s(250_000).as_str(), s(7_260_000).as_str()), ("12 s", "4 min 10 s", "2 h 1 min"));
        assert!(matches!(s(3_210).as_str(), "3.2 s" | "3,2 s"));
    }
}
