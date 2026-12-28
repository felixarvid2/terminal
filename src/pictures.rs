//! Pictures in the terminals: kitty's graphics protocol
//! (https://sw.kovidgoyal.net/kitty/graphics-protocol/) and sixel.
//!
//! Only what is sent in the text itself is shown. The protocol can also ask
//! the terminal to open files and shared memory; that would tell a program on
//! another computer what there is on this one, so the answer is no, and
//! programs send the picture instead.

use std::{
    collections::HashSet,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use alacritty_terminal::{
    event::EventListener,
    grid::Dimensions,
    index::Line,
    vte::ansi::Handler,
};
use base64::{
    Engine, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};

use unicode_width::UnicodeWidthChar;

use crate::stream::Screen;

mod film;
mod pack;

/// The longest side of a picture, in pixels, the bytes of one, and those of
/// all pictures in a terminal. The oldest ones go first.
const LONGEST: u32 = 10_000;
const LARGEST: usize = 100 << 20;
const MOST_BYTES: usize = 256 << 20;
const MOST: usize = 1024;
/// What a program may send of a picture before all of it has come: room for
/// one that fills a large screen, even if it is not compressed.
pub const UNFINISHED: usize = 48 << 20;

/// The character that programs write where a part of a picture is to be.
pub const HOLDER: char = '\u{10eeee}';

/// The combining characters that mean 0, 1, 2 and so on after `HOLDER`.
const NUMBERS: &str = "\
    \u{305}\u{30d}\u{30e}\u{310}\u{312}\u{33d}\u{33e}\u{33f}\u{346}\u{34a}\u{34b}\u{34c}\u{350}\u{351}\u{352}\u{357}\u{35b}\u{363}\
    \u{364}\u{365}\u{366}\u{367}\u{368}\u{369}\u{36a}\u{36b}\u{36c}\u{36d}\u{36e}\u{36f}\u{483}\u{484}\u{485}\u{486}\u{487}\u{592}\
    \u{593}\u{594}\u{595}\u{597}\u{598}\u{599}\u{59c}\u{59d}\u{59e}\u{59f}\u{5a0}\u{5a1}\u{5a8}\u{5a9}\u{5ab}\u{5ac}\u{5af}\u{5c4}\
    \u{610}\u{611}\u{612}\u{613}\u{614}\u{615}\u{616}\u{617}\u{657}\u{658}\u{659}\u{65a}\u{65b}\u{65d}\u{65e}\u{6d6}\u{6d7}\u{6d8}\
    \u{6d9}\u{6da}\u{6db}\u{6dc}\u{6df}\u{6e0}\u{6e1}\u{6e2}\u{6e4}\u{6e7}\u{6e8}\u{6eb}\u{6ec}\u{730}\u{732}\u{733}\u{735}\u{736}\
    \u{73a}\u{73d}\u{73f}\u{740}\u{741}\u{743}\u{745}\u{747}\u{749}\u{74a}\u{7eb}\u{7ec}\u{7ed}\u{7ee}\u{7ef}\u{7f0}\u{7f1}\u{7f3}\
    \u{816}\u{817}\u{818}\u{819}\u{81b}\u{81c}\u{81d}\u{81e}\u{81f}\u{820}\u{821}\u{822}\u{823}\u{825}\u{826}\u{827}\u{829}\u{82a}\
    \u{82b}\u{82c}\u{82d}\u{951}\u{953}\u{954}\u{f82}\u{f83}\u{f86}\u{f87}\u{135d}\u{135e}\u{135f}\u{17dd}\u{193a}\u{1a17}\u{1a75}\
    \u{1a76}\u{1a77}\u{1a78}\u{1a79}\u{1a7a}\u{1a7b}\u{1a7c}\u{1b6b}\u{1b6d}\u{1b6e}\u{1b6f}\u{1b70}\u{1b71}\u{1b72}\u{1b73}\u{1cd0}\
    \u{1cd1}\u{1cd2}\u{1cda}\u{1cdb}\u{1ce0}\u{1dc0}\u{1dc1}\u{1dc3}\u{1dc4}\u{1dc5}\u{1dc6}\u{1dc7}\u{1dc8}\u{1dc9}\u{1dcb}\u{1dcc}\
    \u{1dd1}\u{1dd2}\u{1dd3}\u{1dd4}\u{1dd5}\u{1dd6}\u{1dd7}\u{1dd8}\u{1dd9}\u{1dda}\u{1ddb}\u{1ddc}\u{1ddd}\u{1dde}\u{1ddf}\u{1de0}\
    \u{1de1}\u{1de2}\u{1de3}\u{1de4}\u{1de5}\u{1de6}\u{1dfe}\u{20d0}\u{20d1}\u{20d4}\u{20d5}\u{20d6}\u{20d7}\u{20db}\u{20dc}\u{20e1}\
    \u{20e7}\u{20e9}\u{20f0}\u{2cef}\u{2cf0}\u{2cf1}\u{2de0}\u{2de1}\u{2de2}\u{2de3}\u{2de4}\u{2de5}\u{2de6}\u{2de7}\u{2de8}\u{2de9}\
    \u{2dea}\u{2deb}\u{2dec}\u{2ded}\u{2dee}\u{2def}\u{2df0}\u{2df1}\u{2df2}\u{2df3}\u{2df4}\u{2df5}\u{2df6}\u{2df7}\u{2df8}\u{2df9}\
    \u{2dfa}\u{2dfb}\u{2dfc}\u{2dfd}\u{2dfe}\u{2dff}\u{a66f}\u{a67c}\u{a67d}\u{a6f0}\u{a6f1}\u{a8e0}\u{a8e1}\u{a8e2}\u{a8e3}\u{a8e4}\
    \u{a8e5}\u{a8e6}\u{a8e7}\u{a8e8}\u{a8e9}\u{a8ea}\u{a8eb}\u{a8ec}\u{a8ed}\u{a8ee}\u{a8ef}\u{a8f0}\u{a8f1}\u{aab0}\u{aab2}\u{aab3}\
    \u{aab7}\u{aab8}\u{aabe}\u{aabf}\u{aac1}\u{fe20}\u{fe21}\u{fe22}\u{fe23}\u{fe24}\u{fe25}\u{fe26}\u{10a0f}\u{10a38}\u{1d185}\
    \u{1d186}\u{1d187}\u{1d188}\u{1d189}\u{1d1aa}\u{1d1ab}\u{1d1ac}\u{1d1ad}\u{1d242}\u{1d243}\u{1d244}";

pub struct Picture {
    pub key: u64,
    /// The picture, and then each half as large as the one before: for when
    /// it is shown smaller than it is.
    pub levels: Vec<Level>,
    /// Nothing can be seen through it.
    solid: bool,
}

pub struct Level {
    pub w: u32,
    pub h: u32,
    /// RGBA, multiplied with their alpha.
    pub pixels: Vec<u8>,
}

impl Picture {
    fn new(w: u32, h: u32, pixels: Vec<u8>) -> Self {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let solid = pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        let mut levels = vec![Level { w, h, pixels }];
        while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
            let half = half(l);
            levels.push(half);
        }
        Self { key: MADE.fetch_add(1, Ordering::Relaxed), levels, solid }
    }

    fn size(&self) -> (f32, f32) {
        (self.levels[0].w as f32, self.levels[0].h as f32)
    }

    fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.pixels.len()).sum()
    }
}

fn half(of: &Level) -> Level {
    let (w, h) = ((of.w / 2).max(1), (of.h / 2).max(1));
    let mut pixels = Vec::with_capacity(4 * w as usize * h as usize);
    let row = |y: u32| &of.pixels[4 * (y.min(of.h - 1) * of.w) as usize..][..4 * of.w as usize];
    for y in 0..h {
        let (a, b) = (row(2 * y), row(2 * y + 1));
        for x in 0..w as usize {
            let (l, r) = (8 * x, (8 * x + 4).min(a.len() - 4));
            for i in 0..4 {
                let sum = u16::from(a[l + i]) + u16::from(a[r + i]) + u16::from(b[l + i]) + u16::from(b[r + i]);
                pixels.push(((sum + 2) / 4) as u8);
            }
        }
    }
    Level { w, h, pixels }
}

/// The control data: a key is one letter, a value a number or a letter.
#[derive(Clone, Default, Debug)]
struct Keys(Vec<(u8, i64)>);

impl Keys {
    fn read(text: &[u8]) -> Option<Self> {
        let mut out = Vec::new();
        for pair in text.split(|b| *b == b',').filter(|p| !p.is_empty()) {
            let [key, b'=', value @ ..] = pair else { return None };
            let n = match value {
                [c] if c.is_ascii_alphabetic() => i64::from(*c),
                _ => std::str::from_utf8(value).ok()?.parse().ok().filter(|n| (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(n))?,
            };
            out.push((*key, n));
        }
        Some(Self(out))
    }

    fn get(&self, key: u8) -> i64 {
        self.0.iter().rev().find(|(k, _)| *k == key).map_or(0, |(_, n)| *n)
    }

    fn id(&self, key: u8) -> u32 {
        self.get(key).try_into().unwrap_or(0)
    }

    fn size(&self, key: u8) -> f32 {
        self.id(key) as f32
    }

    fn letter(&self, key: u8, default: u8) -> u8 {
        match self.get(key) {
            0 => default,
            n => n.try_into().unwrap_or(b'?'),
        }
    }
}

/// What a program has asked for, all of it: it may come in many parts.
pub struct Request {
    keys: Keys,
    data: Result<Vec<u8>, Error>,
    sixel: bool,
}

type Error = &'static str;

/// Puts the parts together.
#[derive(Default)]
pub struct Reader(Option<Request>);

impl Reader {
    /// Nothing has come that waits for more.
    pub fn at_rest(&self) -> bool {
        self.0.is_none()
    }

    /// How much there is of a picture that waits for more.
    pub fn held(&self) -> usize {
        self.0.as_ref().and_then(|r| r.data.as_ref().ok()).map_or(0, Vec::len)
    }

    /// There will be too much of it.
    pub fn refuse(&mut self) {
        self.0.iter_mut().for_each(|r| r.data = Err("EFBIG:too much data"));
    }

