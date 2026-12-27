//! Pictures that move. A program sends the frames, which may be only what is
//! different from another one, and says how long each is to be seen. The
//! window asks for the next one when it draws, and only for those that it
//! shows: the others stand still and cost nothing.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use crate::pack::{Reader, Writer};

use super::{Error, Held, Holder, Keys, MOST_BYTES, Picture, Pictures, Pixels};

const MOST_FRAMES: usize = 5000;
/// Between frames that say nothing else.
const GAP: u32 = 40;
/// Later than this and it has not been seen for a while: it goes on from
/// where it was.
const LATE: Duration = Duration::from_secs(1);

const NO_PICTURE: Error = "ENOENT:there is no such picture";
const NO_FRAME: Error = "ENOENT:there is no such frame";
const OUTSIDE: Error = "EINVAL:outside the picture";

struct Frame {
    picture: Arc<Picture>,
    /// In milliseconds. 0: only something to make others from.
    gap: u32,
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Still,
    /// Waits for more after the last frame.
    Loading,
    Runs,
}

pub struct Film {
    frames: Vec<Frame>,
    /// The one that is seen, and since when.
    at: usize,
    since: Option<Instant>,
    state: State,
    /// How many times it is to be shown, 0: always. And how many it has been.
    times: u32,
    shown: u32,
}

/// A part of a picture: x, y, width and height.
type Part = [usize; 4];

impl Film {
    pub fn bytes(&self) -> usize {
        self.frames.iter().map(|f| f.picture.bytes()).sum()
    }

    pub fn pictures(&self) -> impl Iterator<Item = &Arc<Picture>> {
        self.frames.iter().map(|f| &f.picture)
    }

    /// `number`: which picture it is.
    pub fn save(&self, w: &mut Writer, number: impl Fn(&Arc<Picture>) -> usize) {
        w.list(self.frames.iter(), |w, f| {
            w.number(number(&f.picture));
            w.number(f.gap);
        });
        w.number(self.at);
        w.byte(match self.state {
            State::Still => 0,
            State::Loading => 1,
            State::Runs => 2,
        });
        w.number(self.times);
        w.number(self.shown);
    }

    pub fn load(r: &mut Reader, picture: impl Fn(&mut Reader) -> Option<Arc<Picture>>) -> Option<Box<Self>> {
        let frames = r.list(|r| Some(Frame { picture: picture(r)?, gap: r.number()? }))?;
        let at = r.number().filter(|i| *i < frames.len())?;
        let state = [State::Still, State::Loading, State::Runs].into_iter().nth(r.byte()?.into())?;
        Some(Box::new(Self { frames, at, since: None, state, times: r.number()?, shown: r.number()? }))
    }

    /// The frame with this number, which begin at 1.
    fn index(&self, n: u32) -> Result<usize, Error> {
        (n as usize).checked_sub(1).filter(|i| *i < self.frames.len()).ok_or(NO_FRAME)
    }

    /// The frame after the one that is seen, and whether it begins anew.
    fn next(&self) -> Option<(usize, bool)> {
        let seen = |i: &usize| self.frames[*i].gap > 0;
        let again = || (0..=self.at).find(seen).filter(|i| *i != self.at || self.frames.len() > 1);
        match (self.at + 1..self.frames.len()).find(seen) {
            Some(i) => Some((i, false)),
            None if self.state == State::Runs && (self.times == 0 || self.shown + 1 < self.times) => again().map(|i| (i, true)),
            None => None,
        }
    }

    /// Goes on if it is time. When it is next: None, not by itself.
    fn play(&mut self, now: Instant) -> Option<Instant> {
        if self.state == State::Still {
            return None;
        }
        loop {
            let (next, anew) = self.next()?;
            let due = *self.since.get_or_insert(now) + Duration::from_millis(self.frames[self.at].gap.into());
            if now < due {
                return Some(due);
            }
            self.at = next;
            self.shown += u32::from(anew);
            self.since = Some(if now - due > LATE { now } else { due });
        }
    }
}

impl Held {
    fn film(&mut self) -> &mut Film {
        self.film.get_or_insert_with(|| {
            let first = Frame { picture: self.picture.clone(), gap: 0 };
            Box::new(Film { frames: vec![first], at: 0, since: None, state: State::Still, times: 0, shown: 0 })
        })
    }

