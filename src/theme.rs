//! Colours: Catppuccin Mocha when it is dark, something like its Latte when it
//! is light, or a file of the user's own.

use alacritty_terminal::{
    term::color::Colors as Overrides,
    vte::ansi::{Color, NamedColor, Rgb},
};

use crate::{config::{self, ThemeFile}, words::tr};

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

/// The colours of what is around the text: a name, dark and light.
macro_rules! window_colors {
    ($($(#[$doc:meta])* $name:ident: $dark:literal $light:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct Window {
            pub dark: bool,
            $($(#[$doc])* pub $name: Rgba,)*
        }

        impl Window {
            /// Measured from the screenshot the program is designed after.
            pub const DARK: Self = Self { dark: true, $($name: Rgba::new($dark),)* };
            pub const LIGHT: Self = Self { dark: false, $($name: Rgba::new($light),)* };

            /// For the files with themes. None: nothing is called that.
            fn by_name(&mut self, name: &str) -> Option<&mut Rgba> {
                match name {
                    $(stringify!($name) => Some(&mut self.$name),)*
                    _ => None,
                }
            }
        }
    };
}

window_colors! {
    title_bar: 0x1e1e2e 0xeff1f5,
    tab_bar: 0x181825 0xe6e9ef,
    tab_active: 0x3a3a45 0xfafbfd,
    tab_hover: 0x292935 0xd6dae4,
    line: 0x32323e 0xccd0da,
    separator: 0x2a2a3a 0xd3d7e0,
    title: 0xcdd6f4 0x3c3f58,
    tab_text: 0xaeb0b6 0x565970,
    tab_text_active: 0xeff1f5 0x303349,
    tab_close: 0xb9bbc0 0x565970,
    icon: 0xb0b2b9 0x565970,
    /// Text in the menus and the panel.
    text: 0xcdd6f4 0x3c3f58,
    dim: 0x9399b2 0x5b5e74,
    /// Buttons, and what the user has written.
    surface: 0x313244 0xd2d7e3,
    surface_high: 0x45475a 0xc2c9d9,
    popup: 0x292939 0xfafbfd,
    /// Behind code in the answers.
    well: 0x11111b 0xe4e7ee,
    /// Over what is behind a dialog.
    shade: 0x11111b 0x11111b,
    /// Text on blue and red.
    on_color: 0x11111b 0xffffff,
    yellow: 0xf9e2af 0x835300,
    green: 0xa6e3a1 0x2a7019,
    red: 0xf38ba8 0xb80d33,
    blue: 0x89b4fa 0x1450c4,
    mauve: 0xcba6f7 0x7a2fe0,
    peach: 0xfab387 0xa03f00,
    /// The buttons that minimize, maximize and close.
    minimize: 0xf9e2af 0xeebd5c,
    maximize: 0xa6e3a1 0x82c972,
    close: 0xf38ba8 0xec7a90,
    /// What was searched for, and the letters for picking links.
    found: 0xf9e2af 0xf7d774,
    found_current: 0xfab387 0xfca468,
    found_text: 0x11111b 0x1e1e2e,
}

thread_local! {
    /// The window has one thread, and one theme at a time.
    static NOW: std::cell::Cell<Window> = const { std::cell::Cell::new(Window::DARK) };
}

/// The colours of the window as it is drawn now.
pub fn now() -> Window {
    NOW.get()
}

pub fn set(window: Window) {
    NOW.set(window);
}

impl Window {
    /// A button with the mouse over it.
    pub fn lit(&self, c: Rgba) -> Rgba {
        if self.dark { c.mix(Rgba::new(0xffffff), 0.12) } else { c.mix(Rgba::new(0), 0.08) }
    }

    /// Around text in these colours, for themes that do not say.
    fn around(t: &Theme, dark: bool) -> Self {
        let (back, text) = (t.background, t.foreground);
        let deep = |part| back.mix(Rgba::new(0), if dark { part } else { part / 4.0 });
        let up = |part| back.mix(text, part);
        // Readable also on what is a little lighter or darker.
        let clear = |c: Rgba| readable(c, up(0.14), 4.5);
        let [red, green, yellow, blue, mauve] = [1, 2, 3, 4, 5].map(|i| t.palette[i]);
        let peach = red.mix(yellow, 0.5);
        Self {
            title_bar: back,
            tab_bar: deep(0.2),
            tab_active: up(0.14),
            tab_hover: up(0.06),
            line: up(0.1),
            separator: up(0.08),
            title: text,
            tab_text: clear(text.mix(back, 0.2)),
            tab_text_active: text,
            tab_close: clear(text.mix(back, 0.2)),
            icon: clear(text.mix(back, 0.2)),
            text,
            dim: clear(text.mix(back, 0.35)),
            surface: up(0.1),
            surface_high: up(0.2),
            popup: up(0.05),
            well: deep(0.4),
            on_color: if contrast(back, clear(blue)) > 4.5 { back } else if dark { Rgba::new(0) } else { Rgba::new(0xffffff) },
            yellow: clear(yellow),
            green: clear(green),
            red: clear(red),
            blue: clear(blue),
            mauve: clear(mauve),
            peach: clear(peach),
            minimize: yellow,
            maximize: green,
            close: red,
            ..if dark { Self::DARK } else { Self::LIGHT }
        }
    }
}

struct Ground {
    background: u32,
    foreground: u32,
    cursor: u32,
    selection: u32,
    palette: [u32; 16],
}

const DARK: Ground = Ground {
    background: 0x1e1e2e,
    foreground: 0xcdd6f4,
    cursor: 0xf5e0dc,
    selection: 0x585b70,
    palette: [
        0x45475a, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xbac2de,
        0x585b70, 0xf38ba8, 0xa6e3a1, 0xf9e2af, 0x89b4fa, 0xf5c2e7, 0x94e2d5, 0xa6adc8,
    ],
};

/// After Catppuccin Latte, but as dark as it takes to read all of it as text,
/// and no darker: black text on it can be read too (ls).
const LIGHT: Ground = Ground {
    background: 0xeff1f5,
    foreground: 0x3c3f58,
    cursor: 0xb04a34,
    selection: 0xc0cae2,
    palette: [
        0x181926, 0xd20f39, 0x317b21, 0x976014, 0x1560f5, 0xb93696, 0x13787e, 0xacb0be,
        0x6c6f85, 0xd20f39, 0x317b21, 0x976014, 0x1560f5, 0xb93696, 0x13787e, 0xbcc0cc,
    ],
};

pub fn hex(text: &str) -> Option<Rgba> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    u32::from_str_radix(digits, 16).ok().map(Rgba::new)
}

/// The colours of the terminal's own text.
#[derive(Debug, Clone, PartialEq)]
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
    /// The colours that are built in.
    fn built_in(dark: bool) -> Self {
        let ground = if dark { &DARK } else { &LIGHT };
        Self {
            background: Rgba::new(ground.background),
            foreground: Rgba::new(ground.foreground),
            cursor: Rgba::new(ground.cursor),
            selection: Rgba::new(ground.selection),
            palette: std::array::from_fn(|i| match i {
                0..16 => Rgba::new(ground.palette[i]),
                16..232 => {
                    let level = |n: usize| if n == 0 { 0 } else { (n * 40 + 55) as u8 };
                    let i = i - 16;
                    Rgba([level(i / 36), level(i / 6 % 6), level(i % 6), 255])
                }
                _ => {
                    let v = ((i - 232) * 10 + 8) as u8;
                    Rgba([v, v, v, 255])
                }
            }),
            contrast: 1.0,
        }
    }

    fn change(&mut self, background: &Option<String>, foreground: &Option<String>, cursor: &Option<String>, selection: &Option<String>, palette: &[String]) {
        for (text, color) in [(background, &mut self.background), (foreground, &mut self.foreground), (cursor, &mut self.cursor), (selection, &mut self.selection)] {
            if let Some(c) = text.as_deref().and_then(hex) {
                *color = c;
            }
        }
        for (slot, c) in self.palette.iter_mut().zip(palette) {
            *slot = hex(c).unwrap_or(*slot);
        }
    }

    /// The theme that the settings ask for, what is around it, and what was
    /// wrong if something was. `light`: whether the desktop is.
    pub fn choose(c: &config::Colors, light: bool) -> (Self, Window, Option<String>) {
        let name = match c.theme.as_str() {
            "system" if light => &c.when_light,
            "system" => &c.when_dark,
            other => other,
        };
        let (mut theme, mut window, problem) = match name {
            "dark" => (Self::built_in(true), Window::DARK, None),
            "light" => (Self::built_in(false), Window::LIGHT, None),
            name => match config::theme_file(name).and_then(|f| Self::from_file(&f)) {
                Ok((t, w)) => (t, w, None),
                Err(e) => (Self::built_in(true), Window::DARK, Some(format!("{} {name}: {e}", tr("Theme")))),
            },
        };
        theme.change(&c.background, &c.foreground, &c.cursor, &c.selection, &c.palette);
        // Its header would not go with the text any longer.
        if is_dark(theme.background) != window.dark {
            window = Window::around(&theme, !window.dark);
        }
        (theme, window, problem)
    }

    fn from_file(f: &ThemeFile) -> Result<(Self, Window), String> {
        let base = f.background.as_deref().and_then(hex).is_none_or(is_dark);
        let mut theme = Self::built_in(base);
        theme.change(&f.background, &f.foreground, &f.cursor, &f.selection, &f.palette);
        let mut window = Window::around(&theme, base);
        for (name, color) in &f.window {
            let slot = window.by_name(name).ok_or_else(|| format!("[window] {name}?"))?;
            *slot = hex(color).ok_or_else(|| format!("[window] {name} = {color:?}: #rrggbb"))?;
        }
        Ok((theme, window))
    }

    #[cfg(test)]
    pub fn new(c: &config::Colors) -> Self {
        Self::choose(c, false).0
    }

    #[inline(always)]
    pub fn color(&self, color: Color, overrides: &Overrides) -> Rgba {
        match color {
            Color::Spec(rgb) => rgb.into(),
            Color::Indexed(i) => self.index(i as usize, overrides),
            Color::Named(n) => self.index(n as usize, overrides),
        }
    }

    /// Also for programs that ask what a colour is (OSC 4, 10, 11, 12).
    #[inline(always)]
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
        if self.contrast <= 1.0 { fg } else { readable(fg, bg, self.contrast) }
    }

    pub fn dim(&self, c: Rgba) -> Rgba {
        c.mix(self.background, 0.4)
    }
}

