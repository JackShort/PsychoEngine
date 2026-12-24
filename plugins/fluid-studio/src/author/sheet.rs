//! Pictures beside each other with a line of text and a scale on each. The
//! letters are PsychoEngine's own, five pixels wide and nine high with two
//! rows below the line.
use image::{Rgba, RgbaImage};

/// Rows from top to bottom. The highest of five bits is the left pixel.
#[rustfmt::skip]
const GLYPHS: [[u8; 9]; 96] = [
    [0; 9], // space
    [ 4,  4,  4,  4,  4,  0,  4,  0,  0], // !
    [10, 10,  0,  0,  0,  0,  0,  0,  0], // "
    [10, 10, 31, 10, 31, 10, 10,  0,  0], // #
    [ 4, 15, 20, 14,  5, 30,  4,  0,  0], // $
    [25, 25,  2,  4,  8, 19, 19,  0,  0], // %
    [12, 18, 20,  8, 21, 18, 13,  0,  0], // &
    [ 4,  4,  0,  0,  0,  0,  0,  0,  0], // '
    [ 2,  4,  8,  8,  8,  4,  2,  0,  0], // (
    [ 8,  4,  2,  2,  2,  4,  8,  0,  0], // )
    [ 0,  4, 21, 14, 21,  4,  0,  0,  0], // *
    [ 0,  4,  4, 31,  4,  4,  0,  0,  0], // +
    [ 0,  0,  0,  0,  0, 12, 12,  4,  8], // ,
    [ 0,  0,  0, 31,  0,  0,  0,  0,  0], // -
    [ 0,  0,  0,  0,  0, 12, 12,  0,  0], // .
    [ 1,  1,  2,  4,  8, 16, 16,  0,  0], // /
    [14, 17, 19, 21, 25, 17, 14,  0,  0], // 0
    [ 4, 12,  4,  4,  4,  4, 14,  0,  0], // 1
    [14, 17,  1,  2,  4,  8, 31,  0,  0], // 2
    [31,  2,  4,  2,  1, 17, 14,  0,  0], // 3
    [ 2,  6, 10, 18, 31,  2,  2,  0,  0], // 4
    [31, 16, 30,  1,  1, 17, 14,  0,  0], // 5
    [ 6,  8, 16, 30, 17, 17, 14,  0,  0], // 6
    [31,  1,  2,  4,  8,  8,  8,  0,  0], // 7
    [14, 17, 17, 14, 17, 17, 14,  0,  0], // 8
    [14, 17, 17, 15,  1,  2, 12,  0,  0], // 9
    [ 0, 12, 12,  0, 12, 12,  0,  0,  0], // :
    [ 0, 12, 12,  0, 12, 12,  4,  8,  0], // ;
    [ 2,  4,  8, 16,  8,  4,  2,  0,  0], // <
    [ 0,  0, 31,  0, 31,  0,  0,  0,  0], // =
    [ 8,  4,  2,  1,  2,  4,  8,  0,  0], // >
    [14, 17,  1,  2,  4,  0,  4,  0,  0], // ?
    [14, 17, 23, 21, 22, 16, 15,  0,  0], // @
    [14, 17, 17, 31, 17, 17, 17,  0,  0], // A
    [30, 17, 17, 30, 17, 17, 30,  0,  0], // B
    [14, 17, 16, 16, 16, 17, 14,  0,  0], // C
    [28, 18, 17, 17, 17, 18, 28,  0,  0], // D
    [31, 16, 16, 30, 16, 16, 31,  0,  0], // E
    [31, 16, 16, 30, 16, 16, 16,  0,  0], // F
    [14, 17, 16, 23, 17, 17, 15,  0,  0], // G
    [17, 17, 17, 31, 17, 17, 17,  0,  0], // H
    [14,  4,  4,  4,  4,  4, 14,  0,  0], // I
    [ 7,  2,  2,  2,  2, 18, 12,  0,  0], // J
    [17, 18, 20, 24, 20, 18, 17,  0,  0], // K
    [16, 16, 16, 16, 16, 16, 31,  0,  0], // L
    [17, 27, 21, 21, 17, 17, 17,  0,  0], // M
    [17, 25, 25, 21, 19, 19, 17,  0,  0], // N
    [14, 17, 17, 17, 17, 17, 14,  0,  0], // O
    [30, 17, 17, 30, 16, 16, 16,  0,  0], // P
    [14, 17, 17, 17, 21, 18, 13,  0,  0], // Q
    [30, 17, 17, 30, 20, 18, 17,  0,  0], // R
    [15, 16, 16, 14,  1,  1, 30,  0,  0], // S
    [31,  4,  4,  4,  4,  4,  4,  0,  0], // T
    [17, 17, 17, 17, 17, 17, 14,  0,  0], // U
    [17, 17, 17, 17, 17, 10,  4,  0,  0], // V
    [17, 17, 17, 21, 21, 27, 17,  0,  0], // W
    [17, 17, 10,  4, 10, 17, 17,  0,  0], // X
    [17, 17, 10,  4,  4,  4,  4,  0,  0], // Y
    [31,  1,  2,  4,  8, 16, 31,  0,  0], // Z
    [14,  8,  8,  8,  8,  8, 14,  0,  0], // [
    [16, 16,  8,  4,  2,  1,  1,  0,  0], // backslash
    [14,  2,  2,  2,  2,  2, 14,  0,  0], // ]
    [ 4, 10, 17,  0,  0,  0,  0,  0,  0], // ^
    [ 0,  0,  0,  0,  0,  0, 31,  0,  0], // _
    [ 8,  4,  0,  0,  0,  0,  0,  0,  0], // `
    [ 0,  0, 14,  1, 15, 17, 15,  0,  0], // a
    [16, 16, 22, 25, 17, 17, 30,  0,  0], // b
    [ 0,  0, 14, 16, 16, 17, 14,  0,  0], // c
    [ 1,  1, 13, 19, 17, 17, 15,  0,  0], // d
    [ 0,  0, 14, 17, 31, 16, 14,  0,  0], // e
    [ 6,  9,  8, 28,  8,  8,  8,  0,  0], // f
    [ 0,  0, 15, 17, 17, 17, 15,  1, 14], // g
    [16, 16, 22, 25, 17, 17, 17,  0,  0], // h
    [ 4,  0, 12,  4,  4,  4, 14,  0,  0], // i
    [ 2,  0,  6,  2,  2,  2,  2, 18, 12], // j
    [16, 16, 18, 20, 24, 20, 18,  0,  0], // k
    [12,  4,  4,  4,  4,  4, 14,  0,  0], // l
    [ 0,  0, 26, 21, 21, 17, 17,  0,  0], // m
    [ 0,  0, 22, 25, 17, 17, 17,  0,  0], // n
    [ 0,  0, 14, 17, 17, 17, 14,  0,  0], // o
    [ 0,  0, 30, 17, 17, 17, 30, 16, 16], // p
    [ 0,  0, 15, 17, 17, 17, 15,  1,  1], // q
    [ 0,  0, 22, 25, 16, 16, 16,  0,  0], // r
    [ 0,  0, 15, 16, 14,  1, 30,  0,  0], // s
    [ 8,  8, 28,  8,  8,  9,  6,  0,  0], // t
    [ 0,  0, 17, 17, 17, 19, 13,  0,  0], // u
    [ 0,  0, 17, 17, 17, 10,  4,  0,  0], // v
    [ 0,  0, 17, 17, 21, 21, 10,  0,  0], // w
    [ 0,  0, 17, 10,  4, 10, 17,  0,  0], // x
    [ 0,  0, 17, 17, 17, 17, 15,  1, 14], // y
    [ 0,  0, 31,  2,  4,  8, 31,  0,  0], // z
    [ 2,  4,  4,  8,  4,  4,  2,  0,  0], // {
    [ 4,  4,  4,  4,  4,  4,  4,  0,  0], // |
    [ 8,  4,  4,  2,  4,  4,  8,  0,  0], // }
    [ 0,  0,  8, 21,  2,  0,  0,  0,  0], // ~
    [12, 18, 18, 12,  0,  0,  0,  0,  0], // degree
];