    /// What is in an APC sequence, after the G. `whole`: otherwise there was
    /// too much of it, and only the beginning is left.
    pub fn graphics(&mut self, text: &[u8], whole: bool) -> Option<Request> {
        const BASE64: GeneralPurpose = GeneralPurpose::new(
            &alphabet::STANDARD,
            GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent).with_decode_allow_trailing_bits(true),
        );
        let (keys, data) = text.split_at(text.iter().position(|b| *b == b';').unwrap_or(text.len()));
        let keys = Keys::read(keys)?;
        // Anything that has nothing to do with the parts before it: those
        // will never be whole.
        if keys.letter(b'a', b't') == b'd' || keys.get(b'e') != 0 {
            if keys.get(b'e') == 0 {
                self.0 = None;
            }
            return Some(Request { keys, data: Ok(Vec::new()), sixel: false });
        }
        // Later parts say nothing about the picture. One that does is another,
        // and whoever sent the first was interrupted. (Those of animations
        // say what they are every time.)
        let says = |k: u8| keys.0.iter().any(|(key, _)| *key == k);
        let goes_on = self.0.as_ref().is_some_and(|r| r.keys.get(b'a') == keys.get(b'a') && keys.get(b'a') == i64::from(b'f'));
        if b"afsvt".iter().any(|k| says(*k)) && !goes_on {
            self.0 = None;
        }
        let more = keys.get(b'm') == 1;
        let request = self.0.get_or_insert_with(|| Request { keys, data: Ok(Vec::new()), sixel: false });
        if !whole {
            request.data = Err("EFBIG:too much data");
        } else if let Ok(all) = &mut request.data {
            if BASE64.decode_vec(data.get(1..).unwrap_or_default(), all).is_err() {
                request.data = Err("EINVAL:the data is not base64");
            } else if all.len() > UNFINISHED {
                request.data = Err("EFBIG:too much data");
            }
        }
        if more { None } else { self.0.take() }
    }

    /// What is in a DCS sequence, if it is a sixel picture.
    pub fn sixel(text: Vec<u8>) -> Option<Request> {
        is_sixel(&text).then_some(Request { keys: Keys::default(), data: Ok(text), sixel: true })
    }
}

/// Whether the beginning of a DCS sequence can be that of a sixel picture.
pub fn is_sixel(text: &[u8]) -> bool {
    const NUMBERS: usize = 64;
    text.iter().take(NUMBERS).find(|b| !matches!(b, b'0'..=b'9' | b';')).map_or(text.len() < NUMBERS, |b| *b == b'q')
}

/// A request whose picture has been unpacked, which takes time.
pub struct Ready {
    keys: Keys,
    picture: Result<Picture, Error>,
    /// Of a film.
    frame: Result<Pixels, Error>,
    sixel: bool,
}

/// The width, the height and RGBA, multiplied with their alpha.
type Pixels = (u32, u32, Vec<u8>);

impl Request {
    pub fn refuse(self) -> Ready {
        const BUSY: Error = "EBUSY:too many pictures at once";
        Ready { keys: self.keys, picture: Err(BUSY), frame: Err(BUSY), sixel: self.sixel }
    }

    pub fn unpack(self) -> Ready {
        let keys = self.keys;
        if keys.letter(b'a', b't') == b'f' && !self.sixel {
            return Ready { picture: Err(""), frame: self.data.and_then(|data| unpack(&keys, data)), keys, sixel: false };
        }
        let picture = match self.data {
            Err(e) => Err(e),
            Ok(data) if self.sixel => sixel(&data),
            Ok(data) if matches!(keys.letter(b'a', b't'), b't' | b'T' | b'q') && keys.get(b'e') == 0 => unpack(&keys, data).map(|(w, h, pixels)| Picture::new(w, h, pixels)),
            Ok(_) => Err(""),
        };
        Ready { keys, picture, frame: Err(""), sixel: self.sixel }
    }
}

fn unpack(keys: &Keys, data: Vec<u8>) -> Result<Pixels, Error> {
    if keys.letter(b't', b'd') != b'd' {
        // The same answer whatever there is.
        return Err("EBADF:send the picture in the text");
    }
    let data = match keys.letter(b'o', b' ') {
        b' ' => data,
        b'z' => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, LARGEST).map_err(|_| "EINVAL:the compressed data is broken")?,
        _ => return Err("EINVAL:unknown compression"),
    };
    let (w, h) = (keys.id(b's'), keys.id(b'v'));
    let (w, h, pixels) = match keys.get(b'f') {
        100 => png(&data)?,
        f @ (0 | 24 | 32) => {
            if !fits(w as usize, h as usize) {
                return Err("EINVAL:a picture cannot have that size");
            }
            let (count, size) = (w as usize * h as usize, if f == 24 { 3 } else { 4 });
            if data.len() < count * size {
                return Err("ENODATA:too little data for the size");
            }
            (w, h, rgba(&data[..count * size], size))
        }
        _ => return Err("EINVAL:unknown format"),
    };
    Ok((w, h, pixels))
}

fn fits(w: usize, h: usize) -> bool {
    w > 0 && h > 0 && w.max(h) <= LONGEST as usize && 4 * w * h <= LARGEST
}

/// From pixels of grey, grey and alpha, RGB or RGBA.
fn rgba(data: &[u8], size: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / size * 4);
    let times = |c: u8, a: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    for p in data.chunks_exact(size) {
        out.extend(match *p {
            [g] => [g, g, g, 255],
            [g, a] => [times(g, a), times(g, a), times(g, a), a],
            [r, g, b] => [r, g, b, 255],
            [r, g, b, 255] => [r, g, b, 255],
            [r, g, b, a] => [times(r, a), times(g, a), times(b, a), a],
            _ => [0; 4],
        });
    }
    out
}

fn png(data: &[u8]) -> Result<(u32, u32, Vec<u8>), Error> {
    const BROKEN: Error = "EBADPNG:the PNG data is broken";
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(data), png::Limits { bytes: LARGEST });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| BROKEN)?;
    let (w, h) = (reader.info().width, reader.info().height);
    if !fits(w as usize, h as usize) {
        return Err("EINVAL:a picture cannot have that size");
    }
    let mut pixels = vec![0; reader.output_buffer_size().filter(|n| *n <= LARGEST).ok_or("EFBIG:too much data")?];
    let info = reader.next_frame(&mut pixels).map_err(|_| BROKEN)?;
    Ok((w, h, rgba(&pixels[..info.buffer_size()], info.color_type.samples())))
}

/// A DCS sequence, from its numbers on: six pixels above each other in each
/// character.
fn sixel(text: &[u8]) -> Result<Picture, Error> {
    let start = text.iter().position(|b| *b == b'q').ok_or("")?;
    let mut rest = &text[start + 1..];
    let mut colors = [[0; 4]; 256];
    for (c, rgb) in colors.iter_mut().zip([
        0x000000, 0x3333cc, 0xcc2121, 0x33cc33, 0xcc33cc, 0x33cccc, 0xcccc33, 0x878787, 0x424242, 0x545499, 0x994242, 0x549954, 0x995499, 0x549999,
        0x999954, 0xcccccc_u32,
    ]) {
        *c = [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255];
    }
    let number = |rest: &mut &[u8]| {
        let n = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let value = rest[..n].iter().fold(0_u32, |all, b| all.saturating_mul(10).saturating_add(u32::from(b - b'0')));
        *rest = &rest[n..];
        value
    };
    let numbers = |rest: &mut &[u8]| {
        let (mut out, mut count) = ([0; 5], 0);
        loop {
            let n = number(rest);
            if count < out.len() {
                out[count] = n;
                count += 1;
            }
            match rest.strip_prefix(b";") {
                Some(after) => *rest = after,
                None => return (out, count),
            }
        }
    };
    // Rows of six pixels each, as wide as what has been painted in them.
    let mut bands: Vec<Vec<[[u8; 4]; 6]>> = vec![Vec::new()];
    let (mut x, mut color, mut wanted, mut pixels) = (0, 0, (0, 0), 0);
    // Painting the same again and again is no picture.
    let mut left = LARGEST / 4;
    while let [b, after @ ..] = rest {
        rest = after;
        let (repeat, b) = match b {
            b'!' => {
                let n = number(&mut rest);
                let Some((b, after)) = rest.split_first() else { break };
                rest = after;
                (n.clamp(1, LONGEST) as usize, *b)
            }
            b => (1, *b),
        };
        match b {
            b'?'..=b'~' => {
                let bits = b - b'?';
                let to = (x + repeat).min(LONGEST as usize);
                if bits != 0 && let Some(band) = bands.last_mut() {
                    if band.len() < to {
                        pixels += 6 * (to - band.len());
                        if 4 * pixels > LARGEST {
                            return Err("EFBIG:too much data");
                        }
                        band.resize(to, [[0; 4]; 6]);
                    }
                    left = left.checked_sub(repeat).ok_or("EFBIG:too much data")?;
                    for column in band.get_mut(x..to).unwrap_or_default() {
                        (0..6).filter(|i| bits >> i & 1 == 1).for_each(|i| column[i] = colors[color]);
                    }
                }
                x = to;
            }
            b'$' => x = 0,
            b'-' => {
                x = 0;
                bands.push(Vec::new());
                if 6 * bands.len() > LONGEST as usize {
                    return Err("EFBIG:too much data");
                }
            }
            b'#' => {
                let (n, count) = numbers(&mut rest);
                color = n[0] as usize % colors.len();
                if count >= 5 {
                    let part = |n: u32| ((n.min(100) * 255 + 50) / 100) as u8;
                    colors[color] = match n[1] {
                        1 => hls(n[2], n[3], n[4]),
                        _ => [part(n[2]), part(n[3]), part(n[4]), 255],
                    };
                }
            }
            b'"' => {
                let (n, _) = numbers(&mut rest);
                wanted = (n[2].min(LONGEST) as usize, n[3].min(LONGEST) as usize);
            }
            _ => {}
        }
    }
    while bands.last().is_some_and(Vec::is_empty) {
        bands.pop();
    }
    if wanted.0 * wanted.1 > 64 * pixels {
        // Hardly anything of it is painted.
        wanted = (0, 0);
    }
    let w = bands.iter().map(Vec::len).max().unwrap_or(0).max(wanted.0);
    // The last row of characters may be higher than the picture.
    let painted = 6 * bands.len();
    let h = if wanted.1 > 0 && painted < wanted.1 + 6 { wanted.1 } else { painted };
    if w == 0 || h == 0 {
        return Err("EINVAL:nothing in the picture");
    }
    if 4 * w * h > LARGEST {
        return Err("EFBIG:too much data");
    }
    // What is not painted shows what is below. The numbers at the beginning
    // may ask for the background instead, which is the same.
    let mut out = vec![0; 4 * w * h];
    for (n, band) in bands.iter().enumerate() {
        for (x, column) in band.iter().enumerate() {
            for (i, c) in column.iter().enumerate().filter(|(i, c)| c[3] > 0 && 6 * n + i < h) {
                out[4 * ((6 * n + i) * w + x)..][..4].copy_from_slice(c);
            }
        }
    }
    Ok(Picture::new(w as u32, h as u32, out))
}

/// Hue (with blue at 0), lightness and saturation.
fn hls(h: u32, l: u32, s: u32) -> [u8; 4] {
    let (h, l, s) = (((h + 240) % 360) as f32 / 60.0, l.min(100) as f32 / 100.0, s.min(100) as f32 / 100.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - (h % 2.0 - 1.0).abs());
    let (r, g, b) = [(c, x, 0.0), (x, c, 0.0), (0.0, c, x), (0.0, x, c), (x, 0.0, c), (c, 0.0, x)][h as usize % 6];
    let part = |v: f32| ((v + l - c / 2.0) * 255.0).round() as u8;
    [part(r), part(g), part(b), 255]
}

