//! How fast the parts are, without a window or a PTY in the way:
//!
//!   cargo test --release bench -- --ignored --nocapture --test-threads=1
//!
//! tests/speed.py measures the whole program.

use std::time::{Duration, Instant};

use alacritty_terminal::{
    grid::Dimensions,
    term::Term,
};

use crate::{
    config::Config,
    gfx::{Rect, Scene, soft::Paper},
    search::Index,
    session::{self, Size},
    text::{Cell, Fonts, Text},
    theme::Theme,
    view,
};

const CELL: Cell = Cell { w: 10.0, h: 22.0, baseline: 17.0, underline: 19.0, strikeout: 12.0, line: 1.0 };
const SIZE: Size = Size { cols: 160, rows: 45 };

/// The same numbers every time.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    fn word(&mut self) -> String {
        (0..2 + self.roll(9)).map(|_| (b'a' + self.roll(26) as u8) as char).collect()
    }
}

fn until(bytes: usize, mut more: impl FnMut(&mut Dice, &mut String)) -> Vec<u8> {
    let (mut dice, mut out) = (Dice(0x9e37_79b9_7f4a_7c15), String::new());
    while out.len() < bytes {
        more(&mut dice, &mut out);
    }
    out.into_bytes()
}

/// A log: plain lines of different lengths.
fn plain(bytes: usize) -> Vec<u8> {
    until(bytes, |d, out| {
        for _ in 0..1 + d.roll(18) {
            out.push_str(&d.word());
            out.push(' ');
        }
        out.push_str("\r\n");
    })
}

/// A build or ls: a colour every few words.
fn colored(bytes: usize) -> Vec<u8> {
    until(bytes, |d, out| {
        for _ in 0..1 + d.roll(12) {
            let (c, bold) = (31 + d.roll(6), d.roll(2));
            out.push_str(&format!("\x1b[{bold};{c}m{}\x1b[0m {} ", d.word(), d.word()));
        }
        out.push_str("\r\n");
    })
}

/// Text in several scripts.
fn unicode(bytes: usize) -> Vec<u8> {
    const WORDS: [&str; 8] = ["räksmörgås", "Ελλάδα", "привет", "日本語", "한국어", "naïve", "│├──", "→✓"];
    until(bytes, |d, out| {
        for _ in 0..1 + d.roll(12) {
            out.push_str(WORDS[d.roll(8)]);
            out.push(' ');
        }
        out.push_str("\r\n");
    })
}

/// A program that fills the window: every cell placed and coloured.
fn full_screen(bytes: usize) -> Vec<u8> {
    until(bytes, |d, out| {
        out.push_str("\x1b[H");
        for row in 1..=SIZE.rows {
            out.push_str(&format!("\x1b[{row};1H"));
            for _ in 0..SIZE.cols / 8 {
                out.push_str(&format!("\x1b[38;2;{};{};{}m{:<8.8}", d.roll(256), d.roll(256), d.roll(256), d.word()));
            }
        }
    })
}

fn fastest(times: usize, mut what: impl FnMut()) -> Duration {
    (0..times).map(|_| { let t = Instant::now(); what(); t.elapsed() }).min().unwrap()
}

fn say(name: &str, value: f64, unit: &str) {
    println!("{name:<44} {value:>12.2} {unit}");
}

#[test]
#[ignore = "a measurement"]
fn bench_parse() {
    let mb = 32 << 20;
    for (name, bytes) in [("plain", plain(mb)), ("colored", colored(mb)), ("unicode", unicode(mb)), ("full screen", full_screen(mb))] {
        if std::env::var("AI_TERMINAL_BENCH").is_ok_and(|only| only != name) {
            continue;
        }
        let mut worker = session::Worker::alone(SIZE);
        let t = fastest(if std::env::var("AI_TERMINAL_BENCH").is_ok() { 20 } else { 3 }, || bytes.chunks(session::READ).for_each(|c| worker.process(c)));
        say(&format!("parse, {name}"), bytes.len() as f64 / 1e6 / t.as_secs_f64(), "MB/s");
    }
}

fn filled(bytes: &[u8]) -> session::Worker {
    let mut worker = session::Worker::alone(SIZE);
    bytes.chunks(session::READ).for_each(|c| worker.process(c));
    worker
}

