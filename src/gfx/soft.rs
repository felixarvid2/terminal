//! Drawing without the graphics card, and so without its driver, which takes
//! many times more memory than the rest of the program. What is drawn is the
//! same: every function here does what one in gfx.wgsl does.
//!
//! The picture of the window lies in memory that the screen can read. Only
//! what is different is drawn again.

use std::{ops::Range, sync::Arc};

use winit::{event_loop::ActiveEventLoop, window::Window};

use super::{COLOR_ATLAS, Drawn, Grid, Layer, MASK_ATLAS, Quad, Rect, Scene, Upload};
use crate::pictures::{self, Picture, Shown};

mod screen;

use screen::Screen;

/// Blue, green, red and alpha, the lowest first, multiplied with the alpha.
type Pixel = u32;

pub struct Soft {
    /// Before the window, which it belongs to: that is the order in which they
    /// go away.
    screen: Screen,
    window: Arc<Window>,
    size: (usize, usize),
    mask: Vec<u8>,
    color: Vec<Pixel>,
    /// The picture is of another size, or there is none.
    anew: bool,
}

impl Soft {
    pub fn new(events: &ActiveEventLoop, window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        Ok(Self {
            screen: Screen::new(events, &window)?,
            window,
            size: (size.width.max(1) as usize, size.height.max(1) as usize),
            // The system only gives memory for the parts that are written to.
            mask: vec![0; (MASK_ATLAS * MASK_ATLAS) as usize],
            color: vec![0; (COLOR_ATLAS * COLOR_ATLAS) as usize],
            anew: true,
        })
    }

    pub fn name(&self) -> String {
        format!("CPU ({})", self.screen.name())
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let size = (width.max(1) as usize, height.max(1) as usize);
        if self.size != size {
            (self.size, self.anew) = (size, true);
        }
    }

    pub fn upload(&mut self, uploads: impl Iterator<Item = Upload>) {
        upload(uploads, &mut self.mask, &mut self.color);
    }

    pub fn draw(&mut self, scene: &mut Scene, corner_radius: f32) -> Drawn {
        let window = Rect::new(0.0, 0.0, self.size.0 as f32, self.size.1 as f32);
        let area = if scene.all || self.anew { Some(window) } else { scene.changed().map(|r| whole(&r).intersection(&window)) };
        let Some(area) = area else {
            // The desktop may have lost what was there.
            self.screen.again();
            return Drawn::Yes;
        };
        let round = self.screen.transparent() && corner_radius > 0.0;
        let (pixels, fresh) = match self.screen.begin(self.size) {
            Ok(p) => p,
            Err(drawn) => return drawn,
        };
        let area = if fresh { window } else { area };
        paint(pixels, &window, &area, if round { corner_radius } else { 0.0 }, scene, (&self.mask, &self.color));
        self.anew = false;
        self.window.pre_present_notify();
        let drawn = self.screen.present(&area);
        scene.drawn();
        drawn
    }

    /// Gives back the memory that is only needed while much is drawn.
    pub fn rest(&mut self) {
        self.screen.rest();
    }
}

fn upload(uploads: impl Iterator<Item = Upload>, mask: &mut [u8], color: &mut [Pixel]) {
    for u in uploads {
        let (x, y, w) = (u.x as usize, u.y as usize, u.w as usize);
        for (row, y) in (y..y + u.h as usize).enumerate() {
            if u.color {
                let to = &mut color[y * COLOR_ATLAS as usize + x..][..w];
                to.iter_mut().zip(u.data[row * w * 4..].as_chunks::<4>().0).for_each(|(to, p)| *to = from_rgba(*p));
            } else {
                mask[y * MASK_ATLAS as usize + x..][..w].copy_from_slice(&u.data[row * w..][..w]);
            }
        }
    }
}

/// So many pixels are worth a thread of their own.
const SHARE: usize = 400_000;