struct Held {
    /// 0: nobody can ask for it again.
    id: u32,
    number: u32,
    /// The frame that is seen, if it is a film.
    picture: Arc<Picture>,
    film: Option<Box<film::Film>>,
}

/// A picture in its place.
#[derive(Clone)]
struct Placed {
    /// Its own number.
    key: u64,
    picture: Arc<Picture>,
    id: u32,
    placement: u32,
    /// The number of its first line. On the other screen: the row.
    line: i64,
    column: usize,
    columns: usize,
    rows: usize,
    /// Where it is in those cells, in cells: x, y, width and height.
    inside: [f32; 4],
    /// The part of the picture, from 0 to 1.
    part: [f32; 4],
    z: i32,
    sixel: bool,
}

/// Further than any line.
const END: i64 = i64::MAX / 2;

static LAST: AtomicU64 = AtomicU64::new(0);

fn new_key() -> u64 {
    LAST.fetch_add(1, Ordering::Relaxed)
}

impl Placed {
    /// Only what is on these lines. False: nothing is.
    fn cut(&mut self, lines: Range<i64>) -> bool {
        let above = (lines.start - self.line).max(0);
        let below = (self.line.saturating_add(self.rows as i64) - lines.end).max(0);
        if above + below >= self.rows as i64 {
            return false;
        }
        self.line += above;
        self.rows -= (above + below) as usize;
        let [_, y, _, h] = &mut self.inside;
        *y -= above as f32;
        let (over, under) = ((-*y).max(0.0), if below > 0 { (*y + *h - self.rows as f32).max(0.0) } else { 0.0 });
        let left = *h - over - under;
        if left <= 0.0 {
            return false;
        }
        self.part[1] += self.part[3] * over / *h;
        self.part[3] *= left / *h;
        (*y, *h) = (y.max(0.0), left);
        true
    }
}

/// Shown wherever the program writes `HOLDER`.
struct Virtual {
    id: u32,
    placement: u32,
    columns: usize,
    rows: usize,
}

/// A picture, or a part of one, in the window. In cells from the corner.
#[derive(Clone)]
pub struct Shown {
    pub picture: Arc<Picture>,
    pub at: [f32; 4],
    pub part: [f32; 4],
    pub z: i32,
}

/// Cells beside each other that show a part of a picture.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Holder {
    pub column: usize,
    pub count: usize,
    pub id: u32,
    pub placement: u32,
    /// Which cells of the picture.
    pub at: (usize, usize),
}

#[derive(Default)]
pub struct Pictures {
    held: Vec<Held>,
    /// On the main screen, and on the other one.
    placed: [Vec<Placed>; 2],
    virtuals: Vec<Virtual>,
    /// For programs that let us choose.
    chosen: u32,
    /// How wide a cell is for its height.
    cell_shape: f32,
    /// There are some that go away when something is written on them.
    sixels: bool,
}

impl Pictures {
    pub fn clear(&mut self) {
        *self = Self { chosen: self.chosen, cell_shape: self.cell_shape, ..Self::default() };
    }

    /// The other screen is empty again.
    pub fn clear_other(&mut self) {
        self.placed[1].clear();
        self.tidy();
    }

    pub fn clear_main(&mut self) {
        self.placed[0].clear();
        self.tidy();
    }

    /// So many lines up on the other screen, which has nothing above.
    pub fn move_other(&mut self, up: i64) {
        if up > 0 && !self.placed[1].is_empty() {
            self.placed[1].retain_mut(|p| {
                p.line -= up;
                p.cut(0..END)
            });
            self.tidy();
        }
    }

    /// Lines before this one are gone.
    pub fn forget_before(&mut self, line: u64) {
        if !self.placed[0].is_empty() {
            self.placed[0].retain(|p| p.line + p.rows as i64 > line as i64);
            self.tidy();
        }
    }

    /// The first lines of those on the main screen, which move when the
    /// lines are wrapped in other places.
    pub fn lines(&mut self) -> impl Iterator<Item = (u64, &mut i64)> {
        self.placed[0].iter_mut().map(|p| (p.key, &mut p.line))
    }

    pub fn starts(&self) -> impl Iterator<Item = (u64, u64)> {
        self.placed[0].iter().map(|p| (p.key, p.line.max(0) as u64))
    }

    pub fn none_placed(&self) -> bool {
        self.placed.iter().all(Vec::is_empty)
    }

    /// Those that are somewhere, if only in the history, by their keys. And
    /// the ids that `HOLDER` can ask for.
    fn used(&self) -> (HashSet<u64>, HashSet<u32>) {
        (self.placed.iter().flatten().map(|p| p.picture.key).collect(), self.virtuals.iter().map(|v| v.id).collect())
    }

    /// Without those that nobody can see or ask for, and not too many.
    fn tidy(&mut self) {
        for placed in &mut self.placed {
            let many = placed.len().saturating_sub(MOST);
            placed.drain(..many);
        }
        let many = self.virtuals.len().saturating_sub(MOST);
        self.virtuals.drain(..many);
        let (keys, ids) = self.used();
        self.held.retain(|h| h.id != 0 || keys.contains(&h.picture.key));
        let mut bytes: usize = self.held.iter().map(Held::bytes).sum();
        while self.held.len() > 1 && (self.held.len() > MOST || bytes > MOST_BYTES) {
            // Not the last one, which has just come.
            let old = &self.held[..self.held.len() - 1];
            let i = old.iter().position(|h| !keys.contains(&h.picture.key) && !ids.contains(&h.id)).unwrap_or(0);
            let gone = self.held.remove(i);
            bytes -= gone.bytes();
            self.placed.iter_mut().for_each(|p| p.retain(|p| p.picture.key != gone.picture.key));
        }
        self.sixels = self.placed.iter().flatten().any(|p| p.sixel);
    }

    fn position(&self, keys: &Keys) -> Option<usize> {
        let (id, number) = (keys.id(b'i'), keys.id(b'I'));
        self.held.iter().rposition(|h| if id != 0 { h.id == id } else { number != 0 && h.number == number })
    }

    fn find(&self, keys: &Keys) -> Option<&Held> {
        self.position(keys).map(|i| &self.held[i])
    }

    /// Takes a new picture in, in place of the one with the same name.
    fn hold(&mut self, keys: &Keys, picture: Arc<Picture>) -> u32 {
        let (mut id, number) = (keys.id(b'i'), keys.id(b'I'));
        if id != 0 {
            self.held.retain(|h| h.id != id);
            self.placed.iter_mut().for_each(|p| p.retain(|p| p.id != id));
            self.virtuals.retain(|v| v.id != id);
        } else if number != 0 {
            while id == 0 || self.held.iter().any(|h| h.id == id) {
                self.chosen = self.chosen.wrapping_add(1);
                id = self.chosen | 1 << 31;
            }
        }
        self.held.push(Held { id, number, picture, film: None });
        id
    }

    /// What is in the window whose first line is this one. `holders`: the
    /// rows' cells that show parts of pictures.
    pub fn shown<'a>(&self, other: bool, top: u64, rows: usize, holders: impl Iterator<Item = (usize, &'a Holder)>) -> Vec<Shown> {
        let mut out = Vec::new();
        for p in &self.placed[usize::from(other)] {
            let row = p.line - if other { 0 } else { top as i64 };
            if row < rows as i64 && row + p.rows as i64 > 0 {
                let [x, y, w, h] = p.inside;
                out.push((p.z, p.id, Shown { picture: p.picture.clone(), at: [p.column as f32 + x, row as f32 + y, w, h], part: p.part, z: p.z }));
            }
        }
        for (row, h) in holders {
            let Some(v) = self.virtuals.iter().find(|v| v.id == h.id && (h.placement == 0 || v.placement == h.placement)) else { continue };
            let Some(held) = self.held.iter().find(|x| x.id == h.id) else { continue };
            // The cells and the picture have different shapes: as much of it
            // as there is in these.
            let (w, height) = held.picture.size();
            let [x, y, w, height] = fit(w / height / self.cell_shape, v.columns as f32, v.rows as f32);
            let (left, top) = (h.at.0 as f32, h.at.1 as f32);
            let (from, to) = (left.max(x), (left + h.count as f32).min(x + w));
            let (upper, lower) = (top.max(y), (top + 1.0).min(y + height));
            if from < to && upper < lower {
                let part = [(from - x) / w, (upper - y) / height, (to - from) / w, (lower - upper) / height];
                let at = [h.column as f32 + from - left, row as f32 + upper - top, to - from, lower - upper];
                out.push((0, h.id, Shown { picture: held.picture.clone(), at, part, z: 0 }));
            }
        }
        out.sort_by_key(|(z, id, _)| (*z, *id));
        out.into_iter().map(|(.., s)| s).collect()
    }
}

/// The largest place of this shape in the middle of the cells.
fn fit(shape: f32, columns: f32, rows: f32) -> [f32; 4] {
    let w = columns.min(rows * shape);
    let h = w / shape;
    [(columns - w) / 2.0, (rows - h) / 2.0, w, h]
}

impl Holder {
    /// What a cell with `HOLDER` in it shows. What it does not say follows
    /// from the one to the left.
    pub fn read(column: usize, colors: (u32, u32), more: &[char], before: Option<&Holder>) -> Self {
        let mut numbers = more.iter().filter_map(|c| NUMBERS.chars().position(|n| n == *c));
        let (id, placement) = colors;
        let (row, at, high) = (numbers.next(), numbers.next(), numbers.next());
        let before = before.filter(|b| b.column + b.count == column && b.id & 0xff_ffff == id && b.placement == placement);
        let next = |b: &Holder| (b.at.0 + b.count, b.at.1, b.id >> 24);
        let (left, top, byte) = match (row, at, before.map(next)) {
            (None, _, Some(n)) => n,
            (Some(r), None, Some(n)) if n.1 == r => n,
            (Some(r), Some(c), Some(n)) if (n.1, n.0) == (r, c) => n,
            _ => (at.unwrap_or(0), row.unwrap_or(0), 0),
        };
        let byte = high.map_or(byte, |b| b as u32);
        Self { column, count: 1, id: id | byte << 24, placement, at: (left, top) }
    }

    /// One long part rather than many small ones.
    pub fn joins(&self, next: &Holder) -> bool {
        self.column + self.count == next.column
            && (self.id, self.placement, self.at.1) == (next.id, next.placement, next.at.1)
            && self.at.0 + self.count == next.at.0
    }
}

