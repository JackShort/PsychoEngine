//! Integrate three overlapping 45-tick precipitation cohorts in the fixed
//! simulation. No renderer state crosses frames. Each region owns 16 rows:
//! metadata, then 3 x (rain/snow/hail displacement, origin, planar flow).
//! Stable IDs survive priority edits, insertions and deletion of other rows.
use super::*;
const CHANNEL: u32 = key("travel");
const STRIDE: usize = 16;
const LIFE: u32 = 45;
pub const COUNT: usize = (CAP + 1) * STRIDE;
const DT: f32 = 1. / 60.;

fn accumulate(prev: Row, velocity: Row, age: u32, known: bool) -> Row {
    if age == 0 {
        return [0.; 4];
    }
    if !known {
        return velocity.map(|v| v * (age as f32 * DT));
    }
    core::array::from_fn(|i| prev[i] + velocity[i] * DT)
}

// Integrate a cyclic phase in turns. The supported radius and velocity
// envelope bounds a single increment even on the smallest authored vortex.
fn turns(previous: f32, rate: f32) -> f32 {
    let x = previous + rate * DT;
    let fraction = x - (x as i32) as f32;
    if fraction < 0. {
        fraction + 1.
    } else {
        fraction
    }
}

impl State {
    pub fn update_travel(&mut self, t: u32) {
        if self.active == 0 || self.p[3][0] as u32 & 18 == 0 {
            if self.travel_len != 0 || self.dirty != 0 {
                psy::publish_bytes(CHANNEL, &[]);
                self.calls += 1;
            }
            self.travel_len = 0;
            return;
        }
        let old = self.travel;
        let p = &self.p;
        let g = at(REGION, 0);
        let len = self.n[REGION] as usize;
        let global_seed = if p[g][2] as u32 & 1536 != 0 {
            p[g + 2][3]
        } else {
            self.seed() as f32
        };
        for j in 0..len {
            let b = at(REGION, j);
            let h = j * STRIDE;
            let id = p[b][0];
            let prior = (0..self.travel_len as usize)
                .step_by(STRIDE)
                .find(|&x| old[x][0] == id);
            let start = prior.unwrap_or(0);
            let known = prior.is_some();
            let m = p[b][2] as u32;
            let chosen = |mask| if m & mask != 0 { b } else { g };
            let center = if j == 0 { xyz(p[0]) } else { xyz(p[b + 1]) };
            let seed = if m & 1536 != 0 {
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
                    center,
                    p[3][2],
                    seed,
                ),
            );
            let q = if p[b + 12][3] > 0.5 { b } else { g };
            let speed = p[q + 11];
            let response = p[q + 12];
            let flow = p[b + 6];
            // Reserve unused lanes of the flow integrals for a continuous
            // cosmetic tracer. Six bands cover differential rotation while
            // the radial coordinate and particle seeds remain continuous.
            let tracer = self.p[3][0] as u32 & 16 != 0 && j != 0;
            let previous = if known { old[start] } else { [0.; 4] };
            let mut meta = [id, (t % LIFE) as f32, 0., 0.];
            if tracer {
                let speed = length([flow[1], flow[2], 0.]);
                let axis = local(xyz(p[b + 7]), p[b + 3]);
                let span = dot(axis.map(f32::abs), xyz(p[b + 2])).max(0.1);
                meta[2] = turns(previous[2], speed * 0.27 / span);
                let ratio = flow[1] / speed.max(0.02);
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
                        old[src + k],
                        row(scale(wind, response[k]), speed[k]),
                        age,
                        known,
                    );
                }
                let origin = if !known || age == 0 {
                    center
                } else {
                    xyz(old[src + 3])
                };
                self.travel[dst + 3] = row(origin, generation as f32);
                let mut integral = accumulate(old[src + 4], [flow[1], flow[2], 0., 0.], age, known);
                for side in 0..2 {
                    integral[2 + side] = if tracer {
                        let band = 2 * c + side;
                        let u = 0.07 + 0.67 * ((band as f32 + 0.5) / 6.);
                        let taper = (1. - smooth(u)) / (1. + p[b + 7][3] * u);
                        let rate =
                            flow[2] * taper / ((flow[3] * u).max(0.02) * core::f32::consts::TAU);
                        let before = if known { old[src + 4][2 + side] } else { 0. };
                        turns(before, rate)
                    } else {
                        0.
                    };
                }
                self.travel[dst + 4] = integral;
            }
        }
        let count = len * STRIDE;
        self.travel_len = count as u32;
        psy::publish(CHANNEL, &self.travel[..count]);
        self.calls += 1;
    }
}
