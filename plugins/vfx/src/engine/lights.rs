//! Native point lights are a bounded publication of the fixed-tick state.
//! Store the chosen rank on each particle (`Particle.light_status`) so restore
//! recovers exact previous accepted IDs and flux before integrating the next tick.
use super::*;
use plan::{LAMP_CAPACITY, NativeLight};

// Zero means no native record; 1..=LAMP_CAPACITY are publication ranks.
const OVERFLOW: u32 = LAMP_CAPACITY as u32 + 1;
const POLICY: u32 = LAMP_CAPACITY as u32 + 2;
const DARK: u32 = LAMP_CAPACITY as u32 + 3;
const OUTSIDE: u32 = LAMP_CAPACITY as u32 + 4;

#[derive(Default)]
pub struct LightStats {
    pub submitted: u32,
    pub capacity: u32,
    pub policy: u32,
    pub dark: u32,
    pub outside: u32,
}

#[inline(always)]
fn projected(e: &Emitter, v: &Instance, a: &Particle, tick: u32) -> (Vec3, Vec3) {
    let scale = v.factor((e.flags >> 8) & 255);
    let (now, prev) = if scale == 1. {
        (a.body.position, a.body.previous)
    } else {
        output::projected(v, a, tick, scale)
    };
    (now, if v.paused != 0 { now } else { prev })
}

#[inline(always)]
fn inside([x, y, z]: Vec3) -> bool {
    (x.abs() <= 10000.) & (y.abs() <= 10000.) & (z.abs() <= 10000.)
}

// Sort by descending priority then ascending stable ID. Slot is payload.
type Key = (u32, u32, usize);
#[inline(never)]
fn insert(top: &mut [Key; LAMP_CAPACITY], len: &mut usize, key: Key) {
    let mut k = (*len).min(LAMP_CAPACITY - 1);
    if *len < LAMP_CAPACITY {
        *len += 1;
    }
    while k != 0 && key < top[k - 1] {
        k -= 1
    }
    top.copy_within(k..(*len - 1), k + 1);
    top[k] = key;
}

impl State {
    pub(super) fn select_lights(&mut self, plan: &Plan) {
        // Keep the best LAMP_CAPACITY sort keys without sorting the full pool.
        let mut top = [(u32::MAX, u32::MAX, usize::MAX); LAMP_CAPACITY];
        let mut top_len = 0usize;
        for (ei, e) in emitters(plan).iter().enumerate() {
            if e.flags & plan::NATIVE_LIGHT == 0 {
                continue;
            }
            let spec = plan.lights[ei];
            for j in 0..self.emitters[ei].live {
                let ix = slot(e, self.heads[ei], j);
                let a = &mut self.particles[ix];
                let v = &self.instances[index(a.handle)];
                let status = if v.quality.reduced() || v.quality.fallback(e) {
                    POLICY
                } else if spec.lumens * a.tint[3] <= 0.
                    || (a.tint[0] <= 0.) & (a.tint[1] <= 0.) & (a.tint[2] <= 0.)
                {
                    DARK
                } else {
                    let (now, prev) = projected(e, v, a, self.tick);
                    if inside(now) & inside(prev) {
                        let key = (!spec.priority, a.id, ix);
                        if top_len < LAMP_CAPACITY || key < top[LAMP_CAPACITY - 1] {
                            insert(&mut top, &mut top_len, key);
                        }
                        // Winners get their final rank only after all emitters.
                        OVERFLOW
                    } else {
                        OUTSIDE
                    }
                };
                a.light_status = status;
            }
        }
        for (rank, (_, _, ix)) in top[..top_len].iter().copied().enumerate() {
            if ix == usize::MAX {
                break;
            }
            self.particles[ix].light_status = (rank + 1) as u32;
        }
    }

    /// A rank is only a stream location. Interpolation matches the stable ID.
    /// The fourth callback argument indexes the exact packed pose endpoints.
    #[inline(never)]
    pub fn lamps(
        &self,
        plan: &Plan,
        mut selected: impl FnMut(usize, &Particle, NativeLight, usize),
    ) -> LightStats {
        let mut s = LightStats::default();
        if !plan.has_lights() {
            return s;
        }
        let mut start = 0usize;
        for (ei, e) in emitters(plan).iter().enumerate() {
            let base = start;
            start += self.emitters[ei].live as usize;
            if e.flags & plan::NATIVE_LIGHT == 0 {
                continue;
            }
            for j in 0..self.emitters[ei].live {
                let a = &self.particles[slot(e, self.heads[ei], j)];
                match a.light_status {
                    OVERFLOW => s.capacity += 1,
                    POLICY => s.policy += 1,
                    DARK => s.dark += 1,
                    OUTSIDE => s.outside += 1,
                    rank if (1..=LAMP_CAPACITY as u32).contains(&rank) => {
                        selected(rank as usize - 1, a, plan.lights[ei], base + j as usize);
                        s.submitted += 1;
                    }
                    _ => {}
                }
            }
        }
        s
    }
}