fn is_dark(background: Rgba) -> bool {
    contrast(background, Rgba::new(0xffffff)) > contrast(background, Rgba::new(0))
}

fn readable(fg: Rgba, bg: Rgba, least: f32) -> Rgba {
    if contrast(fg, bg) >= least {
        return fg;
    }
    let ends = [Rgba::new(0xffffff), Rgba::new(0)];
    let end = if contrast(ends[0], bg) >= contrast(ends[1], bg) { ends[0] } else { ends[1] };
    // As little as is enough.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..7 {
        let middle = (low + high) / 2.0;
        if contrast(fg.mix(end, middle), bg) >= least { high = middle } else { low = middle }
    }
    fg.mix(end, high)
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

    /// Everything that is written in the window, and what it is written on.
    fn check(name: &str, w: &Window) {
        for (what, text, backs) in [
            ("title", w.title, vec![w.title_bar, w.popup, w.surface]),
            ("tab_text", w.tab_text, vec![w.tab_bar, w.tab_hover]),
            ("tab_text_active", w.tab_text_active, vec![w.tab_active]),
            ("tab_close", w.tab_close, vec![w.tab_active, w.tab_hover]),
            ("icon", w.icon, vec![w.title_bar]),
            ("text", w.text, vec![w.title_bar, w.tab_bar, w.popup, w.surface, w.surface_high, w.well]),
            ("dim", w.dim, vec![w.title_bar, w.tab_bar, w.popup]),
            ("on_color", w.on_color, vec![w.blue, w.red, w.lit(w.blue), w.lit(w.red)]),
            ("yellow", w.yellow, vec![w.title_bar, w.tab_bar]),
            ("green", w.green, vec![w.title_bar, w.tab_bar]),
            ("red", w.red, vec![w.title_bar, w.tab_bar, w.popup]),
            ("blue", w.blue, vec![w.title_bar, w.tab_bar, w.popup]),
            ("peach", w.peach, vec![w.title_bar, w.tab_bar, w.surface]),
            ("found_text", w.found_text, vec![w.found, w.found_current]),
        ] {
            for back in backs {
                assert!(contrast(text, back) >= 4.5, "{name}: {what} {text:?} on {back:?}: {:.1}", contrast(text, back));
            }
        }
    }

    #[test]
    fn everything_can_be_read_in_both_themes() {
        for (name, w, dark) in [("dark", Window::DARK, true), ("light", Window::LIGHT, false)] {
            check(name, &w);
            let t = Theme::built_in(dark);
            check(&format!("around {name}"), &Window::around(&t, dark));
            assert_eq!(is_dark(t.background), dark);
            for c in (1..7).chain(9..15).map(|i| t.palette[i]).chain([t.foreground]) {
                assert!(contrast(c, t.background) >= 4.5, "{name}: {c:?}: {:.1}", contrast(c, t.background));
            }
            // Buttons are seen, and black text on a colour (ls) is read.
            assert!(contrast(w.surface, w.tab_bar) > 1.15 && contrast(w.surface_high, w.surface) > 1.1, "{name}");
            assert!((1..7).all(|i| contrast(t.palette[0], t.palette[i]) > 3.0), "{name}");
            assert!(contrast(t.background, t.cursor) >= 4.5 && contrast(t.foreground, t.selection) >= 4.5, "{name}");
        }
    }

    #[test]
    fn files_and_choices() {
        // Gruvbox, light, with a header of its own.
        let file: ThemeFile = toml::from_str("background = '#fbf1c7'\nforeground = '#3c3836'\n[window]\ntitle_bar = '#ebdbb2'\n").unwrap();
        let (t, w) = Theme::from_file(&file).unwrap();
        assert!(!w.dark && w.title_bar == Rgba::new(0xebdbb2) && t.background == Rgba::new(0xfbf1c7));
        check("gruvbox", &Window { title_bar: t.background, ..w });
        let wrong = |text: &str| Theme::from_file(&toml::from_str(text).unwrap()).unwrap_err();
        assert!(wrong("[window]\nhat = '#ffffff'").contains("hat"));
        assert!(wrong("[window]\ntitle_bar = 'white'").contains("white"));

        let colors = |theme: &str| config::Colors { theme: theme.into(), ..Default::default() };
        assert!(Theme::choose(&colors("system"), false).1.dark);
        assert!(!Theme::choose(&colors("system"), true).1.dark);
        assert!(Theme::choose(&colors("dark"), true).1.dark);
        assert!(Theme::choose(&colors("../no such"), true).2.is_some());
        // A light background of the user's own is not left with a dark header.
        let own = config::Colors { background: Some("#ffffff".into()), foreground: Some("#222222".into()), ..Default::default() };
        assert!(!Theme::choose(&own, false).1.dark);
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
