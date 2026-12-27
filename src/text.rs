//! Text: fonts and shaping by cosmic-text, and the glyphs in the GPU's atlases.

use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hash, Hasher},
    rc::Rc,
};

use cosmic_text::{
    Attrs, Buffer, CacheKey, Cursor, Ellipsize, EllipsizeHeightLimit, Fallback, Family, FontSystem, Metrics, PlatformFallback,
    Shaping, Style, SubpixelBin, SwashCache, SwashContent, Weight, Wrap, fontdb, skrifa,
};

use crate::{
    config,
    custom_glyphs,
    gfx::{COLOR_ATLAS, MASK_ATLAS, Rect, Scene, Sprite, Upload},
    hint::Hinter,
    icons::Icon,
    theme::Rgba,
};

/// Logical pixels per point.
pub const POINT: f32 = 4.0 / 3.0;
pub const UI: &str = "Ubuntu Sans";
const EMOJI: &str = "Noto Color Emoji";
const SYMBOLS: &str = "DejaVu Sans Mono";

/// Fonts to look in for characters the chosen one does not have: those with
/// even widths first.
struct Fallbacks;

impl Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        &[
            "Ubuntu Sans Mono", "DejaVu Sans Mono", "Noto Sans Mono", "Symbols Nerd Font Mono", "Symbols Nerd Font",
            "Noto Sans Symbols 2", "Noto Sans Symbols2", "Noto Sans Symbols", "Noto Sans Math", "DejaVu Sans",
            "Noto Sans", "FreeMono", "FreeSans", EMOJI,
        ]
    }
    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }
    fn script_fallback(&self, script: unicode_script::Script, locale: &str) -> &[&'static str] {
        PlatformFallback.script_fallback(script, locale)
    }
}

/// Which font to ask for a piece of text. cosmic-text only looks for the
/// fonts above when they come in exactly the wanted weight, so symbols among
/// bold letters are given a font here.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pick {
    Own,
    Symbols,
    Emoji,
    /// Whatever the system has, in regular weight.
    Any,
}

/// Free places in an atlas, in rows.
struct Shelves {
    size: u32,
    x: u32,
    y: u32,
    row: u32,
}

impl Shelves {
    fn place(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        // A pixel between, so that scaled glyphs do not see their neighbours.
        if self.x + w + 1 > self.size {
            self.y += self.row;
            (self.x, self.row) = (0, 0);
        }
        if w + 1 > self.size || self.y + h + 1 > self.size {
            return None;
        }
        let at = (self.x, self.y);
        self.x += w + 1;
        self.row = self.row.max(h + 1);
        Some(at)
    }
}

struct Atlas {
    mask: Shelves,
    color: Shelves,
    uploads: Vec<Upload>,
    full: bool,
}

impl Atlas {
    fn new() -> Self {
        let empty = |size| Shelves { size, x: 0, y: 0, row: 0 };
        Self { mask: empty(MASK_ATLAS), color: empty(COLOR_ATLAS), uploads: Vec::new(), full: false }
    }

    fn add(&mut self, w: u32, h: u32, left: f32, top: f32, color: bool, data: Vec<u8>) -> Option<Sprite> {
        if w == 0 || h == 0 {
            return None;
        }
        let Some((x, y)) = (if color { &mut self.color } else { &mut self.mask }).place(w, h) else {
            self.full = true;
            return None;
        };
        self.uploads.push(Upload { color, x, y, w, h, data });
        Some(Sprite { uv: [x as f32, y as f32, w as f32, h as f32], left, top, color })
    }
}

/// The terminal's cells, in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Cell {
    pub w: f32,
    pub h: f32,
    pub baseline: f32,
    pub underline: f32,
    pub strikeout: f32,
    pub line: f32,
}

/// A glyph, and how far from the cell's corner its origin is.
type Placed = (Sprite, f32, f32);

/// A glyph that stands for some of several characters: the cell it belongs to
/// comes first.
type Joined = Rc<[(usize, Placed)]>;

/// How a cell's character is drawn. These bits together with the character
/// are where its glyph is found.
pub const BOLD: u8 = 1;
pub const ITALIC: u8 = 2;
pub const WIDE: u8 = 4;

/// The glyph of a cell, ready for the card.
#[derive(Clone)]
pub struct Glyph {
    pub uv: [u16; 4],
    pub offset: [i16; 2],
    /// As in `gfx::Cell`.
    pub kind: u32,
    /// The few that consist of several.
    pub more: Rc<[Placed]>,
}

/// Characters are their own hash, more or less.
#[derive(Default)]
struct Mix(u64);

