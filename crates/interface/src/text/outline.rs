//! Draws the glyphs of a TrueType or OpenType font. An outline is read when
//! its glyph is drawn, because a font for Chinese has tens of thousands of
//! them, and one page of text needs a few hundred.
//!
//! How curves become lines, and how lines become coverage, is an altered
//! version of `fontdue` 0.9.5, whose own font type reads every outline when it
//! opens. The arithmetic and its order are unchanged, so each mask is the same
//! to the bit, which the test below holds it to. New are the reading on
//! demand, the shared buffers and the bounds checks. Its notice:
//!
//! Copyright (c) 2019 Joe C (mooman219)
//!
//! This software is provided 'as-is', without any express or implied warranty.
//! In no event will the authors be held liable for any damages arising from
//! the use of this software.
//!
//! Permission is granted to anyone to use this software for any purpose,
//! including commercial applications, and to alter it and redistribute it
//! freely, subject to the following restrictions:
//!
//! 1. The origin of this software must not be misrepresented; you must not
//!    claim that you wrote the original software. If you use this software in a
//!    product, an acknowledgment in the product documentation would be
//!    appreciated but is not required.
//! 2. Altered source versions must be plainly marked as such, and must not be
//!    misrepresented as being the original software.
//! 3. This notice may not be removed or altered from any source distribution.
use super::{Result, atlas::Metrics};
use rustybuzz::ttf_parser::{Face, GlyphId, OutlineBuilder, Tag, cmap};
use std::{cell::RefCell, ops::Range, rc::Rc};

/// Pixels per em at which a curve may leave its line by a small area.
const SCALE: f32 = 40.;
/// Curves end far sooner. Only broken coordinates come this far.
const MAX_SPLITS: u32 = 16;
/// Pixels of a canvas that stays for the next glyph.
const KEPT_CANVAS: usize = 1 << 16;

/// From x, from y, to x, to y.
type Line = [f32; 4];

pub struct Outlines {
    bytes: Rc<Vec<u8>>,
    /// Where the font keeps which character is which glyph.
    cmap: Range<usize>,
    units: f32,
    count: u16,
    pen: RefCell<Pen>,
}
/// The outline read last, because its size is asked for before its mask.
#[derive(Default)]
struct Pen {
    glyph: Option<u16>,
    /// Lines straight up or down come first when a glyph is drawn.
    upright: Vec<Line>,
    slanted: Vec<Line>,
    min: [f32; 2],
    max: [f32; 2],
    area: f32,
    max_area: f32,
    /// Coordinates beyond this are too coarse to foresee a curve.
    far: f32,
    start: [f32; 2],
    at: [f32; 2],
    canvas: Vec<f32>,
}
/// Where a mask lies, and where the outline begins inside its first pixel.
struct Place {
    metrics: Metrics,
    scale: f32,
    offset: [f32; 2],
}