/// A part of the window, by as many threads as it is worth. `atlas`: of
/// glyphs, and of those in colour.
fn paint(pixels: &mut [Pixel], window: &Rect, area: &Rect, radius: f32, scene: &Scene, (mask, color): (&[u8], &[Pixel])) {
    let grids: Vec<_> = scene.grids.iter().map(|g| (g.grid.borrow(), g)).collect();
    let grids: Vec<_> = grids.iter().map(|(grid, g)| Seen { grid, x: g.x, y: g.y, cell: g.cell, scale: g.scale, clip: g.clip, pictures: &g.pictures }).collect();
    let (layers, empty) = (scene.layers.each_ref().map(|l| &l[..]), !scene.covers(area));
    let width = window.w as usize;
    let [x, y] = spans(area, window);
    let draw = |pixels: &mut [Pixel], rows: Range<usize>| {
        let mut canvas = Canvas { pixels, width, top: rows.start, part: [x.clone(), rows], mask, color };
        if empty {
            canvas.clear();
        }
        canvas.quads(layers[Layer::Below as usize]);
        grids.iter().for_each(|g| canvas.grid(g));
        canvas.quads(layers[Layer::Live as usize]);
        canvas.quads(layers[Layer::Above as usize]);
        if radius > 0.0 {
            canvas.corners(radius, window);
        }
    };
    let pixels = &mut pixels[y.start * width..y.end * width];
    let shares = (x.len() * y.len() / SHARE + 1).min(4);
    let shares = if shares > 1 { shares.min(std::thread::available_parallelism().map_or(1, |n| n.get())) } else { 1 };
    let rows = y.len().div_ceil(shares).max(1);
    std::thread::scope(|threads| {
        let mut parts = pixels.chunks_mut(rows * width).enumerate().map(|(i, p)| {
            let from = y.start + i * rows;
            let to = from + p.len() / width;
            (p, from..to)
        });
        let own = parts.next();
        let draw = &draw;
        parts.for_each(|(p, rows)| drop(threads.spawn(move || draw(p, rows))));
        own.into_iter().for_each(|(p, rows)| draw(p, rows));
    });
}

/// A terminal's place in the window, as in `Placed`.
struct Seen<'a> {
    grid: &'a Grid,
    x: f32,
    y: f32,
    cell: (f32, f32),
    scale: f32,
    clip: Rect,
    pictures: &'a [(Shown, Quad)],
}

/// Whole pixels around it.
fn whole(r: &Rect) -> Rect {
    let (x, y) = (r.x.floor(), r.y.floor());
    Rect::new(x, y, r.right().ceil() - x, r.bottom().ceil() - y)
}

/// The pixels whose middles are inside both.
fn spans(r: &Rect, clip: &Rect) -> [Range<usize>; 2] {
    let r = r.intersection(clip);
    let edge = |n: f32| (n - 0.5).ceil().max(0.0) as usize;
    let span = |from: f32, to: f32| edge(from)..edge(to).max(edge(from));
    [span(r.x, r.right()), span(r.y, r.bottom())]
}

/// The part that is in both. It is never outside of `within`, even if there is
/// nothing in it.
fn meet(part: &[Range<usize>; 2], within: &[Range<usize>; 2]) -> [Range<usize>; 2] {
    [0, 1].map(|i| {
        let Range { start, end } = within[i];
        let from = part[i].start.clamp(start, end);
        from..part[i].end.clamp(from, end)
    })
}

fn from_rgba([r, g, b, a]: [u8; 4]) -> Pixel {
    u32::from_le_bytes([b, g, r, a])
}

/// A colour multiplied with its alpha.
fn multiplied([r, g, b, a]: [u8; 4]) -> Pixel {
    let m = |c: u8| ((u32::from(c) * u32::from(a) + 127) / 255) as u8;
    from_rgba([m(r), m(g), m(b), a])
}

/// The four bytes with room between them, to be counted with all at once.
#[inline(always)]
fn spread(p: Pixel) -> u64 {
    let p = u64::from(p);
    (p | p << 24) & 0x00ff_00ff_00ff_00ff
}

