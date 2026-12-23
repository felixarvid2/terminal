//! Colours: Catppuccin Mocha, with the window's own shades measured from the
//! screenshot the program is designed after.

use alacritty_terminal::{
    term::color::Colors as Overrides,
    vte::ansi::{Color, NamedColor, Rgb},
};

use crate::config;

/// Straight alpha, sRGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub const fn new(rgb: u32) -> Self {
        Self([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255])
    }

    pub const fn alpha(self, a: f32) -> Self {
        let [r, g, b, _] = self.0;
        Self([r, g, b, (a * 255.0) as u8])
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        Self(std::array::from_fn(|i| {
            (self.0[i] as f32 + (other.0[i] as f32 - self.0[i] as f32) * t).round() as u8
        }))
    }
}

impl From<Rgb> for Rgba {
    fn from(c: Rgb) -> Self {
        Self([c.r, c.g, c.b, 255])
    }
}

pub const HEADER: Rgba = Rgba::new(0x1e1e2e);
pub const TAB_BAR: Rgba = Rgba::new(0x181825);
pub const TAB_ACTIVE: Rgba = Rgba::new(0x3a3a45);
pub const TAB_HOVER: Rgba = Rgba::new(0x292935);
pub const LINE: Rgba = Rgba::new(0x32323e);
pub const TITLE: Rgba = Rgba::new(0xcdd6f4);
pub const TAB_TEXT: Rgba = Rgba::new(0xaeb0b6);
pub const TAB_TEXT_ACTIVE: Rgba = Rgba::new(0xeff1f5);
pub const ICON: Rgba = Rgba::new(0xb0b2b9);
pub const YELLOW: Rgba = Rgba::new(0xf9e2af);
pub const GREEN: Rgba = Rgba::new(0xa6e3a1);
pub const RED: Rgba = Rgba::new(0xf38ba8);
pub const BLUE: Rgba = Rgba::new(0x89b4fa);
pub const MAUVE: Rgba = Rgba::new(0xcba6f7);
pub const PEACH: Rgba = Rgba::new(0xfab387);
pub const TEXT: Rgba = Rgba::new(0xcdd6f4);
pub const DIM: Rgba = Rgba::new(0x9399b2);
pub const SURFACE: Rgba = Rgba::new(0x313244);
pub const SURFACE_HIGH: Rgba = Rgba::new(0x45475a);
pub const POPUP: Rgba = Rgba::new(0x292939);
pub const CRUST: Rgba = Rgba::new(0x11111b);

const PALETTE: [u32; 16] = [
    0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
    0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
];

pub fn hex(text: &str) -> Option<Rgba> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    u32::from_str_radix(digits, 16).ok().map(Rgba::new)
}

/// The colours of the terminal's own text.
#[derive(Debug, Clone)]
pub struct Theme {
    pub background: Rgba,
    pub foreground: Rgba,
    pub cursor: Rgba,
    pub selection: Rgba,
    palette: [Rgba; 256],
    /// The least there may be between text and what is behind it.
    pub contrast: f32,
}

impl Theme {
    pub fn new(c: &config::Colors) -> Self {
        let or = |s: &Option<String>, default: u32| {
            s.as_deref().and_then(hex).unwrap_or(Rgba::new(default))
        };
        let mut palette = [Rgba::new(0); 256];
        for (i, slot) in palette.iter_mut().enumerate() {
            *slot = match i {
                0..16 => c.palette.get(i).and_then(|s| hex(s)).unwrap_or(Rgba::new(PALETTE[i])),
                16..232 => {
                    let level = |n: usize| if n == 0 { 0 } else { (n * 40 + 55) as u8 };
                    let i = i - 16;
                    Rgba([level(i / 36), level(i / 6 % 6), level(i % 6), 255])
                }
                _ => {
                    let v = ((i - 232) * 10 + 8) as u8;
                    Rgba([v, v, v, 255])
                }
            };
        }
        Self {
            background: or(&c.background, 0x1e1e2e),
            foreground: or(&c.foreground, 0xcdd6f4),
            cursor: or(&c.cursor, 0xf5e0dc),
            selection: or(&c.selection, 0x585b70),
            palette,
            contrast: 1.0,
        }
    }

