//! Drawing on a finished picture: text, lines, discs and boxes. The letters
//! are PsychoEngine's own, five pixels wide and nine high with two rows below
//! the line.
use super::Picture;

pub type Ink = [u8; 3];
pub const WHITE: Ink = [255; 3];
pub const DARK: Ink = [24, 27, 32];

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

/// Pixels from one letter to the next, and the height of a line, at scale 1.
pub const ADVANCE: i32 = 6;
pub const LINE: i32 = 9;

pub fn width(text: &str, scale: i32) -> i32 {
    (text.chars().count() as i32 * ADVANCE - 1).max(0) * scale
}
fn glyph(c: char) -> &'static [u8; 9] {
    let c = match c {
        '\u{b0}' => return &GLYPHS[95],
        '\u{2013}' | '\u{2014}' | '\u{2212}' => '-',
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        '\u{d7}' => 'x',
        ' '..='~' => c,
        _ => '?',
    };
    &GLYPHS[c as usize - 32]
}

impl Picture {
    pub(super) fn blank(width: u32, height: u32, color: Ink) -> Self {
        let pixel = [color[0], color[1], color[2], 255];
        Self { width, height, rgba: pixel.repeat(width as usize * height as usize) }
    }
    pub(super) fn dot(&mut self, x: i32, y: i32, color: Ink, alpha: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || alpha <= 0. {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        for (old, new) in self.rgba[at..at + 3].iter_mut().zip(color) {
            *old = (f32::from(*old) + (f32::from(new) - f32::from(*old)) * alpha.min(1.)).round() as u8;
        }
    }
    pub(super) fn fill(&mut self, [x, y, w, h]: [i32; 4], color: Ink, alpha: f32) {
        for j in y..y + h {
            for i in x..x + w {
                self.dot(i, j, color, alpha);
            }
        }
    }
    /// Top left corner of the first letter.
    pub(super) fn text(&mut self, x: i32, y: i32, scale: i32, text: &str, color: Ink) {
        for (n, c) in text.chars().enumerate() {
            for (row, bits) in glyph(c).iter().enumerate() {
                for column in (0..5).filter(|k| bits >> (4 - k) & 1 == 1) {
                    let at = [x + (n as i32 * ADVANCE + column) * scale, y + row as i32 * scale, scale, scale];
                    self.fill(at, color, 1.);
                }
            }
        }
    }
    /// Everything within `radius` of a segment, with soft edges.
    pub(super) fn line(&mut self, a: [f32; 2], b: [f32; 2], radius: f32, color: Ink, alpha: f32) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = (dx * dx + dy * dy).max(1e-9);
        self.shape(a, b, radius + 1., color, |x, y| {
            let t = (((x - a[0]) * dx + (y - a[1]) * dy) / length).clamp(0., 1.);
            let (ex, ey) = (x - a[0] - t * dx, y - a[1] - t * dy);
            alpha * (radius + 0.5 - (ex * ex + ey * ey).sqrt()).clamp(0., 1.)
        });
    }
    pub(super) fn disc(&mut self, at: [f32; 2], radius: f32, color: Ink, alpha: f32) {
        self.line(at, at, radius, color, alpha);
    }
    /// A circle of some thickness. A dashed one marks something hidden.
    pub(super) fn ring(&mut self, at: [f32; 2], radius: f32, thick: f32, dashed: bool, color: Ink) {
        self.shape(at, at, radius + thick + 1., color, |x, y| {
            let (dx, dy) = (x - at[0], y - at[1]);
            if dashed && (libm::atan2f(dy, dx) * 8. / std::f32::consts::TAU).rem_euclid(1.) > 0.55 {
                return 0.;
            }
            (thick * 0.5 + 0.5 - ((dx * dx + dy * dy).sqrt() - radius).abs()).clamp(0., 1.)
        });
    }
    fn shape(&mut self, a: [f32; 2], b: [f32; 2], grow: f32, color: Ink, alpha: impl Fn(f32, f32) -> f32) {
        let range = |a: f32, b: f32, size: u32| {
            let last = size as f32 - 1.;
            ((a.min(b) - grow).clamp(0., last) as i32, (a.max(b) + grow).clamp(0., last) as i32)
        };
        let ((x0, x1), (y0, y1)) = (range(a[0], b[0], self.width), range(a[1], b[1], self.height));
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.dot(x, y, color, alpha(x as f32 + 0.5, y as f32 + 0.5));
            }
        }
    }
    /// Copy another picture in with its top left corner at `x`, `y`.
    pub(super) fn place(&mut self, x: u32, y: u32, from: &Self) {
        let wide = from.width.min(self.width.saturating_sub(x)) as usize * 4;
        for row in 0..from.height.min(self.height.saturating_sub(y)) {
            let to = ((y + row) as usize * self.width as usize + x as usize) * 4;
            let start = row as usize * from.width as usize * 4;
            self.rgba[to..to + wide].copy_from_slice(&from.rgba[start..start + wide]);
        }
    }
    /// Text on a dark plate, so it reads over anything. Returns its size.
    pub(super) fn plate(&mut self, x: i32, y: i32, scale: i32, text: &str) -> [i32; 2] {
        let size = [width(text, scale) + 6 * scale, (LINE + 3) * scale];
        self.fill([x, y, size[0], size[1]], DARK, 0.78);
        self.text(x + 3 * scale, y + 2 * scale, scale, text, WHITE);
        size
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_letter_is_drawn_and_no_two_are_alike() {
        for (i, a) in GLYPHS.iter().enumerate().skip(1) {
            assert!(a.iter().any(|&r| r != 0) && a.iter().all(|&r| r < 32));
            assert!(GLYPHS[..i].iter().all(|b| a != b), "letter {i} repeats");
        }
    }
    #[test]
    fn text_covers_its_width_and_stays_inside_the_picture() {
        let mut p = Picture::blank(40, 12, DARK);
        p.text(1, 1, 1, "HIH", WHITE);
        let lit = |x: u32| (0..12).any(|y| p.rgba[((y * 40 + x) * 4) as usize] == 255);
        assert!(lit(1) && lit(width("HIH", 1) as u32) && !lit(width("HIH", 1) as u32 + 1));
        p.text(-3, 8, 2, "clipped", WHITE);
        p.line([-50., -50.], [90., 90.], 2., WHITE, 1.);
    }
}