/// Each divided by 255, and together again.
#[inline(always)]
fn gather(n: u64) -> Pixel {
    let n = n + 0x0080_0080_0080_0080;
    let n = ((n + ((n >> 8) & 0x00ff_00ff_00ff_00ff)) >> 8) & 0x00ff_00ff_00ff_00ff;
    (n | n >> 24) as u32
}

/// So much, of 255, of a pixel.
#[inline(always)]
fn times(p: Pixel, m: u32) -> Pixel {
    gather(spread(p) * u64::from(m))
}

#[inline(always)]
fn over(below: Pixel, p: Pixel) -> Pixel {
    p + times(below, 255 - (p >> 24))
}

/// `over(below, times(p, m))`, rounded once. `p` covers all, or little is lost.
#[inline(always)]
fn through(below: Pixel, p: Pixel, m: u8) -> Pixel {
    let m = u32::from(m);
    let covered = ((p >> 24) * m + 127) / 255;
    gather(spread(p) * u64::from(m) + spread(below) * u64::from(255 - covered))
}

fn to_floats(p: Pixel) -> [f32; 4] {
    p.to_le_bytes().map(f32::from)
}

fn from_floats(p: [f32; 4]) -> Pixel {
    u32::from_le_bytes(p.map(|c| (c + 0.5) as u8))
}

/// Between four neighbours, or eight.
fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Distance to a rounded rectangle, negative inside.
fn rounded(at: (f32, f32), size: (f32, f32), radius: f32) -> f32 {
    let q = ((at.0 - size.0 * 0.5).abs() - size.0 * 0.5 + radius, (at.1 - size.1 * 0.5).abs() - size.1 * 0.5 + radius);
    let out = (q.0.max(0.0), q.1.max(0.0));
    (out.0 * out.0 + out.1 * out.1).sqrt() + q.0.max(q.1).min(0.0) - radius
}

/// Where to read for a pixel: two neighbours, and how far it is between them.
fn between(at: f32, most: usize) -> (usize, usize, f32) {
    let at = (at - 0.5).clamp(0.0, (most - 1) as f32);
    let low = at as usize;
    (low, (low + 1).min(most - 1), at - low as f32)
}

struct Canvas<'a> {
    /// From this row on.
    pixels: &'a mut [Pixel],
    top: usize,
    width: usize,
    /// Nothing is drawn outside.
    part: [Range<usize>; 2],
    mask: &'a [u8],
    color: &'a [Pixel],
}

