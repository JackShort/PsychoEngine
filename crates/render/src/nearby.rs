//! Spheres sorted by where they stand on the ground, to find those near a
//! place without asking all of them. A city has hundreds of lamps and ten
//! thousand models, and only a few of these belong together.
use glam::Vec3;

/// Metres along one side of a square.
const CELL: f32 = 32.;
/// Squares along one side at most. What stands beyond counts to the last one.
const SIDE: usize = 256;

#[derive(Default)]
pub struct Nearby {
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
    (v / CELL).floor().clamp(-1e6, 1e6) as i32
}

impl Nearby {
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
                low[k] = low[k].min(square(v));
                high[k] = high[k].max(square(v));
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
        for item in std::mem::take(&mut self.unsorted).drain(..) {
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
        (square(v) - self.low[k]).clamp(0, self.size[k] as i32 - 1) as usize
    }
    fn index(&self, center: Vec3) -> usize {
        self.along(1, center.z) * self.size[0] + self.along(0, center.x)
    }
    /// Those in the squares that a box on the ground reaches into, and the large ones.
    fn around(&self, center: Vec3, half: Vec3) -> impl Iterator<Item = &(Vec3, f32, u32)> + '_ {
        let reach = half + self.pad;
        let rows = if self.items.is_empty() { 0..0 } else { self.along(1, center.z - reach.z)..self.along(1, center.z + reach.z) + 1 };
        let near = rows.flat_map(move |row| {
            let start = row * self.size[0];
            let (a, b) = (start + self.along(0, center.x - reach.x), start + self.along(0, center.x + reach.x) + 1);
            &self.items[self.starts[a] as usize..self.starts[b] as usize]
        });
        near.chain(&self.large)
    }
    /// Whether one of them touches this box. `half` is half its size.
    pub fn reaches(&self, center: Vec3, half: Vec3) -> bool {
        self.around(center, half).any(|(c, r, _)| crate::shadows::apart(*c - center, half) <= r * r)
    }
    /// The numbers of those that touch this sphere, in no particular order.
    pub fn touching(&self, center: Vec3, radius: f32) -> impl Iterator<Item = u32> + '_ {
        self.around(center, Vec3::splat(radius)).filter(move |(c, r, _)| (*c - center).length_squared() <= (r + radius).powi(2)).map(|(_, _, i)| *i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_asking_every_one_would() {
        let mut seed = 7u32;
        let mut next = move |span: f32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / (1 << 24) as f32 * span
        };
        let mut n = Nearby::default();
        assert_eq!(n.touching(Vec3::ZERO, 1e4).count(), 0);
        for (count, span) in [(1, 10.), (400, 900.), (400, 90_000.), (0, 1.), (30, 40.)] {
            let spheres: Vec<_> = (0..count).map(|i| (Vec3::new(next(span) - span / 2., next(30.), next(span) - span / 3.), if i % 40 == 7 { 200. } else { next(CELL) })).collect();
            n.fill(spheres.iter().copied());
            for _ in 0..200 {
                let (center, radius) = (Vec3::new(next(span * 1.4) - span * 0.7, next(30.), next(span * 1.4) - span * 0.7), next(80.));
                let mut found: Vec<u32> = n.touching(center, radius).collect();
                found.sort();
                let all: Vec<u32> = (0..count as u32).filter(|&i| spheres[i as usize].0.distance_squared(center) <= (spheres[i as usize].1 + radius).powi(2)).collect();
                assert_eq!(found, all, "{count} over {span} m");
                let half = Vec3::new(next(60.), next(9.), next(60.));
                let any = spheres.iter().any(|(c, r)| c.clamp(center - half, center + half).distance_squared(*c) <= r * r);
                assert_eq!(n.reaches(center, half), any, "a box among {count} over {span} m");
            }
        }
    }
}
