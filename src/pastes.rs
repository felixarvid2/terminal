//! Whether a program can really take several lines without running them.
//!
//! It says so itself (mode 2004), but so can a file that is shown with cat. The
//! kernel here knows better, as long as the program is on this computer. On a
//! server, in a container and so on one has to look at how it goes about it:
//!
//! - bash, zsh and fish say it before the first Enter, and take it back while
//!   a command runs.
//! - A simple shell (dash, BusyBox) never says it. If it is said there after an
//!   Enter, then that was what a command printed.
//! - A command may ask something (a password, yes or no), and that is an Enter
//!   too. Afterwards the same prompt is there as before.
//!
//! Nothing is sent to find out, and nothing waits.

use std::time::{Duration, Instant};

/// Who types this fast before the first letter has come back is not typing: a
/// slow server is no reason to take a command for a password.
const TYPED: Duration = Duration::from_millis(300);

/// The terminal as it is when the user is about to type.
pub struct Now {
    /// The program says that it takes pastes.
    pub says: bool,
    /// How many times it has taken that back.
    pub taken_back: u32,
    /// How much the program has written so far.
    pub written: u64,
}

pub struct Pastes {
    /// What is said is not to be relied on.
    doubt: bool,
    /// Enter was pressed where nobody had said that they take pastes.
    entered: bool,
    /// Enter was pressed where somebody had.
    ran: bool,
    taken_back: u32,
    /// It has been taken back since the last look at a prompt.
    back: bool,
    /// The next prompt has not been seen yet.
    fresh: bool,
    /// The last one that could be relied on.
    prompt: Option<String>,
    /// When the user began to type, and what had been written by then.
    typing: Option<(Instant, u64)>,
}

impl Default for Pastes {
    fn default() -> Self {
        Self { doubt: false, entered: false, ran: false, taken_back: 0, back: false, fresh: true, prompt: None, typing: None }
    }
}

/// Clocks and counters in a prompt go on.
fn still(text: &str) -> String {
    text.trim_end().chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()
}

impl Pastes {
    pub fn doubtful(&self) -> bool {
        self.doubt
    }

    /// Before anything is typed or pasted. `line`: up to the cursor.
    pub fn look(&mut self, now: &Now, line: impl FnOnce() -> String) {
        self.back |= std::mem::replace(&mut self.taken_back, now.taken_back) != now.taken_back;
        let known = |line: &str| self.prompt.as_ref().is_some_and(|p| line.starts_with(p));
        if !now.says {
            // A simple shell with the same prompt: it tells nothing any more.
            if self.typing.is_none() && self.prompt.is_some() && known(&still(&line())) {
                self.prompt = None;
            }
            return;
        }
        if !(self.fresh || self.back || self.entered) {
            return;
        }
        let line = still(&line());
        let known = known(&line);
        let [entered, ran, back] = [&mut self.entered, &mut self.ran, &mut self.back].map(std::mem::take);
        self.fresh = false;
        if known {
            // The shell that was there before.
            self.doubt = false;
        } else if entered {
            self.doubt = true;
        } else if ran && back {
            // It was taken back for a command, as a shell does.
            self.doubt = false;
        }
        if !self.doubt {
            self.prompt = Some(line).filter(|l| !l.is_empty());
        }
    }

    /// After that: what goes to the program.
    pub fn typed(&mut self, now: &Now, enter: bool) {
        if now.says {
            self.typing = None;
            self.ran |= enter;
            self.fresh |= enter;
        } else if enter {
            // Nothing came back of what was typed: a password.
            let secret = self.typing.take().is_some_and(|(t, written)| written == now.written && t.elapsed() >= TYPED);
            self.entered |= !secret;
        } else {
            self.typing.get_or_insert((Instant::now(), now.written));
        }
    }

    /// The kernel here takes the lines, for a program on this computer.
    pub fn by_line(&mut self) {
        self.typing = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal in short: what is on the last line, and what was said.
    struct Desk(Pastes, Now, &'static str);

    impl Desk {
        fn new() -> Self {
            Self(Pastes::default(), Now { says: false, taken_back: 0, written: 0 }, "")
        }

        fn shows(&mut self, line: &'static str) -> &mut Self {
            (self.1.written, self.2) = (self.1.written + 1, line);
            self
        }

        fn says(&mut self, on: bool) -> &mut Self {
            self.1.taken_back += u32::from(self.1.says && !on);
            self.1.says = on;
            self
        }

        /// One key after the other, with what comes back.
        fn types(&mut self, line: &'static str) -> &mut Self {
            for enter in [false, true] {
                self.0.look(&self.1, || self.2.into());
                self.0.typed(&self.1, enter);
                self.shows(line);
            }
            self
        }

        fn password(&mut self) -> &mut Self {
            self.0.look(&self.1, || self.2.into());
            self.0.typed(&self.1, false);
            self.0.typing.as_mut().unwrap().0 -= TYPED;
            self.0.typed(&self.1, true);
            self
        }

        /// A command in a shell that says how it is.
        fn runs(&mut self, line: &'static str) -> &mut Self {
            self.types(line).says(false)
        }

        fn doubtful(&mut self) -> bool {
            self.0.look(&self.1, || self.2.into());
            self.0.doubtful()
        }
    }

    #[test]
    fn a_shell_that_says_so_itself() {
        let mut d = Desk::new();
        assert!(!d.says(true).shows("me@web:~$ ").doubtful());
        assert!(!d.runs("ls").says(true).shows("me@web:/tmp$ ").doubtful());
        // Questions of a command, and what is typed ahead.
        assert!(!d.runs("sudo apt upgrade").password().types("y").says(true).shows("me@web:/tmp$ ").doubtful());
        assert!(!d.runs("sleep 9").types("ls").says(true).shows("me@web:/tmp$ ").doubtful());
        // Another prompt, but nothing was typed but the password.
        assert!(!d.runs("sudo -i").password().says(true).shows("root@web:~# ").doubtful());
        // An editor, and out of it without Enter.
        assert!(!d.runs("vim").says(true).shows("~").types("text").says(false).says(true).shows("root@web:~# ").doubtful());
        assert!(!d.runs("apt upgrade").types("y").says(true).shows("root@web:~# ").doubtful());
        // The clock goes on.
        let mut d = Desk::new();
        d.says(true).shows("[12:03] $ ").runs("rm -i x").types("y").says(true).shows("[12:04] $ ");
        assert!(!d.doubtful());
    }

    #[test]
    fn a_file_that_says_so() {
        // The login shell is a simple one.
        let mut d = Desk::new();
        assert!(d.shows("$ ").types("cat file").says(true).shows("$ ").doubtful());
        // It stays that way, also when the file is shown once more.
        assert!(d.types("ls").shows("$ ").doubtful());
        assert!(d.types("cat file").says(true).shows("$ ").doubtful());
        // One in a container.
        let mut d = Desk::new();
        d.says(true).shows("me@web:~$ ").runs("docker exec -it box sh").shows("/ # ");
        assert!(d.types("cat file").says(true).shows("/ # ").doubtful());
        // And back, where it is not taken back in between.
        assert!(!d.types("exit").shows("me@web:~$ ").doubtful());
        // One that has the same prompt.
        assert!(d.runs("dash").shows("me@web:~$ ").types("cat file").says(true).shows("me@web:~$ ").doubtful());
    }

    #[test]
    fn a_shell_in_a_simple_one() {
        let mut d = Desk::new();
        assert!(d.shows("$ ").types("bash").says(true).shows("me@box:~$ ").doubtful());
        assert!(!d.runs("ls").says(true).shows("me@box:~$ ").doubtful());
    }
}