    pub(super) fn bytes(&self) -> usize {
        self.film.as_ref().map_or_else(|| self.picture.bytes(), |f| f.bytes())
    }
}

/// Puts a part of one picture on another of the same kind (RGBA, multiplied
/// with their alpha). Both parts are inside their pictures.
fn put(on: &mut [u8], width: usize, at: (usize, usize), from: &[u8], from_width: usize, part: Part, replace: bool) {
    let [x, y, w, h] = part;
    for row in 0..h {
        let new = &from[4 * ((y + row) * from_width + x)..][..4 * w];
        let old = &mut on[4 * ((at.1 + row) * width + at.0)..][..4 * w];
        if replace {
            old.copy_from_slice(new);
            continue;
        }
        for (o, n) in old.as_chunks_mut::<4>().0.iter_mut().zip(new.as_chunks::<4>().0) {
            let left = 255 - u16::from(n[3]);
            for (o, n) in o.iter_mut().zip(n) {
                *o = n.saturating_add(((u16::from(*o) * left + 127) / 255) as u8);
            }
        }
    }
}

impl Pictures {
    fn film_of(&mut self, keys: &Keys) -> Result<&mut Held, Error> {
        let i = self.position(keys).ok_or(NO_PICTURE)?;
        Ok(&mut self.held[i])
    }

    /// Everywhere it is, the frame that is seen now.
    fn show_frame(&mut self, i: usize) {
        let held = &mut self.held[i];
        let Some(film) = &held.film else { return };
        let new = &film.frames[film.at].picture;
        if held.picture.key == new.key {
            return;
        }
        let old = std::mem::replace(&mut held.picture, new.clone());
        for p in self.placed.iter_mut().flatten().filter(|p| p.picture.key == old.key) {
            p.picture = held.picture.clone();
        }
    }

    /// a=f: a new frame, or a change in one.
    pub(super) fn frame(&mut self, keys: &Keys, pixels: Pixels) -> Result<(), Error> {
        let i = self.position(keys).ok_or(NO_PICTURE)?;
        let held = &mut self.held[i];
        let (w, h) = (held.picture.levels[0].w as usize, held.picture.levels[0].h as usize);
        let (new_w, new_h, new) = (pixels.0 as usize, pixels.1 as usize, pixels.2);
        let at = (keys.id(b'x') as usize, keys.id(b'y') as usize);
        if at.0.saturating_add(new_w) > w || at.1.saturating_add(new_h) > h {
            return Err(OUTSIDE);
        }
        let film = held.film();
        let edited = match keys.id(b'r') {
            0 => None,
            // The one after the last is a new one.
            n if n as usize == film.frames.len() + 1 => None,
            n => Some(film.index(n)?),
        };
        let one = film.frames[0].picture.bytes();
        if edited.is_none() && (film.frames.len() >= MOST_FRAMES || film.bytes() + one > MOST_BYTES) {
            return Err("ENOSPC:too many frames");
        }
        let base = match (edited, keys.id(b'c')) {
            (Some(i), _) => Some(i),
            (None, 0) => None,
            (None, n) => Some(film.index(n)?),
        };
        let mut all = match base {
            Some(i) => film.frames[i].picture.levels[0].pixels.clone(),
            None => {
                let [r, g, b, a] = keys.id(b'Y').to_be_bytes();
                let times = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
                [times(r), times(g), times(b), a].repeat(w * h)
            }
        };
        put(&mut all, w, at, &new, new_w, [0, 0, new_w, new_h], keys.get(b'X') == 1);
        let picture = Arc::new(Picture::new(w as u32, h as u32, all));
        let gap = gap(keys);
        match edited {
            Some(i) => {
                let f = &mut film.frames[i];
                (f.picture, f.gap) = (picture, gap.unwrap_or(f.gap));
            }
            None => film.frames.push(Frame { picture, gap: gap.unwrap_or(GAP) }),
        }
        self.show_frame(i);
        self.tidy();
        Ok(())
    }