impl Hasher for Mix {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32((*b).into()));
    }
    fn write_u32(&mut self, n: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(n)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: Rgba,
    pub weight: u16,
    pub italic: bool,
    pub mono: bool,
}

impl Span {
    pub fn new(text: impl Into<String>, color: Rgba) -> Self {
        Self { text: text.into(), color, weight: 400, italic: false, mono: false }
    }

    pub fn weight(self, weight: u16) -> Self {
        Self { weight, ..self }
    }

    pub fn mono(self) -> Self {
        Self { mono: true, ..self }
    }
}

/// Text laid out, relative to its upper left corner.
pub struct Layout {
    glyphs: Vec<(CacheKey, f32, f32, Rgba)>,
    pub w: f32,
    pub h: f32,
    /// For what is wrapped, so that it can be marked: the text, and where it
    /// ended up.
    pub text: String,
    rows: Vec<Row>,
}

struct Row {
    top: f32,
    h: f32,
    /// Where an empty row is in the text.
    at: usize,
    /// From one x to another, and what part of the text that is.
    parts: Vec<(f32, f32, usize, usize)>,
}

impl Layout {
    /// The place in the text that is nearest.
    pub fn at(&self, x: f32, y: f32) -> usize {
        let Some(row) = self.rows.iter().rfind(|r| r.top <= y).or(self.rows.first()) else { return 0 };
        let next = row.parts.iter().find(|(a, b, ..)| x < (a + b) / 2.0);
        next.map(|p| p.2).or(row.parts.last().map(|p| p.3)).unwrap_or(row.at)
    }

    /// What a part of the text covers.
    pub fn covers(&self, from: usize, to: usize) -> impl Iterator<Item = Rect> {
        self.rows.iter().filter_map(move |r| {
            let mut parts = r.parts.iter().filter(|p| p.3 > from && p.2 < to);
            let (a, b, ..) = *parts.next()?;
            let (a, b) = parts.fold((a, b), |(a, b), p| (a.min(p.0), b.max(p.1)));
            Some(Rect::new(a, r.top, b - a, r.h))
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    /// One line, however long.
    Free,
    /// One line, cut with … where it no longer fits.
    Cut(f32),
    /// As many lines as it takes.
    Wrap(f32),
}

pub struct Text {
    pub fonts: FontSystem,
    swash: SwashCache,
    hinter: Hinter,
    atlas: Atlas,
    glyphs: HashMap<(CacheKey, bool), Option<Sprite>>,
    /// Of ASCII, in all four styles.
    ascii: Vec<Option<Glyph>>,
    cells: HashMap<u32, Glyph, BuildHasherDefault<Mix>>,
    /// Those with accents and the like of their own.
    composed: HashMap<(u32, Vec<char>), Glyph>,
    /// Several characters that the font may draw as one, and how it does.
    joined: HashMap<(u8, String), Option<Joined>>,
    pub ligatures: bool,
    /// Another one when all glyphs have moved.
    pub generation: u64,
    icons: HashMap<(Icon, u32), Option<Sprite>>,
    layouts: HashMap<u64, (Rc<Layout>, u64)>,
    frame: u64,
    family: String,
    /// The characters in the font of the window, of the terminal, and of symbols.
    known: [HashSet<char>; 3],
    /// Only the fonts in the program are there so far.
    partial: bool,
    /// Something was drawn that they do not have.
    lacking: bool,
    size: f32,
    pub cell: Cell,
}

/// The installed fonts. Finding them takes a while, and can be done while
/// something else is.
pub struct Fonts {
    system: FontSystem,
    family: String,
    known: [HashSet<char>; 3],
    partial: bool,
}

impl Fonts {
    /// Those in the program, which are there at once. Enough to begin with,
    /// unless the terminal is to have another font.
    pub fn own(font: &config::Font) -> Option<Self> {
        (font.family == config::Font::default().family).then(|| Self::with(font, true))
    }

    pub fn find(font: &config::Font) -> Self {
        Self::with(font, false)
    }

    fn with(font: &config::Font, partial: bool) -> Self {
        let mut db = fontdb::Database::new();
        for data in [
            &include_bytes!("../assets/fonts/UbuntuSans.ttf")[..],
            include_bytes!("../assets/fonts/UbuntuSansMono.ttf"),
            include_bytes!("../assets/fonts/UbuntuSansMono-Italic.ttf"),
            // For arrows and symbols, which Ubuntu's fonts lack.
            include_bytes!("../assets/fonts/DejaVuSansMono.ttf"),
        ] {
            db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(data)));
        }
        if !partial {
            let own = db.len();
            db.load_system_fonts();
            // Not another version of the same, or the text might change when
            // the system's fonts have been found.
            let ours = |f: &fontdb::FaceInfo| f.families.iter().any(|(n, _)| *n == UI || *n == config::Font::default().family);
            let others: Vec<_> = db.faces().skip(own).filter(|f| ours(f)).map(|f| f.id).collect();
            others.into_iter().for_each(|id| db.remove_face(id));
        }
        let locale = std::env::var("LANG").unwrap_or_default();
        let locale = locale.split('.').next().unwrap_or("").replace('_', "-");
        let locale = if locale.len() < 2 { "en-US".to_string() } else { locale };
        let installed = db.faces().any(|f| f.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(&font.family)));
        let family = if installed { font.family.clone() } else { config::Font::default().family };
        let known = [UI, &family, SYMBOLS].map(|name| characters(&db, name));
        Self { system: FontSystem::new_with_locale_and_db_and_fallback(locale, db, Fallbacks), family, known, partial }
    }
}