/// Pixels from one letter to the next.
const ADVANCE: u32 = 6;
const LINE: u32 = 9;

fn glyph(c: char) -> &'static [u8; 9] {
    match c {
        '\u{b0}' => &GLYPHS[95],
        ' '..='~' => &GLYPHS[c as usize - 32],
        _ => &GLYPHS['?' as usize - 32],
    }
}
fn text(to: &mut RgbaImage, x: u32, y: u32, scale: u32, text: &str, color: [u8; 3]) {
    for (n, c) in text.chars().enumerate() {
        for (row, bits) in glyph(c).iter().enumerate() {
            for column in (0..5u32).filter(|k| bits >> (4 - k) & 1 == 1) {
                fill(to, [x + (n as u32 * ADVANCE + column) * scale, y + row as u32 * scale, scale, scale], color);
            }
        }
    }
}
fn fill(to: &mut RgbaImage, [x, y, w, h]: [u32; 4], [r, g, b]: [u8; 3]) {
    for j in y..(y + h).min(to.height()) {
        for i in x..(x + w).min(to.width()) {
            to.put_pixel(i, j, Rgba([r, g, b, 255]));
        }
    }
}
/// The colors of a scale, as `ramp` in draw.wgsl has them.
fn ramp(t: f32) -> [u8; 3] {
    const C: [[f32; 3]; 6] = [[0.02, 0.02, 0.06], [0.16, 0.05, 0.35], [0.5, 0.1, 0.42], [0.85, 0.28, 0.2], [0.98, 0.62, 0.12], [1., 0.97, 0.75]];
    let at = t.clamp(0., 1.) * 5.;
    let i = (at as usize).min(4);
    std::array::from_fn(|k| ((C[i][k] + (C[i + 1][k] - C[i][k]) * (at - i as f32)) * 255.) as u8)
}

