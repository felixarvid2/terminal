//! Drawing with the GPU, through wgpu: Vulkan, or OpenGL where there is no
//! Vulkan. The window is lists of rectangles (gfx.wgsl): what is around the
//! terminals, the terminals' cells, and what moves on top of them.
//!
//! All of it stays on the card between two pictures. Only what has changed
//! is sent there, and only the part of the window where something is
//! different is drawn again, into a picture of the window (`canvas`) that is
//! then copied to the screen. When everything is new it goes there directly.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::HashMap,
    ops::Range,
    path::Path,
    rc::Rc,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread::JoinHandle,
};

use bytemuck::{Pod, Zeroable};
use wgpu::*;
use winit::{event_loop::ActiveEventLoop, window::Window};

use crate::{
    config,
    pictures::{self, Picture, Shown},
    theme::Rgba,
};

pub mod soft;

use soft::Soft;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn inset(&self, x: f32, y: f32) -> Self {
        Self::new(self.x + x, self.y + y, self.w - 2.0 * x, self.h - 2.0 * y)
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    /// The least rectangle around both.
    pub fn union(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Self::new(x, y, self.right().max(other.right()) - x, self.bottom().max(other.bottom()) - y)
    }

    pub fn intersection(&self, other: &Self) -> Self {
        let (x, y) = (self.x.max(other.x), self.y.max(other.y));
        Self::new(x, y, (self.right().min(other.right()) - x).max(0.0), (self.bottom().min(other.bottom()) - y).max(0.0))
    }

    /// On whole pixels, so that edges are sharp.
    pub fn round(&self) -> Self {
        let (x, y) = (self.x.round(), self.y.round());
        Self::new(x, y, self.right().round() - x, self.bottom().round() - y)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Quad {
    rect: [f32; 4],
    uv: [f32; 4],
    clip: [f32; 4],
    color: [u8; 4],
    border: [u8; 4],
    shape: [f32; 2],
    kind: u32,
}

const ATTRIBUTES: [VertexAttribute; 7] = vertex_attr_array![
    0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Float32x2, 6 => Uint32
];

/// Where a glyph is in its atlas, and where it goes relative to its origin
/// on the baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    pub uv: [f32; 4],
    pub left: f32,
    pub top: f32,
    /// In the colour atlas (emoji): drawn as it is, not in the text's colour.
    pub color: bool,
}

/// A cell of a terminal: its background and its character.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, PartialEq, Debug, Default)]
pub struct Cell {
    /// Column, and the row's slot in its `Grid`.
    pub at: [u16; 2],
    /// Where the glyph is in its atlas, and its size.
    pub uv: [u16; 4],
    /// From the cell's corner to the glyph's.
    pub offset: [i16; 2],
    pub fg: [u8; 4],
    /// Clear where the window's background shows.
    pub bg: [u8; 4],
    /// 0: no glyph, 1: in the text's colour, 2: a picture (emoji).
    pub kind: u32,
}

const CELL_ATTRIBUTES: [VertexAttribute; 6] = vertex_attr_array![
    0 => Uint16x2, 1 => Uint16x4, 2 => Sint16x2, 3 => Unorm8x4, 4 => Unorm8x4, 5 => Uint32
];

/// The cells of a terminal, here and on the card.
#[derive(Default)]
pub struct Grid {
    cells: Vec<Cell>,
    columns: usize,
    /// The slot of the uppermost row. The next one is in the next slot, and
    /// the first slot comes after the last: rows stay where they are when
    /// the text scrolls.
    first: usize,
    /// In each slot, the columns from the first to the last one that has a
    /// background, and the same for characters.
    used: Vec<[Range<usize>; 2]>,
    /// Slots that the card does not have yet.
    dirty: Vec<bool>,
    /// Rows that look different since the last picture.
    changed: Option<Range<usize>>,
    /// Its cells, its place, how the shader finds that, and which `Gpu`.
    card: Option<(Buffer, Buffer, BindGroup, u32)>,
    place: [f32; 8],
}

fn grow(range: &mut Option<Range<usize>>, row: usize) {
    *range = Some(range.as_ref().map_or(row..row + 1, |r| r.start.min(row)..r.end.max(row + 1)));
}

impl Grid {
    pub fn resize(&mut self, columns: usize, rows: usize) {
        if self.columns != columns || self.cells.len() != columns * rows {
            self.columns = columns;
            self.cells = vec![Cell::default(); columns * rows];
            (self.first, self.dirty) = (0, vec![true; rows]);
            self.used = vec![[0..0, 0..0]; rows];
            self.changed = Some(0..rows);
        }
    }

    fn rows(&self) -> usize {
        self.dirty.len()
    }

    pub fn slot(&self, row: usize) -> usize {
        (self.first + row) % self.rows().max(1)
    }

    /// The rows have moved up this much. New ones are to be set.
    pub fn scroll(&mut self, by: i64) {
        if by != 0 {
            let rows = self.rows();
            self.first = (self.first as i64 + by).rem_euclid(rows as i64) as usize;
            self.changed = Some(0..rows);
        }
    }

    /// Where these rows' cells are: in one piece or two.
    fn pieces(&self, rows: Range<usize>) -> [Range<usize>; 2] {
        let (all, from, to) = (self.rows(), self.first + rows.start, self.first + rows.end);
        [from.min(all)..to.min(all), from.max(all) - all..to.max(all) - all].map(|r| r.start * self.columns..r.end * self.columns)
    }

    /// The cells in a piece that there is something to draw for, 0: their
    /// backgrounds, 1: their characters. Not a draw call for every row: small
    /// gaps are drawn too.
    fn runs(&self, piece: &Range<usize>, what: usize, mut draw: impl FnMut(Range<u32>)) {
        const GAP: usize = 64;
        let columns = self.columns.max(1);
        let mut run = 0..0;
        for (slot, used) in self.used.iter().enumerate().take(piece.end / columns).skip(piece.start / columns) {
            let used = &used[what];
            if used.is_empty() {
                continue;
            }
            let (from, to) = (slot * columns + used.start, slot * columns + used.end);
            if run.is_empty() || from > run.end + GAP {
                if !run.is_empty() {
                    draw(run.start as u32..run.end as u32);
                }
                run.start = from;
            }
            run.end = to;
        }
        if !run.is_empty() {
            draw(run.start as u32..run.end as u32);
        }
    }

    /// Whether the row was different.
    #[inline(never)]
    pub fn set(&mut self, row: usize, cells: &[Cell]) -> bool {
        let slot = self.slot(row);
        let old = &mut self.cells[slot * self.columns..][..self.columns];
        if old == cells {
            return false;
        }
        old.copy_from_slice(cells);
        let used = |is: fn(&Cell) -> bool| cells.iter().position(is).map_or(0..0, |from| from..cells.iter().rposition(is).map_or(0, |to| to + 1));
        self.used[slot] = [used(|c| c.bg[3] > 0), used(|c| c.kind != 0)];
        self.touch(row);
        self.dirty[slot] = true;
        true
    }

    /// What the rows show, from the top down.
    #[cfg(test)]
    pub fn shown(&self) -> Vec<Cell> {
        self.pieces(0..self.rows()).into_iter().flat_map(|p| &self.cells[p]).enumerate().map(|(i, c)| {
            let row = i / self.columns;
            assert_eq!(c.at, [(i % self.columns) as u16, self.slot(row) as u16]);
            Cell { at: [c.at[0], row as u16], ..*c }
        }).collect()
    }

    /// Something on top of the row is different.
    pub fn touch(&mut self, row: usize) {
        grow(&mut self.changed, row);
    }
}

/// A terminal's place in the window.
struct Placed {
    grid: Rc<RefCell<Grid>>,
    x: f32,
    y: f32,
    cell: (f32, f32),
    scale: f32,
    clip: Rect,
    pictures: Vec<(Shown, Quad)>,
}

impl Placed {
    /// Where the rows are, with room for glyphs that reach into the next ones.
    fn rows(&self, rows: &Range<usize>) -> Rect {
        let h = self.cell.1 * self.scale;
        Rect::new(self.clip.x, self.y + (rows.start as f32 - 1.0) * h, self.clip.w, (rows.len() + 2) as f32 * h).intersection(&self.clip)
    }
}

/// What lies on what.
#[derive(Clone, Copy, PartialEq)]
pub enum Layer {
    /// Under the terminals.
    Below,
    /// On top of them, and drawn anew every time: cursors, underlines.
    Live,
    /// Everything else in the window.
    Above,
}

/// What to draw, back to front, in pixels.
pub struct Scene {
    layers: [Vec<Quad>; 3],
    /// `Live` in the last picture.
    before: Vec<Quad>,
    grids: Vec<Placed>,
    /// The pictures in the last picture of the window.
    pictures_before: Vec<(u64, Quad)>,
    layer: Layer,
    /// Everything is new, not just what is live.
    all: bool,
    clips: Vec<Rect>,
    /// For the miniatures of the tabs: scale, then move.
    transform: (f32, f32, f32),
}

const EVERYWHERE: Rect = Rect::new(-1e6, -1e6, 2e6, 2e6);

impl Scene {
    pub fn new() -> Self {
        Self {
            layers: Default::default(), before: Vec::new(), grids: Vec::new(), pictures_before: Vec::new(), layer: Layer::Below, all: true, clips: Vec::new(),
            transform: (1.0, 0.0, 0.0),
        }
    }

    pub fn clear(&mut self) {
        self.layers.iter_mut().for_each(Vec::clear);
        self.grids.clear();
        self.clips.clear();
        self.all = true;
        self.layer = Layer::Below;
    }

    /// Only the terminals are drawn anew, and what moves on top of them.
    pub fn clear_live(&mut self) {
        self.layers[Layer::Live as usize].clear();
        self.grids.clear();
        self.clips.clear();
        self.layer = Layer::Live;
    }

    pub fn on(&mut self, layer: Layer) {
        self.layer = layer;
    }

    pub fn grid(&mut self, grid: &Rc<RefCell<Grid>>, x: f32, y: f32, cell: (f32, f32)) {
        let (scale, dx, dy) = self.transform;
        self.grids.push(Placed { grid: grid.clone(), x: x * scale + dx, y: y * scale + dy, cell, scale, clip: self.clip(), pictures: Vec::new() });
    }

    /// A picture, or a part of one, in the grid that came last.
    pub fn picture(&mut self, p: &Shown, r: Rect) {
        let (r, c) = (self.placed(r), self.clip());
        if let Some(grid) = self.grids.last_mut() {
            let quad = Quad { rect: [r.x, r.y, r.w, r.h], uv: p.part, clip: [c.x, c.y, c.right(), c.bottom()], color: [255; 4], ..Zeroable::zeroed() };
            grid.pictures.push((p.clone(), quad));
        }
    }

    fn pictures(&self) -> impl Iterator<Item = &(Shown, Quad)> {
        self.grids.iter().flat_map(|g| &g.pictures)
    }

    /// Where the window looks different from the last picture.
    fn changed(&self) -> Option<Rect> {
        let mut out: Option<Rect> = None;
        let mut add = |r: Rect| {
            if r.w > 0.0 && r.h > 0.0 {
                out = Some(out.map_or(r, |o| o.union(&r)));
            }
        };
        for g in &self.grids {
            if let Some(rows) = &g.grid.borrow().changed {
                add(g.rows(rows));
            }
        }
        let (old, new) = (&self.before, &self.layers[Layer::Live as usize]);
        let same = |a: &Quad, b: &Quad| bytemuck::bytes_of(a) == bytemuck::bytes_of(b);
        let start = old.iter().zip(new).take_while(|(a, b)| same(a, b)).count();
        let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| same(a, b)).count();
        let now: Vec<_> = self.pictures().map(|(p, q)| (p.picture.key, *q)).collect();
        let same = now.len() == self.pictures_before.len() && now.iter().zip(&self.pictures_before).all(|(a, b)| a.0 == b.0 && same(&a.1, &b.1));
        let pictures = if same { &[][..] } else { &now };
        let pictures = pictures.iter().chain(if same { &[][..] } else { &self.pictures_before }).map(|(_, q)| q);
        for q in old[start..old.len() - end].iter().chain(&new[start..new.len() - end]).chain(pictures) {
            let (clip, r) = (Rect::new(q.clip[0], q.clip[1], q.clip[2] - q.clip[0], q.clip[3] - q.clip[1]), q.rect);
            add(Rect::new(r[0], r[1], r[2], r[3]).intersection(&clip));
        }
        out
    }

    /// What there is has been shown.
    fn drawn(&mut self) {
        self.grids.iter().for_each(|g| g.grid.borrow_mut().changed = None);
        self.before.clone_from(&self.layers[Layer::Live as usize]);
        self.pictures_before = self.pictures().map(|(p, q)| (p.picture.key, *q)).collect();
        self.all = false;
    }

    /// Nothing of what was there before shows through.
    fn covers(&self, area: &Rect) -> bool {
        self.layers[Layer::Below as usize].iter().any(|q| {
            let r = Rect::new(q.rect[0], q.rect[1], q.rect[2], q.rect[3]);
            let clip = Rect::new(q.clip[0], q.clip[1], q.clip[2] - q.clip[0], q.clip[3] - q.clip[1]);
            q.kind == 0 && q.color[3] == 255 && q.shape == [0.0; 2] && r.intersection(&clip).intersection(area) == *area
        })
    }

    pub fn clip(&self) -> Rect {
        self.clips.last().copied().unwrap_or(EVERYWHERE)
    }

    pub fn push_clip(&mut self, r: Rect) {
        let (r, c) = (self.placed(r).round(), self.clip());
        let (x, y) = (r.x.max(c.x), r.y.max(c.y));
        self.clips.push(Rect::new(x, y, (r.right().min(c.right()) - x).max(0.0), (r.bottom().min(c.bottom()) - y).max(0.0)));
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
    }

    /// Draw with everything scaled and moved.
    pub fn transformed(&mut self, scale: f32, x: f32, y: f32, draw: impl FnOnce(&mut Self)) {
        self.transform = (scale, x, y);
        draw(self);
        self.transform = (1.0, 0.0, 0.0);
    }

    fn placed(&self, r: Rect) -> Rect {
        let (s, x, y) = self.transform;
        Rect::new(r.x * s + x, r.y * s + y, r.w * s, r.h * s)
    }

    fn push(&mut self, r: Rect, uv: [f32; 4], color: Rgba, border: Rgba, shape: [f32; 2], kind: u32) {
        let (r, c) = (self.placed(r), self.clip());
        if r.w <= 0.0 || r.h <= 0.0 || r.x >= c.right() || r.y >= c.bottom() || r.right() <= c.x || r.bottom() <= c.y {
            return;
        }
        self.layers[self.layer as usize].push(Quad {
            rect: [r.x, r.y, r.w, r.h],
            uv,
            clip: [c.x, c.y, c.right(), c.bottom()],
            color: color.0,
            border: border.0,
            shape,
            kind,
        });
    }

    pub fn rect(&mut self, r: Rect, color: Rgba) {
        self.push(r, [0.0; 4], color, color, [0.0; 2], 0);
    }

    pub fn rounded(&mut self, r: Rect, radius: f32, color: Rgba) {
        let r = r.round();
        self.push(r, [0.0; 4], color, color, [radius.min(r.w / 2.0).min(r.h / 2.0), 0.0], 0);
    }

    pub fn bordered(&mut self, r: Rect, radius: f32, color: Rgba, border: Rgba, width: f32) {
        let (r, width) = (r.round(), width.max(1.0));
        let shape = [radius, width];
        if color.0[3] > 0 {
            return self.push(r, [0.0; 4], color, border, shape, 0);
        }
        // Only the edges: there is nothing to see in the middle.
        let edge = (radius.max(width) + 1.0).ceil();
        let middle = (r.h - 2.0 * edge).max(0.0);
        for part in [
            Rect::new(r.x, r.y, r.w, edge),
            Rect::new(r.x, r.y + edge, edge, middle),
            Rect::new(r.right() - edge, r.y + edge, edge, middle),
            Rect::new(r.x, r.y + edge + middle, r.w, r.h - edge - middle),
        ] {
            self.push_clip(part);
            self.push(r, [0.0; 4], color, border, shape, 0);
            self.pop_clip();
        }
    }

    pub fn circle(&mut self, x: f32, y: f32, radius: f32, color: Rgba) {
        self.push(Rect::new(x - radius, y - radius, 2.0 * radius, 2.0 * radius), [0.0; 4], color, color, [radius, 0.0], 0);
    }

    pub fn shadow(&mut self, r: Rect, radius: f32, reach: f32) {
        let color = Rgba::new(0x000000).alpha(if crate::theme::now().dark { 0.45 } else { 0.2 });
        let down = reach / 4.0;
        self.push(Rect::new(r.x, r.y + down, r.w, r.h).inset(-reach, -reach), [0.0; 4], color, color, [radius, reach], 3);
    }

    pub fn wave(&mut self, r: Rect, thickness: f32, length: f32, color: Rgba) {
        // The phase follows the pixels, so that the wave goes on in the next cell.
        self.push(r, [r.x, 0.0, r.w, 0.0], color, color, [thickness, length], 4);
    }

    /// A glyph with its origin at x, y.
    pub fn sprite(&mut self, s: &Sprite, x: f32, y: f32, color: Rgba) {
        let r = Rect::new(x + s.left, y - s.top, s.uv[2], s.uv[3]);
        self.push(r, s.uv, color, color, [0.0; 2], if s.color { 2 } else { 1 });
    }
}