impl Text {
    pub fn new(fonts: Fonts, font: &config::Font, scale: f32) -> Self {
        let mut text = Self {
            fonts: fonts.system,
            swash: SwashCache::new(),
            hinter: Hinter::default(),
            atlas: Atlas::new(),
            glyphs: HashMap::new(),
            ascii: vec![None; 4 * 128],
            cells: HashMap::default(),
            composed: HashMap::new(),
            joined: HashMap::new(),
            ligatures: font.ligatures,
            generation: 0,
            icons: HashMap::new(),
            layouts: HashMap::new(),
            frame: 0,
            family: fonts.family,
            known: fonts.known,
            partial: fonts.partial,
            lacking: false,
            size: 0.0,
            cell: Cell::default(),
        };
        text.set_size(font.size * POINT * scale, font.line_height);
        text
    }

    /// The system's fonts have been found. True: something has to be drawn
    /// again. The fonts in the program keep their numbers, and their glyphs.
    pub fn complete(&mut self, fonts: Fonts) -> bool {
        if !self.partial || fonts.family != self.family {
            return false;
        }
        (self.fonts, self.known, self.partial) = (fonts.system, fonts.known, false);
        if self.lacking {
            self.forget_cells();
            self.layouts.clear();
        }
        std::mem::take(&mut self.lacking)
    }

    /// The terminal's font size, in pixels.
    pub fn set_size(&mut self, size: f32, line_height: f32) {
        self.size = size;
        self.cell = self.measure(size, line_height);
        self.forget_cells();
    }

    fn forget_cells(&mut self) {
        self.ascii.fill(None);
        self.cells.clear();
        self.composed.clear();
        self.joined.clear();
        self.generation += 1;
    }

    fn measure(&mut self, size: f32, line_height: f32) -> Cell {
        use skrifa::{MetadataProvider, instance::{LocationRef, Size}};
        let family = self.family.clone();
        let glyph = self.shape("M", &family, 400, false, size).layout_runs().flat_map(|r| r.glyphs.to_vec()).next();
        let (mut advance, mut ascent, mut descent, mut gap) = (size * 0.6, size, size * 0.25, 0.0);
        let (mut under, mut strike, mut line) = (size * 0.1, size * 0.3, size * 0.06);
        if let Some(g) = glyph {
            advance = g.w;
            let index = self.fonts.db().face(g.font_id).map_or(0, |f| f.index);
            self.fonts.db().with_face_data(g.font_id, |data, _| {
                if let Ok(font) = skrifa::FontRef::from_index(data, index) {
                    let m = font.metrics(Size::new(size), LocationRef::default());
                    (ascent, descent, gap) = (m.ascent, -m.descent, m.leading);
                    if let Some(u) = m.underline {
                        (under, line) = (-u.offset, u.thickness);
                    }
                    strike = m.strikeout.map_or(ascent * 0.3, |s| s.offset);
                }
            });
        }
        let own = ascent + descent + gap;
        let h = (own * line_height).round().max(1.0);
        let baseline = (ascent + (h - ascent - descent) / 2.0 - 0.1).ceil();
        let line = line.round().max(1.0);
        Cell {
            w: advance.round().max(1.0),
            h,
            baseline,
            underline: (baseline + under.max(line)).round().min(h - line),
            strikeout: (baseline - strike).round(),
            line,
        }
    }

    /// Forget the glyphs, when an atlas is full or the card has been reset.
    pub fn reset(&mut self) {
        self.atlas = Atlas::new();
        self.glyphs.clear();
        self.forget_cells();
        self.icons.clear();
    }

