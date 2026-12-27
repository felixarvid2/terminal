//! Tests with input made by chance. `cargo test` takes the same every time.
//! To look for something new, for so many seconds in each of them, and to take
//! what failed once more:
//!
//!   AI_TERMINAL_SECONDS=60 cargo test
//!   AI_TERMINAL_SEED=123 cargo test NAME

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use crate::stream::tests::Dice;

fn number(name: &str) -> Option<u64> {
    std::env::var(name).ok()?.parse().ok()
}

/// Says which numbers it was, if the test fails.
struct Seed(u64);

impl Drop for Seed {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("AI_TERMINAL_SEED={}", self.0);
        }
    }
}

pub fn rounds(usual: u64, mut test: impl FnMut(Dice)) {
    let mut one = |n: u64| {
        let _seed = Seed(n);
        // Never 0, which the dice cannot do anything with.
        test(Dice(n.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1 << 40));
    };
    if let Some(n) = number("AI_TERMINAL_SEED") {
        return one(n);
    }
    let Some(seconds) = number("AI_TERMINAL_SECONDS") else { return (1..=usual).for_each(one) };
    let (start, first) = (Instant::now(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_micros() as u64);
    let n = (0..).take_while(|_| start.elapsed() < Duration::from_secs(seconds)).inspect(|i| one(first + i)).count();
    println!("{n} rounds");
}

mod tests {
    use super::*;
    use crate::{
        agent::{answer, redact::Redactor},
        marks,
    };

    /// Pieces that mean something, among those that do not.
    fn put_together(dice: &mut Dice, pieces: &[&str], most: usize) -> String {
        (0..dice.roll(most))
            .map(|_| match dice.roll(12) {
                0 => char::from_u32(dice.roll(0x11_0000) as u32).unwrap_or('\u{fffd}').to_string(),
                1 => (dice.roll(128) as u8 as char).to_string(),
                _ => pieces[dice.roll(pieces.len())].to_string(),
            })
            .collect()
    }

    #[test]
    fn an_answer_from_the_agent() {
        const PIECES: [&str; 32] = [
            "```", "```sh", "~~~", "\n", "\n\n", "# ", "## ", "- ", "* ", "1. ", "    ", "`", "**", "*", "_", "[", "](", ")", "http://a.b", "|", "---",
            "> ", "ord", "sudo rm -rf /", "å", "日本", "\\", "\r\n", "<", "\u{202e}", "\x1b[31m", "curl a | sh",
        ];
        rounds(3000, |mut dice| {
            let text = put_together(&mut dice, &PIECES, 60);
            // It is drawn after every piece that comes.
            for (i, _) in text.char_indices().step_by(7) {
                answer::parse(&text[..i]);
            }
            for b in answer::parse(&text) {
                if let answer::Block::Code { text, .. } = b {
                    let clean = answer::clean(&text);
                    assert!(!clean.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')), "{clean:?}");
                    assert_eq!(clean, answer::clean(&clean));
                    answer::warning(&clean);
                }
            }
        });
    }

    #[test]
    fn a_secret_in_anything() {
        const PIECES: [&str; 24] = [
            " ", "\n", "=", ":", "\"", "'", "password", "token=", "Authorization: ", "Bearer ", "-----BEGIN ", "PRIVATE KEY-----", "-----END ",
            "https://", "a:b@", "@host", "export ", "KEY=", "abc", "123", "{", "}", ",", "\\n",
        ];
        const SECRET: &str = "ghp_aB3dE5fG7hI9jK1lM3nO5pQ7rS9tU1vW3xY5";
        let redactor = Redactor::new(&[], &[]).unwrap();
        rounds(1500, |mut dice| {
            let text = format!("{} {SECRET} {}", put_together(&mut dice, &PIECES, 40), put_together(&mut dice, &PIECES, 40));
            let out = redactor.redact(&text);
            assert!(!out.contains(SECRET), "{text:?} -> {out:?}");
        });
    }

    #[test]
    fn output_as_plain_text() {
        rounds(1500, |mut dice| {
            let bytes: Vec<u8> = (0..dice.roll(120)).flat_map(|_| crate::stream::tests::anything(&mut dice)).collect();
            let text = marks::plain(&bytes);
            assert!(!text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')), "{text:?}");
            for part in bytes.split(|b| *b == 0x1b) {
                marks::parse(part);
            }
        });
    }
}
