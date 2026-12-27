//! What a terminal needs to go on in another process, should this one end:
//! in two files that are only in memory, which keeper.rs holds on to as well.
//!
//! One of them is in use: a snapshot of the terminal, and after it all that
//! the program has written since, as soon as it has been read. Now and then
//! there is a new snapshot, in the other file, and then that is the one. So
//! there always is a whole one, whenever this process ends.
//!
//!   the file       MAGIC, its number (0: not whole), records
//!   a record       the file's number, its kind, its length, what is in it,
//!                  and the number again: then all of it has been written
//!
//! What an older snapshot has left behind has another number.

use std::{
    collections::VecDeque,
    fs::File,
    io::{self, IoSlice},
    os::unix::fs::FileExt,
};

use rustix::{
    fs::{MemfdFlags, memfd_create},
    io::pwritev,
};

use crate::{
    blocks::since_1970,
    pack::{Reader, Writer},
};

/// To be another one when what is written is.
const MAGIC: [u8; 8] = *b"aitlog\0\x01";
const START: u64 = 16;
const HEAD: usize = 9;
const TAIL: usize = 4;
/// So much from the program and there is a new snapshot.
const FULL: u64 = 16 << 20;
/// Hardly anything: it can stay.
const LITTLE: u64 = 64 << 10;

const SNAPSHOT: u8 = 0;
const BYTES: u8 = 1;
const RESIZE: u8 = 2;
const CLEAR: u8 = 3;

/// What happens to a terminal, besides what the program writes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// Columns, rows, and a cell's width and height.
    Resize(usize, usize, (u32, u32)),
    /// The user has cleared it. With what is in the window?
    Clear(bool),
}

pub struct Log {
    files: [File; 2],
    /// The number of the one in use, which is `files[number % 2]`.
    number: u32,
    end: u64,
    /// How much the program has written, ever.
    read: u64,
    /// How much of it since the snapshot.
    since: u64,
    snapshot: u64,
    /// The parts that the snapshot may not have: which bytes, and where.
    parts: VecDeque<(u64, u64, usize)>,
    /// It could not be written. Until the next snapshot there is nothing.
    lost: bool,
    /// When the program has written so much more there is a new snapshot.
    due: u64,
    /// The other file still has what was in it, which may be a lot.
    untidy: bool,
}

impl Log {
    pub fn new() -> io::Result<Self> {
        let file = || Ok::<_, io::Error>(File::from(memfd_create("ai-terminal", MemfdFlags::CLOEXEC)?));
        Ok(Self::with([file()?, file()?], 0))
    }

    fn with(files: [File; 2], number: u32) -> Self {
        Self { files, number, end: START, read: 0, since: 0, snapshot: 0, parts: VecDeque::new(), lost: true, due: 0, untidy: false }
    }

    pub fn files(&self) -> &[File; 2] {
        &self.files
    }

    fn file(&self) -> &File {
        &self.files[self.number as usize % 2]
    }

    fn record(&mut self, kind: u8, parts: [&[u8]; 2]) {
        if self.lost {
            return;
        }
        let length = parts[0].len() + parts[1].len();
        let number = self.number.to_le_bytes();
        let mut head = [0; HEAD];
        head[..4].copy_from_slice(&number);
        head[4] = kind;
        head[5..].copy_from_slice(&(length as u32).to_le_bytes());
        let whole = length + HEAD + TAIL;
        let written = pwritev(self.file(), &[&head, parts[0], parts[1], &number].map(IoSlice::new), self.end);
        // No memory: then there is nothing to go on from.
        if written != Ok(whole) {
            return self.lose();
        }
        self.end += whole as u64;
    }

    fn lose(&mut self) {
        self.lost = true;
        // Not over and over again.
        (self.since, self.due) = (0, FULL);
        // What they have is not how it is any more.
        self.files.iter().for_each(|f| drop(f.set_len(0)));
        self.parts.clear();
    }