    /// The new glyphs since last time, or None if there was no room for them:
    /// then everything must be drawn again.
    pub fn uploads(&mut self) -> Option<Vec<Upload>> {
        if self.atlas.full {
            self.reset();
            return None;
        }
        self.frame += 1;
        // Text that has not been seen for a while.
        if self.frame.is_multiple_of(256) {
            let frame = self.frame;
            self.layouts.retain(|_, (_, used)| frame - *used < 256);
        }
        Some(std::mem::take(&mut self.atlas.uploads))
    }

    fn shape(&mut self, text: &str, family: &str, weight: u16, italic: bool, size: f32) -> Buffer {
        let mut b = Buffer::new_empty(Metrics::new(size, size * 1.25));
        b.set_wrap(Wrap::None);
        let own = Attrs::new().family(Family::Name(family)).weight(Weight(weight)).style(if italic { Style::Italic } else { Style::Normal });
        let parts = if family == EMOJI { vec![(text, Pick::Own)] } else { split(text, &self.known[1], &self.known[2]) };
        self.lacking |= self.partial && (family == EMOJI || parts.iter().any(|(_, p)| lacks(*p)));
        b.set_rich_text(parts.into_iter().map(|(t, pick)| (t, attributes(&own, pick))), &own, Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts, false);
        b
    }

