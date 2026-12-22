//! Box drawing, blocks, braille and Powerline arrows, drawn here instead of
//! taken from a font, so that lines and areas meet exactly between cells
//! whatever the font and the size.

use zeno::{Cap, Command, Mask, PathBuilder, Stroke, Style};

/// How much of each pixel is covered.
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub data: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, data: vec![0; w * h] }
    }

    fn rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, value: u8) {
        let clamp = |v: i32, max: usize| v.clamp(0, max as i32) as usize;
        for y in clamp(y0, self.h)..clamp(y1, self.h) {
            self.data[y * self.w + clamp(x0, self.w)..y * self.w + clamp(x1, self.w).max(clamp(x0, self.w))].fill(value);
        }
    }

    fn path<'a>(&mut self, commands: &[Command], style: impl Into<Style<'a>>) {
        let mut out = vec![0; self.w * self.h];
        Mask::new(commands).size(self.w as u32, self.h as u32).style(style).render_into(&mut out, None);
        for (a, b) in self.data.iter_mut().zip(out) {
            *a = (*a).max(b);
        }
    }
}

/// Lines from the middle to the edges: up, right, down, left.
/// 1 light, 2 heavy, 3 double. U+2500 to U+257F; "" is drawn otherwise.
#[rustfmt::skip]
const ARMS: [&str; 128] = [
    "0101", "0202", "1010", "2020", "", "", "", "", "", "", "", "",
    "0110", "0210", "0120", "0220", "0011", "0012", "0021", "0022",
    "1100", "1200", "2100", "2200", "1001", "1002", "2001", "2002",
    "1110", "1210", "2110", "1120", "2120", "2210", "1220", "2220",
    "1011", "1012", "2011", "1021", "2021", "2012", "1022", "2022",
    "0111", "0112", "0211", "0212", "0121", "0122", "0221", "0222",
    "1101", "1102", "1201", "1202", "2101", "2102", "2201", "2202",
    "1111", "1112", "1211", "1212", "2111", "1121", "2121", "2112",
    "2211", "1122", "1221", "2212", "1222", "2122", "2221", "2222",
    "", "", "", "",
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033",
    "1300", "3100", "3300", "1003", "3001", "3003", "1310", "3130", "3330",
    "1013", "3031", "3033", "0313", "0131", "0333", "1303", "3101", "3303",
    "1313", "3131", "3333",
    "", "", "", "", "", "", "",
    "0001", "1000", "0100", "0010", "0002", "2000", "0200", "0020",
    "0201", "1020", "0102", "2010",
];