impl Outlines {
    pub fn new(bytes: Rc<Vec<u8>>, name: &str) -> Result<Self> {
        let face = Face::parse(&bytes, 0).map_err(|e| format!("font {name} {e}"))?;
        let (units, count) = (face.units_per_em() as f32, face.number_of_glyphs());
        if units == 0. {
            return Err(format!("font {name} has no units per em"));
        }
        let pen = Pen { max_area: 6. * (units / SCALE), far: 2. * units, ..Default::default() };
        let table = face.raw_face().table(Tag::from_bytes(b"cmap")).unwrap_or_default();
        let start = (table.as_ptr() as usize).saturating_sub(bytes.as_ptr() as usize);
        let cmap = if table.is_empty() { 0..0 } else { start..start + table.len() };
        Ok(Self { bytes, cmap, units, count, pen: RefCell::new(pen) })
    }
    fn face(&self) -> Face<'_> {
        Face::parse(&self.bytes, 0).expect("read once already")
    }
    pub fn count(&self) -> u16 {
        self.count
    }
    /// The glyph of a character, or 0. The last table that knows it counts.
    pub fn index(&self, ch: char) -> u16 {
        let Some(cmap::Table { subtables: tables }) = cmap::Table::parse(&self.bytes[self.cmap.clone()]) else { return 0 };
        (0..tables.len())
            .rev()
            .filter_map(|i| tables.get(i)?.glyph_index(ch as u32))
            .map(|id| id.0)
            .find(|id| (1..self.count).contains(id))
            .unwrap_or(0)
    }
    pub fn metrics(&self, id: u16, px: f32) -> Metrics {
        self.read(id).place(px / self.units).metrics
    }
    pub fn mask(&self, id: u16, px: f32) -> (Metrics, Vec<u8>) {
        if px <= 0. {
            return Default::default();
        }
        let mut pen = self.read(id);
        let place = pen.place(px / self.units);
        let mask = pen.draw(&place);
        (place.metrics, mask)
    }
    fn read(&self, id: u16) -> std::cell::RefMut<'_, Pen> {
        let mut pen = self.pen.borrow_mut();
        if pen.glyph != Some(id) {
            pen.glyph = Some(id);
            pen.upright.clear();
            pen.slanted.clear();
            (pen.area, pen.start, pen.at) = Default::default();
            self.face().outline_glyph(GlyphId(id), &mut *pen);
            pen.measure();
        }
        pen
    }
}

