//! Integrate three overlapping 45-tick precipitation cohorts in the fixed simulation.
//!
//! No renderer state crosses frames. Each region owns 16 `vec4f` rows: metadata,
//! then 3 x (rain/snow/hail displacement, origin, planar flow). Stable IDs survive
//! priority edits, insertions, and deletion of other rows.

use crate::field::{Row, add, at, blend, dot, gust, length, local, row, scale, smooth, sub, xyz};
use crate::schema::{REGION, TRAVEL_LIFE, TRAVEL_ROWS, TRAVEL_STRIDE, U24};
use crate::sim::AtmosphereState;
use std::f32::consts::TAU;

pub const COUNT: usize = TRAVEL_ROWS;
const STRIDE: usize = TRAVEL_STRIDE;
const LIFE: u32 = TRAVEL_LIFE;
const DT: f32 = 1.0 / 60.0;

fn accumulate(prev: Row, velocity: Row, age: u32, known: bool) -> Row {
    if age == 0 {
        return [0.0; 4];
    }
    if !known {
        return velocity.map(|v| v * (age as f32 * DT));
    }
    std::array::from_fn(|i| prev[i] + velocity[i] * DT)
}

/// Integrate a cyclic phase in turns `[0, 1)`.
fn turns(previous: f32, rate: f32) -> f32 {
    let x = previous + rate * DT;
    let f = x - libm::floorf(x);
    if f < 0.0 { f + 1.0 } else { f }
}

impl AtmosphereState {
    pub fn update_travel(&mut self, t: u32) {
        if !self.active || (self.p[3][0] as u32 & 18) == 0 {
            if self.travel_len != 0 {
                self.travel.fill([0.0; 4]);
                self.travel_len = 0;
            }
            return;
        }
        let old = self.travel.clone();
        let old_len = (self.travel_len as usize).min(old.len());
        let len = self.n[REGION] as usize;
        let count = len * STRIDE;
        let needed = count.max(TRAVEL_ROWS);
        if self.travel.len() < needed {
            self.travel.resize(needed, [0.0; 4]);
        }
        let p = &self.p;
        let g = at(p, REGION, 0);
        let global_seed = if (p[g][2] as u32 & 1536) != 0 {
            p[g + 2][3]
        } else {
            self.seed() as f32
        };
        let prev_row = |idx: usize, known: bool| -> Row {
            if known && idx < old.len() {
                old[idx]
            } else {
                [0.0; 4]
            }
        };
        for j in 0..len {
            let b = at(p, REGION, j);
            let h = j * STRIDE;
            let region_id = p[b][0];
            let prior = (0..old_len)
                .step_by(STRIDE)
                .find(|&x| old[x][0] == region_id);
            let start = prior.unwrap_or(0);
            let known = prior.is_some();
            let m = p[b][2] as u32;
            let chosen = |mask: u32| if (m & mask) != 0 { b } else { g };
            let center = if j == 0 { xyz(p[0]) } else { xyz(p[b + 1]) };
            let seed = if (m & 1536) != 0 {
                p[b + 2][3]
            } else {
                global_seed
            };
            let wind = add(
                xyz(p[chosen(4) + 4]),
                gust(
                    xyz(p[chosen(512) + 5]),
                    p[chosen(1024) + 5][3],
                    p[chosen(2048) + 6][0],
                    p[chosen(4096) + 4][3],
                    sub(center, self.frame),
                    p[3][2],
                    seed,
                ),
            );
            let q = if p[b + 12][3] > 0.5 { b } else { g };
            let speed = p[q + 11];
            let response = p[q + 12];
            let flow = p[b + 6];
            let tracer = (self.p[3][0] as u32 & 16) != 0 && j != 0;
            let previous = prev_row(start, known);
            let mut meta = [region_id, (t % LIFE) as f32, 0.0, 0.0];
            if tracer {
                let spd = length([flow[1], flow[2], 0.0]);
                let axis = local(xyz(p[b + 7]), p[b + 3]);
                let span = dot(axis.map(f32::abs), xyz(p[b + 2])).max(0.1);
                meta[2] = turns(previous[2], spd * 0.27 / span);
                let ratio = flow[1] / spd.max(0.02);
                meta[3] = if known {
                    blend(previous[3], ratio, 0.125)
                } else {
                    ratio
                };
            }
            self.travel[h] = meta;
            for c in 0..3 {
                let phase = (t % LIFE) + c as u32 * (LIFE / 3);
                let age = phase % LIFE;
                let generation = (t / LIFE + phase / LIFE) & U24;
                let dst = h + 1 + c * 5;
                let src = start + 1 + c * 5;
                for k in 0..3 {
                    self.travel[dst + k] = accumulate(
                        prev_row(src + k, known),
                        row(scale(wind, response[k]), speed[k]),
                        age,
                        known,
                    );
                }
                let origin = if !known || age == 0 {
                    center
                } else {
                    xyz(prev_row(src + 3, known))
                };
                self.travel[dst + 3] = row(origin, generation as f32);
                let mut integral = accumulate(
                    prev_row(src + 4, known),
                    [flow[1], flow[2], 0.0, 0.0],
                    age,
                    known,
                );
                for side in 0..2 {
                    integral[2 + side] = if tracer {
                        let band = 2 * c + side;
                        let u = 0.07 + 0.67 * ((band as f32 + 0.5) / 6.0);
                        let taper = (1.0 - smooth(u)) / (1.0 + p[b + 7][3] * u);
                        let rate = flow[2] * taper / ((flow[3] * u).max(0.02) * TAU);
                        let before = prev_row(src + 4, known)[2 + side];
                        turns(before, rate)
                    } else {
                        0.0
                    };
                }
                self.travel[dst + 4] = integral;
            }
        }
        if count < self.travel.len() {
            self.travel[count..].fill([0.0; 4]);
        }
        self.travel_len = count as u32;
    }
}