#[test]
#[ignore = "a measurement"]
fn bench_draw() {
    let config = Config::default();
    let theme = Theme::new(&config.colors);
    let mut text = Text::new(Fonts::new(&config.font), &config.font, 1.25);
    for (name, bytes) in [("plain", plain(1 << 20)), ("colored", colored(1 << 20)), ("full screen", full_screen(1 << 20))] {
        let mut worker = filled(&bytes);
        let look = view::Look { focused: true, cursor_on: true, ..Default::default() };
        let (mut scene, mut view) = (Scene::new(), view::View::new());
        let mut draw = |worker: &session::Worker, look: &view::Look| {
            scene.clear_live();
            view.update(&mut worker.term.lock(), &mut text, &theme, look);
            view.draw(&mut scene, &CELL, 0.0, 0.0);
        };
        draw(&worker, &look);
        let mut dice = Dice(1);
        // Every row moves.
        let mut t = Duration::MAX;
        for _ in 0..200 {
            worker.process(format!("{}\r\n", dice.word()).as_bytes());
            t = t.min(fastest(1, || draw(&worker, &look)));
        }
        say(&format!("draw the grid, {name}, scrolled"), t.as_secs_f64() * 1e6, "µs");
        let mut t = Duration::MAX;
        for _ in 0..200 {
            worker.process(b"x");
            t = t.min(fastest(1, || draw(&worker, &look)));
        }
        say("  one more character", t.as_secs_f64() * 1e6, "µs");
        say("  nothing new", fastest(200, || draw(&worker, &look)).as_secs_f64() * 1e6, "µs");
        let mut index = Index::default();
        index.look_for("a", false);
        index.refresh(&worker.term.lock());
        let matches = index.visible(&worker.term.lock());
        let n = matches.len();
        let look = view::Look { matches, ..look };
        say(&format!("  with {n} matches"), fastest(50, || draw(&worker, &look)).as_secs_f64() * 1e6, "µs");
        let worker = filled(&bytes);
        for (w, h) in [(1600, 990), (3840, 2160)] {
            let (mut paper, mut all) = (Paper::new((w, h)), Scene::new());
            // With new glyphs, for a new atlas.
            text.reset();
            let mut view = view::View::new();
            view.update(&mut worker.term.lock(), &mut text, &theme, &view::Look::default());
            all.rect(Rect::new(0.0, 0.0, w as f32, h as f32), theme.background);
            // As many terminals as it takes to fill it.
            for i in 0..(w / 1600 + 1) * (h / 990 + 1) {
                view.draw(&mut all, &CELL, (i % (w / 1600 + 1) * 1600) as f32, (i / (w / 1600 + 1) * 990) as f32);
            }
            paper.draw(&all, text.uploads().unwrap(), None);
            say(&format!("  all of it, by the processor, {w} by {h}"), fastest(30, || paper.draw(&all, Vec::new(), None)).as_secs_f64() * 1e6, "µs");
            let row = Rect::new(0.0, 440.0, w as f32, 66.0);
            say("  a row", fastest(100, || paper.draw(&all, Vec::new(), Some(row))).as_secs_f64() * 1e6, "µs");
        }
    }
}

#[test]
#[ignore = "a measurement"]
fn bench_search() {
    let worker = filled(&plain(4 << 20));
    let term = worker.term.lock();
    println!("{} lines", Term::total_lines(&term));
    let mut first = Duration::MAX;
    for _ in 0..5 {
        let mut index = Index::default();
        first = first.min(fastest(1, || {
            index.look_for("not to be found", false);
            assert!(index.step(&term, true).is_none());
        }));
    }
    say("search everything, the first time", first.as_secs_f64() * 1e6, "µs");
    let mut index = Index::default();
    index.refresh(&term);
    for text in ["not to be found", "e", "ab"] {
        let t = fastest(20, || {
            index.look_for(text, false);
            index.step(&term, true);
        });
        say(&format!("  another word ({} hits)", index.count().1), t.as_secs_f64() * 1e6, "µs");
        say("  the next hit", fastest(20, || assert!(index.step(&term, true).is_some() || index.count().1 == 0)).as_secs_f64() * 1e6, "µs");
        say("  what is seen", fastest(20, || drop(index.visible(&term))).as_secs_f64() * 1e6, "µs");
    }
}

#[test]
#[ignore = "a measurement"]
fn bench_fonts() {
    let config = Config::default();
    say("fonts ready", fastest(5, || drop(Text::new(Fonts::new(&config.font), &config.font, 1.25))).as_secs_f64() * 1e3, "ms");
}

#[test]
#[ignore = "a measurement"]
fn bench_resize() {
    for (name, bytes) in [("plain", plain(4 << 20)), ("colored", colored(4 << 20))] {
        let worker = filled(&bytes);
        let mut term = worker.term.lock();
        let (rows, all) = (term.screen_lines(), Term::total_lines(&term));
        let mut cols = 160;
        let mut t = Duration::MAX;
        for _ in 0..20 {
            cols = 319 - cols;
            t = t.min(fastest(1, || term.resize_to(Size { cols, rows })));
        }
        say(&format!("another width, {name}, {all} lines"), t.as_secs_f64() * 1e6, "µs");
        let mut rows = rows;
        let t = fastest(20, || {
            rows = 91 - rows;
            term.resize_to(Size { cols, rows });
        });
        say("  another height", t.as_secs_f64() * 1e6, "µs");
    }
}

/// For the process that may have to go on: how long the terminal waits.
#[test]
#[ignore = "takes a while; see above"]
fn a_snapshot() {
    for (name, bytes) in [("plain", plain(4 << 20)), ("colored", colored(4 << 20))] {
        let mut worker = filled(&bytes);
        let mut size = 0;
        let t = fastest(10, || size = worker.snapshot().len());
        println!("{name:>9}: {:.1} ms, {} KiB", t.as_secs_f64() * 1e3, size >> 10);
    }
}