/// A picture that the card has.
struct OnCard {
    /// None: there was no room for it.
    group: Option<BindGroup>,
    drawn: u64,
    picture: Weak<Picture>,
}

/// More pictures than this are not kept on the card when they are not seen.
const MANY: usize = 64;

/// Pixels on their way to an atlas.
pub struct Upload {
    pub color: bool,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
}

pub const MASK_ATLAS: u32 = 2048;
pub const COLOR_ATLAS: u32 = 1024;

/// What draws in the window: the graphics card, or the processor.
pub enum Painter {
    Card(Box<Gpu>),
    Soft(Box<Soft>),
}

impl Painter {
    pub fn new(events: &ActiveEventLoop, window: Arc<Window>, wanted: &config::Gpu, mut early: Option<Early>) -> Result<Self, String> {
        let soft = |window| Ok(Self::Soft(Box::new(Soft::new(events, window)?)));
        let mut card = |window| Ok(Self::Card(Box::new(Gpu::new(events, window, wanted, early.take())?)));
        // The other one, if there is something wrong with it.
        let first: Result<Self, String> = if wanted.soft() { soft(window.clone()) } else { card(window.clone()) };
        match first {
            Err(e) if wanted.api == "auto" || !wanted.soft() => {
                eprintln!("ai-terminal: {e}");
                (if wanted.soft() { card(window) } else { soft(window) }).map_err(|_: String| e)
            }
            made => made,
        }
    }

