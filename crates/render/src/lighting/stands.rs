//! What stands on the ground around the player, for pictures without rays: how
//! high the models reach in every square metre, with the floors and roofs. A
//! mirror shows the ground or the sky only along a way that none of them
//! crosses: `passes` in trace.wgsl.
use super::relief;
use art::{Vec3, scene::BoxProxy};
use std::ops::Range;

/// Squares of a metre along each side, over the near square of the ground.
const SIDE: usize = 128;
/// Metres along a square of the wide map, which follows the fine one and holds
/// what is in all of its squares.
const WIDE: usize = 4;
const CELLS: usize = SIDE * SIDE;
const EACH: usize = 2;
/// Both maps, and the height that all others count from.
pub(super) const WORDS: usize = EACH * (CELLS + CELLS / (WIDE * WIDE)) + 1;
/// Where the map begins in the light list, in words. Match `STANDS` in trace.wgsl.
pub(super) const FIRST: usize = relief::FIRST + relief::WORDS;
/// Rows that are looked at in one frame, so that all of them take 16.
const ROWS: usize = 8;
/// Width from which on a model can be a floor or a roof.
const FLOOR: f32 = 1.5;
/// Steps of a metre that heights are rounded up to.
const STEPS: f32 = 64.;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Square {
    /// The highest and lowest point of what stands here.
    top: i16,
    foot: i16,
    /// The lowest top of something wide, which no way down crosses.
    floor: i16,
    /// The highest top of something wide and flat, which no way up crosses.
    /// Something taller can be the very model that mirrors the sky.
    roof: i16,
}
impl Square {
    const EMPTY: Self = Self { top: i16::MIN, foot: i16::MAX, floor: i16::MAX, roof: i16::MIN };
    fn with(self, b: Self) -> Self {
        Self { top: self.top.max(b.top), foot: self.foot.min(b.foot), floor: self.floor.min(b.floor), roof: self.roof.max(b.roof) }
    }
    fn of(b: &BoxProxy, base: f32) -> Self {
        let [low, high] = [b.min[1], b.max[1]].map(|y| ((y - base) * STEPS).ceil() as i16);
        let width = (b.max[0] - b.min[0]).min(b.max[2] - b.min[2]);
        let wide = width >= FLOOR;
        let flat = wide && b.max[1] - b.min[1] <= 0.5 * width;
        let mut s = Self::EMPTY;
        if flat {
            s.roof = high;
        } else {
            (s.top, s.foot) = (high, low);
        }
        if wide {
            s.floor = high;
        }
        s
    }
    fn words(self) -> [u32; EACH] {
        let pair = |a: i16, b: i16| (a as u16 as u32) << 16 | b as u16 as u32;
        [pair(self.top, self.foot), pair(self.floor, self.roof)]
    }
}