    /// a=c: a part of one frame onto another.
    pub(super) fn compose(&mut self, keys: &Keys) -> Result<(), Error> {
        let i = self.position(keys).ok_or(NO_PICTURE)?;
        let held = &mut self.held[i];
        let (w, h) = (held.picture.levels[0].w as usize, held.picture.levels[0].h as usize);
        let film = held.film();
        let (from, to) = (film.index(keys.id(b'r'))?, film.index(keys.id(b'c'))?);
        let id = |key: u8| keys.id(key) as usize;
        let or = |n: usize, all: usize| if n == 0 { all } else { n };
        let (pw, ph) = (or(id(b'w'), w), or(id(b'h'), h));
        let (source, target) = ((id(b'X'), id(b'Y')), (id(b'x'), id(b'y')));
        let outside = |(x, y): (usize, usize)| x.saturating_add(pw) > w || y.saturating_add(ph) > h;
        if outside(source) || outside(target) {
            return Err(OUTSIDE);
        }
        if from == to && source.0.abs_diff(target.0) < pw && source.1.abs_diff(target.1) < ph {
            return Err("EINVAL:the parts overlap");
        }
        let mut all = film.frames[to].picture.levels[0].pixels.clone();
        put(&mut all, w, target, &film.frames[from].picture.levels[0].pixels, w, [source.0, source.1, pw, ph], keys.get(b'C') == 1);
        film.frames[to].picture = Arc::new(Picture::new(w as u32, h as u32, all));
        self.show_frame(i);
        Ok(())
    }

    /// a=a: which frame is seen, how long, and whether it moves.
    pub(super) fn control(&mut self, keys: &Keys) -> Result<(), Error> {
        let i = self.position(keys).ok_or(NO_PICTURE)?;
        let film = self.film_of(keys)?.film();
        if let (n @ 1.., Some(gap)) = (keys.id(b'r'), gap(keys)) {
            let frame = film.index(n)?;
            film.frames[frame].gap = gap;
        }
        if let n @ 1.. = keys.id(b'c') {
            (film.at, film.since) = (film.index(n)?, None);
        }
        if let n @ 1.. = keys.id(b'v') {
            film.times = n - 1;
        }
        let state = match keys.get(b's') {
            1 => State::Still,
            2 => State::Loading,
            3 => State::Runs,
            _ => film.state,
        };
        if state == State::Still {
            film.shown = 0;
        }
        if film.state == State::Still {
            film.since = None;
        }
        film.state = state;
        self.show_frame(i);
        Ok(())
    }

    /// a=d,d=f: one frame, by its number, or the first one. The picture as
    /// well if it was the only one and all is to go.
    pub(super) fn delete_frame(&mut self, keys: &Keys, all: bool) {
        let Some(i) = self.position(keys) else { return };
        let film = self.held[i].film();
        if film.frames.len() > 1 {
            let n = (keys.id(b'r').max(1) as usize).min(film.frames.len()) - 1;
            film.frames.remove(n);
            film.at = (film.at - usize::from(film.at > n)).min(film.frames.len() - 1);
            self.show_frame(i);
        } else if all {
            let gone = self.held.remove(i);
            self.placed.iter_mut().for_each(|p| p.retain(|p| p.picture.key != gone.picture.key));
            self.virtuals.retain(|v| v.id != gone.id);
        }
    }

    /// Lets those move that are in the window: see `shown`. Returns when it
    /// is time for the next frame.
    pub fn play<'a>(&mut self, other: bool, top: u64, rows: usize, holders: impl Iterator<Item = &'a Holder>, now: Instant) -> Option<Instant> {
        if self.held.iter().all(|h| h.film.as_ref().is_none_or(|f| f.state == State::Still)) {
            return None;
        }
        let first = if other { 0 } else { top as i64 };
        let seen = |line: i64, n: usize| line < first + rows as i64 && line + n as i64 > first;
        let mut keys: Vec<u64> = self.placed[usize::from(other)].iter().filter(|p| seen(p.line, p.rows)).map(|p| p.picture.key).collect();
        let ids: Vec<u32> = holders.map(|h| h.id).collect();
        keys.extend(self.held.iter().filter(|h| ids.contains(&h.id)).map(|h| h.picture.key));
        let mut soonest: Option<Instant> = None;
        for i in 0..self.held.len() {
            let held = &mut self.held[i];
            if let Some(film) = &mut held.film && keys.contains(&held.picture.key) {
                let next = film.play(now);
                soonest = soonest.into_iter().chain(next).min();
                self.show_frame(i);
            }
        }
        soonest
    }
}

/// None: it says nothing about that.
fn gap(keys: &Keys) -> Option<u32> {
    match keys.get(b'z') {
        0 => None,
        n => Some(n.clamp(0, 24 * 3600 * 1000) as u32),
    }
}