    /// The program has written this.
    pub fn bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let mut w = Writer::default();
        w.0.extend(self.read.to_le_bytes());
        w.0.extend(since_1970(std::time::Instant::now()).to_le_bytes());
        if !self.lost {
            self.parts.push_back((self.read, self.end + (HEAD + w.0.len()) as u64, bytes.len()));
        }
        self.record(BYTES, [&w.0, bytes]);
        self.read += bytes.len() as u64;
        self.since += bytes.len() as u64;
    }

    /// `after`: so many bytes from the program.
    pub fn event(&mut self, after: u64, event: Event) {
        let mut w = Writer::default();
        w.0.extend(after.to_le_bytes());
        let kind = match event {
            Event::Resize(columns, rows, (width, height)) => {
                w.number(columns);
                w.number(rows);
                w.number(width);
                w.number(height);
                RESIZE
            }
            Event::Clear(all) => {
                w.flag(all);
                CLEAR
            }
        };
        self.record(kind, [&w.0, &[]]);
    }

    /// It is time for a new snapshot. `quiet`: there is nothing else to do.
    pub fn wants_snapshot(&self, quiet: bool) -> bool {
        // One that is large, with pictures, is not made more often than it
        // is worth.
        if quiet { self.lost || self.untidy || self.since > LITTLE.max(self.snapshot / 4) } else { self.since >= self.due }
    }

    /// The program is in the middle of something without an end.
    pub fn too_much(&mut self) {
        if !self.lost && self.since > 4 * self.due {
            self.lose();
            self.due = 0;
        }
    }

    /// The terminal as it is after so many bytes. `quiet`: nothing needs the
    /// memory soon.
    pub fn snapshot(&mut self, after: u64, snapshot: &[u8], quiet: bool) {
        // What has been read but not carried out comes along.
        self.parts.retain(|(from, _, n)| from + *n as u64 > after);
        let mut rest = Vec::new();
        for (from, at, n) in &self.parts {
            let skip = after.saturating_sub(*from) as usize;
            let mut bytes = vec![0; n - skip];
            if self.file().read_exact_at(&mut bytes, at + skip as u64).is_err() {
                return self.lose();
            }
            rest.push((from + skip as u64, bytes));
        }
        // Without those there would be a hole.
        let whole = rest.first().map_or(self.read, |(from, _)| *from) == after;
        self.number += 1;
        (self.end, self.lost) = (START, !whole);
        self.parts.clear();
        if self.lost {
            return self.lose();
        }
        let mut head = [0; START as usize];
        head[..8].copy_from_slice(&MAGIC);
        if self.file().write_all_at(&head, 0).is_err() {
            return self.lose();
        }
        self.record(SNAPSHOT, [&after.to_le_bytes(), snapshot]);
        self.snapshot = snapshot.len() as u64;
        (self.since, self.read, self.due) = (0, after, FULL.max(2 * self.snapshot));
        for (_, bytes) in rest {
            self.bytes(&bytes);
        }
        // Now it counts.
        if self.lost || self.file().write_all_at(&self.number.to_le_bytes(), 8).is_err() {
            return self.lose();
        }
        self.untidy = !quiet && self.files[(self.number as usize + 1) % 2].metadata().is_ok_and(|m| m.len() > LITTLE);
        if quiet {
            // The memory back, and nothing to do about it if that fails.
            let _ = self.file().set_len(self.end);
            let _ = self.files[(self.number as usize + 1) % 2].set_len(0);
        }
    }

    /// What there is in the files of a terminal whose process has ended, or
    /// has let go of it. None: nothing that can be used.
    pub fn open(files: [File; 2]) -> (Self, Option<Past>) {
        let number = |f: &File| {
            let mut head = [0; START as usize];
            f.read_exact_at(&mut head, 0).ok().filter(|()| head[..8] == MAGIC)?;
            Some(u32::from_le_bytes([head[8], head[9], head[10], head[11]])).filter(|n| *n > 0)
        };
        let numbers = [number(&files[0]), number(&files[1])];
        // The next snapshot must not be in the file that is read now.
        let last = numbers.into_iter().flatten().max().unwrap_or(0);
        let past = numbers.iter().position(|n| last > 0 && *n == Some(last)).and_then(|i| Past::read(&files[i], last));
        let last = if numbers[last as usize % 2] == Some(last) { last } else { last + 1 };
        let mut log = Self::with(files, last);
        log.read = past.as_ref().map_or(0, |p| p.read);
        (log, past)
    }

    pub fn read(&self) -> u64 {
        self.read
    }
}

/// What has happened to a terminal.
pub struct Past {
    pub snapshot: Vec<u8>,
    /// What the program wrote after that, how many bytes there had been
    /// before the first one, and the time of each part.
    pub bytes: Vec<u8>,
    pub after: u64,
    pub times: Vec<(u64, u64)>,
    /// After how many bytes.
    pub events: VecDeque<(u64, Event)>,
    read: u64,
}