/// The glyph for a cell of w by h pixels, or None: take it from the font.
pub fn draw(c: char, w: usize, h: usize) -> Option<Canvas> {
    let mut out = Canvas::new(w, h);
    let (wf, hf) = (w as f32, h as f32);
    // As thick as the strokes of the letters.
    let light = ((wf / 6.0).round() as i32).max(1);
    match c {
        '\u{2500}'..='\u{257f}' => {
            let i = c as usize - 0x2500;
            match ARMS[i] {
                "" => dashes_and_curves(&mut out, c, light),
                // Two lines and the space between them need five of these.
                arms if arms.contains('3') => lines(&mut out, arms.as_bytes(), (w as i32 / 7).clamp(1, light)),
                arms => lines(&mut out, arms.as_bytes(), light),
            }
        }
        '\u{2580}'..='\u{259f}' => blocks(&mut out, c),
        '\u{2800}'..='\u{28ff}' => {
            let bits = c as u32 - 0x2800;
            let size = (wf / 4.0).round().max(1.0);
            for (bit, (col, row)) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)].into_iter().enumerate() {
                if bits >> bit & 1 == 1 {
                    let x = (wf * (0.25 + 0.5 * col as f32) - size / 2.0).round() as i32;
                    let y = (hf * (0.125 + 0.25 * row as f32) - size / 2.0).round() as i32;
                    out.rect(x, y, x + size as i32, y + size as i32, 255);
                }
            }
        }
        // Marks that command line programs like to use and few fonts have.
        '⎿' => {
            let (x, y) = ((w as i32 - light) / 2, (h as i32 - light) / 2);
            out.rect(x, 0, x + light, y + light, 255);
            out.rect(x, y, w as i32, y + light, 255);
        }
        '⎯' => lines(&mut out, b"0101", light),
        '⏴'..='⏺' => {
            // As high as the lower case letters.
            let (cx, cy, r) = (wf / 2.0, hf * 0.55, (wf * 0.42).min(hf * 0.21));
            let mut p: Vec<Command> = Vec::new();
            match c {
                '⏴'..='⏷' => {
                    let corners = [(-0.7, -1.0), (0.9, 0.0), (-0.7, 1.0)];
                    for (i, (a, b)) in corners.into_iter().enumerate() {
                        let (dx, dy) = match c {
                            '⏴' => (-a, b),
                            '⏵' => (a, b),
                            '⏶' => (b, -a),
                            _ => (b, a),
                        };
                        let to = [cx + dx * r, cy + dy * r];
                        if i == 0 { p.move_to(to) } else { p.line_to(to) };
                    }
                    p.close();
                }
                '⏸' => {
                    let t = r * 0.55;
                    p.add_rect([cx - r * 0.8, cy - r], t, 2.0 * r);
                    p.add_rect([cx + r * 0.8 - t, cy - r], t, 2.0 * r);
                }
                '⏹' => drop(p.add_rect([cx - r * 0.85, cy - r * 0.85], 1.7 * r, 1.7 * r)),
                _ => drop(p.add_circle([cx, cy], r)),
            }
            out.path(&p, zeno::Fill::NonZero);
        }
        '\u{e0b0}'..='\u{e0b7}' => {
            let left = matches!(c, '\u{e0b2}' | '\u{e0b3}' | '\u{e0b6}' | '\u{e0b7}');
            let x = |v: f32| if left { wf - v } else { v };
            let mut p: Vec<Command> = Vec::new();
            p.move_to([x(0.0), 0.0]);
            if c < '\u{e0b4}' {
                p.line_to([x(wf), hf / 2.0]);
                p.line_to([x(0.0), hf]);
            } else {
                const K: f32 = 0.5523;
                p.curve_to([x(wf * K), 0.0], [x(wf), hf / 2.0 * (1.0 - K)], [x(wf), hf / 2.0]);
                p.curve_to([x(wf), hf / 2.0 * (1.0 + K)], [x(wf * K), hf], [x(0.0), hf]);
            }
            if (c as u32).is_multiple_of(2) {
                p.close();
                out.path(&p, zeno::Fill::NonZero);
            } else {
                out.path(&p, &Stroke::new(light as f32));
            }
        }
        _ => return None,
    }
    Some(out)
}

fn lines(out: &mut Canvas, arms: &[u8], light: i32) {
    let [up, right, down, left] = [0, 1, 2, 3].map(|i| arms[i] - b'0');
    let (w, h) = (out.w as i32, out.h as i32);
    let thick = |kind: u8| if kind == 2 { light * 2 } else { light };
    // Where a line of this thickness starts, centered. Even and odd widths
    // round the same way everywhere, so neighbours line up.
    let start = |size: i32, t: i32| (size - t) / 2;
    let gap = light * 2;

    // Along an arm, seen from the middle towards the edge: `a` and `b` are
    // the arms across it (on the low and the high side), `opposite` the one
    // that continues it. Returns the pieces as (offset across, start along).
    let pieces = |kind: u8, a: u8, b: u8, opposite: u8| -> Vec<(i32, i32)> {
        // Start this far beyond the middle, measured outwards.
        if kind == 3 {
            let side = |near: u8, far: u8| match (near, far) {
                (3, _) => gap,
                (_, 3) => -gap,
                _ => 0,
            };
            vec![(-gap, side(a, b)), (gap, side(b, a))]
        } else {
            let from = match (a, b) {
                (3, 3) if opposite == 0 => gap,
                (3, 3) => 0,
                (3, _) | (_, 3) if opposite == 0 => -gap,
                _ => 0,
            };
            vec![(0, from)]
        }
    };
    let cross = |a: u8, b: u8| thick(a.max(b).min(2)) * i32::from(a.max(b) > 0);

    for (kind, a, b, opposite, dir) in
        [(up, left, right, down, 0), (right, up, down, left, 1), (down, left, right, up, 2), (left, up, down, right, 3)]
    {
        if kind == 0 {
            continue;
        }
        let t = thick(kind);
        for (across, along) in pieces(kind, a, b, opposite) {
            // Reach over the whole width of the line across, to fill the corner.
            let half = if kind == 3 || along != 0 { light } else { cross(a, b).max(t) };
            if dir == 0 || dir == 2 {
                let x = start(w, t) + across;
                let mid = start(h, half);
                let (y0, y1) = if dir == 0 { (0, mid + half - along) } else { (mid + along, h) };
                out.rect(x, y0, x + t, y1, 255);
            } else {
                let y = start(h, t) + across;
                let mid = start(w, half);
                let (x0, x1) = if dir == 3 { (0, mid + half - along) } else { (mid + along, w) };
                out.rect(x0, y, x1, y + t, 255);
            }
        }
    }
}