pub struct Tile {
    pub image: RgbaImage,
    pub label: String,
    /// The number and unit at the top of its scale.
    pub top: Option<String>,
}
const GAP: u32 = 4;
const BAND: u32 = 24;

/// Tiles of one size in rows, each with its label below.
pub fn sheet(tiles: &[Tile], columns: usize) -> RgbaImage {
    let (w, h) = tiles.first().map_or((1, 1), |t| t.image.dimensions());
    let columns = columns.clamp(1, tiles.len().max(1)) as u32;
    let rows = (tiles.len() as u32).div_ceil(columns).max(1);
    let mut out = RgbaImage::from_pixel(columns * (w + GAP) - GAP, rows * (h + BAND + GAP) - GAP, Rgba([18, 20, 24, 255]));
    for (n, t) in tiles.iter().enumerate() {
        let (x, y) = (n as u32 % columns * (w + GAP), n as u32 / columns * (h + BAND + GAP));
        image::imageops::replace(&mut out, &t.image, i64::from(x), i64::from(y));
        // As many letters as fit, larger where there is room.
        let bar = if t.top.is_some() { w / 3 } else { 0 };
        let room = |scale: u32| (w - bar - 12) / (ADVANCE * scale);
        let scale = if t.label.chars().count() as u32 <= room(2) { 2 } else { 1 };
        let label: String = t.label.chars().take(room(scale) as usize).collect();
        text(&mut out, x + 6, y + h + (BAND - 7 * scale) / 2, scale, &label, [235, 238, 242]);
        if let Some(top) = &t.top {
            let wide = top.chars().count() as u32 * ADVANCE + 4;
            let long = bar.saturating_sub(wide + 8);
            for i in 0..long {
                fill(&mut out, [x + w - bar + i, y + h + 8, 1, BAND - 16], ramp(i as f32 / long.max(1) as f32));
            }
            text(&mut out, x + w - wide, y + h + (BAND - LINE) / 2 + 1, 1, top, [235, 238, 242]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_tile_and_its_label_is_on_the_sheet() {
        let tile = |c: u8| Tile { image: RgbaImage::from_pixel(200, 100, Rgba([c, 0, 0, 255])), label: "0.5 s".into(), top: Some("12 K".into()) };
        let s = sheet(&[tile(100), tile(150), tile(200)], 2);
        assert_eq!(s.dimensions(), (404, 252));
        assert_eq!([s.get_pixel(5, 5)[0], s.get_pixel(300, 5)[0], s.get_pixel(5, 200)[0]], [100, 150, 200]);
        let bright = |x0: u32, x1: u32| (x0..x1).flat_map(|x| (100..124).map(move |y| (x, y))).filter(|(x, y)| s.get_pixel(*x, *y)[1] > 200).count();
        assert!(bright(0, 100) > 20 && bright(170, 200) > 10);
    }
}