impl Pen {
    fn line(&mut self, [x0, y0]: [f32; 2], [x1, y1]: [f32; 2]) {
        // A level line covers nothing.
        if y0.to_bits() == y1.to_bits() {
            return;
        }
        self.area += (y1 - y0) * (x1 + x0);
        let kind = if x0.to_bits() == x1.to_bits() { &mut self.upright } else { &mut self.slanted };
        kind.push([x0, y0, x1, y1]);
    }
    fn measure(&mut self) {
        let (mut min, mut max) = ([f32::MAX; 4], [f32::MIN; 4]);
        for line in self.upright.iter().chain(&self.slanted) {
            for i in 0..4 {
                min[i] = if line[i] < min[i] { line[i] } else { min[i] };
                max[i] = if line[i] > max[i] { line[i] } else { max[i] };
            }
        }
        let empty = self.upright.is_empty() && self.slanted.is_empty();
        (self.min, self.max) = if empty {
            Default::default()
        } else {
            ([min[0].min(min[2]), min[1].min(min[3])], [max[0].max(max[2]), max[1].max(max[3])])
        };
    }
    /// Halve the part of a curve from `a` to `c` until its lines fit. The
    /// later half goes first: the order of the lines decides the last bit.
    fn curve(&mut self, point: &impl Fn(f32) -> [f32; 2], a: ([f32; 2], f32), c: ([f32; 2], f32), splits: u32) {
        let t = (a.1 + c.1) * 0.5;
        let b = point(t);
        let ([ax, ay], [cx, cy]) = (a.0, c.0);
        let area = (b[0] - ax) * (cy - ay) - (cx - ax) * (b[1] - ay);
        if area.abs() > self.max_area && splits < MAX_SPLITS {
            self.curve(point, (b, t), c, splits + 1);
            self.curve(point, a, (b, t), splits + 1);
        } else {
            self.line(a.0, c.0);
        }
    }
    fn place(&self, scale: f32) -> Place {
        let size = [self.max[0] - self.min[0], self.max[1] - self.min[1]].map(|n| n * scale);
        let [x, y] = self.min.map(|n| n * scale);
        let offset = [fract(x), fract(1. - fract(size[1]) - fract(y))].map(|n| if n.is_sign_negative() { n + 1. } else { n });
        let metrics = Metrics {
            xmin: x.floor() as i32,
            ymin: y.floor() as i32,
            width: (size[0] + offset[0]).ceil() as i32 as usize,
            height: (size[1] + offset[1]).ceil() as i32 as usize,
        };
        Place { metrics, scale, offset }
    }
    fn draw(&mut self, place: &Place) -> Vec<u8> {
        let Metrics { width, height, .. } = place.metrics;
        let mut canvas = std::mem::take(&mut self.canvas);
        canvas.clear();
        canvas.resize(width * height + 3, 0.);
        let [left, top] = [self.min[0], self.max[1]];
        let turn = self.area > 0.;
        for (lines, upright) in [(&self.upright, true), (&self.slanted, false)] {
            for lines in lines.chunks(LANES) {
                let mut sides = [[0.; LANES]; 4];
                for (i, line) in lines.iter().enumerate() {
                    for k in 0..4 {
                        // The other way round, swap the ends.
                        sides[k][i] = line[if turn { k ^ 2 } else { k }];
                    }
                }
                let batch = Batch::new(&sides, [left, top], place);
                for i in 0..lines.len() {
                    if upright { batch.upright(i, &mut canvas, width as i32) } else { batch.slanted(i, &mut canvas, width as i32) }
                }
            }
        }
        let mut mask = vec![0; width * height];
        let (mut sum, mut level) = (0f32, 0);
        for (to, from) in mask.chunks_mut(8).zip(canvas.chunks(8)) {
            // No line touched most of these, so they are like the last one.
            if from.iter().fold(0, |all, n| all | n.to_bits()) == 0 {
                to.fill(level);
                continue;
            }
            for (to, n) in to.iter_mut().zip(from) {
                sum += n;
                level = (sum.abs() * 255.9) as u8;
                *to = level;
            }
        }
        if canvas.len() <= KEPT_CANVAS {
            self.canvas = canvas;
        }
        mask
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        (self.start, self.at) = ([x, y], [x, y]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.line(self.at, [x, y]);
        self.at = [x, y];
    }
    fn quad_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32) {
        let [ax, ay] = self.at;
        let point = |t: f32| {
            let n = 1. - t;
            let (a, b, c) = (n * n, 2. * n * t, t * t);
            [a * ax + b * bx + c * cx, a * ay + b * by + c * cy]
        };
        self.at = [cx, cy];
        if [ax, ay, bx, by, cx, cy].iter().any(|n| n.abs() > self.far) {
            return self.curve(&point, ([ax, ay], 0.), ([cx, cy], 1.), 0);
        }
        // Each half of such a curve leaves its line by an eighth of the area,
        // so they all end after as many splits.
        let [mx, my] = point(0.5);
        let mut area = ((mx - ax) * (cy - ay) - (cx - ax) * (my - ay)).abs();
        let mut parts = 1;
        while area > self.max_area * 1.05 {
            area /= 8.;
            parts *= 2;
        }
        // Unless rounding could make a difference.
        if area > self.max_area * 0.95 {
            return self.curve(&point, ([ax, ay], 0.), ([cx, cy], 1.), 0);
        }
        let mut to = [cx, cy];
        for i in (1..parts).rev() {
            let from = point(i as f32 / parts as f32);
            self.line(from, to);
            to = from;
        }
        self.line([ax, ay], to);
    }
    fn curve_to(&mut self, bx: f32, by: f32, cx: f32, cy: f32, dx: f32, dy: f32) {
        let [ax, ay] = self.at;
        let point = |t: f32| {
            let n = 1. - t;
            let (a, b, c, d) = (n * n * n, 3. * (n * n) * t, 3. * n * (t * t), t * t * t);
            [a * ax + b * bx + c * cx + d * dx, a * ay + b * by + c * cy + d * dy]
        };
        self.curve(&point, ([ax, ay], 0.), ([dx, dy], 1.), 0);
        self.at = [dx, dy];
    }
    fn close(&mut self) {
        if self.start != self.at {
            self.line(self.at, self.start);
        }
        self.at = self.start;
    }
}