impl<T: EventListener> Screen<T> {
    /// Does what a program has asked for. `cell`: the size of one, in pixels.
    /// Returns the answer to the program.
    pub fn picture(&mut self, ready: Ready, cell: (u16, u16)) -> Option<String> {
        let Ready { keys, picture, frame, sixel } = ready;
        let cell = if cell.0 == 0 || cell.1 == 0 { (10.0, 20.0) } else { (f32::from(cell.0), f32::from(cell.1)) };
        self.pictures.cell_shape = cell.0 / cell.1;
        let action = keys.letter(b'a', b't');
        let mut keys = keys;
        let mut more = String::new();
        let done: Result<(), Error> = (|| {
            if keys.id(b'i') != 0 && keys.id(b'I') != 0 {
                return Err("EINVAL:both an id and a number");
            }
            match action {
                _ if sixel => {
                    let picture = Arc::new(picture?);
                    self.pictures.hold(&keys, picture.clone());
                    let placed = self.place(&picture, 0, &keys, cell, true);
                    self.pictures.tidy();
                    placed
                }
                b'q' if keys.get(b'e') != 0 => {
                    more = features(&keys);
                    Ok(())
                }
                b'q' => picture.map(drop),
                b't' | b'T' => {
                    let picture = Arc::new(picture?);
                    let id = self.pictures.hold(&keys, picture.clone());
                    if id != 0 && keys.id(b'i') == 0 {
                        keys.0.push((b'i', i64::from(id)));
                    }
                    let placed = if action == b'T' { self.place(&picture, id, &keys, cell, false) } else { Ok(()) };
                    self.pictures.tidy();
                    placed
                }
                b'p' => {
                    let (id, picture) = self.pictures.find(&keys).map(|h| (h.id, h.picture.clone())).ok_or("ENOENT:there is no such picture")?;
                    if keys.id(b'i') == 0 {
                        keys.0.push((b'i', i64::from(id)));
                    }
                    self.place(&picture, id, &keys, cell, false)
                }
                b'd' => {
                    self.delete(&keys);
                    Err("")
                }
                b'f' => self.pictures.frame(&keys, frame?),
                b'c' => self.pictures.compose(&keys),
                // Nobody waits for more than what is wrong.
                b'a' => self.pictures.control(&keys).and(Err("")),
                _ => Err("EINVAL:unknown action"),
            }
        })();
        let (id, number, placement, quiet) = (keys.id(b'i'), keys.id(b'I'), keys.id(b'p'), keys.get(b'q'));
        let text = done.err().unwrap_or("OK");
        if (id == 0 && number == 0) || text.is_empty() || quiet >= 2 || (quiet == 1 && done.is_ok()) {
            return None;
        }
        let name = |key: &str, n: u32| if n == 0 { String::new() } else { format!(",{key}={n}") };
        Some(format!("\x1b_Gi={id}{}{}{more};{text}\x1b\\", name("I", number), name("p", placement)))
    }

    fn place(&mut self, picture: &Arc<Picture>, id: u32, keys: &Keys, cell: (f32, f32), sixel: bool) -> Result<(), Error> {
        if keys.id(b'P') != 0 {
            return Err("EINVAL:places relative to others are not known");
        }
        let (all_w, all_h) = picture.size();
        let (x, y) = (keys.size(b'x').min(all_w), keys.size(b'y').min(all_h));
        let rest = |wanted: f32, room: f32| if wanted == 0.0 { room } else { wanted.min(room) };
        let (w, h) = (rest(keys.size(b'w'), all_w - x), rest(keys.size(b'h'), all_h - y));
        if w <= 0.0 || h <= 0.0 {
            return Err("EINVAL:nothing of the picture is left");
        }
        // Everything from here on is measured in cells.
        let (left, top) = (keys.size(b'X').min(cell.0 - 1.0) / cell.0, keys.size(b'Y').min(cell.1 - 1.0) / cell.1);
        let shape = w / h / self.pictures.cell_shape;
        let most = LONGEST as f32;
        let (c, r) = (keys.size(b'c').min(most), keys.size(b'r').min(most));
        // Not one more for what the sums lack in exactness.
        let up = |cells: f32| (cells - 0.001).ceil();
        let (inside, columns, rows) = match (c > 0.0, r > 0.0) {
            (true, true) => {
                let [x, y, w, h] = fit(shape, c, r);
                ([x + left, y + top, w, h], c, r)
            }
            (true, false) => ([left, top, c, c / shape], c, up(c / shape + top)),
            (false, true) => ([left, top, r * shape, r], up(r * shape + left), r),
            (false, false) => ([left, top, w / cell.0, h / cell.1], up(w / cell.0 + left), up(h / cell.1 + top)),
        };
        let (columns, rows) = (columns.clamp(1.0, most) as usize, rows.clamp(1.0, most) as usize);
        let placement = if id == 0 { 0 } else { keys.id(b'p') };
        if keys.id(b'U') == 1 {
            self.pictures.virtuals.retain(|v| (v.id, v.placement) != (id, placement));
            self.pictures.virtuals.push(Virtual { id, placement, columns, rows });
            return Ok(());
        }
        let other = self.alternate();
        if !other && !self.counts() {
            // Without a history nobody knows where the lines go.
            return Err("ENOTSUP:pictures need a history");
        }
        let point = self.grid().cursor.point;
        let (mut line, column) = (if other { i64::from(point.line.0) } else { self.id(point.line) as i64 }, point.column.0);
        let z = keys.get(b'z').clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
        let placed = &mut self.pictures.placed[usize::from(other)];
        placed.retain(|p| {
            let same = placement != 0 && (p.id, p.placement) == (id, placement);
            // Films are pictures on top of each other.
            let film = p.sixel == sixel && (sixel || id == 0 && p.id == 0 && picture.solid && p.z == z);
            let below = film && (p.line, p.column) == (line, column) && p.rows <= rows && p.columns <= columns;
            !same && !below
        });
        // The cursor goes to the last row, and past it for kitty's.
        let columns_after = column + columns;
        let wraps = !sixel && columns_after >= self.columns();
        let (top, bottom) = self.region();
        let mut moved = false;
        if keys.get(b'C') != 1 {
            for _ in 0..rows - 1 + usize::from(wraps) {
                // The text moves up, but not into the history.
                if self.grid().cursor.point.line.0 + 1 == bottom && (other || top > 0) {
                    line -= 1;
                    moved = true;
                }
                self.line_feed();
                self.trim();
            }
            self.goto_col(if sixel { column } else if wraps { 0 } else { columns_after });
        }
        let mut new = Placed {
            key: new_key(),
            picture: picture.clone(), id, placement, line, column, columns, rows, inside, sixel, z,
            part: [x / all_w, y / all_h, w / all_w, h / all_h],
        };
        // What had no room among the lines that scroll is above them now.
        let from = if moved { self.first() + i64::from(top) } else { -END };
        if new.cut(from..END) {
            self.pictures.placed[usize::from(other)].push(new);
        }
        self.pictures.tidy();
        Ok(())
    }

    /// The first line that scrolls, and the one after the last.
    fn region(&self) -> (i32, i32) {
        self.margins.unwrap_or((0, self.screen_lines() as i32))
    }

    /// The number of the first line in the window, or 0 on the other screen,
    /// as the pictures count.
    pub fn first(&self) -> i64 {
        if self.alternate() { 0 } else { self.id(Line(0)) as i64 }
    }

    /// The pictures go with the text when it moves inside the window. `first`:
    /// as it was before. `up`: less than 0 is down.
    fn scrolled(&mut self, first: i64, (top, bottom): (i32, i32), up: i64) {
        let other = self.alternate();
        let to_the_end = bottom == self.screen_lines() as i32;
        let placed = &mut self.pictures.placed[usize::from(other)];
        let count = placed.len();
        let (from, to) = (first + i64::from(top), first + i64::from(bottom));
        if !other && top == 0 && up > 0 {
            // Into the history, where the lines keep their numbers. Those
            // below do not move, and so get others.
            placed.iter_mut().filter(|p| p.line >= to).for_each(|p| p.line += up);
            return;
        }
        placed.retain_mut(|p| {
            // Those that are only partly among these lines stay. Below the
            // last row of the window there is nothing else.
            if p.line < from || p.line >= to || p.line + p.rows as i64 > to && !to_the_end {
                return true;
            }
            p.line -= up;
            p.cut(from..if up > 0 { END } else { to })
        });
        if placed.len() < count {
            self.pictures.tidy();
        }
    }

    /// To the next line, which may move the others.
    pub fn line_feed(&mut self) {
        self.moving(true, |term| term.linefeed());
    }

    /// Something that goes to the next line, if that is so.
    pub fn moving(&mut self, next_line: bool, act: impl FnOnce(&mut alacritty_terminal::Term<T>)) {
        if !next_line || self.pictures.none_placed() {
            return self.step(act);
        }
        let (region, first) = (self.region(), self.first());
        let scrolls = self.grid().cursor.point.line.0 + 1 == region.1;
        self.step(act);
        if scrolls {
            self.scrolled(first, region, 1);
        }
    }

    /// A character, which may do the same if there is no room for it.
    pub fn input(&mut self, c: char) {
        if self.pictures.none_placed() {
            return self.step(|term| term.input(c));
        }
        let (cursor, width) = (&self.grid().cursor, c.width().unwrap_or(0));
        let full = cursor.input_needs_wrap || width == 2 && cursor.point.column.0 + 1 >= self.columns();
        self.moving(width > 0 && full && self.mode().contains(alacritty_terminal::term::TermMode::LINE_WRAP), |term| term.input(c));
        let cursor = &self.grid().cursor;
        let (at, end) = (cursor.point.line.0, cursor.point.column.0 + usize::from(cursor.input_needs_wrap));
        self.written(at..at + 1, end.saturating_sub(width)..end);
    }

    /// Something is written there, or taken away: that goes for sixels too,
    /// but not for kitty's pictures.
    #[inline]
    pub fn written(&mut self, lines: Range<i32>, columns: Range<usize>) {
        if self.pictures.sixels && !columns.is_empty() {
            self.written_over(lines, columns);
        }
    }

    fn written_over(&mut self, lines: Range<i32>, columns: Range<usize>) {
        let (first, other) = (self.first(), self.alternate());
        let (from, to) = (first + i64::from(lines.start), first + i64::from(lines.end));
        let hit = |p: &Placed| p.sixel && p.line < to && p.line + p.rows as i64 > from && p.column < columns.end && p.column + p.columns > columns.start;
        let placed = &mut self.pictures.placed[usize::from(other)];
        if !placed.iter().any(hit) {
            return;
        }
        for p in std::mem::take(placed) {
            if hit(&p) {
                placed.extend([-END..from, to..END].into_iter().filter_map(|lines| {
                    let mut left = Placed { key: new_key(), ..p.clone() };
                    left.cut(lines).then_some(left)
                }));
            } else {
                placed.push(p);
            }
        }
        self.pictures.tidy();
    }

