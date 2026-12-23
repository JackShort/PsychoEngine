//! Projected climate field v1 grid (`X` varies fastest).
//!
//! Native and browser clients share the exact 12-word header + `N * 8` lane word
//! layout, and `field` queries reconstruct values by trilinear interpolation over
//! the published words.

use crate::field::{Row, Vec3, add, at, blend, dot, inward, row, sat, scale, sub, xyz};
use crate::schema::{CLOUD, REGION};
use crate::sim::AtmosphereState;

pub fn script_lanes(w: Row) -> [f32; 8] {
    [1.0, 0.0, w[0], w[3], w[1], w[2], 1.0, 1.0]
}

fn product(n: [u32; 3]) -> u32 {
    n[0] * n[1] * n[2]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldQueryReading {
    pub tick: u32,
    pub weight: f32,
    pub inside: bool,
    pub mask: u32,
    pub clipped: u32,
    pub lanes: [f32; 8],
}

impl AtmosphereState {
    pub fn dynamic_grid(&self) -> bool {
        for i in 0..self.n[CLOUD] as usize {
            if self.p[at(CLOUD, i) + 3][3] > 0.0 {
                return true;
            }
        }
        if (self.mask & 4) != 0 {
            for i in 0..self.n[REGION] as usize {
                if (self.p[at(REGION, i)][2] as u32 & (512 | 1024)) != 0 {
                    return true;
                }
            }
        }
        false
    }

    pub fn cells(&self) -> u32 {
        if !self.active {
            0
        } else {
            product(self.resolution)
        }
    }

    pub fn budget_cells(&self) -> [u32; 3] {
        // Reserve tick headroom even with every oriented region overlapping and
        // every cloud active. Only the projection coarsens; samples remain exact.
        let per_cell = 1350
            + 920 * self.n[0]
            + 1200 * self.n[1]
            + if (self.mask & 4) == 0 {
                0
            } else {
                800 * self.n[0] + 700
            };
        let mut n = self.requested;
        for _ in 0..21 {
            if product(n) * per_cell <= 1_200_000 {
                break;
            }
            let mut i = 0;
            if n[2] > n[i] {
                i = 2;
            }
            if n[1] > n[i] {
                i = 1;
            }
            n[i] = n[i].saturating_sub(1).max(1);
        }
        n
    }

    /// Recompute the projected climate field v1 grid without mutating tick counters.
    pub fn build_grid_words(&mut self) -> usize {
        let n = self.budget_cells();
        self.resolution = n;
        self.p[5] = row(n.map(|i| i as f32), self.p[5][3]);
        let center = xyz(self.p[0]);
        let h = scale(xyz(self.p[1]), 0.5);
        let lo = sub(center, h);
        let hi = add(center, h);
        self.grid[0] = 1;
        self.grid[1..4].copy_from_slice(&n);
        self.grid[4..7].copy_from_slice(&lo.map(f32::to_bits));
        self.grid[7] = self.mask;
        self.grid[8..11].copy_from_slice(&hi.map(f32::to_bits));
        self.grid[11] = self.p[5][3].to_bits();
        let fallback = script_lanes(self.p[4]);
        self.clipped = 0;
        let mut idx = 12;
        let mut points = [[0.0; 8]; 3];
        for a in 0..3 {
            for j in 0..n[a] {
                points[a][j as usize] = if n[a] == 1 {
                    center[a]
                } else {
                    blend(lo[a], hi[a], j as f32 / (n[a] - 1) as f32)
                };
            }
        }
        for &z in &points[2][..n[2] as usize] {
            for &y in &points[1][..n[1] as usize] {
                for &x in &points[0][..n[0] as usize] {
                    let v = self.evaluate([x, y, z], true);
                    self.clipped |= v.clipped;
                    let scalar = if v.vector == 0 {
                        fallback[2]
                    } else {
                        dot(v.wind, self.axis).clamp(-10.0, 10.0)
                    };
                    let cell = &mut self.grid[idx..idx + 8];
                    macro_rules! store {
                        ($k:literal,$v:expr) => {
                            cell[$k] = if (self.mask & (1 << $k)) != 0 {
                                $v
                            } else {
                                fallback[$k]
                            }
                            .to_bits();
                        };
                    }
                    store!(0, v.density);
                    store!(1, v.extinction);
                    store!(2, scalar);
                    store!(3, v.coverage);
                    store!(4, v.rain);
                    store!(5, v.snow);
                    store!(6, v.direct);
                    store!(7, v.ambient);
                    idx += 8;
                }
            }
        }
        self.grid_len = idx;
        idx
    }

    pub fn publish_grid(&mut self) {
        let _idx = self.build_grid_words();
        self.work = product(self.resolution);
        self.updates = self.updates.saturating_add(1);
    }

    pub fn sample_grid_field(&self, x: Vec3) -> FieldQueryReading {
        let g = &self.grid;
        let mut a = script_lanes(self.baseline());
        let mut t = 0.0;
        let mut inside = false;
        if self.active && g[0] == 1 {
            let mut d = f32::MAX;
            let mut i = [0u32; 3];
            let mut j = [0u32; 3];
            let mut q = [0.0f32; 3];
            for k in 0..3 {
                let lo = f32::from_bits(g[4 + k]);
                let hi = f32::from_bits(g[8 + k]);
                d = d.min((x[k] - lo).min(hi - x[k]));
                let count = g[1 + k].saturating_sub(1);
                let span = (hi - lo).max(1e-6);
                let u = sat((x[k] - lo) / span) * count as f32;
                i[k] = u as u32;
                j[k] = (i[k] + 1).min(count);
                q[k] = u - i[k] as f32;
            }
            inside = d >= 0.0;
            t = inward(d, f32::from_bits(g[11]));
            if t > 0.0 {
                for k in 0..8 {
                    if (self.mask & (1 << k)) == 0 {
                        continue;
                    }
                    let read = |cx: u32, cy: u32, cz: u32| {
                        f32::from_bits(g[12 + k + 8 * (cx + g[1] * (cy + g[2] * cz)) as usize])
                    };
                    let u_fn = |cy, cz| blend(read(i[0], cy, cz), read(j[0], cy, cz), q[0]);
                    let v_fn = |cz| blend(u_fn(i[1], cz), u_fn(j[1], cz), q[1]);
                    a[k] = blend(a[k], blend(v_fn(i[2]), v_fn(j[2]), q[2]), t);
                }
            }
        }
        FieldQueryReading {
            tick: self.tick,
            weight: t,
            inside,
            mask: if self.active { self.mask } else { 0 },
            clipped: if self.active { self.clipped } else { 0 },
            lanes: a,
        }
    }
}