/// Without the call that `f32::trunc` is on x86-64. No pixel is far enough
/// from zero to leave the range.
fn whole(n: f32) -> f32 {
    n as i32 as f32
}
fn fract(n: f32) -> f32 {
    n - whole(n)
}
/// Note how much of each row's height a line covers, and how far to the left.
fn cover(canvas: &mut [f32], index: i32, height: f32, x: f32) {
    let m = height * x;
    if let Some([a, b]) = canvas.get_mut(index as usize..).and_then(|c| c.first_chunk_mut()) {
        *a += height - m;
        *b += m;
    }
}

/// Lines side by side, so that the compiler can prepare several at once.
const LANES: usize = 8;
type Lane = [f32; LANES];
/// Each pair is x, then y, in pixels from the upper left.
struct Batch {
    from: [Lane; 2],
    to: [Lane; 2],
    /// The pixels where a line begins and ends. On the border of two it is the
    /// one that the line crosses.
    first: [Lane; 2],
    last: [Lane; 2],
    /// The border it crosses first.
    target: [Lane; 2],
    /// Its length, and the part of it that crosses one pixel.
    span: [Lane; 2],
    step: [Lane; 2],
}
impl Batch {
    fn new(sides: &[Lane; 4], corner: [f32; 2], place: &Place) -> Self {
        let zero = [[0.; LANES]; 2];
        let mut all = Self { from: zero, to: zero, first: zero, last: zero, target: zero, span: zero, step: zero };
        let (scale, back) = (place.scale, 1. / place.scale);
        for k in 0..2 {
            let (corner, offset) = (corner[k], place.offset[k]);
            for i in 0..LANES {
                let [a, b] = [sides[k][i], sides[k + 2][i]].map(|n| (n - corner).abs());
                let [from, to] = [a, b].map(|n| n * scale + offset);
                let pixel = |n: f32, before: bool| whole(f32::from_bits(n.to_bits().wrapping_sub(before as u32)));
                all.from[k][i] = from;
                all.to[k][i] = to;
                all.first[k][i] = pixel(from, b < a);
                all.last[k][i] = pixel(to, b > a);
                all.target[k][i] = all.first[k][i] + if b >= a { 1. } else { 0. };
                all.span[k][i] = b - a;
            }
            for i in 0..LANES {
                let span = all.span[k][i];
                all.step[k][i] = if k == 0 && span == 0. { f32::MAX } else { 1. / span } * back;
                all.span[k][i] = span * scale;
            }
        }
        all
    }
    /// The first and the last pixel of a line on the canvas, and how many
    /// columns and rows lie between.
    fn path(&self, i: usize, width: i32) -> (i32, i32, [f32; 2]) {
        let [first, last] = [&self.first, &self.last].map(|p| [p[0][i], p[1][i]]);
        let index = |[x, y]: [f32; 2]| x as i32 + y as i32 * width;
        (index(first), index(last), [0, 1].map(|k| (first[k] - last[k]).abs()))
    }
    fn upright(&self, i: usize, canvas: &mut [f32], width: i32) {
        let (mut index, last, [_, rows]) = self.path(i, width);
        let (mut y, end) = (self.from[1][i], self.to[1][i]);
        let step = 1f32.copysign(end - y);
        let down = if step < 0. { -width } else { width };
        let x = fract(self.from[0][i]);
        let mut target = self.target[1][i];
        for _ in 0..rows as i32 {
            cover(canvas, index, y - target, x);
            index += down;
            y = target;
            target += step;
        }
        cover(canvas, last, y - end, x);
    }
    fn slanted(&self, i: usize, canvas: &mut [f32], width: i32) {
        let (mut index, last, [columns, rows]) = self.path(i, width);
        let [x0, y0] = [self.from[0][i], self.from[1][i]];
        let [x1, y1] = [self.to[0][i], self.to[1][i]];
        let [dx, dy] = [self.span[0][i], self.span[1][i]];
        let [step_x, step_y] = [self.step[0][i], self.step[1][i]];
        let [mut target_x, mut target_y] = [self.target[0][i], self.target[1][i]];
        let [sign_x, sign_y] = [step_x, step_y].map(|n| 1f32.copysign(n));
        let right = if sign_x < 0. { -1 } else { 1 };
        let down = if sign_y < 0. { -width } else { width };
        let mut next_x = step_x * (target_x - x0);
        let mut next_y = step_y * (target_y - y0);
        let [step_x, step_y] = [step_x.abs(), step_y.abs()];
        let [mut x, mut y] = [x0, y0];
        for _ in 0..(columns + rows) as i32 {
            let here = index;
            let (new_x, new_y);
            if next_x < next_y {
                (new_x, new_y) = (target_x, next_x * dy + y0);
                next_x += step_x;
                target_x += sign_x;
                index += right;
            } else {
                (new_x, new_y) = (next_y * dx + x0, target_y);
                next_y += step_y;
                target_y += sign_y;
                index += down;
            }
            cover(canvas, here, y - new_y, fract((x + new_x) / 2.));
            (x, y) = (new_x, new_y);
        }
        cover(canvas, last, y - y1, fract((x + x1) / 2.));
    }
}