    /// What it is, for the help page.
    pub fn name(&self) -> String {
        match self {
            Self::Card(g) => g.name.clone(),
            Self::Soft(s) => s.name(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        match self {
            Self::Card(g) => g.resize(width, height),
            Self::Soft(s) => s.resize(width, height),
        }
    }

    pub fn upload(&mut self, uploads: impl Iterator<Item = Upload>) {
        match self {
            Self::Card(g) => g.upload(uploads),
            Self::Soft(s) => s.upload(uploads),
        }
    }

    pub fn draw(&mut self, scene: &mut Scene, corner_radius: f32) -> Drawn {
        match self {
            Self::Card(g) => g.draw(scene, corner_radius),
            Self::Soft(s) => s.draw(scene, corner_radius),
        }
    }

    /// Nothing has been drawn for a while.
    pub fn rest(&mut self) {
        if let Self::Soft(s) = self {
            s.rest();
        }
    }
}

pub struct Gpu {
    instance: Instance,
    window: Arc<Window>,
    surface: Surface<'static>,
    device: Device,
    queue: Queue,
    config: SurfaceConfiguration,
    pipeline: RenderPipeline,
    corners: RenderPipeline,
    flat: RenderPipeline,
    picture: RenderPipeline,
    pictures: HashMap<u64, OnCard>,
    picture_quads: Buffer,
    /// How many times.
    drawn: u64,
    bind_group: BindGroup,
    grid_pipelines: [RenderPipeline; 2],
    grid_layout: BindGroupLayout,
    erase: RenderPipeline,
    /// For cards that cannot copy to the screen.
    copy: Option<RenderPipeline>,
    copy_layout: BindGroupLayout,
    screen: Buffer,
    quads: [Buffer; 3],
    corner_quads: Buffer,
    canvas: Option<Canvas>,
    /// The last picture was new all over.
    large: bool,
    /// The canvas has missed some pictures.
    stale: bool,
    mask: Texture,
    color: Texture,
    /// The card and how it is reached, for the help page.
    pub name: String,
    /// The window can have see-through parts: rounded corners, opacity.
    pub transparent: bool,
    lost: Arc<AtomicBool>,
    /// Another one after the card has been reset.
    id: u32,
}

/// The window's picture, and how to copy it to the screen.
struct Canvas {
    texture: Texture,
    view: TextureView,
    group: Option<BindGroup>,
}

pub enum Drawn {
    Yes,
    /// Nothing was drawn; ask again.
    Again,
    /// The window cannot be seen.
    Hidden,
    /// The card was reset: everything on it must be made anew.
    Lost,
}

impl Gpu {
    pub fn new(events: &ActiveEventLoop, window: Arc<Window>, wanted: &config::Gpu, early: Option<Early>) -> Result<Self, String> {
        let (instance, surface, adapter) = Self::find(events, &window, wanted, early)?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor {
            label: None,
            required_features: Features::empty(),
            required_limits: Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            memory_hints: MemoryHints::MemoryUsage,
            ..Default::default()
        }))
        .map_err(|e| format!("{}: {e}", info.name))?;
        // The default is to end the program. What could not be done is not
        // seen, and that is all.
        device.on_uncaptured_error(Arc::new(|e: Error| eprintln!("ai-terminal: {e}")));
        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let (lost, window) = (lost.clone(), window.clone());
            move |reason, _| {
                if reason != DeviceLostReason::Destroyed {
                    lost.store(true, Ordering::Relaxed);
                    window.request_redraw();
                }
            }
        });

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| matches!(f, TextureFormat::Bgra8Unorm | TextureFormat::Rgba8Unorm))
            .or(caps.formats.first().copied())
            .ok_or("the window has no usable pixel format")?;
        let transparent = caps.alpha_modes.contains(&CompositeAlphaMode::PreMultiplied);
        let size = window.inner_size();
        let config = SurfaceConfiguration {
            // Mailbox: never waits for a window that is covered by another.
            present_mode: if caps.present_modes.contains(&PresentMode::Mailbox) { PresentMode::Mailbox } else { PresentMode::Fifo },
            alpha_mode: if transparent { CompositeAlphaMode::PreMultiplied } else { CompositeAlphaMode::Auto },
            desired_maximum_frame_latency: 1,
            usage: TextureUsages::RENDER_ATTACHMENT | (caps.usages & TextureUsages::COPY_DST),
            ..surface.get_default_config(&adapter, size.width.max(1), size.height.max(1)).ok_or("the card cannot draw in the window")?
        };
        let config = SurfaceConfiguration { format, ..config };
        surface.configure(&device, &config);

        let atlas = |size: u32, format| {
            device.create_texture(&TextureDescriptor {
                label: Some("atlas"),
                size: Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let mask = atlas(MASK_ATLAS, TextureFormat::R8Unorm);
        let color = atlas(COLOR_ATLAS, TextureFormat::Rgba8Unorm);
        let screen = device.create_buffer(&BufferDescriptor {
            label: Some("screen"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let entry = |binding, visibility, ty| BindGroupLayoutEntry { binding, visibility, ty, count: None };
        let texture = BindingType::Texture {
            sample_type: TextureSampleType::Float { filterable: true },
            view_dimension: TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[
                entry(0, ShaderStages::VERTEX_FRAGMENT, BindingType::Buffer {
                    ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None,
                }),
                entry(1, ShaderStages::FRAGMENT, texture),
                entry(2, ShaderStages::FRAGMENT, texture),
                entry(3, ShaderStages::FRAGMENT, BindingType::Sampler(SamplerBindingType::Filtering)),
            ],
        });
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        });
        let view = |t: &Texture| t.create_view(&TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: screen.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: BindingResource::TextureView(&view(&mask)) },
                BindGroupEntry { binding: 2, resource: BindingResource::TextureView(&view(&color)) },
                BindGroupEntry { binding: 3, resource: BindingResource::Sampler(&sampler) },
            ],
        });
        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: None,
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!("gfx.wgsl"))),
        });
        let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let grid_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[entry(0, ShaderStages::VERTEX, BindingType::Buffer {
                ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None,
            })],
        });
        let copy_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &[entry(0, ShaderStages::FRAGMENT, texture)] });
        let more_layouts = |more: &BindGroupLayout| {
            device.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout), Some(more)], immediate_size: 0 })
        };
        let (grid_pipeline_layout, copy_pipeline_layout) = (more_layouts(&grid_layout), more_layouts(&copy_layout));
        let quad_buffers = [Some(VertexBufferLayout { array_stride: size_of::<Quad>() as u64, step_mode: VertexStepMode::Instance, attributes: &ATTRIBUTES })];
        let cell_buffers = [Some(VertexBufferLayout { array_stride: size_of::<Cell>() as u64, step_mode: VertexStepMode::Instance, attributes: &CELL_ATTRIBUTES })];
        let make = |layout: &PipelineLayout, vs: &str, fs: &str, buffers: &[Option<VertexBufferLayout>], blend: Option<BlendState>| {
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: Some(layout),
                vertex: VertexState { module: &shader, entry_point: Some(vs), compilation_options: Default::default(), buffers },
                primitive: PrimitiveState { topology: PrimitiveTopology::TriangleStrip, ..Default::default() },
                depth_stencil: None,
                multisample: MultisampleState::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(ColorTargetState { format, blend, write_mask: ColorWrites::ALL })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let keep = BlendComponent { src_factor: BlendFactor::Zero, dst_factor: BlendFactor::SrcAlpha, operation: BlendOperation::Add };
        let over = Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let quad = |blend| make(&pipeline_layout, "vs", "fs", &quad_buffers, blend);
        let cells = |vs: &str, fs: &str| make(&grid_pipeline_layout, vs, fs, &cell_buffers, over);
        let copies = config.usage.contains(TextureUsages::COPY_DST);
        // The driver compiles each: most of the work, so all at once.
        let (pipeline, corners, flat, picture, back, glyph) = std::thread::scope(|s| {
            let picture = s.spawn(|| make(&copy_pipeline_layout, "vs", "fs_picture", &quad_buffers, over));
            let flat = s.spawn(|| make(&pipeline_layout, "vs_flat", "fs_flat", &quad_buffers, over));
            let corners = s.spawn(|| quad(Some(BlendState { color: keep, alpha: keep })));
            let back = s.spawn(|| cells("cell_back", "fs_back"));
            let glyph = s.spawn(|| cells("cell_glyph", "fs_glyph"));
            (quad(over), corners.join(), flat.join(), picture.join(), back.join(), glyph.join())
        });
        let made = "the driver could not make the shaders";
        Ok(Self {
            pipeline,
            corners: corners.map_err(|_| made)?,
            flat: flat.map_err(|_| made)?,
            picture: picture.map_err(|_| made)?,
            pictures: HashMap::new(),
            picture_quads: quad_buffer(&device, 4),
            drawn: 0,
            grid_pipelines: [back.map_err(|_| made)?, glyph.map_err(|_| made)?],
            erase: make(&pipeline_layout, "vs_all", "fs_nothing", &[], None),
            copy: (!copies).then(|| make(&copy_pipeline_layout, "vs_all", "fs_copy", &[], None)),
            grid_layout,
            copy_layout,
            name: format!("{} ({})", info.name, info.backend),
            quads: [16, 256, 1024].map(|n| quad_buffer(&device, n)),
            corner_quads: quad_buffer(&device, 4),
            canvas: None,
            large: false,
            stale: false,
            instance,
            window,
            surface,
            device,
            queue,
            config,
            bind_group,
            screen,
            mask,
            color,
            transparent,
            lost,
            id: {
                static MADE: AtomicU32 = AtomicU32::new(0);
                MADE.fetch_add(1, Ordering::Relaxed)
            },
        })
    }

    /// A card that can draw in the window: hardware before software, Vulkan
    /// before OpenGL.
    fn find(events: &ActiveEventLoop, window: &Arc<Window>, wanted: &config::Gpu, early: Option<Early>) -> Result<(Instance, Surface<'static>, Adapter), String> {
        let apis: &[Backends] = match wanted.api.as_str() {
            "vulkan" => &[Backends::VULKAN],
            "gl" => &[Backends::GL],
            _ => &[Backends::VULKAN, Backends::GL],
        };
        // Later there are other threads that may read the environment.
        let first = early.is_some();
        let mut early = early.and_then(|mut e| e.wait());
        let mut software = None;
        let mut problem = "no Vulkan or OpenGL driver".to_string();
        for &backends in apis {
            let instance = early.take().filter(|_| backends == Backends::VULKAN).unwrap_or_else(|| {
                let _asleep = first.then(|| LetNvidiaSleep::if_unused(&wanted.card));
                Instance::new(InstanceDescriptor {
                    backends,
                    ..InstanceDescriptor::new_with_display_handle(Box::new(events.owned_display_handle()))
                })
            });
            let surface = match instance.create_surface(window.clone()) {
                Ok(s) => s,
                Err(e) => {
                    problem = e.to_string();
                    continue;
                }
            };
            let named = (wanted.card != "auto").then(|| {
                let name = wanted.card.to_lowercase();
                pollster::block_on(instance.enumerate_adapters(backends))
                    .into_iter()
                    .find(|a| a.get_info().name.to_lowercase().contains(&name) && a.is_surface_supported(&surface))
            });
            let adapter = match named.flatten() {
                Some(a) => a,
                None => match pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
                    power_preference: PowerPreference::LowPower,
                    compatible_surface: Some(&surface),
                    ..Default::default()
                })) {
                    Ok(a) => a,
                    Err(e) => {
                        problem = e.to_string();
                        continue;
                    }
                },
            };
            let found = (instance, surface, adapter);
            if found.2.get_info().device_type != DeviceType::Cpu {
                return Ok(found);
            }
            software.get_or_insert(found);
        }
        software.ok_or(problem)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.device.limits().max_texture_dimension_2d;
        let (width, height) = (width.clamp(1, max), height.clamp(1, max));
        if (self.config.width, self.config.height) != (width, height) {
            (self.config.width, self.config.height) = (width, height);
            self.surface.configure(&self.device, &self.config);
            self.canvas = None;
        }
    }

    pub fn upload(&self, uploads: impl Iterator<Item = Upload>) {
        for u in uploads {
            let (texture, bytes) = if u.color { (&self.color, 4) } else { (&self.mask, 1) };
            self.queue.write_texture(
                TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: Origin3d { x: u.x, y: u.y, z: 0 },
                    aspect: TextureAspect::All,
                },
                &u.data,
                TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(u.w * bytes), rows_per_image: None },
                Extent3d { width: u.w, height: u.h, depth_or_array_layers: 1 },
            );
        }
    }

    pub fn draw(&mut self, scene: &mut Scene, corner_radius: f32) -> Drawn {
        if self.lost.load(Ordering::Relaxed) {
            return Drawn::Lost;
        }
        let (w, h) = (self.config.width as f32, self.config.height as f32);
        let window = Rect::new(0.0, 0.0, w, h);
        let mut area = if scene.all || self.canvas.is_none() {
            window
        } else {
            match scene.changed() {
                Some(r) => {
                    // Whole pixels around it.
                    let (x, y) = (r.x.floor(), r.y.floor());
                    Rect::new(x, y, r.right().ceil() - x, r.bottom().ceil() - y).intersection(&window)
                }
                None => return Drawn::Yes,
            }
        };
        let frame = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(f) | CurrentSurfaceTexture::Suboptimal(f) => f,
            CurrentSurfaceTexture::Occluded => return Drawn::Hidden,
            CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.device, &self.config);
                return Drawn::Again;
            }
            CurrentSurfaceTexture::Lost => {
                let Ok(surface) = self.instance.create_surface(self.window.clone()) else { return Drawn::Lost };
                self.surface = surface;
                self.surface.configure(&self.device, &self.config);
                return Drawn::Again;
            }
            CurrentSurfaceTexture::Timeout | CurrentSurfaceTexture::Validation => return Drawn::Again,
        };
        // When most of the window is new time after time, as when text runs
        // by, the picture goes straight to the screen.
        let large = area.w * area.h > window.w * window.h / 2.0;
        let direct = large && self.large;
        self.large = large;
        if self.canvas.is_none() {
            self.canvas = Some(self.canvas());
            let srgb = f32::from(u8::from(self.config.format.remove_srgb_suffix() != self.config.format));
            self.queue.write_buffer(&self.screen, 0, bytemuck::cast_slice(&[w, h, srgb, 0.0]));
        }
        for (i, quads) in scene.layers.iter().enumerate() {
            if !quads.is_empty() && (scene.all || i == Layer::Live as usize) {
                if self.quads[i].size() < size_of_val(&quads[..]) as u64 {
                    self.quads[i] = quad_buffer(&self.device, (quads.len() as u64).next_power_of_two());
                }
                self.queue.write_buffer(&self.quads[i], 0, bytemuck::cast_slice(quads));
            }
        }
        let r = if self.transparent { corner_radius.ceil() } else { 0.0 };
        if scene.all && r > 0.0 {
            let corner = |x, y| Quad {
                rect: [x, y, r, r],
                clip: [0.0, 0.0, w, h],
                shape: [corner_radius, 0.0],
                kind: 5,
                ..Zeroable::zeroed()
            };
            let corners = [corner(0.0, 0.0), corner(w - r, 0.0), corner(0.0, h - r), corner(w - r, h - r)];
            self.queue.write_buffer(&self.corner_quads, 0, bytemuck::cast_slice(&corners));
        }
        for g in &scene.grids {
            self.send(g);
        }
        self.send_pictures(scene);

        let mut encoder = self.device.create_command_encoder(&CommandEncoderDescriptor::default());
        if direct {
            self.stale = true;
            let view = frame.texture.create_view(&TextureViewDescriptor::default());
            self.paint(&mut encoder, &view, scene, None, r > 0.0);
        } else if let Some(canvas) = &self.canvas {
            if std::mem::take(&mut self.stale) {
                area = window;
            }
            self.paint(&mut encoder, &canvas.view, scene, Some(area).filter(|a| *a != window), r > 0.0);
            if self.copy.is_none() {
                encoder.copy_texture_to_texture(canvas.texture.as_image_copy(), frame.texture.as_image_copy(), frame.texture.size());
            } else {
                let view = frame.texture.create_view(&TextureViewDescriptor::default());
                let mut pass = pass(&mut encoder, &view, LoadOp::Clear(Color::TRANSPARENT));
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_bind_group(1, &canvas.group, &[]);
                self.copy.iter().for_each(|p| pass.set_pipeline(p));
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        self.window.pre_present_notify();
        self.queue.present(frame);
        scene.drawn();
        Drawn::Yes
    }

    /// The window, or the part of it that is different.
    fn paint(&self, encoder: &mut CommandEncoder, view: &TextureView, scene: &Scene, part: Option<Rect>, corners: bool) {
        let area = part.unwrap_or(Rect::new(0.0, 0.0, self.config.width as f32, self.config.height as f32));
        let mut pass = pass(encoder, view, if part.is_none() { LoadOp::Clear(Color::TRANSPARENT) } else { LoadOp::Load });
        let cut = |pass: &mut RenderPass, r: Rect| pass.set_scissor_rect(r.x as u32, r.y as u32, r.w as u32, r.h as u32);
        cut(&mut pass, area);
        pass.set_bind_group(0, &self.bind_group, &[]);
        if part.is_some() && !scene.covers(&area) {
            pass.set_pipeline(&self.erase);
            pass.draw(0..3, 0..1);
        }
        let quads = |pass: &mut RenderPass, layer: Layer| {
            let count = scene.layers[layer as usize].len() as u32;
            if count > 0 {
                pass.set_pipeline(&self.pipeline);
                pass.set_vertex_buffer(0, self.quads[layer as usize].slice(..));
                pass.draw(0..4, 0..count);
            }
        };
        // What the window is filled with comes first.
        let below = &scene.layers[Layer::Below as usize];
        let even = below.iter().take_while(|q| q.kind == 0 && q.shape == [0.0; 2]).count() as u32;
        if !below.is_empty() {
            pass.set_vertex_buffer(0, self.quads[Layer::Below as usize].slice(..));
            for (pipeline, range) in [(&self.flat, 0..even), (&self.pipeline, even..below.len() as u32)] {
                if !range.is_empty() {
                    pass.set_pipeline(pipeline);
                    pass.draw(0..4, range);
                }
            }
        }
        let mut picture = 0;
        for g in &scene.grids {
            let first = picture;
            picture += g.pictures.len() as u32;
            let grid = g.grid.borrow();
            let part = area.intersection(&g.clip.round());
            let Some((cells, _, group, _)) = grid.card.as_ref().filter(|_| part.w >= 1.0 && part.h >= 1.0) else { continue };
            // Only the rows that are there, and their neighbours.
            let h = g.cell.1 * g.scale;
            let row = |y: f32, more: f32| (((y - g.y) / h + more).max(0.0) as usize).min(grid.rows());
            let pieces = grid.pieces(row(part.y, -1.0)..row(part.bottom(), 2.0));
            cut(&mut pass, part);
            // Pictures lie below the backgrounds, between them and the text,
            // or on top.
            let pictures = |pass: &mut RenderPass, level: usize| {
                for (i, (p, _)) in (first..).zip(&g.pictures).filter(|(_, (p, _))| pictures::level(p.z) == level) {
                    let Some(group) = self.pictures.get(&p.picture.key).and_then(|c| c.group.as_ref()) else { continue };
                    pass.set_pipeline(&self.picture);
                    pass.set_bind_group(1, group, &[]);
                    pass.set_vertex_buffer(0, self.picture_quads.slice(..));
                    pass.draw(0..4, i..i + 1);
                }
            };
            // All backgrounds first: a glyph may reach into its neighbour's cell.
            for (what, pipeline) in self.grid_pipelines.iter().enumerate() {
                pictures(&mut pass, what);
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, group, &[]);
                pass.set_vertex_buffer(0, cells.slice(..));
                for p in &pieces {
                    grid.runs(p, what, |cells| pass.draw(0..4, cells));
                }
            }
            pictures(&mut pass, 2);
        }
        cut(&mut pass, area);
        quads(&mut pass, Layer::Live);
        quads(&mut pass, Layer::Above);
        if corners {
            pass.set_pipeline(&self.corners);
            pass.set_vertex_buffer(0, self.corner_quads.slice(..));
            pass.draw(0..4, 0..4);
        }
    }

    /// The cells that are new, to the card.
    fn send(&self, g: &Placed) {
        let mut grid = g.grid.borrow_mut();
        let grid = &mut *grid;
        let size = size_of_val(&grid.cells[..]) as u64;
        if grid.card.as_ref().is_none_or(|(cells, _, _, id)| cells.size() != size || *id != self.id) {
            let buffer = |label, size, usage| {
                self.device.create_buffer(&BufferDescriptor { label: Some(label), size, usage: usage | BufferUsages::COPY_DST, mapped_at_creation: false })
            };
            let place = buffer("place", 32, BufferUsages::UNIFORM);
            let group = self.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.grid_layout,
                entries: &[BindGroupEntry { binding: 0, resource: place.as_entire_binding() }],
            });
            grid.place = [f32::NAN; 8];
            grid.card = Some((buffer("cells", size, BufferUsages::VERTEX), place, group, self.id));
            grid.dirty.fill(true);
        }
        let Some((cells, place, ..)) = &grid.card else { return };
        let mut slot = 0;
        for run in grid.dirty.chunk_by(|a, b| a == b) {
            let range = slot * grid.columns..(slot + run.len()) * grid.columns;
            slot += run.len();
            if run[0] {
                self.queue.write_buffer(cells, (range.start * size_of::<Cell>()) as u64, bytemuck::cast_slice(&grid.cells[range]));
            }
        }
        grid.dirty.fill(false);
        let now = [g.x, g.y, g.cell.0, g.cell.1, g.scale, grid.first as f32, grid.rows() as f32, 0.0];
        if grid.place != now {
            grid.place = now;
            self.queue.write_buffer(place, 0, bytemuck::cast_slice(&now));
        }
    }

    /// The pictures that the card does not have yet. Those that nobody shows
    /// any more go when there are many.
    fn send_pictures(&mut self, scene: &Scene) {
        self.drawn += 1;
        let quads: Vec<Quad> = scene.pictures().map(|(_, q)| *q).collect();
        if !quads.is_empty() {
            if self.picture_quads.size() < size_of_val(&quads[..]) as u64 {
                self.picture_quads = quad_buffer(&self.device, (quads.len() as u64).next_power_of_two());
            }
            self.queue.write_buffer(&self.picture_quads, 0, bytemuck::cast_slice(&quads));
        }
        let most = self.device.limits().max_texture_dimension_2d;
        for (p, _) in scene.pictures() {
            if let Some(card) = self.pictures.get_mut(&p.picture.key) {
                card.drawn = self.drawn;
                continue;
            }
            // As much of it as the card can take.
            let skip = p.picture.levels.iter().take_while(|l| l.w.max(l.h) > most).count();
            let levels = &p.picture.levels[skip..];
            let Some(first) = levels.first() else { continue };
            let room = self.device.push_error_scope(ErrorFilter::OutOfMemory);
            let texture = self.device.create_texture(&TextureDescriptor {
                label: Some("picture"),
                size: Extent3d { width: first.w, height: first.h, depth_or_array_layers: 1 },
                mip_level_count: levels.len() as u32,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Rgba8Unorm,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            for (n, l) in (0..).zip(levels) {
                self.queue.write_texture(
                    TexelCopyTextureInfo { mip_level: n, ..texture.as_image_copy() },
                    &l.pixels,
                    TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4 * l.w), rows_per_image: None },
                    Extent3d { width: l.w, height: l.h, depth_or_array_layers: 1 },
                );
            }
            let group = self.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.copy_layout,
                entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&texture.create_view(&TextureViewDescriptor::default())) }],
            });
            let group = pollster::block_on(room.pop()).is_none().then_some(group);
            self.pictures.insert(p.picture.key, OnCard { group, drawn: self.drawn, picture: Arc::downgrade(&p.picture) });
        }
        let many = self.pictures.len() > MANY;
        self.pictures.retain(|_, c| c.drawn == self.drawn || (!many && c.picture.strong_count() > 0));
    }

    fn canvas(&self) -> Canvas {
        let (width, height) = (self.config.width, self.config.height);
        let texture = self.device.create_texture(&TextureDescriptor {
            label: Some("canvas"),
            size: Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: self.config.format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        let group = self.copy.is_some().then(|| {
            self.device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &self.copy_layout,
                entries: &[BindGroupEntry { binding: 0, resource: BindingResource::TextureView(&view) }],
            })
        });
        Canvas { texture, view, group }
    }
}