    /// Sequences that move lines or take text away. To be called before they
    /// are carried out; `numbers`: those of a CSI sequence.
    pub fn before(&mut self, action: u8, csi: bool, number: impl Fn(u16) -> u16) {
        if self.pictures.none_placed() {
            return;
        }
        let (region, first, cursor) = (self.region(), self.first(), self.grid().cursor.point);
        let (line, column) = (cursor.line.0, cursor.column.0);
        let (columns, rows) = (self.columns(), self.screen_lines() as i32);
        let inside = (region.0..region.1).contains(&line);
        let n = |from: i32| i64::from(number(1)).min(i64::from(region.1 - from));
        match (csi, action) {
            (false, b'D' | b'E') if line + 1 == region.1 => self.scrolled(first, region, 1),
            (false, b'M') if line == region.0 => self.scrolled(first, region, -1),
            (true, b'S') => self.scrolled(first, region, n(region.0)),
            (true, b'T') => self.scrolled(first, region, -n(region.0)),
            (true, b'M') if inside => self.scrolled(first, (line, region.1), n(line)),
            (true, b'L') if inside => self.scrolled(first, (line, region.1), -n(line)),
            // All of the screen is for `cleared`.
            (true, b'K' | b'J') if number(0) < 2 || action == b'K' && number(0) == 2 => {
                let what = number(0);
                self.written(line..line + 1, match what {
                    0 => column..columns,
                    1 => 0..column + 1,
                    _ => 0..columns,
                });
                match (action, what) {
                    (b'J', 0) => self.written(line + 1..rows, 0..columns),
                    (b'J', 1) => self.written(0..line, 0..columns),
                    _ => {}
                }
            }
            (true, b'X') => self.written(line..line + 1, column..(column + usize::from(number(1))).min(columns)),
            (true, b'P' | b'@') => self.written(line..line + 1, column..columns),
            _ => {}
        }
    }

    fn delete(&mut self, keys: &Keys) {
        let what = keys.letter(b'd', b'a');
        if let b'f' | b'F' = what {
            return self.pictures.delete_frame(keys, what == b'F');
        }
        let other = self.alternate();
        let first = if other { 0 } else { self.id(Line(0)) as i64 };
        let cursor = self.grid().cursor.point;
        let (id, placement) = (self.pictures.find(keys).map_or(0, |h| h.id), keys.id(b'p'));
        let (x, y, z) = (keys.id(b'x') as usize, i64::from(keys.id(b'y')), keys.get(b'z'));
        let on = |p: &Placed, column: usize, row: i64| (p.column..p.column + p.columns).contains(&column) && (p.line..p.line + p.rows as i64).contains(&(first + row));
        let named = |i: u32, p: u32| match what.to_ascii_lowercase() {
            b'i' | b'n' => id != 0 && i == id && (placement == 0 || p == placement),
            b'r' => i != 0 && (keys.id(b'x')..=keys.id(b'y')).contains(&i),
            _ => false,
        };
        let gone = |p: &Placed| match what.to_ascii_lowercase() {
            b'a' => p.line + p.rows as i64 > first,
            b'c' => on(p, cursor.column.0, i64::from(cursor.line.0)),
            b'p' => on(p, x.wrapping_sub(1), y - 1),
            b'q' => on(p, x.wrapping_sub(1), y - 1) && i64::from(p.z) == z,
            b'x' => (p.column..p.column + p.columns).contains(&x.wrapping_sub(1)),
            b'y' => (p.line..p.line + p.rows as i64).contains(&(first + y - 1)),
            b'z' => i64::from(p.z) == z,
            _ => named(p.id, p.placement),
        };
        let mut ids = Vec::new();
        self.pictures.placed[usize::from(other)].retain(|p| {
            let gone = gone(p);
            if gone {
                ids.push(p.id);
            }
            !gone
        });
        self.pictures.virtuals.retain(|v| !named(v.id, v.placement));
        if what.is_ascii_uppercase() {
            ids.extend(self.pictures.held.iter().map(|h| h.id).filter(|i| named(*i, placement)));
            let (keys, wanted) = self.pictures.used();
            self.pictures.held.retain(|h| !ids.contains(&h.id) || keys.contains(&h.picture.key) || wanted.contains(&h.id));
        }
        self.pictures.tidy();
    }

    /// ED 2: the text goes into the history, and what is left of pictures on
    /// the screen goes away.
    pub fn cleared(&mut self) {
        if self.alternate() {
            self.pictures.clear_other();
        } else if !self.pictures.placed[0].is_empty() {
            let first = self.id(Line(0)) as i64;
            self.pictures.placed[0].retain(|p| p.line + p.rows as i64 <= first);
            self.pictures.tidy();
        }
    }
}

/// Which of the keys in a question about what we can do we know.
fn features(keys: &Keys) -> String {
    let action = keys.letter(b'e', b' ');
    if !matches!(action, b't' | b'T' | b'p' | b'd' | b'q' | b'f' | b'a' | b'c') {
        return String::new();
    }
    let mut out = format!(",e={}", char::from(action));
    for (key, n) in &keys.0 {
        let letter = (*n).try_into().ok().filter(u8::is_ascii_alphabetic);
        let known = match (key, letter) {
            (b'f', _) => matches!(n, 24 | 32 | 100),
            (b't', l) => l == Some(b'd'),
            (b'o', l) => l == Some(b'z'),
            (b'U' | b'C', _) => *n == 1,
            (b'Y' | b'v', _) if matches!(action, b'f' | b'a') => *n != 0,
            (b's' | b'v' | b'x' | b'y' | b'w' | b'h' | b'X' | b'Y' | b'c' | b'r' | b'z' | b'p', _) => *n != 0,
            (b'd', Some(l)) => b"aicfnpqrxyz".contains(&l.to_ascii_lowercase()),
            _ => false,
        };
        if known {
            let value = letter.filter(|_| matches!(key, b't' | b'o' | b'd')).map_or_else(|| n.to_string(), |l| char::from(l).to_string());
            out += &format!(",{}={value}", char::from(*key));
        }
    }
    out
}

