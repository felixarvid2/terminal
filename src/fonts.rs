//! The fonts: those in the program, and which of the installed ones has a
//! character that they lack. A font is opened when something of it is to be
//! drawn, and not before: with hundreds of them, looking into each takes both
//! time and memory.

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use cosmic_text::{
    Fallback, FontSystem, PlatformFallback,
    fontdb::{Database, FaceInfo, Family, Query, Source, Stretch, Style, Weight},
    skrifa::{FontRef, MetadataProvider, Tag},
};
use unicode_script::{Script, UnicodeScript};

use crate::config;

pub const UI: &str = "Ubuntu Sans";
pub const EMOJI: &str = "Noto Color Emoji";
pub const SYMBOLS: &str = "DejaVu Sans Mono";

/// Where to look first for characters the chosen font does not have: in those
/// with even widths.
const FIRST: [&str; 14] = [
    "Ubuntu Sans Mono", SYMBOLS, "Noto Sans Mono", "Symbols Nerd Font Mono", "Symbols Nerd Font",
    "Noto Sans Symbols 2", "Noto Sans Symbols2", "Noto Sans Symbols", "Noto Sans Math", "DejaVu Sans",
    "Noto Sans", "FreeMono", "FreeSans", EMOJI,
];

/// For what is written in a text field: among the fonts that are open.
struct Fallbacks;

impl Fallback for Fallbacks {
    fn common_fallback(&self) -> &[&'static str] {
        &FIRST
    }
    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }
    fn script_fallback(&self, script: Script, locale: &str) -> &[&'static str] {
        PlatformFallback.script_fallback(script, locale)
    }
}

/// The fonts to begin with: those in the program, and the terminal's.
pub struct Fonts {
    pub system: FontSystem,
    pub family: String,
    /// The characters in the font of the window, of the terminal, and of symbols.
    pub known: [HashSet<char>; 3],
}

impl Fonts {
    /// Takes a while if the terminal's font is not in the program.
    pub fn new(font: &config::Font) -> Self {
        let mut db = own();
        let usual = config::Font::default().family;
        let mut family = usual.clone();
        if font.family != usual {
            let all = installed();
            let mut files: Vec<_> = Vec::new();
            for f in all.faces() {
                let Some((name, _)) = f.families.iter().find(|(n, _)| n.eq_ignore_ascii_case(&font.family)) else { continue };
                family.clone_from(name);
                files.extend(file(f).filter(|p| !files.contains(p)));
            }
            files.into_iter().for_each(|p| drop(db.load_font_source(Source::File(p))));
        }
        let known = [UI, &family, SYMBOLS].map(|name| characters(&db, name));
        Self { system: FontSystem::new_with_locale_and_db_and_fallback(locale(), db, Fallbacks), family, known }
    }
}

fn locale() -> String {
    let locale = std::env::var("LANG").unwrap_or_default();
    let locale = locale.split('.').next().unwrap_or("").replace('_', "-");
    if locale.len() < 2 { "en-US".to_string() } else { locale }
}

fn own() -> Database {
    let mut db = Database::new();
    for data in [
        &include_bytes!("../assets/fonts/UbuntuSans.ttf")[..],
        include_bytes!("../assets/fonts/UbuntuSansMono.ttf"),
        include_bytes!("../assets/fonts/UbuntuSansMono-Italic.ttf"),
        // For arrows and symbols, which Ubuntu's fonts lack.
        include_bytes!("../assets/fonts/DejaVuSansMono.ttf"),
    ] {
        db.load_font_source(Source::Binary(Arc::new(data)));
    }
    db
}

/// The fonts in the program first, and no other versions of Ubuntu's: the text
/// is to look the same whatever is installed.
fn installed() -> Database {
    let mut db = own();
    let own = db.len();
    db.load_system_fonts();
    let usual = config::Font::default().family;
    let others: Vec<_> = db.faces().skip(own).filter(|f| f.families.iter().any(|(n, _)| *n == UI || *n == usual)).map(|f| f.id).collect();
    others.into_iter().for_each(|id| db.remove_face(id));
    db
}

fn file(f: &FaceInfo) -> Option<PathBuf> {
    match &f.source {
        Source::File(path) | Source::SharedFile(path, _) => Some(path.clone()),
        Source::Binary(_) => None,
    }
}

/// Every character a family has, in its first face.
fn characters(db: &Database, family: &str) -> HashSet<char> {
    let query = Query { families: &[Family::Name(family)], ..Default::default() };
    db.query(&query)
        .and_then(|id| {
            db.with_face_data(id, |data, index| {
                let font = FontRef::from_index(data, index).ok()?;
                Some(font.charmap().mappings().filter_map(|(c, _)| char::from_u32(c)).collect())
            })
        })
        .flatten()
        .unwrap_or_default()
}