#[cfg(all(test, feature = "compiler"))]
mod tests {
    use crate::text::Raster;

    /// A copy of a font whose tables are changed by `edit`.
    fn changed(font: &[u8], tag: &[u8; 4], edit: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut font = font.to_vec();
        let word = |f: &[u8], at: usize| u32::from_be_bytes(f[at..at + 4].try_into().unwrap()) as usize;
        let entry = (12..).step_by(16).find(|at| &font[*at..at + 4] == tag).unwrap();
        let (start, len) = (word(&font, entry + 8), word(&font, entry + 12));
        edit(&mut font[start..start + len]);
        font
    }
    fn every_glyph_matches(font: &[u8]) {
        let old = fontdue::Font::from_bytes(font, Default::default()).unwrap();
        let new = Raster::load(font.to_vec(), "x").unwrap().1;
        assert_eq!(old.glyph_count(), new.glyph_count());
        for ch in '\0'..='\u{ffff}' {
            assert_eq!(old.lookup_glyph_index(ch), new.lookup_glyph_index(ch), "{ch:?}");
        }
        let mut drawn = 0;
        for id in 0..old.glyph_count() {
            for px in [7.25, 13., 16., 48.5] {
                let ((a, old), (b, new)) = (old.rasterize_indexed(id, px), new.rasterize_indexed(id, px));
                // The old one leaves out what no character leads to.
                if old.is_empty() {
                    continue;
                }
                assert_eq!((a.xmin, a.ymin, a.width, a.height), (b.xmin, b.ymin, b.width, b.height), "glyph {id} at {px}");
                assert!(old == new, "glyph {id} at {px}");
                drawn += 1;
            }
        }
        assert!(drawn > 1000, "{drawn}");
    }
    #[test]
    fn masks_match_to_the_bit() {
        for font in [epaint_default_fonts::UBUNTU_LIGHT, epaint_default_fonts::HACK_REGULAR, epaint_default_fonts::EMOJI_ICON] {
            every_glyph_matches(font);
        }
    }
    #[test]
    fn broken_outlines_do_no_harm() {
        let font = epaint_default_fonts::UBUNTU_LIGHT;
        for seed in 1..40u32 {
            let broken = changed(font, b"glyf", |glyf| {
                let mut n = seed;
                for _ in 0..glyf.len() / 50 {
                    n = n.wrapping_mul(1664525).wrapping_add(1013904223);
                    let at = n as usize % glyf.len();
                    glyf[at] = (n >> 24) as u8;
                }
            });
            let raster = Raster::load(broken, "x").unwrap().1;
            for id in (0..raster.glyph_count()).step_by(3) {
                let (m, mask) = raster.rasterize_indexed(id, 14.);
                assert_eq!(mask.len(), m.width * m.height);
            }
        }
    }
}