    /// `spare`: see `Hinter::draw`.
    fn glyph(&mut self, key: CacheKey, spare: Option<f32>) -> Option<Sprite> {
        let place = (key, spare.is_some());
        if let Some(s) = self.glyphs.get(&place) {
            return *s;
        }
        if let Some((data, p)) = self.hinter.draw(&mut self.fonts, key, spare) {
            let sprite = self.atlas.add(p.width, p.height, p.left as f32, p.top as f32, false, data);
            self.glyphs.insert(place, sprite);
            return sprite;
        }
        let sprite = self.swash.get_image_uncached(&mut self.fonts, key).and_then(|i| {
            let (p, color) = (i.placement, i.content == SwashContent::Color);
            let mut data = i.data;
            if color {
                // Emoji are often pictures of one size only. Take it large and
                // make it small here, with every pixel counted.
                let large = CacheKey { font_size_bits: 109f32.to_bits(), x_bin: SubpixelBin::Zero, y_bin: SubpixelBin::Zero, ..key };
                if let Some(big) = self.swash.get_image_uncached(&mut self.fonts, large)
                    && big.content == SwashContent::Color
                    && big.placement.width >= p.width
                    && big.placement.height >= p.height
                {
                    data = shrink(&big.data, (big.placement.width, big.placement.height), (p.width, p.height));
                }
            }
            if color {
                // As the blending wants it.
                data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| (0..3).for_each(|c| p[c] = (u16::from(p[c]) * u16::from(p[3]) / 255) as u8));
            }
            self.atlas.add(p.width, p.height, p.left as f32, p.top as f32, color, data)
        });
        self.glyphs.insert(place, sprite);
        sprite
    }

    /// The glyph of a cell. `more`: what stands on or under the character.
    pub fn cell_glyph(&mut self, c: char, more: &[char], style: u8) -> &Glyph {
        let key = c as u32 | u32::from(style) << 21;
        if !more.is_empty() {
            let key = (key, more.to_vec());
            if !self.composed.contains_key(&key) {
                let g = self.make_glyph(c, more, style);
                self.composed.insert(key.clone(), g);
            }
            return &self.composed[&key];
        }
        if c.is_ascii() && style & WIDE == 0 {
            let i = usize::from(style) << 7 | c as usize;
            if self.ascii[i].is_none() {
                self.ascii[i] = Some(self.make_glyph(c, more, style));
            }
            return self.ascii[i].as_ref().unwrap();
        }
        if !self.cells.contains_key(&key) {
            let g = self.make_glyph(c, more, style);
            self.cells.insert(key, g);
        }
        &self.cells[&key]
    }

    /// How the font draws these ASCII characters together. None: as it draws
    /// them one by one.
    pub fn ligature(&mut self, text: &str, style: u8) -> Option<Joined> {
        let key = (style, text.to_string());
        if let Some(j) = self.joined.get(&key) {
            return j.clone();
        }
        let family = self.family.clone();
        let weight = if style & BOLD != 0 { 700 } else { 400 };
        let mut shape = |t: &str| {
            let b = self.shape(t, &family, weight, style & ITALIC != 0, self.size);
            b.layout_runs().flat_map(|r| r.glyphs.to_vec()).collect::<Vec<_>>()
        };
        let together = shape(text);
        let alone = text.char_indices().flat_map(|(i, c)| shape(&text[i..i + c.len_utf8()])).map(|g| g.glyph_id);
        let out = (!together.iter().map(|g| g.glyph_id).eq(alone)).then(|| {
            let baseline = self.cell.baseline;
            together
                .iter()
                .filter_map(|g| {
                    // From the corner of its own cell: those are whole pixels.
                    let p = g.physical((-g.x, 0.0), 1.0);
                    Some((g.start, (self.glyph(p.cache_key, None)?, p.x as f32, baseline + p.y as f32)))
                })
                .collect()
        });
        // Whatever a program prints may end up here.
        if self.joined.len() > 4096 {
            self.joined.clear();
        }
        self.joined.insert(key, out.clone());
        out
    }

    fn make_glyph(&mut self, c: char, more: &[char], style: u8) -> Glyph {
        let placed = self.shape_cell(c, more, style);
        let mut out = Glyph { uv: [0; 4], offset: [0; 2], kind: 0, more: [].into() };
        if let Some((s, dx, dy)) = placed.first() {
            out.uv = s.uv.map(|v| v as u16);
            out.offset = [(dx + s.left) as i16, (dy - s.top) as i16];
            out.kind = if s.color { 2 } else { 1 };
            out.more = placed[1..].into();
        }
        out
    }

    fn shape_cell(&mut self, c: char, more: &[char], style: u8) -> Vec<Placed> {
        let cell = self.cell;
        let (bold, italic, wide) = (style & BOLD != 0, style & ITALIC != 0, style & WIDE != 0);
        if let Some(g) = custom_glyphs::draw(c, cell.w as usize, cell.h as usize) {
            return self.atlas.add(g.w as u32, g.h as u32, 0.0, 0.0, false, g.data).map(|s| (s, 0.0, 0.0)).into_iter().collect();
        }
        let text: String = std::iter::once(c).chain(more.iter().copied()).collect();
        // Emoji that take two cells, or ask to be emoji, come in colour.
        let emoji = more.contains(&'\u{fe0f}') || (wide && matches!(c, '\u{1f000}'..='\u{1faff}' | '\u{231a}'..='\u{2bff}'));
        let family = if emoji { EMOJI.to_string() } else { self.family.clone() };
        let weight = if bold { 700 } else { 400 };
        let room = cell.w * if wide { 2.0 } else { 1.0 };
        let mut size = self.size;
        let mut buffer = self.shape(&text, &family, weight, italic, size);
        let width = |b: &Buffer| b.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
        let w = width(&buffer);
        if w > room * 1.05 {
            // From another font, and wider than the cell.
            size *= room / w;
            buffer = self.shape(&text, &family, weight, italic, size);
        }
        // Glyphs of the terminal's own font stand where the font puts them;
        // others are centered in their cells.
        let w = width(&buffer);
        let dx = if w < room { ((room - w) / 2.0).round() } else { 0.0 };
        let keys: Vec<_> = buffer
            .layout_runs()
            .flat_map(|r| r.glyphs.iter().map(|g| g.physical((dx, 0.0), 1.0)).collect::<Vec<_>>())
            .collect();
        // Upright letters that stand alone. The others lean anyway, or have to
        // meet what is beside them.
        let spare = (c.is_alphanumeric() && more.is_empty() && !italic && !wide && dx == 0.0).then_some((room - w).max(0.0));
        keys.into_iter()
            .filter_map(|p| Some((self.glyph(p.cache_key, spare)?, p.x as f32, cell.baseline + p.y as f32)))
            .collect()
    }

    pub fn icon(&mut self, scene: &mut Scene, icon: Icon, x: f32, y: f32, size: f32, color: Rgba) {
        let px = size.round().max(1.0) as u32;
        let sprite = match self.icons.get(&(icon, px)) {
            Some(s) => *s,
            None => {
                let s = self.atlas.add(px, px, 0.0, 0.0, false, icon.mask(px));
                self.icons.insert((icon, px), s);
                s
            }
        };
        if let Some(s) = sprite {
            scene.sprite(&s, (x - size / 2.0).round(), (y - size / 2.0).round(), color);
        }
    }

    pub fn layout(&mut self, spans: &[Span], size: f32, line_height: f32, fit: Fit) -> Rc<Layout> {
        let mut h = std::hash::DefaultHasher::new();
        for s in spans {
            (&s.text, s.color, s.weight, s.italic, s.mono).hash(&mut h);
        }
        (size.to_bits(), line_height.to_bits()).hash(&mut h);
        match fit {
            Fit::Free => 0u8.hash(&mut h),
            Fit::Cut(w) => (1u8, w.to_bits()).hash(&mut h),
            Fit::Wrap(w) => (2u8, w.to_bits()).hash(&mut h),
        }
        let key = h.finish();
        let frame = self.frame;
        if let Some((l, used)) = self.layouts.get_mut(&key) {
            *used = frame;
            return l.clone();
        }
        let buffer = self.buffer(spans, size, line_height, fit);
        let mut out = Layout { glyphs: Vec::new(), w: 0.0, h: 0.0, text: String::new(), rows: Vec::new() };
        // Where each line begins in the text.
        let mut starts = Vec::new();
        if matches!(fit, Fit::Wrap(_)) {
            // The last one has an ending too, whether it was there or not.
            let mut ending = "";
            for line in &buffer.lines {
                out.text.push_str(ending);
                starts.push(out.text.len());
                out.text.push_str(line.text());
                ending = line.ending().as_str();
            }
        }
        for run in buffer.layout_runs() {
            if let Some(at) = starts.get(run.line_i) {
                let parts = run.glyphs.iter().map(|g| (g.x, g.x + g.w, at + g.start, at + g.end)).collect();
                out.rows.push(Row { top: run.line_top, h: run.line_height, at: *at, parts });
            }
            out.w = out.w.max(run.line_w);
            out.h = out.h.max(run.line_top + run.line_height);
            for g in run.glyphs {
                let p = g.physical((0.0, run.line_y.round()), 1.0);
                let color = spans.get(g.metadata).map_or(crate::theme::now().text, |s| s.color);
                out.glyphs.push((p.cache_key, p.x as f32, p.y as f32, color));
            }
        }
        let out = Rc::new(out);
        self.layouts.insert(key, (out.clone(), frame));
        out
    }

    fn buffer(&mut self, spans: &[Span], size: f32, line_height: f32, fit: Fit) -> Buffer {
        let mut b = Buffer::new_empty(Metrics::new(size, line_height));
        match fit {
            Fit::Free => b.set_wrap(Wrap::None),
            Fit::Cut(w) => {
                b.set_wrap(Wrap::None);
                b.set_ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)));
                b.set_size(Some(w.max(1.0)), None);
            }
            Fit::Wrap(w) => {
                b.set_wrap(Wrap::WordOrGlyph);
                b.set_size(Some(w.max(1.0)), None);
            }
        }
        let family = self.family.clone();
        let attrs = |i: usize, s: &Span| {
            Attrs::new()
                .family(Family::Name(if s.mono { &family } else { UI }))
                .weight(Weight(s.weight))
                .style(if s.italic { Style::Italic } else { Style::Normal })
                .metadata(i)
        };
        let all: Vec<_> = spans
            .iter()
            .enumerate()
            .flat_map(|(i, s)| {
                let own = attrs(i, s);
                split(&s.text, &self.known[usize::from(s.mono)], &self.known[2]).into_iter().map(move |(t, pick)| (t, attributes(&own, pick)))
            })
            .collect();
        self.lacking |= self.partial && spans.iter().any(|s| split(&s.text, &self.known[usize::from(s.mono)], &self.known[2]).iter().any(|(_, p)| lacks(*p)));
        b.set_rich_text(all, &Attrs::new().family(Family::Name(UI)), Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts, false);
        b
    }

    pub fn draw(&mut self, scene: &mut Scene, layout: &Layout, x: f32, y: f32) {
        let (x, y) = (x.round(), y.round());
        let c = scene.clip();
        if y > c.bottom() || y + layout.h < c.y || c.w <= 0.0 {
            return;
        }
        for (key, gx, gy, color) in &layout.glyphs {
            if let Some(s) = self.glyph(*key, None) {
                scene.sprite(&s, x + gx, y + gy, *color);
            }
        }
    }

    /// The text of a field, with a part of it marked.
    pub fn draw_buffer(&mut self, scene: &mut Scene, b: &Buffer, x: f32, y: f32, color: Rgba, marked: Option<(Cursor, Cursor)>) {
        for run in b.layout_runs() {
            if let Some((from, to)) = marked {
                for (mx, mw) in run.highlight(from, to) {
                    scene.rect(Rect::new(x + mx, y + run.line_top, mw, run.line_height).round(), crate::theme::now().blue.alpha(0.35));
                }
            }
            for g in run.glyphs {
                let p = g.physical((0.0, run.line_y.round()), 1.0);
                if let Some(s) = self.glyph(p.cache_key, None) {
                    scene.sprite(&s, x + p.x as f32, y + p.y as f32, color);
                }
            }
        }
    }
}