fn dashes_and_curves(out: &mut Canvas, c: char, light: i32) {
    let (w, h) = (out.w as i32, out.h as i32);
    let i = c as u32 - 0x2500;
    if let 0x04..=0x0b | 0x4c..=0x4f = i {
        let n = match i {
            0x04..=0x07 => 3,
            0x08..=0x0b => 4,
            _ => 2,
        };
        let t = if i % 2 == 1 { light * 2 } else { light };
        let vertical = i & 2 == 2;
        let size = if vertical { h } else { w };
        let gap = (size / (n * 3)).max(1);
        for k in 0..n {
            let (a, b) = (size * k / n + gap / 2, size * (k + 1) / n - (gap - gap / 2));
            if vertical {
                out.rect((w - t) / 2, a, (w - t) / 2 + t, b, 255);
            } else {
                out.rect(a, (h - t) / 2, b, (h - t) / 2 + t, 255);
            }
        }
        return;
    }
    let (wf, hf, t) = (w as f32, h as f32, light as f32);
    // The middle of the straight lines, which are whole pixels.
    let (cx, cy) = (((w - light) / 2) as f32 + t / 2.0, ((h - light) / 2) as f32 + t / 2.0);
    let mut p: Vec<Command> = Vec::new();
    match c {
        '╭' | '╮' | '╯' | '╰' => {
            let edge_x = if matches!(c, '╭' | '╰') { wf } else { 0.0 };
            let edge_y = if matches!(c, '╭' | '╮') { hf } else { 0.0 };
            let (dx, dy) = ((edge_x - cx).signum(), (edge_y - cy).signum());
            // A straight end, to meet the next cell exactly.
            let r = (wf / 2.0).min(hf / 2.0) * 0.8;
            p.move_to([cx, edge_y]);
            p.line_to([cx, cy + dy * r]);
            const K: f32 = 0.4477;
            p.curve_to([cx, cy + dy * r * K], [cx + dx * r * K, cy], [cx + dx * r, cy]);
            p.line_to([edge_x, cy]);
        }
        _ => {
            if c != '╲' {
                p.move_to([0.0, hf]);
                p.line_to([wf, 0.0]);
            }
            if c != '╱' {
                p.move_to([0.0, 0.0]);
                p.line_to([wf, hf]);
            }
        }
    }
    out.path(&p, Stroke::new(t).cap(Cap::Butt));
}