/// Whether text is drawn over the picture, and cells with a colour too.
pub fn level(z: i32) -> usize {
    match z {
        i32::MIN..-0x4000_0000 => 0,
        -0x4000_0000..0 => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use alacritty_terminal::{event::VoidListener, index::Point};

    use super::*;
    use crate::stream::{
        Piece, Stream,
        tests::{feed, screen},
    };

    const CELL: (u16, u16) = (10, 20);

    struct Tab {
        screen: Screen<VoidListener>,
        stream: Stream,
        told: Vec<u8>,
        size: (usize, usize),
    }

    impl Tab {
        fn new(columns: usize, rows: usize) -> Self {
            Self { screen: screen(columns, rows), stream: Stream::new(), told: Vec::new(), size: (columns, rows) }
        }

        /// Returns what the terminal answers.
        fn write(&mut self, text: &str) -> String {
            let (mut rest, mut out) = (text.as_bytes(), String::new());
            while !rest.is_empty() {
                // In small parts, which may cut anything off anywhere.
                let n = self.stream.feed(&mut self.screen, &rest[..rest.len().min(7)], |_, p| match p {
                    Piece::Reply(text) => out += &text,
                    Piece::Bytes(b) => self.told.extend(b),
                    _ => {}
                });
                rest = &rest[n..];
                if let Some(r) = self.stream.picture.take() {
                    out += &self.screen.picture(r.unpack(), CELL).unwrap_or_default();
                }
            }
            out
        }

        fn shown(&self) -> Vec<([f32; 4], [f32; 4])> {
            let top = self.screen.id(Line(-(self.screen.grid().display_offset() as i32)));
            self.screen.pictures.shown(self.screen.alternate(), top, self.size.1, [].into_iter()).into_iter().map(|s| (s.at, s.part)).collect()
        }

        fn play(&mut self, now: Instant) -> Option<Instant> {
            let top = self.screen.id(Line(-(self.screen.grid().display_offset() as i32)));
            let other = self.screen.alternate();
            self.screen.pictures.play(other, top, self.size.1, [].iter(), now)
        }

        /// The first two pixels of what is seen.
        fn pixels(&self) -> [u8; 8] {
            let top = self.screen.id(Line(-(self.screen.grid().display_offset() as i32)));
            let all = self.screen.pictures.shown(self.screen.alternate(), top, self.size.1, [].into_iter());
            all[0].picture.levels[0].pixels[..8].try_into().unwrap()
        }

        fn cursor(&self) -> (i32, usize) {
            let Point { line, column } = self.screen.grid().cursor.point;
            (line.0, column.0)
        }
    }

    /// 30 by 40 pixels: three columns and two rows.
    fn red(keys: &str) -> String {
        let data = base64::engine::general_purpose::STANDARD.encode([255, 0, 0].repeat(30 * 40));
        format!("\x1b_Gf=24,s=30,v=40,{keys};{data}\x1b\\")
    }

    const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

    #[test]
    fn placing_and_scrolling() {
        let mut t = Tab::new(20, 5);
        assert_eq!(t.write(&format!("a\r\nb{}c", red("a=T"))), "");
        assert_eq!(t.shown(), [([1.0, 1.0, 3.0, 2.0], WHOLE)]);
        assert_eq!(t.cursor(), (2, 5));
        assert_eq!(t.told, b"a\r\nbc");
        t.write("\r\n\n\n\n");
        assert_eq!(t.shown()[0].0, [1.0, -1.0, 3.0, 2.0]);
        t.write("\n");
        assert_eq!(t.shown(), []);
        t.screen.scroll_display(alacritty_terminal::grid::Scroll::Delta(2));
        assert_eq!(t.shown()[0].0, [1.0, 0.0, 3.0, 2.0]);
        // At the bottom, the text moves up to make room.
        t.write("\x1b[5;1H");
        t.write(&red("a=T"));
        t.screen.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        assert_eq!(t.shown()[0].0, [0.0, 3.0, 3.0, 2.0]);
        assert_eq!(t.cursor(), (4, 3));
    }

    #[test]
    fn answers() {
        let mut t = Tab::new(20, 5);
        // How programs find out.
        assert_eq!(t.write("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c"), "\x1b_Gi=31;OK\x1b\\\x1b[?62;4;22c");
        assert_eq!(t.write("\x1b_Ga=q,i=31,e=T,U=1,C=1,P=3\x1b\\"), "\x1b_Gi=31,e=T,U=1,C=1;OK\x1b\\");
        assert_eq!(t.write("\x1b_Ga=q,i=31,e=x,r=1\x1b\\"), "\x1b_Gi=31;OK\x1b\\");
        assert!(t.shown().is_empty());
        // Files are not looked at, whether they are there or not.
        for file in ["L2V0Yy9wYXNzd2Q=", "L25vc3VjaA=="] {
            assert_eq!(t.write(&format!("\x1b_Gi=1,a=T,f=100,t=f;{file}\x1b\\")), "\x1b_Gi=1;EBADF:send the picture in the text\x1b\\");
        }
        assert_eq!(t.write(&red("a=t,i=7")), "\x1b_Gi=7;OK\x1b\\");
        assert_eq!(t.write(&red("a=t,i=7,q=1")), "");
        assert_eq!(t.write("\x1b_Ga=p,i=7,p=3\x1b\\"), "\x1b_Gi=7,p=3;OK\x1b\\");
        assert_eq!(t.write("\x1b_Ga=p,i=8\x1b\\"), "\x1b_Gi=8;ENOENT:there is no such picture\x1b\\");
        assert_eq!(t.write("\x1b_Ga=p,i=8,q=2\x1b\\"), "");
        assert!(t.write("\x1b_Ga=p,i=8,I=2\x1b\\").contains("EINVAL"));
        assert_eq!(t.write("\x1b_Gi=9,s=10,v=10;AAAA\x1b\\"), "\x1b_Gi=9;ENODATA:too little data for the size\x1b\\");
        assert_eq!(t.write("\x1b_Gi=9,s=10,v=10;%%\x1b\\"), "\x1b_Gi=9;EINVAL:the data is not base64\x1b\\");
        // In parts, each with an end of its own, and an untidy one.
        assert_eq!(t.write("\x1b_Gi=9,s=2,v=1,f=24,m=1\x1b\\\x1b_Gm=1;AAB=\x1b\\\x1b_Gm=1;AAAAAA==\x1b\\\x1b_Gm=0\x1b\\"), "\x1b_Gi=9;OK\x1b\\");
        // Numbers: the terminal chooses the id.
        let answer = t.write(&red("a=T,I=13"));
        assert!(answer.starts_with("\x1b_Gi=2147483649,I=13;OK"), "{answer:?}");
        assert!(t.write("\x1b_Ga=p,I=13\x1b\\").contains("i=2147483649,I=13;OK"));
        // What nobody understands is no answer, and no text.
        assert_eq!(t.write("\x1b_Gwhat;is\x1b\\\x1b_other\x1b\\\x1bPnothing\x1b\\"), "");
        assert_eq!(t.write("\x1b[?1;1;0S\x1b[?2;1S\x1b[?3;1S"), "\x1b[?1;0;256S\x1b[?2;0;5000;5000S\x1b[?3;1S");
        assert!(!t.told.iter().any(|b| b"AGow".contains(b)), "{:?}", t.told.escape_ascii().to_string());
    }

    #[test]
    fn sizes() {
        let mut t = Tab::new(40, 20);
        let mut at = |keys: &str| {
            t.write("\x1b[H\x1b_Ga=d\x1b\\");
            t.write(&red(&format!("a=T,{keys}")));
            (t.shown()[0], t.cursor())
        };
        assert_eq!(at("c=6"), (([0.0, 0.0, 6.0, 4.0], WHOLE), (3, 6)));
        assert_eq!(at("r=1"), (([0.0, 0.0, 1.5, 1.0], WHOLE), (0, 2)));
        // In the middle, in its own shape.
        assert_eq!(at("c=10,r=4"), (([2.0, 0.0, 6.0, 4.0], WHOLE), (3, 10)));
        assert_eq!(at("X=5,Y=10"), (([0.5, 0.5, 3.0, 2.0], WHOLE), (2, 4)));
        assert_eq!(at("x=15,y=10,w=100,h=20"), (([0.0, 0.0, 1.5, 1.0], [0.5, 0.25, 0.5, 0.5]), (0, 2)));
        assert_eq!(at("C=1"), (([0.0, 0.0, 3.0, 2.0], WHOLE), (0, 0)));
    }

    #[test]
    fn taking_away() {
        let mut t = Tab::new(40, 10);
        let two = |t: &mut Tab| {
            t.write("\x1b[H");
            t.write(&(red("a=T,i=1,z=-1") + "\r\n\n" + &red("a=T,i=2,p=5")));
        };
        for (what, left) in [
            ("", 0), ("d=i,i=1", 1), ("d=I,i=2,p=4", 2), ("d=I,i=2,p=5", 1), ("d=z,z=-1", 1), ("d=p,x=3,y=2", 1), ("d=p,x=4,y=2", 2),
            ("d=x,x=2", 0), ("d=y,y=4", 1), ("d=r,x=1,y=2", 0), ("d=c", 2), ("d=q,x=1,y=1,z=0", 2),
        ] {
            t.write("\x1b_Ga=d,d=A\x1b\\");
            two(&mut t);
            assert_eq!(t.shown().len(), 2);
            t.write(&format!("\x1b_Ga=d,{what}\x1b\\"));
            assert_eq!(t.shown().len(), left, "{what}");
        }
        t.write("\x1b_Ga=d,d=a\x1b\\");
        assert_eq!(t.screen.pictures.held.len(), 2);
        t.write("\x1b_Ga=d,d=I,i=1\x1b\\");
        assert_eq!(t.screen.pictures.held.len(), 1);
        // Clearing the screen, and everything.
        two(&mut t);
        t.write("\x1b[H\x1b[2J");
        assert_eq!(t.shown(), []);
        two(&mut t);
        t.write("\x1bc");
        assert!(t.shown().is_empty() && t.screen.pictures.held.is_empty());
    }

    #[test]
    fn the_other_screen() {
        let mut t = Tab::new(20, 5);
        t.write(&red("a=T"));
        t.write("\x1b[?1049h\x1b[4;1H");
        assert_eq!(t.shown(), []);
        t.write(&red("a=T"));
        assert_eq!(t.shown()[0].0, [0.0, 3.0, 3.0, 2.0]);
        t.write(&red("a=T,r=4"));
        assert_eq!(t.shown().iter().map(|s| s.0[1]).collect::<Vec<_>>(), [0.0, 1.0]);
        t.write("\x1b[2J");
        assert_eq!(t.shown(), []);
        t.write(&red("a=T"));
        t.write("\x1b[?1049l");
        assert_eq!(t.shown()[0].0, [0.0, 0.0, 3.0, 2.0]);
        t.write("\x1b[?1049h");
        assert_eq!(t.shown(), []);
    }

    #[test]
    fn another_width() {
        let mut t = Tab::new(20, 8);
        t.write(&"x".repeat(35));
        t.write("\r\n");
        t.write(&red("a=T"));
        assert_eq!(t.shown()[0].0[1], 2.0);
        for (cols, last) in [(10, 5), (40, 35), (7, 7), (20, 15)] {
            crate::blocks::resize(&mut t.screen, crate::session::Size { cols, rows: 8 });
            // Below the last row of the text, wherever that went.
            let row = Line(t.shown()[0].0[1] as i32);
            let text = |row: Line| t.screen.grid()[row].into_iter().filter(|c| c.c == 'x').count();
            assert_eq!((text(row - 1), text(row)), (last, 0), "{cols}");
        }
    }

    #[test]
    fn holders() {
        let mut t = Tab::new(20, 5);
        t.write(&red("a=T,U=1,i=42,c=3,r=2,q=2"));
        assert_eq!((t.shown().len(), t.cursor()), (0, (0, 0)));
        let row = |t: &Tab, y: i32| {
            let mut out: Vec<Holder> = Vec::new();
            for (x, c) in t.screen.grid()[Line(y)].into_iter().enumerate().filter(|(_, c)| c.c == HOLDER) {
                let id = if let alacritty_terminal::vte::ansi::Color::Indexed(n) = c.fg { n.into() } else { 0 };
                let new = Holder::read(x, (id, 0), c.zerowidth().unwrap_or(&[]), out.last());
                match out.last_mut() {
                    Some(l) if l.joins(&new) => l.count += 1,
                    _ => out.push(new),
                }
            }
            out
        };
        t.write("\x1b[38;5;42m\u{10eeee}\u{305}\u{305}\u{10eeee}\u{305}\u{30d}\u{10eeee}\r\n");
        t.write(" \u{10eeee}\u{30d}\u{10eeee}\u{10eeee}\u{30d}\u{305}\u{10eeee}\u{30d}\u{305}\u{30e}");
        let holder = |column, count, id, at| Holder { column, count, id, placement: 0, at };
        assert_eq!(row(&t, 0), [holder(0, 3, 42, (0, 0))]);
        assert_eq!(row(&t, 1), [holder(1, 2, 42, (0, 1)), holder(3, 1, 42, (0, 1)), holder(4, 1, 42 + (2 << 24), (0, 1))]);
        let all: Vec<_> = (0..2).flat_map(|y| row(&t, y).into_iter().map(move |h| (y as usize, h))).collect();
        let shown = t.screen.pictures.shown(false, 0, 5, all.iter().map(|(y, h)| (*y, h)));
        let shown: Vec<_> = shown.iter().map(|s| (s.at, s.part)).collect();
        assert_eq!(shown[0], ([0.0, 0.0, 3.0, 1.0], [0.0, 0.0, 1.0, 0.5]));
        assert_eq!(shown[1].0, [1.0, 1.0, 2.0, 1.0]);
        assert_eq!(shown.len(), 3);
    }

    #[test]
    fn png_and_zlib() {
        let mut file = Vec::new();
        let mut e = png::Encoder::new(&mut file, 2, 1);
        e.set_color(png::ColorType::GrayscaleAlpha);
        e.write_header().unwrap().write_image_data(&[200, 128, 255, 255]).unwrap();
        let level = |keys: &str, data: &[u8]| {
            unpack(&Keys::read(keys.as_bytes()).unwrap(), data.to_vec()).map(|(w, h, pixels)| Picture::new(w, h, pixels)).map(|p| (p.levels[0].pixels.clone(), p.levels.len()))
        };
        let pixels = vec![100, 100, 100, 128, 255, 255, 255, 255];
        assert_eq!(level("f=100", &file), Ok((pixels.clone(), 2)));
        assert_eq!(level("f=100", &file[..file.len() - 20]), Err("EBADPNG:the PNG data is broken"));
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(&[200, 200, 200, 128, 255, 255, 255, 255], 6);
        assert_eq!(level("s=2,v=1,o=z", &packed), Ok((pixels, 2)));
        assert!(level("s=2,v=1,o=z", &file).is_err());
        assert!(level("s=20000,v=1", &[0; 80000]).is_err());
    }

    #[test]
    fn sixels() {
        let pixels = |text: &str| sixel(text.as_bytes()).map(|p| (p.levels[0].w, p.levels[0].h, p.levels[0].pixels.clone()));
        let (w, h, all) = pixels("0;1;0q\"1;1;3;2#1;2;100;0;0#2;2;0;0;100#1!2A$#2@@@").unwrap();
        let (red, blue, none) = ([255, 0, 0, 255], [0, 0, 255, 255], [0; 4]);
        assert_eq!((w, h, all), (3, 2, [blue, blue, blue, red, red, none].concat()));
        let (w, h, all) = pixels("q#1;1;120;50;100~-~").unwrap();
        assert_eq!((w, h, &all[..4]), (1, 12, &red[..]));
        assert!(pixels("q").is_err() && pixels("q!99999999~!99999999~-").is_ok());
        let mut t = Tab::new(20, 5);
        t.write("ab\x1bP0;1q#1;2;0;100;0!15~-!15~-!15~-!15~\x1b\\");
        assert_eq!((t.shown()[0].0, t.cursor()), ([2.0, 0.0, 1.5, 1.2], (1, 2)));
        // A film.
        t.write("\x1b[H\x1b[1;3H\x1bPq!15~-!15~-!15~-!15~\x1b\\");
        assert_eq!(t.shown().len(), 1);
    }

    /// What a review found.
    #[test]
    fn with_the_text() {
        let places = |t: &Tab| t.shown().iter().map(|s| (s.0[1], s.0[3])).collect::<Vec<_>>();
        // The other screen has no history.
        let mut t = Tab::new(20, 5);
        t.write(&format!("\x1b[?1049h\x1b[3;1H{}\x1b[5;1H\n", red("a=T")));
        assert_eq!(places(&t), [(1.0, 2.0)]);
        t.write("\n\n");
        assert_eq!(t.shown(), [([0.0, 0.0, 3.0, 1.0], [0.0, 0.5, 1.0, 0.5])]);
        t.write("\x1bM\x1b[H\x1bM\x1bM");
        assert_eq!(places(&t), [(2.0, 1.0)]);
        t.write("\x1b[2;4r\x1b[S");
        assert_eq!(places(&t), [(1.0, 1.0)]);
        t.write("\x1b[2;1H\x1b[L\x1b[5;1H\n\n");
        assert_eq!(places(&t), [(2.0, 1.0)]);
        t.write("\x1b[3;1H\x1b[M");
        assert_eq!(places(&t), []);
        // Lines that do not go into the history, and those that do.
        let mut t = Tab::new(20, 6);
        t.write(&format!("\x1b[5;1H{}\x1b[H\x1bM", red("a=T,C=1")));
        assert_eq!(places(&t), [(5.0, 1.0)]);
        t.write(&format!("\x1b[2;1H{}\x1b[1;3r\x1b[3;1H\n", red("a=T,C=1,i=1")));
        assert_eq!(places(&t), [(5.0, 1.0), (0.0, 2.0)]);
        t.write(&format!("\x1b[2;4r\x1b[3;1H{}\x1b[4;20Hab", red("a=T,C=1,i=2")));
        assert_eq!(places(&t), [(5.0, 1.0), (0.0, 2.0), (1.0, 2.0)]);
        // No room: the text has to move up.
        let mut t = Tab::new(20, 6);
        t.write(&format!("\x1b[2;4r\x1b[4;1H{}", red("a=T")));
        assert_eq!((places(&t), t.cursor()), (vec![(2.0, 2.0)], (3, 3)));
    }

    /// Pictures are where the text is that they were put on: every row is
    /// marked, and looked for after each sequence.
    #[test]
    fn as_the_text() {
        use alacritty_terminal::{index::Column, vte::ansi::{Color, Rgb}};
        crate::chance::rounds(600, |mut dice| {
            let (cols, rows) = (2 + dice.roll(20), 1 + dice.roll(9));
            let mut t = Tab::new(cols, rows);
            let (mut marks, mut count, mut log) = (0u32, 0, Vec::new());
            for _ in 0..60 {
                if dice.roll(2) == 0 {
                    count += 1;
                    let (row, column) = (1 + dice.roll(rows), 1 + dice.roll(cols));
                    t.write(&format!("\x1b7\x1b[{row};{column}H\x1b_Ga=T,q=2,C=1,c=1,r=1,s=1,v=1,f=32,i={count};AAAAAA==\x1b\\\x1b8"));
                }
                let other = t.screen.alternate();
                let mut on = std::collections::HashMap::new();
                for line in t.screen.topmost_line().0.max(-40)..rows as i32 {
                    marks += 1;
                    on.insert(i64::from(line), marks);
                    let color = Color::Spec(Rgb { r: (marks >> 16) as u8, g: (marks >> 8) as u8, b: marks as u8 });
                    t.screen.grid_mut()[Line(line)][Column(0)..Column(cols)].iter_mut().for_each(|c| c.set_underline_color(Some(color)));
                }
                let places = |t: &Tab| t.screen.pictures.placed[usize::from(other)].iter().map(|p| (p.id, p.line - t.screen.first())).collect::<Vec<_>>();
                let before = places(&t);
                let (a, b) = (1 + dice.roll(rows + 2), 1 + dice.roll(cols + 1));
                let what = match dice.roll(23) {
                    0 | 1 => "\n".into(),
                    2 => "\x1bD".into(),
                    3 => "\x1bE".into(),
                    4 | 5 => "\x1bM".into(),
                    n @ 6..=9 => format!("\x1b[{a}{}", ["S", "T", "L", "M"][n - 6]),
                    10 => format!("\x1b[{a};{}r", a + dice.roll(5)),
                    11 => "\x1b[r".into(),
                    12 => "x".repeat(1 + dice.roll(2 * cols)),
                    13 => "日".repeat(1 + dice.roll(cols)),
                    14 => "\t".into(),
                    15 => ["\x1b[4h", "\x1b[4l", "\x1b[?7l", "\x1b[?7h"][dice.roll(4)].into(),
                    16 => ["\x1b[?1049h", "\x1b[?1049l"][dice.roll(2)].into(),
                    17 | 18 => format!("\x1b[{a};{b}H"),
                    19 => format!("\x1b[{}b", a * 3),
                    20 => format!("\x1b[{a}{}", b"ABCDEFGdP@XIZK"[dice.roll(14)] as char),
                    21 => ["\x1b(E", "\x1b(D", "\x1b(B", "\x1b#8", "\x1b[?3l", "\x1b[?6h", "\x1b[?6l", "\x1b[20h"][dice.roll(8)].into(),
                    _ => "e\u{301}é→".repeat(1 + dice.roll(cols)),
                };
                t.write(&what);
                log.push(what.clone());
                // One row that all scrolls is the only one DECCOLM leaves as it is.
                if t.screen.alternate() != other || what.contains("?3l") {
                    continue;
                }
                let mut now = std::collections::HashMap::new();
                for line in t.screen.topmost_line().0..rows as i32 {
                    for c in &t.screen.grid()[Line(line)] {
                        if let Some(Color::Spec(c)) = c.underline_color() {
                            now.entry(u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)).or_insert(i64::from(line));
                        }
                    }
                }
                let after = places(&t);
                for (id, line) in before {
                    // Rows that have been emptied may be anywhere.
                    let Some(there) = on.get(&line).and_then(|mark| now.get(mark)) else { continue };
                    assert_eq!(after.iter().find(|p| p.0 == id).map(|p| p.1), Some(*there), "{cols}x{rows}, {:?}", &log[log.len().saturating_sub(6)..]);
                }
            }
        });
    }

    #[test]
    fn at_the_edges() {
        let places = |t: &Tab| t.shown().iter().map(|s| (s.0[1], s.0[3])).collect::<Vec<_>>();
        let sixel = "\x1bPq!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~\x1b\\";
        // In two parts, and then another size.
        let mut t = Tab::new(20, 8);
        t.write(&format!("{sixel}\x1b[2;1Hx\x1b[5;1H$ "));
        assert_eq!(places(&t), [(0.0, 1.0), (2.0, 1.0)]);
        t.size.1 = 9;
        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: 20, rows: 9 });
        assert_eq!(places(&t), [(0.0, 1.0), (2.0, 1.0)]);
        // All of it goes into the history.
        let mut t = Tab::new(20, 8);
        t.write(&format!("{sixel}\x1b[3J"));
        assert_eq!(places(&t), [(0.0, 3.0)]);
        t.write("\r\nprompt\x1b[H\x1b[2J");
        assert_eq!(t.screen.pictures.placed[0].iter().map(|p| p.rows).collect::<Vec<_>>(), [3]);
        assert_eq!(places(&t), []);
        // The other screen gets lower.
        let mut t = Tab::new(20, 8);
        t.write(&format!("\x1b[?1049h\x1b[4;1H{}\x1b[8;1H", red("a=T")));
        t.size.1 = 6;
        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: 20, rows: 6 });
        assert_eq!(places(&t), [(1.0, 2.0)]);
        t.write("\x1b[2;4r\x1b[?3l");
        assert!(places(&t).is_empty() && t.screen.margins.is_none());
        // Higher than the lines that scroll.
        for other in ["", "\x1b[?1049h"] {
            let mut t = Tab::new(20, 8);
            t.write(&format!("{other}a\r\nb\x1b[3;5r\x1b[5;1H{}", red("a=T,r=5")));
            assert_eq!(places(&t), [(2.0, 3.0)]);
        }
        t.write("\x1b[?1049l");
        t.write(&red("a=T"));
        t.screen.set_options(alacritty_terminal::term::Config { scrolling_history: 0, ..Default::default() }, 0);
        assert!(places(&t).is_empty());
    }

    #[test]
    fn films() {
        let mut t = Tab::new(20, 5);
        for _ in 0..5 {
            t.write(&("\x1b[H".to_string() + &red("a=T,C=1,q=2")));
        }
        assert_eq!((t.shown().len(), t.screen.pictures.held.len()), (1, 1));
        // Interrupted, and then another.
        t.write("\x1b_Ga=T,f=100,i=5,m=1;AAAA\x1b\\");
        assert_eq!(t.write("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\"), "\x1b_Gi=31;OK\x1b\\");
        t.write("\x1b_Ga=T,f=100,i=5,m=1;AAAA\x1b\\\x1bc");
        assert!(t.write("\x1b_Gm=0;AAAA\x1b\\").is_empty());
    }

    #[test]
    fn written_over() {
        let sixel = "\x1bPq!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~-!30~\x1b\\";
        let after = |text: &str| {
            let mut t = Tab::new(20, 6);
            t.write(&format!("\x1b[2;3H{sixel}{text}"));
            t.shown().iter().map(|s| (s.0[1], s.0[3])).collect::<Vec<_>>()
        };
        assert_eq!(after(""), [(1.0, 3.0)]);
        assert_eq!(after("\x1b[3;1Hab\x1b[3;6Hcd\x1b[2;6H\x1b[K"), [(1.0, 3.0)]);
        assert_eq!(after("\x1b[3;3Ha"), [(1.0, 1.0), (3.0, 1.0)]);
        assert_eq!(after("\x1b[3;1H日本"), [(1.0, 1.0), (3.0, 1.0)]);
        assert_eq!(after("\x1b[3;1H\x1b[J"), [(1.0, 1.0)]);
        assert_eq!(after("\x1b[3;5H\x1b[1J"), [(3.0, 1.0)]);
        assert_eq!(after("\x1b[H\x1b[J"), []);
        // kitty's stay.
        let mut t = Tab::new(20, 6);
        t.write(&format!("{}\x1b[H\x1b[J   ", red("a=T")));
        assert_eq!(t.shown().len(), 1);
    }

    #[test]
    fn large_ones_from_little() {
        let mut t = Tab::new(20, 5);
        t.write("\x1bPq\"1;1;8000;8000\x1b\\");
        assert!(t.shown().is_empty());
        assert!(sixel(b"q\"1;1;8000;8000~").is_ok_and(|p| p.size() == (1.0, 6.0)));
        assert!(sixel("q".chars().chain("!10000~$".chars().cycle().take(80_000)).collect::<String>().as_bytes()).is_err());
        assert!(is_sixel(b"0;1;8q") && is_sixel(b"") && !is_sixel(&[b'1'; 100]) && !is_sixel(b"$q"));
        // Exactly 7 by 23 cells of 6 by 12 pixels.
        let keys = Keys::read(b"c=7").unwrap();
        let picture = Arc::new(Picture::new(42, 276, vec![255; 4 * 42 * 276]));
        t.screen.pictures.cell_shape = 0.5;
        t.screen.place(&picture, 0, &keys, (6.0, 12.0), false).unwrap();
        assert_eq!(t.screen.pictures.placed[0][0].rows, 23);
        // Without a history there is no place for it.
        let config = alacritty_terminal::term::Config { scrolling_history: 0, ..Default::default() };
        let mut screen = Screen::new(alacritty_terminal::Term::new(config, &alacritty_terminal::term::test::TermSize::new(9, 9), VoidListener), 0);
        screen.picture(Reader::sixel(b"q~".to_vec()).unwrap().unpack(), CELL);
        assert!(screen.pictures.held.is_empty());
    }

    #[test]
    fn under_the_other_screen() {
        let mut t = Tab::new(20, 12);
        t.write(&format!("{}\r\n{}\r\n{}\x1b[2;1H", red("a=T,i=1"), red("a=T,i=2"), red("a=T,i=3")));
        // Below the cursor.
        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: 15, rows: 12 });
        assert_eq!(t.shown().iter().map(|s| s.0[1]).collect::<Vec<_>>(), [0.0, 2.0, 4.0]);
        t.write(&format!("\x1b[?1049h{}", red("a=T,i=1")));
        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: 20, rows: 12 });
        t.write("\x1b[?1049l");
        assert_eq!(t.shown().iter().map(|s| s.0[1]).collect::<Vec<_>>(), [2.0, 4.0]);
        t.screen.clear(true);
        assert!(t.shown().is_empty());
    }

    #[test]
    fn not_too_many() {
        let mut t = Tab::new(20, 5);
        for _ in 0..MOST + 10 {
            t.write("\x1b_Ga=T,C=1,s=1,v=1,f=32;AAAAAA==\x1b\\");
        }
        assert_eq!((t.shown().len(), t.screen.pictures.held.len()), (MOST, MOST));
        // Lines that are forgotten take their pictures with them.
        feed(&mut t.stream, &mut t.screen, &b"\n".repeat(5000));
        assert_eq!(t.screen.pictures.held.len(), 0);
    }

    /// Whatever comes, nothing breaks.
    /// 2 by 1 pixels, or as the keys say.
    fn frame(keys: &str, pixels: &[u8]) -> String {
        let data = base64::engine::general_purpose::STANDARD.encode(pixels);
        let size = if keys.contains("s=") { "" } else { "s=2,v=1," };
        format!("\x1b_G{size}{keys};{data}\x1b\\")
    }

    const R: [u8; 4] = [255, 0, 0, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const NONE: [u8; 4] = [0; 4];

    #[test]
    fn films_move_while_they_are_seen() {
        let mut t = Tab::new(20, 4);
        assert_eq!(t.write(&frame("a=T,i=1,c=2,r=1", &[R, R].concat())), "\x1b_Gi=1;OK\x1b\\");
        assert_eq!(t.write(&frame("a=f,i=1,z=50", &[G, G].concat())), "\x1b_Gi=1;OK\x1b\\");
        assert_eq!(t.write(&frame("a=f,i=1", &[B, B].concat())), "\x1b_Gi=1;OK\x1b\\");
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        // It stands still until it is told to move.
        assert_eq!((t.play(start), t.pixels()[..4].to_vec()), (None, R.to_vec()));
        assert_eq!(t.write("\x1b_Ga=a,i=1,r=1,z=100\x1b\\\x1b_Ga=a,i=1,s=3\x1b\\"), "");
        assert_eq!(t.play(start), Some(ms(100)));
        assert_eq!(t.play(ms(99)), Some(ms(100)));
        assert_eq!((t.play(ms(100)), t.pixels()[..4].to_vec()), (Some(ms(150)), G.to_vec()));
        // Two at once, if it is late.
        assert_eq!((t.play(ms(195)), t.pixels()[..4].to_vec()), (Some(ms(290)), R.to_vec()));
        // Out of sight: nobody waits for it, and it goes on from there.
        t.write("\r\n\n\n\n\n\n");
        assert_eq!(t.play(ms(290)), None);
        t.screen.scroll_display(alacritty_terminal::grid::Scroll::Delta(9));
        assert_eq!((t.play(ms(60_000)), t.pixels()[..4].to_vec()), (Some(ms(60_050)), G.to_vec()));
        // Still, and at another frame.
        t.write("\x1b_Ga=a,i=1,s=1,c=3\x1b\\");
        assert_eq!((t.play(ms(70_000)), t.pixels()[..4].to_vec()), (None, B.to_vec()));
        // Once more from there, and once from the beginning.
        t.write("\x1b_Ga=a,i=1,s=3,v=3\x1b\\");
        let mut now = ms(70_000);
        let mut seen = vec![t.pixels()[0..3].to_vec()];
        while let Some(next) = t.play(now) {
            now = next;
            t.play(now);
            seen.push(t.pixels()[0..3].to_vec());
        }
        assert_eq!(seen, [&B[..3], &R[..3], &G[..3], &B[..3]]);
        // It waits for more, and shows them at once.
        t.write("\x1b_Ga=a,i=1,s=2\x1b\\");
        assert_eq!(t.play(ms(80_000)), None);
        t.write(&frame("a=f,i=1", &[G, R].concat()));
        t.play(ms(90_000));
        assert_eq!(t.pixels(), [G, R].concat()[..]);
        // The picture goes, and the film with it.
        t.write("\x1b_Ga=d,d=I,i=1\x1b\\");
        assert!(t.shown().is_empty() && t.screen.pictures.held.is_empty());
    }

    #[test]
    fn frames_from_other_frames() {
        let mut t = Tab::new(20, 4);
        let look = |t: &mut Tab, n: usize| {
            t.write(&format!("\x1b_Ga=a,i=1,c={n}\x1b\\"));
            t.pixels()
        };
        t.write(&frame("a=T,i=1", &[R, G].concat()));
        // On the first one, on nothing, and on a colour.
        t.write(&frame("a=f,i=1,c=1,s=1,v=1,x=1", &B));
        t.write(&frame("a=f,i=1,s=1,v=1,x=1", &B));
        t.write(&frame("a=f,i=1,s=1,v=1,Y=16711935", &B));
        assert_eq!(look(&mut t, 2), [R, B].concat()[..]);
        assert_eq!(look(&mut t, 3), [NONE, B].concat()[..]);
        assert_eq!(look(&mut t, 4), [B, G].concat()[..]);
        // Half of it can be seen through, or takes the place of what is there.
        let half = [255, 255, 255, 128];
        t.write(&frame("a=f,i=1,r=4,s=1,v=1", &half));
        assert_eq!(look(&mut t, 4)[..4], [128, 128, 255, 255]);
        t.write(&frame("a=f,i=1,r=4,s=1,v=1,X=1", &half));
        assert_eq!(look(&mut t, 4)[..4], [128, 128, 128, 128]);
        // From one to another, in another place.
        assert_eq!(t.write("\x1b_Ga=c,i=1,r=1,c=3,w=1,h=1,X=1\x1b\\"), "\x1b_Gi=1;OK\x1b\\");
        assert_eq!(look(&mut t, 3), [G, B].concat()[..]);
        for wrong in ["r=9,c=1", "r=1,c=1", "r=1,c=2,w=2,X=1", "c=1"] {
            let said = t.write(&format!("\x1b_Ga=c,i=1,{wrong}\x1b\\"));
            assert!(said.contains(";E"), "{wrong}: {said:?}");
        }
        assert!(t.write(&frame("a=f,i=1,x=1", &[B, B].concat())).contains("EINVAL"));
        assert!(t.write(&frame("a=f,i=2", &[B, B].concat())).contains("ENOENT"));
        assert!(t.write("\x1b_Ga=a,i=1,c=9\x1b\\").contains("ENOENT"));
        t.write("\x1b_Ga=d,d=f,i=1,r=1\x1b\\");
        assert_eq!(look(&mut t, 1), [R, B].concat()[..]);
        assert_eq!(t.write("\x1b_Ga=q,e=f,i=1,z=1,c=1,Y=5\x1b\\"), "\x1b_Gi=1,e=f,z=1,c=1,Y=5;OK\x1b\\");
    }

    #[test]
    fn anything() {
        crate::chance::rounds(300, |mut dice| {
            // One column is less than alacritty_terminal can do with.
            let mut t = Tab::new(2 + dice.roll(30), 1 + dice.roll(8));
            let mut now = Instant::now();
            for _ in 0..40 {
                let mut keys: Vec<String> = Vec::new();
                for _ in 0..dice.roll(9) {
                    let key = b"aiIpcrxywhXYzUCdqmsvfPSaaaiii"[dice.roll(29)] as char;
                    let value = match (key, dice.roll(6)) {
                        ('a', _) => (b"tTpdqTTpfffac"[dice.roll(13)] as char).to_string(),
                        ('d', _) => (b"aAiInNcCpPqQrRxXyYzZfF"[dice.roll(22)] as char).to_string(),
                        (_, 0) => "4294967295".into(),
                        (_, 1) => "-1".into(),
                        _ => dice.roll(12).to_string(),
                    };
                    keys.push(format!("{key}={value}"));
                }
                let keys = keys.join(",");
                match dice.roll(8) {
                    0 => drop(t.write("\n\n\n")),
                    1 => drop(t.write(["\x1b[?1049h", "\x1b[?1049l", "\x1b[2J", "\x1b[3J", "\x1b[2;3r", "\x1b[r", "\x1bM", "\x1b[2S", "\x1b[3T", "\x1b[L", "\x1b[2M", "\x1b[J", "日本 text", "\x1b[2;2H"][dice.roll(14)])),
                    2 => {
                        t.size = (2 + dice.roll(30), 1 + dice.roll(8));
                        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: t.size.0, rows: t.size.1 });
                    }
                    3 => drop(t.write(&format!("\x1b_G{keys}\x1b\\"))),
                    4 => drop(t.write(&format!("\x1bP{keys}q{keys}~~!9~-#3~\x1b\\"))),
                    _ => drop(t.write(&red(&keys))),
                }
                now += Duration::from_millis(dice.roll(100) as u64);
                t.play(now);
                for s in t.shown() {
                    assert!(s.0.iter().chain(&s.1).all(|n| n.is_finite()), "{s:?}");
                }
            }
        });
    }
}
