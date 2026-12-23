//! Pictures in the terminals: kitty's graphics protocol
//! (https://sw.kovidgoyal.net/kitty/graphics-protocol/) and sixel.
//!
//! Only what is sent in the text itself is shown. The protocol can also ask
//! the terminal to open files and shared memory; that would tell a program on
//! another computer what there is on this one, so the answer is no, and
//! programs send the picture instead.

use std::{
    collections::HashSet,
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

use crate::stream::Screen;

/// The longest side of a picture, in pixels, and the bytes of all pictures in
/// a terminal. The oldest ones go first.
const LONGEST: u32 = 10_000;
const MOST_BYTES: usize = 256 << 20;
const MOST: usize = 1024;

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
        let mut levels = vec![Level { w, h, pixels }];
        while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
            let half = half(l);
            levels.push(half);
        }
        Self { key: MADE.fetch_add(1, Ordering::Relaxed), levels }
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
    /// What is in an APC sequence, after the G.
    pub fn graphics(&mut self, text: &[u8]) -> Option<Request> {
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
        let more = keys.get(b'm') == 1;
        let request = self.0.get_or_insert_with(|| Request { keys, data: Ok(Vec::new()), sixel: false });
        if let Ok(all) = &mut request.data {
            if BASE64.decode_vec(data.get(1..).unwrap_or_default(), all).is_err() {
                request.data = Err("EINVAL:the data is not base64");
            } else if all.len() > MOST_BYTES {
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
    text.iter().find(|b| !matches!(b, b'0'..=b'9' | b';')).is_none_or(|b| *b == b'q')
}

/// A request whose picture has been unpacked, which takes time.
pub struct Ready {
    keys: Keys,
    picture: Result<Picture, Error>,
    sixel: bool,
}

impl Request {
    pub fn unpack(self) -> Ready {
        let keys = self.keys;
        let picture = match self.data {
            Err(e) => Err(e),
            Ok(data) if self.sixel => sixel(&data),
            Ok(data) if matches!(keys.letter(b'a', b't'), b't' | b'T' | b'q') && keys.get(b'e') == 0 => unpack(&keys, data),
            Ok(_) => Err(""),
        };
        Ready { keys, picture, sixel: self.sixel }
    }
}

fn unpack(keys: &Keys, data: Vec<u8>) -> Result<Picture, Error> {
    if keys.letter(b't', b'd') != b'd' {
        // The same answer whatever there is.
        return Err("EBADF:send the picture in the text");
    }
    let data = match keys.letter(b'o', b' ') {
        b' ' => data,
        b'z' => miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, MOST_BYTES).map_err(|_| "EINVAL:the compressed data is broken")?,
        _ => return Err("EINVAL:unknown compression"),
    };
    let (w, h) = (keys.id(b's'), keys.id(b'v'));
    let (w, h, pixels) = match keys.get(b'f') {
        100 => png(&data)?,
        f @ (0 | 24 | 32) => {
            if w == 0 || h == 0 || w > LONGEST || h > LONGEST {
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
    Ok(Picture::new(w, h, pixels))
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
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(data), png::Limits { bytes: MOST_BYTES });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|_| BROKEN)?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w > LONGEST || h > LONGEST {
        return Err("EINVAL:a picture cannot have that size");
    }
    let mut pixels = vec![0; reader.output_buffer_size().filter(|n| *n <= MOST_BYTES).ok_or("EFBIG:too much data")?];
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
                        if 4 * pixels > MOST_BYTES {
                            return Err("EFBIG:too much data");
                        }
                        band.resize(to, [[0; 4]; 6]);
                    }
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
    let w = bands.iter().map(Vec::len).max().unwrap_or(0).max(wanted.0);
    // The last row of characters may be higher than the picture.
    let painted = 6 * bands.len();
    let h = if wanted.1 > 0 && painted < wanted.1 + 6 { wanted.1 } else { painted };
    if w == 0 || h == 0 {
        return Err("EINVAL:nothing in the picture");
    }
    if 4 * w * h > MOST_BYTES {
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
    picture: Arc<Picture>,
}

/// A picture in its place.
struct Placed {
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

    /// Lines before this one are gone.
    pub fn forget_before(&mut self, line: u64) {
        if !self.placed[0].is_empty() {
            self.placed[0].retain(|p| p.line + p.rows as i64 > line as i64);
            self.tidy();
        }
    }

    /// The first lines of those on the main screen, which move when the
    /// lines are wrapped in other places.
    pub fn lines(&mut self) -> impl Iterator<Item = &mut i64> {
        self.placed[0].iter_mut().map(|p| &mut p.line)
    }

    pub fn starts(&self) -> impl Iterator<Item = u64> {
        self.placed[0].iter().map(|p| p.line.max(0) as u64)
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
        let mut bytes: usize = self.held.iter().map(|h| h.picture.bytes()).sum();
        while self.held.len() > 1 && (self.held.len() > MOST || bytes > MOST_BYTES) {
            // Not the last one, which has just come.
            let old = &self.held[..self.held.len() - 1];
            let i = old.iter().position(|h| !keys.contains(&h.picture.key) && !ids.contains(&h.id)).unwrap_or(0);
            let gone = self.held.remove(i);
            bytes -= gone.picture.bytes();
            self.placed.iter_mut().for_each(|p| p.retain(|p| p.picture.key != gone.picture.key));
        }
    }

    fn find(&self, keys: &Keys) -> Option<&Held> {
        let (id, number) = (keys.id(b'i'), keys.id(b'I'));
        self.held.iter().rev().find(|h| if id != 0 { h.id == id } else { number != 0 && h.number == number })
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
        self.held.push(Held { id, number, picture });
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
        let Ready { keys, picture, sixel } = ready;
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
                    self.place(&picture, 0, &keys, cell, true)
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
                _ => Err("EINVAL:animations are not shown"),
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
        let (inside, columns, rows) = match (c > 0.0, r > 0.0) {
            (true, true) => {
                let [x, y, w, h] = fit(shape, c, r);
                ([x + left, y + top, w, h], c, r)
            }
            (true, false) => ([left, top, c, c / shape], c, (c / shape + top).ceil()),
            (false, true) => ([left, top, r * shape, r], (r * shape + left).ceil(), r),
            (false, false) => ([left, top, w / cell.0, h / cell.1], (w / cell.0 + left).ceil(), (h / cell.1 + top).ceil()),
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
        let (line, column) = (if other { i64::from(point.line.0) } else { self.id(point.line) as i64 }, point.column.0);
        let placed = &mut self.pictures.placed[usize::from(other)];
        placed.retain(|p| {
            let same = placement != 0 && (p.id, p.placement) == (id, placement);
            // Films in sixel are pictures on top of each other.
            let below = sixel && p.sixel && (p.line, p.column) == (line, column) && p.rows <= rows && p.columns <= columns;
            !same && !below
        });
        placed.push(Placed {
            picture: picture.clone(), id, placement, line, column, columns, rows, inside, sixel,
            part: [x / all_w, y / all_h, w / all_w, h / all_h],
            z: keys.get(b'z').clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
        });
        self.pictures.tidy();
        if keys.get(b'C') == 1 {
            return Ok(());
        }
        // The cursor goes to the last row, and past it for kitty's.
        let columns_after = column + columns;
        let wraps = !sixel && columns_after >= self.columns();
        let down = rows - 1 + usize::from(wraps);
        for _ in 0..down {
            self.step(|term| term.linefeed());
            self.trim();
        }
        if other {
            let went = i64::from(self.grid().cursor.point.line.0 - point.line.0);
            // Everything has moved up.
            self.pictures.placed[1].iter_mut().for_each(|p| p.line -= down as i64 - went);
        }
        self.goto_col(if sixel { column } else if wraps { 0 } else { columns_after });
        Ok(())
    }

    fn delete(&mut self, keys: &Keys) {
        let what = keys.letter(b'd', b'a');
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
    if !matches!(action, b't' | b'T' | b'p' | b'd' | b'q') {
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
            (b's' | b'v' | b'x' | b'y' | b'w' | b'h' | b'X' | b'Y' | b'c' | b'r' | b'z' | b'p', _) => *n != 0,
            (b'd', Some(l)) => b"aicnpqrxyz".contains(&l.to_ascii_lowercase()),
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
        assert_eq!(t.write("\x1b_Ga=q,i=31,e=f,r=1\x1b\\"), "\x1b_Gi=31;OK\x1b\\");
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
        assert_eq!(t.write("\x1b[?1;1;0S\x1b[?2;1S\x1b[?3;1S"), "\x1b[?1;0;256S\x1b[?2;0;10000;10000S\x1b[?3;1S");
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
            unpack(&Keys::read(keys.as_bytes()).unwrap(), data.to_vec()).map(|p| (p.levels[0].pixels.clone(), p.levels.len()))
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
        t.write("ab\x1bP0;1q#1;2;0;100;0!15~-!15~-!15~-!15~\x1b\\c");
        assert_eq!((t.shown()[0].0, t.cursor()), ([2.0, 0.0, 1.5, 1.2], (1, 3)));
        // A film.
        t.write("\x1b[H\x1b[1;3H\x1bPq!15~-!15~-!15~-!15~\x1b\\");
        assert_eq!(t.shown().len(), 1);
    }

    #[test]
    fn not_too_many() {
        let mut t = Tab::new(20, 5);
        for _ in 0..MOST + 10 {
            t.write("\x1b_Ga=T,C=1,s=1,v=1,f=24;AAAA\x1b\\");
        }
        assert_eq!((t.shown().len(), t.screen.pictures.held.len()), (MOST, MOST));
        // Lines that are forgotten take their pictures with them.
        feed(&mut t.stream, &mut t.screen, &b"\n".repeat(5000));
        assert_eq!(t.screen.pictures.held.len(), 0);
    }

    /// Whatever comes, nothing breaks.
    #[test]
    fn anything() {
        let mut dice = crate::stream::tests::Dice(7);
        for _ in 0..300 {
            let mut t = Tab::new(1 + dice.roll(30), 1 + dice.roll(8));
            for _ in 0..40 {
                let mut keys: Vec<String> = Vec::new();
                for _ in 0..dice.roll(9) {
                    let key = b"aiIpcrxywhXYzUCdqmsvfPS"[dice.roll(23)] as char;
                    let value = match (key, dice.roll(6)) {
                        ('a', _) => (b"tTpdqTTp"[dice.roll(8)] as char).to_string(),
                        ('d', _) => (b"aAiInNcCpPqQrRxXyYzZ"[dice.roll(20)] as char).to_string(),
                        (_, 0) => "4294967295".into(),
                        (_, 1) => "-1".into(),
                        _ => dice.roll(12).to_string(),
                    };
                    keys.push(format!("{key}={value}"));
                }
                let keys = keys.join(",");
                match dice.roll(8) {
                    0 => drop(t.write("\n\n\n")),
                    1 => drop(t.write(["\x1b[?1049h", "\x1b[?1049l", "\x1b[2J", "\x1b[3J", "\x1b[2;3r", "\x1b[r"][dice.roll(6)])),
                    2 => {
                        t.size = (1 + dice.roll(30), 1 + dice.roll(8));
                        crate::blocks::resize(&mut t.screen, crate::session::Size { cols: t.size.0, rows: t.size.1 });
                    }
                    3 => drop(t.write(&format!("\x1b_G{keys}\x1b\\"))),
                    4 => drop(t.write(&format!("\x1bP{keys}q{keys}~~!9~-#3~\x1b\\"))),
                    _ => drop(t.write(&red(&keys))),
                }
                for s in t.shown() {
                    assert!(s.0.iter().chain(&s.1).all(|n| n.is_finite()), "{s:?}");
                }
            }
        }
    }
}