/// A smaller RGBA picture, where each pixel is the average of what it covers.
fn shrink(data: &[u8], from: (u32, u32), to: (u32, u32)) -> Vec<u8> {
    // The pixels under each new one along an axis, and how much of them.
    let parts = |from: u32, to: u32| -> Vec<Vec<(usize, f32)>> {
        let step = from as f32 / to as f32;
        (0..to)
            .map(|i| {
                let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(from as f32));
                (a as u32..b.ceil() as u32).map(|p| (p as usize, (b.min(p as f32 + 1.0) - a.max(p as f32)).max(0.0))).collect()
            })
            .collect()
    };
    let (columns, rows) = (parts(from.0, to.0), parts(from.1, to.1));
    let mut out = Vec::with_capacity((to.0 * to.1 * 4) as usize);
    for row in &rows {
        for column in &columns {
            let (mut sum, mut alpha, mut area) = ([0.0; 3], 0.0, 0.0);
            for &(y, h) in row {
                for &(x, w) in column {
                    let p = &data[(y * from.0 as usize + x) * 4..][..4];
                    let a = f32::from(p[3]) * w * h;
                    (0..3).for_each(|c| sum[c] += f32::from(p[c]) * a);
                    alpha += a;
                    area += w * h;
                }
            }
            out.extend(sum.map(|c| (c / alpha.max(1e-6)).round() as u8));
            out.push((alpha / area.max(1e-6)).round() as u8);
        }
    }
    out
}