fn pass<'a>(encoder: &'a mut CommandEncoder, view: &TextureView, load: LoadOp<Color>) -> RenderPass<'a> {
    encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Operations { load, store: StoreOp::Store } })],
        ..Default::default()
    })
}

fn quad_buffer(device: &Device, count: u64) -> Buffer {
    device.create_buffer(&BufferDescriptor {
        label: Some("quads"),
        size: count * size_of::<Quad>() as u64,
        usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Vulkan, which can load its drivers while the window is opened.
pub struct Early {
    thread: Option<JoinHandle<Instance>>,
    instance: Option<Instance>,
    asleep: Option<LetNvidiaSleep>,
}

impl Early {
    /// To be called before there are other threads.
    pub fn new(wanted: &config::Gpu) -> Self {
        if wanted.soft() || wanted.api == "gl" {
            return Self { thread: None, instance: None, asleep: None };
        }
        let asleep = Some(LetNvidiaSleep::if_unused(&wanted.card)).filter(|a| !a.0.is_empty());
        let make = || {
            let instance = Instance::new(InstanceDescriptor { backends: Backends::VULKAN, ..InstanceDescriptor::new_without_display_handle() });
            // The drivers look for their cards the first time they are asked.
            pollster::block_on(instance.enumerate_adapters(Backends::VULKAN));
            instance
        };
        Self { thread: std::thread::Builder::new().name("vulkan".into()).spawn(make).ok(), instance: None, asleep }
    }

    /// Makes the environment what it was, for the programs in the terminal.
    pub fn clean(&mut self) {
        if self.asleep.is_some() {
            self.instance = self.wait();
        }
    }

    fn wait(&mut self) -> Option<Instance> {
        if let Some(t) = self.thread.take() {
            self.instance = t.join().ok();
        }
        self.asleep = None;
        self.instance.take()
    }
}

/// In a laptop with two cards, NVIDIA's driver wakes its card as soon as
/// somebody lists the cards, and it is slow to fall asleep again. When the
/// screen is on the other card, the drivers are told to leave it alone. The
/// variables are gone again before any program is started in the terminal.
struct LetNvidiaSleep(Vec<&'static str>);

const MESA_EGL: &str = "/usr/share/glvnd/egl_vendor.d/50_mesa.json";

impl LetNvidiaSleep {
    fn if_unused(card: &str) -> Self {
        let mut set = Vec::new();
        if is_not_nvidia(card) && nvidia_is_unused(Path::new("/sys/class/drm")) {
            let mesa = Path::new(MESA_EGL).exists().then_some(("__EGL_VENDOR_LIBRARY_FILENAMES", MESA_EGL));
            for (k, v) in [("VK_LOADER_DRIVERS_DISABLE", "*nvidia*")].into_iter().chain(mesa) {
                if std::env::var_os(k).is_none() {
                    // SAFETY: the threads that there are by now (the shell's)
                    // read the environment through std only, which has a lock.
                    unsafe { std::env::set_var(k, v) };
                    set.push(k);
                }
            }
        }
        Self(set)
    }
}

impl Drop for LetNvidiaSleep {
    fn drop(&mut self) {
        for k in &self.0 {
            // SAFETY: as above; the graphics driver's own threads read none
            // of these after the instance is made.
            unsafe { std::env::remove_var(k) };
        }
    }
}

/// Whether the card in the settings is surely another one: "auto", or a name
/// that only AMD's and Intel's cards have. Anything else may be NVIDIA's.
fn is_not_nvidia(card: &str) -> bool {
    let card = card.to_lowercase();
    card == "auto" || ["amd", "radeon", "radv", "intel"].iter().any(|name| card.contains(name))
}

/// Whether there is an NVIDIA card with no screen, and another card with one.
fn nvidia_is_unused(drm: &Path) -> bool {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let Ok(dir) = std::fs::read_dir(drm) else { return false };
    let names: Vec<String> = dir.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    let (mut nvidia, mut nvidia_screen, mut other_screen) = (false, false, false);
    for card in names.iter().filter(|n| n.starts_with("card") && !n.contains('-')) {
        let is_nvidia = read(drm.join(card).join("device/vendor")) == "0x10de";
        let screen = names
            .iter()
            .filter(|n| n.strip_prefix(card.as_str()).is_some_and(|r| r.starts_with('-')))
            .any(|n| read(drm.join(n).join("status")) == "connected");
        nvidia |= is_nvidia;
        nvidia_screen |= is_nvidia && screen;
        other_screen |= !is_nvidia && screen;
    }
    nvidia && other_screen && !nvidia_screen
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nvidia_sleeps_when_the_screen_is_elsewhere() {
        let dir = std::env::temp_dir().join(format!("ait-drm-{}", std::process::id()));
        let card = |name: &str, vendor: &str, connectors: &[(&str, &str)]| {
            fs::create_dir_all(dir.join(name).join("device")).unwrap();
            fs::write(dir.join(name).join("device/vendor"), format!("{vendor}\n")).unwrap();
            for (c, status) in connectors {
                fs::create_dir_all(dir.join(format!("{name}-{c}"))).unwrap();
                fs::write(dir.join(format!("{name}-{c}/status")), format!("{status}\n")).unwrap();
            }
        };
        card("card0", "0x10de", &[("HDMI-A-1", "disconnected")]);
        assert!(!nvidia_is_unused(&dir));
        card("card1", "0x1002", &[("eDP-1", "connected")]);
        assert!(nvidia_is_unused(&dir));
        // An external screen on the NVIDIA card: it is awake anyway.
        card("card0", "0x10de", &[("HDMI-A-1", "connected")]);
        assert!(!nvidia_is_unused(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert!(!nvidia_is_unused(&dir));
    }

    #[test]
    fn nvidia_sleeps_when_another_card_is_wanted() {
        for card in ["auto", "radeon", "AMD Radeon 780M", "Intel"] {
            assert!(is_not_nvidia(card), "{card}");
        }
        for card in ["nvidia", "GeForce", "RTX 5060", "780m", ""] {
            assert!(!is_not_nvidia(card), "{card}");
        }
    }

    #[test]
    fn clips_shrink_and_hide() {
        let mut s = Scene::new();
        s.push_clip(Rect::new(0.0, 0.0, 100.0, 100.0));
        s.push_clip(Rect::new(50.0, 50.0, 100.0, 100.0));
        s.rect(Rect::new(0.0, 0.0, 40.0, 40.0), Rgba::new(0));
        assert!(s.layers[0].is_empty());
        s.rect(Rect::new(0.0, 0.0, 60.0, 60.0), Rgba::new(0));
        assert_eq!(s.layers[0][0].clip, [50.0, 50.0, 100.0, 100.0]);
        s.pop_clip();
        s.rect(Rect::new(0.0, 0.0, 40.0, 40.0), Rgba::new(0));
        assert_eq!(s.layers[0].len(), 2);
    }

    #[test]
    fn the_shader_is_valid() {
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let options = RequestAdapterOptions::default();
        // Machines without any driver (CI) skip this.
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&options)) else { return };
        let (device, _queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor::default())).unwrap();
        let scope = device.push_error_scope(ErrorFilter::Validation);
        let _ = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(include_str!("gfx.wgsl").into()) });
        assert!(pollster::block_on(scope.pop()).is_none());
    }
}
