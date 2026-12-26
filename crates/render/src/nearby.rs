//! Spheres sorted by where they stand on the ground, to find those near a
//! place without asking all of them. A city has hundreds of lamps and ten
//! thousand models, and only a few of these belong together.
use glam::Vec3;

/// Metres along one side of a square.
const CELL: f32 = 32.;
/// Squares along one side at most. What stands beyond counts to the last one.
const SIDE: usize = 256;

/// A box up to this half-width on the ground needs just the list in the
/// square of its centre. Wider boxes search all the squares they reach.
const SMALL: f32 = 8.;

/// Lamps with mapped shadows. Many more boxes ask about these than there
/// are lamps, and a street full of them often stays put for the whole run.
#[derive(Default)]
pub struct Nearby {
    grid: Spheres,
    lamps: Vec<(Vec3, f32)>,
    incoming: Vec<(Vec3, f32)>,
    /// For each square, all lamps that could touch a small box centred
    /// anywhere in it. The last comparison still uses the box in 3D.
    starts: Vec<u32>,
    candidates: Vec<(Vec3, f32)>,
}
impl Nearby {
    pub fn fill(&mut self, spheres: impl Iterator<Item = (Vec3, f32)>) {
        self.incoming.clear();
        self.incoming.extend(spheres);
        if self.incoming == self.lamps {
            return;
        }
        std::mem::swap(&mut self.lamps, &mut self.incoming);
        self.grid.fill(self.lamps.iter().copied());
        let grid = &self.grid;
        let squares = |center: Vec3, radius: f32| {
            // Expand the search slightly to include a tangent even if
            // adding the radius here rounds differently from subtracting
            // the box extent in the exact distance test.
            let reach = radius + SMALL + 0.001;
            let columns = grid.along(0, center.x - reach)..=grid.along(0, center.x + reach);
            let rows = grid.along(1, center.z - reach)..=grid.along(1, center.z + reach);
            rows.flat_map(move |z| columns.clone().map(move |x| z * grid.size[0] + x))
        };
        self.starts.clear();
        self.starts.resize(grid.starts.len(), 0);
        for &(center, radius, _) in &grid.items {
            for at in squares(center, radius) {
                self.starts[at + 1] += 1;
            }
        }
        for i in 1..self.starts.len() {
            self.starts[i] += self.starts[i - 1];
        }
        self.candidates.resize(*self.starts.last().unwrap() as usize, (Vec3::ZERO, 0.));
        for &(center, radius, _) in &grid.items {
            for at in squares(center, radius) {
                let place = &mut self.starts[at];
                self.candidates[*place as usize] = (center, radius * radius);
                *place += 1;
            }
        }
        self.starts.rotate_right(1);
        self.starts[0] = 0;
    }
    /// Whether a lamp touches this box. `half` is half its size.
    pub fn reaches(&self, center: Vec3, half: Vec3) -> bool {
        let touches = |c: Vec3, squared: f32| crate::shadows::apart(c - center, half) <= squared;
        if half.x > SMALL || half.z > SMALL {
            return self.grid.around(center, half).any(|&(c, r, _)| touches(c, r * r));
        }
        if !self.grid.items.is_empty() {
            let at = self.grid.index(center);
            let (a, b) = (self.starts[at] as usize, self.starts[at + 1] as usize);
            for &(c, squared) in &self.candidates[a..b] {
                if touches(c, squared) {
                    return true;
                }
            }
        }
        self.grid.large.iter().any(|&(c, r, _)| touches(c, r * r))
    }
}

/// Each sphere in just one square, so that a query can name all it meets
/// without duplicates. Also used for the much larger set of shadow casters.
#[derive(Default)]
pub struct Spheres {
    low: [i32; 2],
    size: [usize; 2],
    /// Where the items of each square start.
    starts: Vec<u32>,
    items: Vec<(Vec3, f32, u32)>,
    /// How far one of them can reach out of the square its centre is in.
    pad: f32,
    /// Those that reach further than a square is wide.
    large: Vec<(Vec3, f32, u32)>,
    unsorted: Vec<(Vec3, f32, u32)>,
}

fn square(v: f32) -> i32 {
    (v / CELL).floor() as i32
}