/// Every character a family has, in its first face.
fn characters(db: &fontdb::Database, family: &str) -> HashSet<char> {
    use skrifa::MetadataProvider;
    let query = fontdb::Query { families: &[Family::Name(family)], ..Default::default() };
    db.query(&query)
        .and_then(|id| {
            db.with_face_data(id, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                Some(font.charmap().mappings().filter_map(|(c, _)| char::from_u32(c)).collect())
            })
        })
        .flatten()
        .unwrap_or_default()
}

fn split<'a>(text: &'a str, own: &HashSet<char>, symbols: &HashSet<char>) -> Vec<(&'a str, Pick)> {
    let mut parts: Vec<(usize, Pick)> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let last = parts.last().map_or(Pick::Own, |p| p.1);
        let pick = if chars.peek().is_some_and(|(_, next)| *next == '\u{fe0f}') {
            Pick::Emoji
        } else if c.is_ascii() || own.contains(&c) {
            Pick::Own
        } else if c.is_whitespace() || matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}' | '\u{300}'..='\u{36f}' | '\u{1f3fb}'..='\u{1f3ff}') {
            // Belongs to the character before.
            last
        } else if symbols.contains(&c) {
            Pick::Symbols
        } else {
            Pick::Any
        };
        if parts.is_empty() || pick != last {
            parts.push((i, pick));
        }
    }
    let ends: Vec<usize> = parts.iter().skip(1).map(|p| p.0).chain([text.len()]).collect();
    parts.into_iter().zip(ends).map(|((from, pick), to)| (&text[from..to], pick)).collect()
}

/// The program has no font for it.
fn lacks(pick: Pick) -> bool {
    matches!(pick, Pick::Emoji | Pick::Any)
}