pub(super) struct Stands {
    /// The middle of the map, and the height that others count from.
    origin: Vec3,
    words: Vec<u32>,
    row: usize,
}
impl Stands {
    pub fn new() -> Self {
        Self { origin: Vec3::INFINITY, words: vec![0; WORDS], row: 0 }
    }
    /// The next frame looks at every row.
    pub fn forget(&mut self) {
        self.origin = Vec3::INFINITY;
    }
    /// Look at the next rows, or at all if the square around `middle` is new or
    /// the frame wants it. Answers with the words to upload and their place.
    pub fn follow<'a>(&mut self, middle: [f32; 2], eye: f32, boxes: impl Iterator<Item = &'a BoxProxy>, all: bool, still: impl Fn(usize, &BoxProxy) -> bool) -> Vec<(usize, Vec<u32>)> {
        // Sixteen bits reach 512 m up and down from here.
        let level = if (eye - self.origin.y).abs() < 96. { self.origin.y } else { (eye / 64.).round() * 64. };
        let origin = Vec3::new(middle[0], level, middle[1]);
        let all = all || self.origin != origin;
        self.origin = origin;
        let rows = if all { 0..SIDE } else { self.row..self.row + ROWS };
        self.row = rows.end % SIDE;
        let mut squares = vec![Square::EMPTY; rows.len() * SIDE];
        let half = (SIDE / 2) as f32;
        let span = |lo: f32, hi: f32, from: f32| {
            let at = |v: f32| (v - from + half).clamp(0., SIDE as f32);
            at(lo).floor() as usize..at(hi).ceil() as usize
        };
        for (i, b) in boxes.enumerate() {
            // Reject boxes outside this strip before reading their history or
            // rounding to map coordinates. The strip is usually only 8 m deep.
            if b.min[2] - origin.z + half >= rows.end as f32 || b.max[2] - origin.z + half <= rows.start as f32 {
                continue;
            }
            // Rigs move, and leaves let the light through.
            if !(b.albedo[0] >= 0. && b.albedo[1] >= 0.) || !still(i, b) {
                continue;
            }
            let deep = span(b.min[2], b.max[2], origin.z);
            let deep = deep.start.max(rows.start)..deep.end.min(rows.end);
            if deep.is_empty() {
                continue;
            }
            let square = Square::of(b, level);
            for z in deep {
                for x in span(b.min[0], b.max[0], origin.x) {
                    let s = &mut squares[(z - rows.start) * SIDE + x];
                    *s = s.with(square);
                }
            }
        }
        let wide: Vec<u32> = (0..rows.len() / WIDE * SIDE / WIDE)
            .flat_map(|k| {
                let (x, z) = (k % (SIDE / WIDE) * WIDE, k / (SIDE / WIDE) * WIDE);
                let parts = (0..WIDE * WIDE).map(|i| squares[(z + i / WIDE) * SIDE + x + i % WIDE]);
                parts.fold(Square::EMPTY, Square::with).words()
            })
            .collect();
        let fine: Vec<u32> = squares.into_iter().flat_map(Square::words).collect();
        let place = |rows: &Range<usize>, first: usize, wide: usize| EACH * (first + rows.start / wide * (SIDE / wide));
        [(place(&rows, 0, 1), fine), (place(&rows, CELLS, WIDE), wide), (WORDS - 1, vec![level.to_bits()])]
            .into_iter()
            .filter(|(at, now)| {
                let held = &mut self.words[*at..at + now.len()];
                let changed = held != &now[..];
                held.copy_from_slice(now);
                changed || all
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::vec3;

    fn solid(lo: Vec3, hi: Vec3) -> BoxProxy {
        BoxProxy::bounds(lo, hi, Vec3::ONE, 0, 0.)
    }
    /// Top and foot of what stands in a square, its floor and its roof.
    fn heights(s: &Stands, at: usize) -> [Option<f32>; 4] {
        let base = f32::from_bits(s.words[WORDS - 1]);
        let [a, b] = [s.words[2 * at], s.words[2 * at + 1]];
        [a >> 16, a, b >> 16, b].map(|v| v as u16 as i16).map(|v| (v.unsigned_abs() < i16::MAX as u16).then(|| v as f32 / STEPS + base))
    }
    #[test]
    fn the_shader_finds_the_map_behind_the_ground() {
        let shader = include_str!("../shaders/trace.wgsl");
        for (name, at) in [("", 0), ("_WIDE", 2 * CELLS), ("_BASE", WORDS - 1)] {
            let line = format!("const STANDS{name}:u32={}u;", FIRST + at);
            assert!(shader.contains(&line), "{line}");
        }
    }
    #[test]
    fn only_candidates_touching_the_active_strip_need_motion_history() {
        let boxes = [-65., -64., -56.5, -56.].map(|z| solid(vec3(0., 0., z), vec3(1., 2., z + 1.)));
        let mut s = Stands::new();
        s.follow([0., 0.], 0., boxes.iter(), true, |_, _| true);
        s.follow([0., 0.], 0., boxes.iter(), false, |i, _| {
            assert!(i == 1 || i == 2);
            i == 2
        });
        assert_eq!(heights(&s, 64), [None; 4]);
        assert_eq!(heights(&s, 7 * SIDE + 64)[0], Some(2.));
    }

    #[test]
    fn a_square_knows_what_stands_there_its_lowest_floor_and_its_highest_roof() {
        let floor = solid(vec3(-4., -0.25, -4.), vec3(4., 0.125, 4.));
        let ball = solid(vec3(0.2, 0.125, 0.2), vec3(1.4, 1.375, 1.4));
        let roof = solid(vec3(-4., 3., -4.), vec3(1., 3.25, 4.));
        let person = solid(vec3(8.1, 0., 0.1), vec3(8.9, 2., 0.9)).envelope(3);
        let mut s = Stands::new();
        let mut look = |boxes: &[&BoxProxy], x: f32, all: bool| s.follow([x, 0.], 1.7, boxes.iter().copied(), all, |_, _| true).len();
        assert_eq!(look(&[&floor, &ball, &roof, &person], 0., false), 3);
        // Nothing new is nothing to upload. What goes is gone within 16 frames.
        assert_eq!((0..16).map(|_| look(&[&floor, &ball, &roof], 0., false)).sum::<usize>(), 0);
        let at = |s: &Stands, x: usize, z: usize| heights(s, z * SIDE + x);
        assert_eq!(at(&s, 64, 65), [Some(1.375), Some(0.125), Some(0.125), Some(3.25)]);
        assert_eq!(at(&s, 65, 65), [Some(1.375), Some(0.125), Some(0.125), Some(0.125)]);
        assert_eq!((at(&s, 59, 64), at(&s, 72, 64)), ([None; 4], [None; 4]));
        assert_eq!(heights(&s, CELLS + 16 * 32 + 16), at(&s, 64, 65));
        let mut look = |boxes: &[&BoxProxy], x: f32| s.follow([x, 0.], 1.7, boxes.iter().copied(), false, |_, _| true).len();
        assert_eq!((0..16).map(|_| look(&[&floor, &roof], 0.)).sum::<usize>(), 2);
        // The map moves with the ground's. A tall block is no roof, but a floor.
        let tower = solid(vec3(0., 0., 0.), vec3(4., 6., 4.));
        look(&[&floor, &tower], 16.);
        assert_eq!((at(&s, 49, 65), at(&s, 65, 65)), ([Some(6.), Some(0.), Some(0.125), Some(0.125)], [None; 4]));
        assert_eq!(at(&s, 45, 65), [None, None, Some(0.125), Some(0.125)]);
    }
}