impl Spheres {
    /// Take these in place of the last ones. Each is known by its number.
    pub fn fill(&mut self, spheres: impl Iterator<Item = (Vec3, f32)>) {
        self.large.clear();
        self.unsorted.clear();
        self.pad = 0.;
        let (mut low, mut high) = ([i32::MAX; 2], [i32::MIN; 2]);
        for (i, (center, radius)) in spheres.enumerate() {
            let item = (center, radius, i as u32);
            if radius > CELL || !center.is_finite() {
                self.large.push(item);
                continue;
            }
            self.pad = self.pad.max(radius);
            for (k, v) in [center.x, center.z].into_iter().enumerate() {
                let at = square(v).clamp(-1_000_000, 1_000_000);
                low[k] = low[k].min(at);
                high[k] = high[k].max(at);
            }
            self.unsorted.push(item);
        }
        self.low = low;
        self.size = if self.unsorted.is_empty() { [0; 2] } else { [0, 1].map(|k| ((high[k] - low[k]) as usize + 1).min(SIDE)) };
        // Count, then place.
        self.starts.clear();
        self.starts.resize(self.size[0] * self.size[1] + 1, 0);
        for item in &self.unsorted {
            let at = self.index(item.0);
            self.starts[at + 1] += 1;
        }
        for i in 1..self.starts.len() {
            self.starts[i] += self.starts[i - 1];
        }
        self.items.clear();
        self.items.resize(self.unsorted.len(), (Vec3::ZERO, 0., 0));
        for &item in &self.unsorted {
            let at = self.index(item.0);
            let place = &mut self.starts[at];
            self.items[*place as usize] = item;
            *place += 1;
        }
        // Every start has moved on to the next one.
        self.starts.rotate_right(1);
        self.starts[0] = 0;
    }
    fn along(&self, k: usize, v: f32) -> usize {
        // The grid is already bounded. Clamp the coordinate once, before
        // subtracting the origin, even for points beyond the i32 range.
        let low = self.low[k];
        (square(v).clamp(low, low + self.size[k] as i32 - 1) - low) as usize
    }
    fn index(&self, center: Vec3) -> usize {
        self.along(1, center.z) * self.size[0] + self.along(0, center.x)
    }
    /// Those in the squares that a box on the ground reaches into, and the large ones.
    fn around(&self, center: Vec3, half: Vec3) -> impl Iterator<Item = &(Vec3, f32, u32)> + '_ {
        let reach = half + self.pad;
        let (rows, left, right) = if self.items.is_empty() {
            (0..0, 0, 0)
        } else {
            (self.along(1, center.z - reach.z)..self.along(1, center.z + reach.z) + 1,
             self.along(0, center.x - reach.x), self.along(0, center.x + reach.x) + 1)
        };
        let near = rows.flat_map(move |row| {
            let start = row * self.size[0];
            let (a, b) = (start + left, start + right);
            &self.items[self.starts[a] as usize..self.starts[b] as usize]
        });
        near.chain(&self.large)
    }
    /// The numbers of those that touch this sphere, in no particular order.
    pub fn touching(&self, center: Vec3, radius: f32) -> impl Iterator<Item = u32> + '_ {
        self.around(center, Vec3::splat(radius)).filter(move |(c, r, _)| (*c - center).length_squared() <= (r + radius).powi(2)).map(|(_, _, i)| *i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exhaustive(lamps: &[(Vec3, f32)], center: Vec3, half: Vec3) -> bool {
        lamps.iter().any(|&(c, r)| crate::shadows::apart(c - center, half) <= r * r)
    }

    #[test]
    fn unbounded_coordinates_still_land_in_the_end_squares() {
        for low in [-1_000_000, -1, 0, 999_745] {
            let grid = Spheres { low: [low; 2], size: [SIDE; 2], ..Default::default() };
            for v in [f32::MIN, -32e6, -32., -0.1, 0., 32., 32e6, f32::MAX, f32::NAN] {
                let old = (v / CELL).floor().clamp(-1e6, 1e6) as i32;
                assert_eq!(grid.along(0, v), (old - low).clamp(0, SIDE as i32 - 1) as usize);
            }
        }
    }

    #[test]
    fn small_boxes_at_cell_edges_follow_moving_and_removed_lamps() {
        let mut n = Nearby::default();
        assert!(!n.reaches(Vec3::ZERO, Vec3::ONE));
        let half = Vec3::new(SMALL, 2., 0.);
        for x in [-32_000_000., -CELL, 0., CELL, 32_000_000.] {
            let center = Vec3::new(x, 0., CELL);
            let lamp = center - Vec3::X * (CELL + SMALL);
            let others = [(center + Vec3::Z * (SIDE as f32 * CELL), 2.), (center - Vec3::Z * (SIDE as f32 * CELL), 2.)];
            for (p, r) in [(lamp, CELL), (lamp, CELL), (lamp, CELL - 0.125), (lamp, CELL + 1.), (lamp + Vec3::Y * 50., CELL)] {
                let lamps = [others[0], (p, r), others[1]];
                n.fill(lamps.into_iter());
                for offset in [-0.125, 0., 0.125] {
                    let at = center + Vec3::X * offset;
                    assert_eq!(n.reaches(at, half), exhaustive(&lamps, at, half), "{at:?} from {p:?} at {r}");
                }
            }
            n.fill([(center, 2. * CELL)].into_iter());
            assert!(n.reaches(center, half));
            n.fill(std::iter::empty());
            assert!(!n.reaches(center, half));
        }
    }

    /// A city-sized workload. Time the same ground queries through the
    /// original centre grid and the lamp lists without a machine-dependent
    /// pass threshold. Include the cost of refreshing each frame's lamps.
    #[test]
    #[ignore = "timing comparison"]
    fn city_lamp_queries() {
        use std::{hint::black_box, time::Instant};
        let lamps: Vec<_> = (0..632).map(|i| {
            (Vec3::new((i % 25) as f32 * 60., 8., (i / 25) as f32 * 60.), [27., 27., 27., 14., 22., 30.][i % 6])
        }).collect();
        let boxes: Vec<_> = (0..11_701).map(|i| {
            let center = Vec3::new((i * 1433 % 1559) as f32, 3., (i * 439 % 1571) as f32);
            (center, Vec3::new(1. + (i % 6) as f32, 3., if i % 16 == 0 { 13. } else { 2. }))
        }).collect();
        let (mut grid, mut nearby) = (Spheres::default(), Nearby::default());
        let mut run = |indexed: bool| {
            let start = Instant::now();
            let mut hits = 0;
            for _ in 0..32 {
                let lamps = black_box(&lamps).iter().copied();
                if indexed { nearby.fill(lamps); } else { grid.fill(lamps); }
                for &(center, half) in black_box(&boxes) {
                    let hit = if indexed {
                        nearby.reaches(center, half)
                    } else {
                        grid.around(center, half).any(|&(c, r, _)| crate::shadows::apart(c - center, half) <= r * r)
                    };
                    hits += usize::from(hit);
                }
            }
            (hits, start.elapsed())
        };
        let (before, old) = run(false);
        let (after, new) = run(true);
        assert_eq!(before, after);
        eprintln!("{} box queries, {before} hits, centre grid {old:?}, lamp lists {new:?}", boxes.len() * 32);
    }

    #[test]
    fn finds_what_asking_every_one_would() {
        let mut seed = 7u32;
        let mut next = move |span: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 * span
        };
        let mut n = Nearby::default();
        assert_eq!(n.grid.touching(Vec3::ZERO, 1e4).count(), 0);
        for (count, span) in [(1, 10.), (400, 900.), (400, 90_000.), (0, 1.), (30, 40.)] {
            let spheres: Vec<_> = (0..count).map(|i| (Vec3::new(next(span) - span / 2., next(30.), next(span) - span / 3.), if i % 40 == 7 { 200. } else { next(CELL) })).collect();
            n.fill(spheres.iter().copied());
            for _ in 0..200 {
                let (center, radius) = (Vec3::new(next(span * 1.4) - span * 0.7, next(30.), next(span * 1.4) - span * 0.7), next(80.));
                let mut found: Vec<u32> = n.grid.touching(center, radius).collect();
                found.sort();
                let all: Vec<u32> = (0..count as u32).filter(|&i| spheres[i as usize].0.distance_squared(center) <= (spheres[i as usize].1 + radius).powi(2)).collect();
                assert_eq!(found, all, "{count} over {span} m");
                let half = Vec3::new(next(60.), next(9.), next(60.));
                let any = spheres.iter().any(|(c, r)| c.clamp(center - half, center + half).distance_squared(*c) <= r * r);
                assert_eq!(n.reaches(center, half), any, "a box among {count} over {span} m");
                let half = half * 0.125;
                assert_eq!(n.reaches(center, half), exhaustive(&spheres, center, half), "a small box among {count} over {span} m");
            }
        }
    }
}