impl Past {
    fn read(file: &File, number: u32) -> Option<Self> {
        let length = usize::try_from(file.metadata().ok()?.len()).ok()?;
        let mut all = vec![0; length];
        file.read_exact_at(&mut all, 0).ok()?;
        let mut rest = all.get(START as usize..)?;
        let mut out = Self { snapshot: Vec::new(), bytes: Vec::new(), after: 0, times: Vec::new(), events: VecDeque::new(), read: 0 };
        while let Some((head, after)) = rest.split_at_checked(HEAD) {
            let kind = head[4];
            let n = u32::from_le_bytes([head[5], head[6], head[7], head[8]]) as usize;
            // The last one may have been cut off, or there are only old ones.
            let number = number.to_le_bytes();
            let Some((body, after)) = after.split_at_checked(n).filter(|(_, after)| head[..4] == number && after.starts_with(&number)) else { break };
            rest = &after[TAIL..];
            let (place, body) = body.split_first_chunk::<8>()?;
            let place = u64::from_le_bytes(*place);
            let mut r = Reader(body);
            match kind {
                SNAPSHOT => (out.snapshot, out.after, out.read) = (body.to_vec(), place, place),
                BYTES => {
                    let (time, body) = body.split_first_chunk::<8>()?;
                    if place != out.read {
                        break;
                    }
                    out.times.push((place, u64::from_le_bytes(*time)));
                    out.bytes.extend_from_slice(body);
                    out.read += body.len() as u64;
                }
                RESIZE => out.events.push_back((place, Event::Resize(r.number()?, r.number()?, (r.number()?, r.number()?)))),
                CLEAR => out.events.push_back((place, Event::Clear(r.flag()?))),
                _ => return None,
            }
        }
        (!out.snapshot.is_empty()).then_some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn again(log: &Log) -> (Log, Option<Past>) {
        Log::open([log.files[0].try_clone().unwrap(), log.files[1].try_clone().unwrap()])
    }

    #[test]
    fn what_has_happened() {
        let mut log = Log::new().unwrap();
        assert!(log.wants_snapshot(false));
        // Nobody knows what was before it.
        log.bytes(b"lost");
        assert!(again(&log).1.is_none());
        log.snapshot(4, b"ett", false);
        log.bytes(b"abc");
        log.event(6, Event::Resize(80, 24, (8, 16)));
        log.bytes(b"defg");
        log.event(9, Event::Clear(true));
        let past = again(&log).1.unwrap();
        assert_eq!((&*past.snapshot, &*past.bytes, past.after), (&b"ett"[..], &b"abcdefg"[..], 4));
        assert_eq!(past.events, [(6, Event::Resize(80, 24, (8, 16))), (9, Event::Clear(true))]);
        assert_eq!(past.times.iter().map(|t| t.0).collect::<Vec<_>>(), [4, 7]);
        // In the other file, with what was read but not carried out.
        log.snapshot(6, b"tv\xc3\xa5", false);
        log.bytes(b"h");
        let past = again(&log).1.unwrap();
        assert_eq!((&*past.snapshot, &*past.bytes, past.after), ("två".as_bytes(), &b"cdefgh"[..], 6));
        // Shorter than what the file had before.
        log.snapshot(12, b"3", false);
        let past = again(&log).1.unwrap();
        assert_eq!((&*past.snapshot, past.bytes.len(), past.events.len()), (&b"3"[..], 0, 0));
        assert!(!log.wants_snapshot(true));
        log.bytes(&[b'x'; 100_000]);
        log.snapshot(100_012, b"stor", false);
        assert!(log.wants_snapshot(true));
        log.snapshot(100_012, b"4", true);
        assert!(!log.wants_snapshot(true));
        assert_eq!(log.files[(log.number as usize + 1) % 2].metadata().unwrap().len(), 0);
    }

    /// Another process goes on, and then yet another one.
    #[test]
    fn from_one_to_the_next() {
        let mut log = Log::new().unwrap();
        log.snapshot(0, b"0", false);
        let mut all = Vec::new();
        for i in 0..7_u8 {
            log.bytes(&[b'a' + i; 3]);
            all.extend([b'a' + i; 3]);
            let (next, past) = again(&log);
            let past = past.unwrap();
            assert!(all.ends_with(&past.bytes), "{i}: {:?}", past.bytes);
            assert_eq!(past.after + past.bytes.len() as u64, all.len() as u64);
            log = next;
            assert_eq!(log.read(), all.len() as u64);
            // Until this one is whole the old one is.
            assert!(log.wants_snapshot(false));
            assert!(again(&log).1.is_some());
            log.snapshot(all.len() as u64, &[i], i % 2 == 0);
        }
    }

    /// Wherever it is cut off, or whatever is in it.
    #[test]
    fn broken() {
        let mut log = Log::new().unwrap();
        log.snapshot(0, b"0", false);
        log.bytes(b"abc");
        log.event(2, Event::Resize(80, 24, (8, 16)));
        let mut all = vec![0; log.end as usize];
        log.file().read_exact_at(&mut all, 0).unwrap();
        for n in 0..all.len() {
            log.file().set_len(n as u64).unwrap();
            again(&log);
            log.file().write_all_at(&all, 0).unwrap();
        }
        crate::chance::rounds(500, |mut dice| {
            let mut bad = all.clone();
            let n = dice.roll(bad.len());
            bad[n] = dice.roll(256) as u8;
            log.file().write_all_at(&bad, 0).unwrap();
            again(&log);
        });
    }
}