/// An installed font, and how to ask for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    /// None: it is in the program.
    pub file: Option<PathBuf>,
    index: u32,
    pub names: Vec<String>,
    pub weight: Weight,
    pub stretch: Stretch,
    /// It comes in the usual weight.
    regular: bool,
}

/// Which installed font has which character.
pub struct Installed {
    /// In the order that they are asked.
    faces: Vec<Face>,
    /// From one character to another, and the first font that has them.
    ranges: Vec<(u32, u32, u16)>,
    /// The families where all letters are as wide.
    pub even: Vec<String>,
    locale: String,
}

impl Installed {
    /// Takes a while.
    pub fn find() -> Self {
        let db = installed();
        let mut even: Vec<_> = db.faces().filter(|f| f.monospaced).filter_map(|f| Some(f.families.first()?.0.clone())).collect();
        even.sort();
        even.dedup();
        let mut faces: Vec<_> = db
            .faces()
            .filter_map(|f| {
                let varies = |data: &[u8], index| {
                    let axis = FontRef::from_index(data, index).ok()?.axes().get_by_tag(Tag::new(b"wght"))?;
                    Some(axis.min_value() <= 400.0 && axis.max_value() >= 400.0)
                };
                let regular = f.weight == Weight::NORMAL || db.with_face_data(f.id, varies)? == Some(true);
                let off = (f.weight.0.abs_diff(400), f.stretch.to_number().abs_diff(5), f.style != Style::Normal);
                let face = Face {
                    file: file(f),
                    index: f.index,
                    names: f.families.iter().map(|(n, _)| n.clone()).collect(),
                    weight: if regular { Weight::NORMAL } else { f.weight },
                    stretch: f.stretch,
                    regular,
                };
                Some(((!f.post_script_name.contains("Emoji"), off, f.weight, f.stretch.to_number()), f.id, face))
            })
            .collect();
        faces.sort_by_key(|(order, id, _)| (*order, *id));
        let first = |f: &Face| f.regular.then(|| FIRST.iter().position(|n| f.has_name(n))).flatten().unwrap_or(FIRST.len());
        faces.sort_by_key(|(.., f)| first(f));
        // One bit each: somebody has it.
        let mut taken = vec![0u64; 0x11_0000 / 64];
        // Symbols are always from the font in the program.
        let symbols = characters(&db, SYMBOLS);
        symbols.iter().for_each(|c| taken[*c as usize / 64] |= 1 << (*c as usize % 64));
        let mut ranges: Vec<(u32, u32, u16)> = Vec::new();
        for (i, (_, id, _)) in faces.iter().enumerate().take(usize::from(u16::MAX)) {
            db.with_face_data(*id, |data, index| {
                let Ok(font) = FontRef::from_index(data, index) else { return };
                for (c, glyph) in font.charmap().mappings() {
                    let Some(bits) = taken.get_mut(c as usize / 64) else { continue };
                    if glyph.to_u32() == 0 || *bits & 1 << (c % 64) != 0 {
                        continue;
                    }
                    *bits |= 1 << (c % 64);
                    match ranges.last_mut() {
                        Some(r) if r.2 == i as u16 && r.1 + 1 == c => r.1 = c,
                        _ => ranges.push((c, c, i as u16)),
                    }
                }
            });
        }
        ranges.sort_unstable();
        ranges.shrink_to_fit();
        Self { faces: faces.into_iter().map(|f| f.2).collect(), ranges, even, locale: locale() }
    }

    /// The font for a character: those for its script first.
    pub fn with(&self, c: char) -> Option<&Face> {
        let script = match c.script() {
            Script::Common | Script::Inherited | Script::Latin | Script::Unknown => &[],
            script => PlatformFallback.script_fallback(script, &self.locale),
        };
        let own = script.iter().find_map(|name| self.named(name, c));
        own.or_else(|| {
            let i = self.ranges.partition_point(|r| r.1 < c as u32);
            let (from, _, face) = self.ranges.get(i)?;
            (*from <= c as u32).then(|| &self.faces[usize::from(*face)])
        })
    }

    /// The one of this name, if it has the character.
    pub fn named(&self, name: &str, c: char) -> Option<&Face> {
        self.faces.iter().filter(|f| f.regular && f.has_name(name)).find(|f| f.has(c))
    }
}

impl Face {
    fn has_name(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    fn has(&self, c: char) -> bool {
        let Some(path) = &self.file else { return false };
        let data = std::fs::File::open(path).ok().and_then(|f| {
            // SAFETY: as every program does with fonts; they are replaced, not
            // written to.
            unsafe { memmap2::Mmap::map(&f) }.ok()
        });
        let font = data.as_ref().and_then(|d| FontRef::from_index(d, self.index).ok());
        font.and_then(|f| f.charmap().map(c)).is_some_and(|g| g.to_u32() != 0)
    }
}