fn blocks(out: &mut Canvas, c: char) {
    let (w, h) = (out.w as i32, out.h as i32);
    let x = |eighths: i32| (w * eighths + 4) / 8;
    let y = |eighths: i32| (h * eighths + 4) / 8;
    let i = c as i32 - 0x2580;
    match i {
        0x00 => out.rect(0, 0, w, y(4), 255),
        0x01..=0x08 => out.rect(0, h - y(i), w, h, 255),
        0x09..=0x0f => out.rect(0, 0, x(0x10 - i), h, 255),
        0x10 => out.rect(x(4), 0, w, h, 255),
        0x11..=0x13 => out.rect(0, 0, w, h, (64 * (i - 0x10)) as u8),
        0x14 => out.rect(0, 0, w, y(1), 255),
        0x15 => out.rect(w - x(1), 0, w, h, 255),
        _ => {
            // Quadrants: upper left, upper right, lower left, lower right.
            let parts = [0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111][i as usize - 0x16];
            for (bit, (cx, cy)) in [(3, (0, 0)), (2, (1, 0)), (1, (0, 1)), (0, (1, 1))] {
                if parts >> bit & 1 == 1 {
                    let (x0, x1) = if cx == 0 { (0, x(4)) } else { (x(4), w) };
                    // The upper half ends where ▄ starts and ▀ ends.
                    let (y0, y1) = if cy == 0 { (0, y(4)) } else { (h - y(4), h) };
                    out.rect(x0, y0, x1, y1, 255);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(c: char, w: usize, h: usize) -> Vec<String> {
        let g = draw(c, w, h).unwrap();
        g.data.chunks(w).map(|r| r.iter().map(|&v| if v > 127 { '#' } else { '.' }).collect()).collect()
    }

    /// Which edges a glyph touches: up, right, down, left.
    fn edges(c: char) -> [bool; 4] {
        let (w, h) = (10, 22);
        let g = draw(c, w, h).unwrap();
        let on = |x: usize, y: usize| g.data[y * w + x] > 60;
        [(0..w).any(|x| on(x, 0)), (0..h).any(|y| on(w - 1, y)), (0..w).any(|x| on(x, h - 1)), (0..h).any(|y| on(0, y))]
    }

    #[test]
    fn lines_reach_the_edges_they_should() {
        for (c, e) in [
            ('─', "0101"), ('│', "1010"), ('┌', "0110"), ('┐', "0011"), ('└', "1100"), ('┘', "1001"),
            ('├', "1110"), ('┤', "1011"), ('┬', "0111"), ('┴', "1101"), ('┼', "1111"), ('╋', "1111"),
            ('╔', "0110"), ('╝', "1001"), ('╠', "1110"), ('╬', "1111"), ('╤', "0111"), ('╨', "1101"),
            ('╭', "0110"), ('╮', "0011"), ('╯', "1001"), ('╰', "1100"), ('╴', "0001"), ('╷', "0010"),
            ('╼', "0101"), ('╿', "1010"), ('╸', "0001"), ('╹', "1000"), ('┠', "1110"), ('╇', "1111"),
        ] {
            assert_eq!(edges(c).map(|b| if b { '1' } else { '0' }).iter().collect::<String>(), e, "{c}");
        }
    }

    #[test]
    fn neighbours_meet() {
        // The line leaves ╭ on the same rows as ─ enters.
        let (w, h) = (10, 22);
        let column = |c: char, x: usize| -> Vec<u8> {
            draw(c, w, h).unwrap().data.chunks(w).map(|r| r[x]).collect()
        };
        // Curves are antialiased: a few steps of 255 off.
        assert!(column('╭', w - 1).iter().zip(column('─', 0)).all(|(a, b)| a.abs_diff(b) < 10));
        assert_eq!(column('┌', w - 1), column('─', 0));
        assert_eq!(column('╔', w - 1), column('═', 0));
        let row = |c: char, y: usize| draw(c, w, h).unwrap().data[y * w..(y + 1) * w].to_vec();
        assert!(row('╭', h - 1).iter().zip(row('│', 0)).all(|(a, b)| a.abs_diff(b) < 10));
        assert_eq!(row('╔', h - 1), row('║', 0));
    }

    #[test]
    fn double_corner() {
        assert_eq!(art('╔', 9, 9), [
            ".........", ".........", "..#######", "..#......", "..#......", "..#......", "..#...###", "..#...#..", "..#...#..",
        ]);
    }

    #[test]
    fn block_elements() {
        assert_eq!(art('▌', 4, 2), ["##..", "##.."]);
        assert_eq!(art('▄', 2, 4), ["..", "..", "##", "##"]);
        assert_eq!(art('▛', 4, 4), ["####", "####", "##..", "##.."]);
        assert_eq!(art('▟', 4, 4), ["..##", "..##", "####", "####"]);
        assert_eq!(art('▘', 4, 4), ["##..", "##..", "....", "...."]);
        assert_eq!(art('▚', 4, 4), ["##..", "##..", "..##", "..##"]);
        assert_eq!(art('▏', 8, 1), ["#......."]);
        assert_eq!(art('▕', 8, 1), [".......#"]);
        assert_eq!(art('█', 2, 1), ["##"]);
        assert_eq!(draw('▒', 2, 1).unwrap().data, [128, 128]);
    }

    #[test]
    fn everything_in_the_ranges_is_drawn() {
        for (w, h) in [(1, 1), (5, 9), (10, 22), (31, 64)] {
            for c in ('\u{2500}'..='\u{259f}').chain('\u{2801}'..='\u{28ff}').chain('\u{e0b0}'..='\u{e0b7}') {
                let g = draw(c, w, h).unwrap();
                assert!(w < 5 || g.data.iter().any(|&v| v > 0), "{c} {w}x{h}");
            }
        }
        assert!(draw('a', 10, 22).is_none());
    }
}