fn attributes<'a>(own: &Attrs<'a>, pick: Pick) -> Attrs<'a> {
    let other = |own: &Attrs<'a>| own.clone().weight(Weight::NORMAL).style(Style::Normal);
    match pick {
        Pick::Own => own.clone(),
        Pick::Symbols => other(own).family(Family::Name(SYMBOLS)),
        Pick::Emoji => other(own).family(Family::Name(EMOJI)),
        Pick::Any => other(own),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(scale: f32) -> Text {
        let font = config::Font::default();
        Text::new(Fonts::find(&font), &font, scale)
    }

    #[test]
    fn the_system_s_fonts_later() {
        let font = config::Font::default();
        let mut t = Text::new(Fonts::own(&font).unwrap(), &font, 1.25);
        let mut all = text(1.25);
        assert_eq!(t.cell.w, all.cell.w);
        // The same glyphs from the same fonts, before and after.
        let shapes = |t: &mut Text, s: &str| {
            let b = t.shape(s, &font.family, 700, false, 18.0);
            b.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| (g.font_id, g.glyph_id, g.x.to_bits())).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let known = "abc åäö ─ ● → ✓";
        assert_eq!(shapes(&mut t, known), shapes(&mut all, known));
        assert!(!t.lacking);
        assert!(!t.complete(Fonts::find(&font)));
        let mut t = Text::new(Fonts::own(&font).unwrap(), &font, 1.25);
        t.cell_glyph('日', &[], WIDE);
        let before = t.generation;
        assert!(t.complete(Fonts::find(&font)));
        assert!(t.generation > before);
        assert_eq!(shapes(&mut t, "日本"), shapes(&mut all, "日本"));
        assert!(Fonts::own(&config::Font { family: "Liberation Mono".into(), ..font.clone() }).is_none());
    }

    #[test]
    fn cells_as_in_the_screenshot() {
        // 11 points at a scale of 1.25 gave cells of 10 by 22 pixels.
        let t = text(1.25);
        assert_eq!((t.cell.w, t.cell.h), (10.0, 22.0));
        assert!(t.cell.underline < t.cell.h && t.cell.underline > t.cell.baseline);
    }

    #[test]
    fn letters_meet_the_pixels() {
        let mut t = text(1.0);
        // How much of its strongest pixel each row of a letter covers.
        let mut rows = |c: &str, size: f32, weight: u16| {
            let b = t.shape(c, "Ubuntu Sans Mono", weight, false, size);
            let key = b.layout_runs().next().unwrap().glyphs[0].physical((0.0, 0.0), 1.0).cache_key;
            let (data, p) = t.hinter.draw(&mut t.fonts, key, None).unwrap();
            let plain = t.swash.get_image_uncached(&mut t.fonts, key).unwrap().placement;
            assert!((p.top - plain.top).abs() <= 1 && (p.left - plain.left).abs() <= 1, "{c} at {size}: {p:?} {plain:?}");
            let rows: Vec<u8> = data.chunks(p.width as usize).map(|r| *r.iter().max().unwrap()).collect();
            (rows, p.top, p.height as i32)
        };
        for size in [12.0, 13.3, 14.666667, 16.0, 18.333334, 22.0, 29.333334] {
            for weight in [400, 700] {
                // What stands on the line ends there, and begins with a full row.
                for c in ["x", "z", "E", "T", "h"] {
                    let (rows, top, h) = rows(c, size, weight);
                    assert_eq!(top, h, "{c} at {size}");
                    // How high an h reaches is up to the font.
                    assert!((c == "h" || rows[0] > 160) && rows[rows.len() - 1] > 160, "{c} at {size}: {rows:?}");
                }
                let (_, top, h) = rows("p", size, weight);
                assert!(h > top);
            }
        }
        // These say themselves how it is done, or are pictures.
        for (family, c) in [(SYMBOLS, "a"), (EMOJI, "\u{1f600}")] {
            let b = t.shape(c, family, 400, false, 15.0);
            let key = b.layout_runs().next().unwrap().glyphs[0].physical((0.0, 0.0), 1.0).cache_key;
            assert!(t.hinter.draw(&mut t.fonts, key, None).is_none(), "{family}");
        }
    }

    #[test]
    fn symbols_do_not_depend_on_the_system() {
        let t = text(1.0);
        let (own, symbols) = (&t.known[0], &t.known[2]);
        assert_eq!(split("✳ Ab", own, symbols), [("✳", Pick::Symbols), (" Ab", Pick::Own)]);
        assert_eq!(split("a✳\u{fe0f}日本", own, symbols), [("a", Pick::Own), ("✳\u{fe0f}", Pick::Emoji), ("日本", Pick::Any)]);
        assert!(split("", own, symbols).is_empty());
        for c in "⚠❯●✻✳→✓✗☐▶λ".chars() {
            assert!(t.known[1].contains(&c) || symbols.contains(&c), "{c}");
        }
    }

    #[test]
    fn shrinking_counts_only_what_is_seen() {
        // Two pixels into one: red, and one nobody can see.
        assert_eq!(shrink(&[200, 0, 0, 255, 0, 255, 0, 0], (2, 1), (1, 1)), [200, 0, 0, 128]);
        assert_eq!(shrink(&[9; 36], (3, 3), (2, 2)), [9; 16]);
    }

    #[test]
    fn a_full_atlas_starts_over() {
        let mut t = text(1.0);
        t.set_size(200.0, 1.0);
        let before = t.generation;
        for c in '!'..='~' {
            [0, BOLD, ITALIC].into_iter().for_each(|style| drop(t.cell_glyph(c, &[], style).clone()));
        }
        assert!(t.uploads().is_none());
        assert!(t.generation > before);
        assert_eq!(t.cell_glyph('a', &[], 0).kind, 1);
        assert_eq!(t.uploads().unwrap().len(), 1);
    }

    #[test]
    fn layouts() {
        let mut t = text(1.0);
        let long = [Span::new("ett två tre fyra fem sex sju åtta nio tio", crate::theme::now().text)];
        let free = t.layout(&long, 15.0, 20.0, Fit::Free);
        let cut = t.layout(&long, 15.0, 20.0, Fit::Cut(100.0));
        let wrap = t.layout(&long, 15.0, 20.0, Fit::Wrap(100.0));
        assert!(free.w > 200.0 && free.h == 20.0);
        assert!(cut.w <= 100.0 && cut.h == 20.0);
        assert!(wrap.w <= 100.0 && wrap.h >= 60.0);
    }
}
