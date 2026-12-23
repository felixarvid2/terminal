//! How a tab is divided between its panes: a tree, where every fork divides a
//! place in two.

use crate::{gfx::Rect, saved::Place};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Layout {
    Pane(u64),
    Fork(Box<Fork>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fork {
    /// Side by side, else one above the other.
    beside: bool,
    /// How much of the place the first one has.
    part: f32,
    halves: [Layout; 2],
}

/// The line between two halves.
#[derive(Debug, Clone, PartialEq)]
pub struct Divider {
    pub rect: Rect,
    pub beside: bool,
    /// Which fork it belongs to: the way there from the top.
    pub path: Vec<bool>,
    /// What is divided.
    of: Rect,
}

const LEAST: f32 = 0.05;

impl Layout {
    pub fn fork(beside: bool, part: f32, halves: [Layout; 2]) -> Self {
        Self::Fork(Box::new(Fork { beside, part: if part.is_finite() { part.clamp(LEAST, 1.0 - LEAST) } else { 0.5 }, halves }))
    }

    /// Another tree of the same shape.
    pub fn saved(&self, pane: &impl Fn(u64) -> Option<Place>) -> Option<Place> {
        match self {
            Self::Pane(id) => pane(*id),
            Self::Fork(f) => match f.halves.each_ref().map(|h| h.saved(pane)) {
                [Some(a), Some(b)] => Some(Place::Fork { beside: f.beside, part: f.part, halves: Box::new([a, b]) }),
                // Its neighbour takes over the place.
                [a, b] => a.or(b),
            },
        }
    }

    pub fn panes(&self) -> Vec<u64> {
        match self {
            Self::Pane(id) => vec![*id],
            Self::Fork(f) => f.halves.iter().flat_map(Self::panes).collect(),
        }
    }

    /// Where every pane is, and what is between them, `gap` wide.
    pub fn places(&self, r: Rect, gap: f32) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let mut out = (Vec::new(), Vec::new());
        self.place(r, gap, &mut Vec::new(), &mut out);
        out
    }

    fn place(&self, r: Rect, gap: f32, path: &mut Vec<bool>, out: &mut (Vec<(u64, Rect)>, Vec<Divider>)) {
        let f = match self {
            Self::Pane(id) => return out.0.push((*id, r)),
            Self::Fork(f) => f,
        };
        let (first, line, second);
        if f.beside {
            let w = ((r.w - gap) * f.part).round().max(0.0);
            first = Rect { w, ..r };
            line = Rect { x: r.x + w, w: gap, ..r };
            second = Rect { x: line.right(), w: (r.w - w - gap).max(0.0), ..r };
        } else {
            let h = ((r.h - gap) * f.part).round().max(0.0);
            first = Rect { h, ..r };
            line = Rect { y: r.y + h, h: gap, ..r };
            second = Rect { y: line.bottom(), h: (r.h - h - gap).max(0.0), ..r };
        }
        out.1.push(Divider { rect: line, beside: f.beside, path: path.clone(), of: r });
        for (half, (r, second)) in f.halves.iter().zip([(first, false), (second, true)]) {
            path.push(second);
            half.place(r, gap, path, out);
            path.pop();
        }
    }

    /// Room for a new pane beside or below another.
    pub fn split(&mut self, id: u64, beside: bool, new: u64) {
        match self {
            Self::Pane(p) if *p == id => {
                *self = Self::Fork(Box::new(Fork { beside, part: 0.5, halves: [Self::Pane(id), Self::Pane(new)] }));
            }
            Self::Pane(_) => {}
            Self::Fork(f) => f.halves.iter_mut().for_each(|h| h.split(id, beside, new)),
        }
    }

    /// The pane's neighbour takes over its place. Returns a pane in there.
    pub fn remove(&mut self, id: u64) -> Option<u64> {
        let Self::Fork(f) = self else { return None };
        for i in 0..2 {
            if f.halves[i] == Self::Pane(id) {
                *self = std::mem::replace(&mut f.halves[1 - i], Self::Pane(id));
                // The one that was closest.
                let panes = self.panes();
                return if i == 0 { panes.first() } else { panes.last() }.copied();
            }
        }
        f.halves.iter_mut().find_map(|h| h.remove(id))
    }

    /// Moves a divider to where the mouse is.
    pub fn drag(&mut self, divider: &Divider, x: f32, y: f32, gap: f32) {
        let of = divider.of;
        let part = if divider.beside { (x - of.x) / (of.w - gap).max(1.0) } else { (y - of.y) / (of.h - gap).max(1.0) };
        if let Some(f) = self.find(&divider.path) {
            f.part = part.clamp(LEAST, 1.0 - LEAST);
        }
    }

    fn find(&mut self, path: &[bool]) -> Option<&mut Fork> {
        let Self::Fork(f) = self else { return None };
        match path {
            [] => Some(f),
            [second, rest @ ..] => f.halves[usize::from(*second)].find(rest),
        }
    }

    /// Moves the nearest divider that goes the right way. False: there is none.
    pub fn grow(&mut self, id: u64, side: Way, by: f32) -> bool {
        let Self::Fork(f) = self else { return false };
        let Some(half) = f.halves.iter().position(|h| h.panes().contains(&id)) else { return false };
        if f.halves[half].grow(id, side, by) {
            return true;
        }
        let fits = f.beside == matches!(side, Way::Left | Way::Right);
        if fits {
            let by = if matches!(side, Way::Left | Way::Up) { -by } else { by };
            f.part = (f.part + by).clamp(LEAST, 1.0 - LEAST);
        }
        fits
    }

    /// Every pane as much room as the others in the same row or column.
    pub fn even(&mut self) {
        fn count(l: &Layout, beside: bool) -> usize {
            match l {
                Layout::Fork(f) if f.beside == beside => f.halves.iter().map(|h| count(h, beside)).sum(),
                _ => 1,
            }
        }
        if let Self::Fork(f) = self {
            let [a, b] = f.halves.each_ref().map(|h| count(h, f.beside) as f32);
            f.part = a / (a + b);
            f.halves.iter_mut().for_each(Self::even);
        }
    }
}

/// The closest pane on one side of another.
pub fn neighbour(places: &[(u64, Rect)], id: u64, side: Way) -> Option<u64> {
    let from = places.iter().find(|(p, _)| *p == id)?.1;
    let (cx, cy) = from.center();
    places
        .iter()
        .filter(|(p, r)| {
            let beside = r.y < from.bottom() && r.bottom() > from.y;
            let above = r.x < from.right() && r.right() > from.x;
            *p != id
                && match side {
                    Way::Left => beside && r.right() <= from.x,
                    Way::Right => beside && r.x >= from.right(),
                    Way::Up => above && r.bottom() <= from.y,
                    Way::Down => above && r.y >= from.bottom(),
                }
        })
        .min_by(|(_, a), (_, b)| {
            let far = |r: &Rect| {
                let (x, y) = r.center();
                match side {
                    Way::Left | Way::Right => (if side == Way::Left { from.x - r.right() } else { r.x - from.right() }, (y - cy).abs()),
                    Way::Up | Way::Down => (if side == Way::Up { from.y - r.bottom() } else { r.y - from.bottom() }, (x - cx).abs()),
                }
            };
            far(a).partial_cmp(&far(b)).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(p, _)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Rect = Rect { x: 0.0, y: 0.0, w: 101.0, h: 81.0 };

    /// 1 to the left, 2 over 3 to the right.
    fn three() -> Layout {
        let mut l = Layout::Pane(1);
        l.split(1, true, 2);
        l.split(2, false, 3);
        l
    }

    #[test]
    fn places_and_neighbours() {
        let (places, dividers) = three().places(ALL, 1.0);
        assert_eq!(places, [
            (1, Rect::new(0.0, 0.0, 50.0, 81.0)),
            (2, Rect::new(51.0, 0.0, 50.0, 40.0)),
            (3, Rect::new(51.0, 41.0, 50.0, 40.0)),
        ]);
        assert_eq!(dividers.iter().map(|d| d.path.len()).collect::<Vec<_>>(), [0, 1]);
        let to = |id, side| neighbour(&places, id, side);
        assert_eq!((to(1, Way::Right), to(3, Way::Left), to(3, Way::Up), to(2, Way::Down)), (Some(2), Some(1), Some(2), Some(3)));
        assert_eq!((to(1, Way::Left), to(1, Way::Up), to(2, Way::Right)), (None, None, None));
    }

    #[test]
    fn closing() {
        let mut l = three();
        assert_eq!(l.remove(1), Some(2));
        assert_eq!(l.panes(), [2, 3]);
        assert_eq!(l.remove(3), Some(2));
        assert_eq!(l, Layout::Pane(2));
        assert_eq!(l.remove(2), None);
    }

    #[test]
    fn sizes() {
        let mut l = three();
        assert!(l.grow(3, Way::Left, 0.1));
        assert!(l.grow(3, Way::Down, 0.25));
        let (places, dividers) = l.places(ALL, 1.0);
        assert_eq!((places[0].1.w, places[1].1.h), (40.0, 60.0));
        l.drag(&dividers[1], 0.0, 20.0, 1.0);
        assert_eq!(l.places(ALL, 1.0).0[1].1.h, 20.0);
        l.drag(&dividers[0], -500.0, 0.0, 1.0);
        assert_eq!(l.places(ALL, 1.0).0[0].1.w, 5.0);
        assert!(!Layout::Pane(1).grow(1, Way::Up, 0.1));
        // Three in a row.
        let mut l = Layout::Pane(1);
        l.split(1, true, 2);
        l.split(2, true, 3);
        l.even();
        let w: Vec<f32> = l.places(Rect { w: 302.0, ..ALL }, 1.0).0.iter().map(|p| p.1.w).collect();
        assert_eq!(w, [100.0, 100.0, 100.0]);
    }
}
