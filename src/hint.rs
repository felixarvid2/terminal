//! Sharp letters from fonts that say nothing about how they meet the pixels.
//! Their horizontal strokes are moved to whole rows, as FreeType does it for
//! other programs. swash leaves such a font alone when it has a table that
//! only seems to be about this, as Ubuntu's fonts have.

use std::collections::HashMap;

use cosmic_text::{
    CacheKey, CacheKeyFlags, FontSystem, fontdb,
    skrifa::{
        FontRef, GlyphId, MetadataProvider, Tag,
        instance::Size,
        outline::{DrawSettings, Engine, GlyphStyles, HintingInstance, HintingOptions, OutlineGlyphFormat, OutlinePen, SmoothMode, Target},
    },
};
use zeno::{Angle, Command, Format, Mask, Origin, Placement, Transform, Vector};

/// Sizes and weights to remember. A window uses about ten.
const MOST: usize = 32;

#[derive(Default)]
pub struct Hinter {
    /// Which kind of letter each glyph is. None: the font sees to it itself.
    fonts: HashMap<fontdb::ID, Option<GlyphStyles>>,
    sizes: HashMap<(fontdb::ID, u16, u32), Option<HintingInstance>>,
}

struct Pen(Vec<Command>);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.push(Command::MoveTo(Vector::new(x, y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.push(Command::LineTo(Vector::new(x, y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.0.push(Command::QuadTo(Vector::new(cx, cy), Vector::new(x, y)));
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.0.push(Command::CurveTo(Vector::new(ax, ay), Vector::new(bx, by), Vector::new(x, y)));
    }
    fn close(&mut self) {
        self.0.push(Command::Close);
    }
}

/// Whether nothing in the font moves its lines to the pixels.
fn needs_help(font: &FontRef) -> bool {
    let has = |tag: &[u8; 4]| font.table_data(Tag::new(tag)).is_some_and(|d| !d.as_bytes().is_empty());
    let pictures = [b"COLR", b"CBDT", b"sbix", b"SVG "].into_iter().any(has);
    font.outline_glyphs().format() == Some(OutlineGlyphFormat::Glyf) && !has(b"fpgm") && !pictures
}

impl Hinter {
    /// The glyph, if its font needs help. `spare`: how much wider its cell is,
    /// for one that stands in a cell. It is moved sideways, by less than one
    /// can see, to where its upright strokes are the sharpest.
    pub fn draw(&mut self, fonts: &mut FontSystem, key: CacheKey, spare: Option<f32>) -> Option<(Vec<u8>, Placement)> {
        if let Some(None) = self.fonts.get(&key.font_id) {
            return None;
        }
        let index = fonts.db().face(key.font_id)?.index;
        let data = fonts.get_font(key.font_id, key.font_weight)?;
        let font = FontRef::from_index(data.data(), index).ok()?;
        let outlines = font.outline_glyphs();
        let styles = self.fonts.entry(key.font_id).or_insert_with(|| needs_help(&font).then(|| GlyphStyles::new(&outlines))).clone()?;
        if self.sizes.len() >= MOST {
            self.sizes.clear();
        }
        let hints = self.sizes.entry((key.font_id, key.font_weight.0, key.font_size_bits)).or_insert_with(|| {
            let place = font.axes().location([("wght", f32::from(key.font_weight.0))]);
            // Only up and down: across, letters keep their widths.
            let target = Target::Smooth { mode: SmoothMode::Light, symmetric_rendering: true, preserve_linear_metrics: true };
            let options = HintingOptions { engine: Engine::Auto(Some(styles)), target };
            HintingInstance::new(&outlines, Size::new(f32::from_bits(key.font_size_bits)), &place, options).ok()
        });
        let mut pen = Pen(Vec::new());
        outlines.get(GlyphId::from(key.glyph_id))?.draw(DrawSettings::hinted(hints.as_ref()?, false), &mut pen).ok()?;
        let slant = key.flags.contains(CacheKeyFlags::FAKE_ITALIC).then(|| Transform::skew(Angle::from_degrees(14.0), Angle::ZERO));
        let render = |x: f32| {
            let at = Vector::new(x, key.y_bin.as_float());
            let mut mask = Mask::new(&pen.0[..]);
            mask.format(Format::Alpha).origin(Origin::BottomLeft).transform(slant).offset(at).render_offset(at);
            // zeno only knows how high up it begins when this has measured it.
            mask.inspect(|_, _, _| {});
            mask.render()
        };
        let x = key.x_bin.as_float();
        let Some(spare) = spare else { return Some(render(x)) };
        // The middle of the cell first: another place has to be better.
        let sharp = |data: &[u8]| data.iter().map(|c| u64::from(*c).pow(2)).sum::<u64>();
        let places = [0.0, -0.125, 0.125, -0.25, 0.25, -0.375, 0.375].map(|by| render(x + spare / 2.0 + by));
        places.into_iter().reduce(|best, p| if sharp(&p.0) > sharp(&best.0) * 51 / 50 { p } else { best })
    }
}