impl Canvas<'_> {
    fn row(&mut self, y: usize, x: &Range<usize>) -> &mut [Pixel] {
        &mut self.pixels[(y - self.top) * self.width..][x.clone()]
    }

    fn clear(&mut self) {
        for y in self.part[1].clone() {
            let x = self.part[0].clone();
            self.row(y, &x).fill(0);
        }
    }

    fn quads(&mut self, quads: &[Quad]) {
        quads.iter().for_each(|q| self.quad(q));
    }

    fn quad(&mut self, q: &Quad) {
        let r = Rect::new(q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
        let clip = Rect::new(q.clip[0], q.clip[1], (q.clip[2] - q.clip[0]).max(0.0), (q.clip[3] - q.clip[1]).max(0.0));
        let part = meet(&spans(&r, &clip), &self.part);
        if part.iter().any(Range::is_empty) {
            return;
        }
        let color = multiplied(q.color);
        let size = (r.w, r.h);
        match q.kind {
            1 | 2 => self.sprite(&r, &part, q.uv, color, q.kind == 2),
            3 => {
                let (radius, reach) = (q.shape[0], q.shape[1]);
                let inner = (r.w - 2.0 * reach, r.h - 2.0 * reach);
                self.shaded(&part, |x, y| {
                    let d = rounded((x - r.x - reach, y - r.y - reach), inner, radius);
                    let t = (1.0 - d / reach).clamp(0.0, 1.0);
                    times(color, (t * t * 255.0 + 0.5) as u32)
                });
            }
            4 => {
                let (thick, length) = (q.shape[0], q.shape[1]);
                let height = (r.h - thick) * 0.5;
                const TURN: f32 = std::f32::consts::TAU;
                for x in part[0].clone() {
                    let phase = (q.uv[0] + (x as f32 + 0.5 - r.x) / r.w * q.uv[2]) / length * TURN;
                    let (sin, cos) = phase.sin_cos();
                    let (middle, slope) = (r.h * 0.5 + sin * height, cos * height * TURN / length);
                    let steep = (1.0 + slope * slope).sqrt();
                    self.shaded(&[x..x + 1, part[1].clone()], |_, y| {
                        let d = (y - r.y - middle).abs() / steep - thick * 0.5;
                        times(color, ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u32)
                    });
                }
            }
            _ if q.shape[0] <= 0.0 && q.shape[1] <= 0.0 => self.fill(&part, color),
            _ => {
                let (radius, width) = (q.shape[0], q.shape[1]);
                let border = to_floats(multiplied(q.border));
                let inside = to_floats(color);
                let at = move |x: f32, y: f32| {
                    let d = rounded((x - r.x, y - r.y), size, radius);
                    let covers = (0.5 - d).clamp(0.0, 1.0);
                    let c = if width <= 0.0 { inside } else { mix(border, inside, (0.5 - (d + width)).clamp(0.0, 1.0)) };
                    from_floats(c.map(|c| c * covers))
                };
                // In the middle there is one colour.
                let edge = radius.max(width) + 1.0;
                let middle = meet(&spans(&r.inset(edge, edge), &clip), &part);
                if middle.iter().any(Range::is_empty) {
                    return self.shaded(&part, at);
                }
                let [x, y] = &part;
                self.shaded(&[x.clone(), y.start..middle[1].start], at);
                self.shaded(&[x.clone(), middle[1].end..y.end], at);
                self.shaded(&[x.start..middle[0].start, middle[1].clone()], at);
                self.shaded(&[middle[0].end..x.end, middle[1].clone()], at);
                self.fill(&middle, color);
            }
        }
    }

    fn fill(&mut self, part: &[Range<usize>; 2], color: Pixel) {
        if color >> 24 == 0 {
            return;
        }
        for y in part[1].clone() {
            let row = self.row(y, &part[0]);
            if color >> 24 == 255 {
                row.fill(color);
            } else {
                row.iter_mut().for_each(|p| *p = over(*p, color));
            }
        }
    }

    /// A colour of its own for each pixel, from where its middle is.
    fn shaded(&mut self, part: &[Range<usize>; 2], color: impl Fn(f32, f32) -> Pixel) {
        for y in part[1].clone() {
            let row = self.row(y, &part[0]);
            for (x, p) in part[0].clone().zip(row) {
                *p = over(*p, color(x as f32 + 0.5, y as f32 + 0.5));
            }
        }
    }

    /// From an atlas. `part`: what is seen of it.
    fn sprite(&mut self, r: &Rect, part: &[Range<usize>; 2], uv: [f32; 4], color: Pixel, emoji: bool) {
        let even = |n: f32| (n - n.round()).abs() < 1.0 / 512.0;
        let alpha = color >> 24;
        if r.w == uv[2] && r.h == uv[3] && even(r.x) && even(r.y) {
            // Pixel for pixel, as nearly all of them are.
            let from = |at: usize, r: f32, uv: f32| (at as i64 - r.round() as i64 + uv as i64) as usize;
            let (u, n) = (from(part[0].start, r.x, uv[0]), part[0].len());
            for y in part[1].clone() {
                let v = from(y, r.y, uv[1]);
                let to = &mut self.pixels[(y - self.top) * self.width + part[0].start..][..n];
                if emoji {
                    let from = &self.color[v * COLOR_ATLAS as usize + u..][..n];
                    to.iter_mut().zip(from).for_each(|(to, p)| *to = over(*to, times(*p, alpha)));
                } else {
                    glyph_row(to, &self.mask[v * MASK_ATLAS as usize + u..][..n], color);
                }
            }
            return;
        }
        let (mask, colors) = (self.mask, self.color);
        self.shaded(part, |x, y| {
            let size = if emoji { COLOR_ATLAS } else { MASK_ATLAS } as usize;
            let (u0, u1, s) = between(uv[0] + (x - r.x) / r.w * uv[2], size);
            let (v0, v1, t) = between(uv[1] + (y - r.y) / r.h * uv[3], size);
            if emoji {
                let at = |u, v: usize| to_floats(colors[v * size + u]);
                let c = mix(mix(at(u0, v0), at(u1, v0), s), mix(at(u0, v1), at(u1, v1), s), t);
                times(from_floats(c), alpha)
            } else {
                let at = |u, v: usize| f32::from(mask[v * size + u]);
                let (a, b) = (at(u0, v0) + (at(u1, v0) - at(u0, v0)) * s, at(u0, v1) + (at(u1, v1) - at(u0, v1)) * s);
                times(color, (a + (b - a) * t + 0.5) as u32)
            }
        });
    }

    /// Pixel for pixel, from the atlas.
    fn glyph(&mut self, (left, top): (i32, i32), [u, v, w, h]: [u16; 4], color: Pixel) {
        // What is seen of it.
        let seen = |from: i32, n: u16, part: &Range<usize>| {
            let start = from.max(part.start as i32);
            (start, (from + i32::from(n)).min(part.end as i32) - start)
        };
        let ((x, n), (y, rows)) = (seen(left, w, &self.part[0]), seen(top, h, &self.part[1]));
        if n <= 0 || rows <= 0 {
            return;
        }
        let from = (usize::from(v) + (y - top) as usize) * MASK_ATLAS as usize + usize::from(u) + (x - left) as usize;
        let to = (y as usize - self.top) * self.width + x as usize;
        let to = self.pixels[to..].chunks_mut(self.width);
        for (to, mask) in to.zip(self.mask[from..].chunks(MASK_ATLAS as usize)).take(rows as usize) {
            glyph_row(&mut to[..n as usize], &mask[..n as usize], color);
        }
    }

    fn grid(&mut self, g: &Seen) {
        let grid = g.grid;
        let clip = g.clip.round();
        let all = self.part.clone();
        // Not outside of the pane, also what reaches out of its cell.
        self.part = meet(&spans(&clip, &clip), &all);
        if grid.rows() > 0 && !self.part.iter().any(Range::is_empty) {
            let (w, h) = (g.cell.0 * g.scale, g.cell.1 * g.scale);
            let row = |y: usize, more: f32| (((y as f32 - g.y) / h + more).max(0.0) as usize).min(grid.rows());
            let rows = row(self.part[1].start, -1.0)..row(self.part[1].end, 2.0);
            // Pictures lie below the backgrounds, between them and the text,
            // or on top.
            self.pictures(g, 0);
            for row in rows.clone() {
                let slot = grid.slot(row);
                let cells = &grid.cells[slot * grid.columns..][grid.used[slot][0].clone()];
                for run in cells.chunk_by(|a, b| a.bg == b.bg) {
                    if run[0].bg[3] > 0 {
                        let r = Rect::new(g.x + f32::from(run[0].at[0]) * w, g.y + row as f32 * h, run.len() as f32 * w, h);
                        let part = meet(&spans(&r, &clip), &self.part);
                        self.fill(&part, multiplied(run[0].bg));
                    }
                }
            }
            self.pictures(g, 1);
            // Nearly always everything is in whole pixels.
            let whole = |n: f32| (n.fract() == 0.0 && n.abs() < 1e5).then_some(n as i32);
            let place = (whole(g.x), whole(g.y), whole(w), whole(h));
            let place = if let (1.0, (Some(x), Some(y), Some(w), Some(h))) = (g.scale, place) { Some((x, y, w, h)) } else { None };
            for row in rows {
                let slot = grid.slot(row);
                let mut color = ([0; 4], 0);
                for c in grid.cells[slot * grid.columns..][grid.used[slot][1].clone()].iter().filter(|c| c.kind != 0) {
                    if color.0 != c.fg {
                        color = (c.fg, multiplied(c.fg));
                    }
                    if let Some((left, top, w, h)) = place && c.kind != 2 {
                        let at = (left + i32::from(c.at[0]) * w + i32::from(c.offset[0]), top + row as i32 * h + i32::from(c.offset[1]));
                        self.glyph(at, c.uv, color.1);
                        continue;
                    }
                    let (x, y) = (f32::from(c.at[0]) * w + f32::from(c.offset[0]) * g.scale, row as f32 * h + f32::from(c.offset[1]) * g.scale);
                    let uv = c.uv.map(f32::from);
                    let r = Rect::new(g.x + x, g.y + y, uv[2] * g.scale, uv[3] * g.scale);
                    let part = meet(&spans(&r, &clip), &self.part);
                    if !part.iter().any(Range::is_empty) {
                        self.sprite(&r, &part, uv, color.1, c.kind == 2);
                    }
                }
            }
            self.pictures(g, 2);
        }
        self.part = all;
    }

    fn pictures(&mut self, g: &Seen, level: usize) {
        for (p, q) in g.pictures.iter().filter(|(p, _)| pictures::level(p.z) == level) {
            let r = Rect::new(q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
            let clip = Rect::new(q.clip[0], q.clip[1], (q.clip[2] - q.clip[0]).max(0.0), (q.clip[3] - q.clip[1]).max(0.0));
            let part = meet(&spans(&r, &clip), &self.part);
            if !part.iter().any(Range::is_empty) && !p.picture.levels.is_empty() {
                self.picture(&r, &part, q.uv, &p.picture);
            }
        }
    }

    /// `uv`: the part of the picture that is shown, from 0 to 1.
    fn picture(&mut self, r: &Rect, part: &[Range<usize>; 2], uv: [f32; 4], picture: &Picture) {
        let first = &picture.levels[0];
        // How many of the picture's pixels there are for one here.
        let step = (uv[2] * first.w as f32 / r.w).max(uv[3] * first.h as f32 / r.h);
        let level = step.log2().clamp(0.0, (picture.levels.len() - 1) as f32);
        let near = &picture.levels[level as usize];
        let far = picture.levels.get(level as usize + 1).filter(|_| level.fract() > 1.0 / 256.0);
        let columns = |w: u32| -> Vec<_> {
            part[0].clone().map(|x| between((uv[0] + (x as f32 + 0.5 - r.x) / r.w * uv[2]) * w as f32, w as usize)).collect()
        };
        let (near_columns, far_columns) = (columns(near.w), far.map(|l| columns(l.w)));
        for y in part[1].clone() {
            let v = uv[1] + (y as f32 + 0.5 - r.y) / r.h * uv[3];
            let read = |l: &pictures::Level, columns: &[(usize, usize, f32)], i: usize| {
                let (v0, v1, t) = between(v * l.h as f32, l.h as usize);
                let (u0, u1, s) = columns[i];
                let at = |u: usize, v: usize| l.pixels[(v * l.w as usize + u) * 4..].first_chunk::<4>().map_or([0.0; 4], |p| p.map(f32::from));
                if s == 0.0 && t == 0.0 { at(u0, v0) } else { mix(mix(at(u0, v0), at(u1, v0), s), mix(at(u0, v1), at(u1, v1), s), t) }
            };
            for (i, to) in self.row(y, &part[0]).iter_mut().enumerate() {
                let mut c = read(near, &near_columns, i);
                if let (Some(far), Some(columns)) = (far, &far_columns) {
                    c = mix(c, read(far, columns, i), level.fract());
                }
                let [r, g, b, a] = c;
                *to = over(*to, from_floats([b, g, r, a]));
            }
        }
    }

    /// The window's rounded corners: less of what is there.
    fn corners(&mut self, radius: f32, window: &Rect) {
        let r = radius.ceil();
        for (x, y) in [(0.0, 0.0), (window.w - r, 0.0), (0.0, window.h - r), (window.w - r, window.h - r)] {
            let part = meet(&spans(&Rect::new(x, y, r, r), window), &self.part);
            for y in part[1].clone() {
                for (x, p) in part[0].clone().zip(self.row(y, &part[0])) {
                    let d = rounded((x as f32 + 0.5, y as f32 + 0.5), (window.w, window.h), radius);
                    *p = times(*p, ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
                }
            }
        }
    }
}

/// A row of a glyph, in one colour.
#[inline]
fn glyph_row(to: &mut [Pixel], mask: &[u8], color: Pixel) {
    let (fours, to) = to.as_chunks_mut::<4>();
    let (masks, mask) = mask.as_chunks::<4>();
    for (to, m) in fours.iter_mut().zip(masks) {
        // Most of it is empty.
        if *m != [0; 4] {
            four(to, *m, color);
        }
    }
    for (to, m) in to.iter_mut().zip(mask) {
        if *m != 0 {
            *to = through(*to, color, *m);
        }
    }
}

/// `through` for four pixels at once.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn four(to: &mut [Pixel; 4], mask: [u8; 4], color: Pixel) {
    use std::arch::x86_64::*;
    // SAFETY: every x86-64 processor can do this, and `to` is as large as what
    // is read and written.
    unsafe {
        let zero = _mm_setzero_si128();
        // Each divided by 255.
        let scaled = |n| {
            let n = _mm_add_epi16(n, _mm_set1_epi16(128));
            _mm_srli_epi16::<8>(_mm_add_epi16(n, _mm_srli_epi16::<8>(n)))
        };
        let below = _mm_loadu_si128(to.as_ptr().cast());
        let color = _mm_unpacklo_epi8(_mm_set1_epi32(color as i32), zero);
        let alpha = _mm_shufflehi_epi16::<0xff>(_mm_shufflelo_epi16::<0xff>(color));
        // Each of the masks four times.
        let m = _mm_cvtsi32_si128(i32::from_ne_bytes(mask));
        let m = _mm_unpacklo_epi8(m, m);
        let m = _mm_unpacklo_epi16(m, m);
        let half = |below, m| {
            let left = _mm_sub_epi16(_mm_set1_epi16(255), scaled(_mm_mullo_epi16(alpha, m)));
            scaled(_mm_add_epi16(_mm_mullo_epi16(color, m), _mm_mullo_epi16(below, left)))
        };
        let low = half(_mm_unpacklo_epi8(below, zero), _mm_unpacklo_epi8(m, zero));
        let high = half(_mm_unpackhi_epi8(below, zero), _mm_unpackhi_epi8(m, zero));
        _mm_storeu_si128(to.as_mut_ptr().cast(), _mm_packus_epi16(low, high));
    }
}

#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
fn four(to: &mut [Pixel; 4], mask: [u8; 4], color: Pixel) {
    to.iter_mut().zip(mask).for_each(|(to, m)| *to = through(*to, color, m));
}

/// Draws without a window, for the measurements in bench.rs.
#[cfg(test)]
pub struct Paper {
    pixels: Vec<Pixel>,
    size: (usize, usize),
    mask: Vec<u8>,
    color: Vec<Pixel>,
}

#[cfg(test)]
impl Paper {
    pub fn new(size: (usize, usize)) -> Self {
        Self { pixels: vec![0; size.0 * size.1], size, mask: vec![0; (MASK_ATLAS * MASK_ATLAS) as usize], color: vec![0; (COLOR_ATLAS * COLOR_ATLAS) as usize] }
    }

    pub fn draw(&mut self, scene: &Scene, uploads: Vec<Upload>, area: Option<Rect>) {
        upload(uploads.into_iter(), &mut self.mask, &mut self.color);
        let window = Rect::new(0.0, 0.0, self.size.0 as f32, self.size.1 as f32);
        paint(&mut self.pixels, &window, &area.unwrap_or(window), 10.0, scene, (&self.mask, &self.color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Rgba;

    #[test]
    fn nothing_outside() {
        let mut paper = Paper::new((60, 40));
        let mut scene = Scene::new();
        let white = Rgba([255; 4]);
        // Everywhere around the window, and partly in it.
        for (x, y) in [-90.0, -10.5, 30.0, 55.5, 200.0].into_iter().flat_map(|x| [-70.0, -3.0, 20.0, 39.0, 300.0].map(|y| (x, y))) {
            for (w, h) in [(0.0, 0.0), (3.0, 4.0), (30.0, 25.0), (500.0, 700.0)] {
                scene.rect(Rect::new(x, y, w, h), white);
                scene.rounded(Rect::new(x, y, w, h), 5.0, white);
            }
        }
        paper.draw(&scene, Vec::new(), None);
        // Less than the whole: the rest stays.
        let mut paper = Paper::new((60, 40));
        paper.draw(&scene, Vec::new(), Some(Rect::new(10.0, 12.0, 3.0, 2.0)));
        let drawn: Vec<_> = (0..60 * 40).filter(|i| paper.pixels[*i] != 0).map(|i| (i % 60, i / 60)).collect();
        assert_eq!(drawn, [(10, 12), (11, 12), (12, 12), (10, 13), (11, 13), (12, 13)]);
    }

    #[test]
    fn blending() {
        // Within one step of what it should be, for every amount.
        for a in 0..=255u32 {
            for (below, above) in [(0u32, 255u32), (255, 0), (17, 200), (128, 128)] {
                let (b, p) = (0xff00_0000 | (below * 0x01_0101), 0xff00_0000 | (above * 0x01_0101));
                let right = (above * a + below * (255 - a)) as f32 / 255.0;
                for out in [through(b, p, a as u8), over(b, times(p, a))] {
                    assert_eq!(out >> 24, 255);
                    assert!((0..3).all(|i| ((out >> (8 * i) & 255) as f32 - right).abs() <= 1.01), "{below} {above} {a}: {out:x} {right}");
                }
            }
        }
    }

    #[test]
    fn four_at_once() {
        for color in [0xffff_ffff, 0xff12_80fe, 0x8040_1080, 0x0100_0001, 0] {
            for m in 0..=255u8 {
                let below = [0xff00_0000, 0xffff_ffff, 0xff30_60c0, 0x8020_4080];
                let mask = [m, 255 - m, m / 2, 255];
                let mut to = below;
                four(&mut to, mask, color);
                for (i, to) in to.iter().enumerate() {
                    let right = through(below[i], color, mask[i]);
                    let near = |a: u32, b: u32| a.to_le_bytes().iter().zip(b.to_le_bytes()).all(|(a, b)| a.abs_diff(b) <= 1);
                    assert!(near(*to, right), "{color:x} {}: {to:x} {right:x}", mask[i]);
                }
            }
        }
    }

    #[test]
    fn as_many_threads_as_you_like() {
        // The same picture, however it was divided.
        let mut scene = Scene::new();
        scene.rect(Rect::new(0.0, 0.0, 2000.0, 1000.0), Rgba([20, 30, 40, 255]));
        for i in 0..40 {
            let i = i as f32;
            scene.rounded(Rect::new(i * 47.3, i * 21.7, 300.0, 90.5), 12.0, Rgba([200, i as u8 * 5, 90, 120]));
        }
        let mut whole = Paper::new((2000, 1000));
        whole.draw(&scene, Vec::new(), None);
        let mut parts = Paper::new((2000, 1000));
        for y in 0..10 {
            parts.draw(&scene, Vec::new(), Some(Rect::new(0.0, y as f32 * 100.0, 2000.0, 100.0)));
        }
        assert!(whole.pixels == parts.pixels);
    }
}