    pub fn color(&self, color: Color, overrides: &Overrides) -> Rgba {
        match color {
            Color::Spec(rgb) => rgb.into(),
            Color::Indexed(i) => self.index(i as usize, overrides),
            Color::Named(n) => self.index(n as usize, overrides),
        }
    }

    /// Also for programs that ask what a colour is (OSC 4, 10, 11, 12).
    pub fn index(&self, i: usize, overrides: &Overrides) -> Rgba {
        if i < alacritty_terminal::term::color::COUNT
            && let Some(rgb) = overrides[i]
        {
            return rgb.into();
        }
        const BG: usize = NamedColor::Background as usize;
        const CURSOR: usize = NamedColor::Cursor as usize;
        const DIM_FIRST: usize = NamedColor::DimBlack as usize;
        const DIM_LAST: usize = NamedColor::DimWhite as usize;
        const DIM_FG: usize = NamedColor::DimForeground as usize;
        match i {
            ..=255 => self.palette[i],
            BG => self.background,
            CURSOR => self.cursor,
            DIM_FIRST..=DIM_LAST => self.dim(self.palette[i - DIM_FIRST]),
            DIM_FG => self.dim(self.foreground),
            _ => self.foreground,
        }
    }

    /// The text's colour, made lighter or darker if it can hardly be told
    /// from what is behind it.
    pub fn readable(&self, fg: Rgba, bg: Rgba) -> Rgba {
        if self.contrast <= 1.0 || contrast(fg, bg) >= self.contrast {
            return fg;
        }
        let ends = [Rgba::new(0xffffff), Rgba::new(0)];
        let end = if contrast(ends[0], bg) >= contrast(ends[1], bg) { ends[0] } else { ends[1] };
        // As little as is enough.
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..7 {
            let middle = (low + high) / 2.0;
            if contrast(fg.mix(end, middle), bg) >= self.contrast { high = middle } else { low = middle }
        }
        fg.mix(end, high)
    }

    pub fn dim(&self, c: Rgba) -> Rgba {
        c.mix(self.background, 0.4)
    }
}

/// 1 to 21, as in WCAG.
fn contrast(a: Rgba, b: Rgba) -> f32 {
    static LINEAR: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
    });
    let light = |c: Rgba| 0.2126 * LINEAR[usize::from(c.0[0])] + 0.7152 * LINEAR[usize::from(c.0[1])] + 0.0722 * LINEAR[usize::from(c.0[2])];
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_that_can_be_read() {
        let mut t = Theme::new(&Default::default());
        let (dark, back) = (Rgba::new(0x222233), t.background);
        assert!((contrast(Rgba::new(0xffffff), Rgba::new(0)) - 21.0).abs() < 0.01);
        assert_eq!(t.readable(dark, back), dark);
        t.contrast = 4.5;
        assert!((4.5..5.0).contains(&contrast(t.readable(dark, back), back)));
        assert!(contrast(t.readable(Rgba::new(0xeeeeee), Rgba::new(0xffffff)), Rgba::new(0xffffff)) >= 4.5);
        assert_eq!(t.readable(t.foreground, back), t.foreground);
    }

    #[test]
    fn colours() {
        assert_eq!(hex("#1e1e2e"), Some(Rgba([0x1e, 0x1e, 0x2e, 255])));
        assert_eq!(hex("1e1e2e"), None);
        assert_eq!(hex("#1e1e2ö"), None);
        let t = Theme::new(&Default::default());
        let none = Overrides::default();
        assert_eq!(t.color(Color::Indexed(196), &none), Rgba([255, 0, 0, 255]));
        assert_eq!(t.color(Color::Indexed(255), &none), Rgba([238, 238, 238, 255]));
        assert_eq!(t.color(Color::Named(NamedColor::Background), &none), t.background);
        assert_eq!(t.color(Color::Named(NamedColor::BrightForeground), &none), t.foreground);
        let mut o = Overrides::default();
        o[1] = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(t.color(Color::Named(NamedColor::Red), &o), Rgba([1, 2, 3, 255]));
    }
}
