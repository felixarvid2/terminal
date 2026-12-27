//! The pictures of a terminal that goes on in another process.

use std::{
    collections::HashMap,
    sync::{Arc, atomic::Ordering},
};

use super::{Held, LARGEST, Picture, Pictures, Placed, Virtual, fits};
use crate::pack::{Reader, Writer};

impl Pictures {
    /// None of this is large if there are no pictures.
    pub fn save(&self, w: &mut Writer) {
        // Each one once, however many places it has.
        let mut numbers: HashMap<u64, usize> = HashMap::new();
        let mut all: Vec<&Arc<Picture>> = Vec::new();
        let held = self.held.iter().flat_map(|h| [&h.picture].into_iter().chain(h.film.iter().flat_map(|f| f.pictures())));
        for p in held.chain(self.placed.iter().flatten().map(|p| &p.picture)) {
            numbers.entry(p.key).or_insert_with(|| {
                all.push(p);
                all.len() - 1
            });
        }
        let number = |p: &Arc<Picture>| numbers[&p.key];
        w.list(all.iter(), |w, p| {
            w.number(p.levels[0].w);
            w.number(p.levels[0].h);
            w.bytes(&p.levels[0].pixels);
        });
        w.list(self.held.iter(), |w, h| {
            w.number(h.id);
            w.number(h.number);
            w.number(number(&h.picture));
            w.maybe(h.film.as_deref(), |w, f| f.save(w, number));
        });
        for placed in &self.placed {
            w.list(placed.iter(), |w, p| {
                // Those that are written down in `Places` know them by these.
                w.number(p.key);
                w.number(number(&p.picture));
                w.number(p.id);
                w.number(p.placement);
                w.signed(p.line);
                [p.column, p.columns, p.rows].into_iter().for_each(|n| w.number(n));
                p.inside.iter().chain(&p.part).for_each(|n| w.float(*n));
                w.signed(p.z.into());
                w.flag(p.sixel);
            });
        }
        w.list(self.virtuals.iter(), |w, v| {
            w.number(v.id);
            w.number(v.placement);
            w.number(v.columns);
            w.number(v.rows);
        });
        w.number(self.chosen);
        w.float(self.cell_shape);
    }

    pub fn load(r: &mut Reader) -> Option<Self> {
        let all = r.list(|r| {
            let (w, h): (u32, u32) = (r.number()?, r.number()?);
            let pixels = r.bytes()?;
            (fits(w as usize, h as usize) && pixels.len() == 4 * w as usize * h as usize && pixels.len() <= LARGEST)
                .then(|| Arc::new(Picture::new(w, h, pixels.to_vec())))
        })?;
        let picture = |r: &mut Reader| all.get(r.number::<usize>()?).cloned();
        let held = r.list(|r| Some(Held { id: r.number()?, number: r.number()?, picture: picture(r)?, film: r.maybe(|r| super::film::Film::load(r, picture))? }))?;
        let mut placed = || {
            r.list(|r| {
                let key: u64 = r.number()?;
                // New ones must be others.
                super::LAST.fetch_max(key.checked_add(1)?, Ordering::Relaxed);
                let mut p = Placed {
                    key,
                    picture: picture(r)?,
                    id: r.number()?,
                    placement: r.number()?,
                    line: r.signed()?,
                    column: r.number()?,
                    columns: r.number()?,
                    rows: r.number()?,
                    inside: [0.0; 4],
                    part: [0.0; 4],
                    z: 0,
                    sixel: false,
                };
                for n in p.inside.iter_mut().chain(&mut p.part) {
                    *n = r.float().filter(|n| n.is_finite())?;
                }
                (p.z, p.sixel) = (r.signed()?.try_into().ok()?, r.flag()?);
                Some(p)
            })
        };
        let placed = [placed()?, placed()?];
        let virtuals = r.list(|r| Some(Virtual { id: r.number()?, placement: r.number()?, columns: r.number()?, rows: r.number()? }))?;
        let (chosen, cell_shape) = (r.number()?, r.float().filter(|n| n.is_finite())?);
        let sixels = placed.iter().flatten().any(|p| p.sixel);
        Some(Self { held, placed, virtuals, chosen, cell_shape, sixels })
    }
}
