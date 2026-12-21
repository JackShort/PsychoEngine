//! Reconstructible particle emission. Only counts cross the simulation boundary.
//! GPU state is cosmetic. No device, mutable RNG, or previous frame is required.
use crate::{Emitter, Project, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const MAX_EMITTERS: usize = 128;
pub const MAX_CAPACITY: u32 = 32768;
pub const MAX_SOURCE: u32 = 8192;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub capacity: u32,
    pub lifetime: f32,
    pub start: f32,
    pub seed: u32,
    pub velocity: [f32; 3],
    pub spread: [f32; 3],
    pub volume: [f32; 3],
    pub acceleration: [f32; 3],
    pub drag: f32,
    pub wind: f32,
    pub rain: f32,
    pub radius: [f32; 2],
    pub opacity: f32,
    pub spin: f32,
    pub aspect: f32,
    pub collision: Option<Collision>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Collision {
    pub floor: Option<f32>,
    pub restitution: f32,
    pub extinguish_in_water: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            capacity: 256,
            lifetime: 3.,
            start: 0.,
            seed: 1,
            velocity: [0., 2., 0.],
            spread: [0.6, 0.5, 0.6],
            volume: [0.; 3],
            acceleration: [0.; 3],
            drag: 0.,
            wind: 0.5,
            rain: 0.,
            radius: [0.04, 0.01],
            opacity: 0.9,
            spin: 0.3,
            aspect: 1.,
            collision: None,
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        self.validate_with_max(MAX_SOURCE)
    }
    pub fn validate_with_max(&self, max_source: u32) -> Result<()> {
        let range = |v: f32, a: f32, b: f32| (a..=b).contains(&v);
        let vec = |v: [f32; 3], a: f32, b: f32| v.into_iter().all(|n| range(n, a, b));
        if !(1..=max_source).contains(&self.capacity)
            || !range(self.lifetime, 0.01, 30.)
            || !range(self.start, 0., 86400.)
        {
            return Err(format!(
                "capacity must be 1..{max_source} (got {}), lifetime 0.01..30 s and start 0..86400 s",
                self.capacity
            ));
        }
        if !vec(self.velocity, -100., 100.)
            || !vec(self.spread, 0., 100.)
            || !vec(self.volume, 0., 200.)
            || !vec(self.acceleration, -100., 100.)
            || !range(self.drag, 0., 20.)
            || !range(self.wind, -10., 10.)
            || !range(self.rain, 0., 1.)
        {
            return Err("Check emitter volume, force or environmental response".into());
        }
        if !self.radius.iter().all(|n| range(*n, 0., 12.))
            || self.radius == [0., 0.]
            || !range(self.opacity, 0., 1.)
            || !range(self.spin, -100., 100.)
            || !range(self.aspect, 0.02, 4.)
        {
            return Err("Check start/end radius, opacity, spin or aspect".into());
        }
        if let Some(c) = &self.collision {
            if !range(c.restitution, 0., 1.)
                || c.floor.is_some_and(|y| !range(y, -2000., 2000.))
                || c.floor.is_none() && !c.extinguish_in_water
            {
                return Err(
                    "Specify a floor height or extinguishInWater, and restitution 0..1".into(),
                );
            }
            if c.floor.is_some() && self.acceleration[1] > -0.001 {
                return Err(
                    "Floor collisions require downward acceleration of at least 0.001 m/s²".into(),
                );
            }
        }
        Ok(())
    }
    /// The age of a particle is strictly less than lifetime, including at
    /// exact emission boundaries. A repeated, evenly thinned set of birth
    /// indices limits live slots without ad hoc frame-dependent eviction.
    pub fn window(&self, rate: f32, seconds: f64) -> Window {
        let age = seconds - f64::from(self.start);
        let rate = f64::from(rate);
        let period = (rate * f64::from(self.lifetime)).ceil().max(1.) as u32;
        let slots = self.capacity.min(period);
        let ticks = |s: f64| {
            if s < 0. || rate <= 0. {
                0
            } else {
                (s * rate).floor() as u32 + 1
            }
        };
        let admitted = |n: u32| n / period * slots + ((n % period) * slots).div_ceil(period);
        let births = ticks(age);
        let expired = ticks(age - f64::from(self.lifetime));
        let first = admitted(expired);
        let end = admitted(births);
        Window {
            period,
            slots,
            first,
            active: end - first,
            requested: births - expired,
            births,
            admitted: end,
            dropped: births - end,
            phase: (age.max(0.) * rate).fract() as f32,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Default, PartialEq)]
pub struct Window {
    pub period: u32,
    pub slots: u32,
    pub first: u32,
    pub active: u32,
    pub requested: u32,
    pub births: u32,
    pub admitted: u32,
    pub dropped: u32,
    pub phase: f32,
}
impl Window {
    pub fn report(&self, id: &str, source: &Emitter, c: &Config) -> Value {
        json!({"id":id,"kind":source.kind,"rate":source.rate,"capacity":c.capacity,"lifetime":c.lifetime,
   "originHalfExtents":c.volume,"velocitySpread":c.spread,"peakDemand":if source.rate==0.{0}else{self.period},
   "active":self.active,"liveDemand":self.requested,"liveDeficit":self.requested-self.active,
   "births":self.births,"admitted":self.admitted,"drops":self.dropped,
   "firstOrdinal":self.first,"collision":c.collision,"wind":c.wind,"rain":c.rain,"seed":c.seed})
    }
}
pub fn inspect(p: &Project, seconds: f64) -> Result<Value> {
    if !(0.0..=86400.).contains(&seconds) {
        return Err("seconds must be within 0..86400".into());
    }
    let mut capacity = 0;
    let mut active = 0;
    let mut dropped = 0u64;
    let mut sources = vec![];
    for e in &p.scene.entities {
        if let Some(src) = &e.components.emitter
            && let Some(c) = &src.simulation
        {
            c.validate()?;
            let w = c.window(src.rate, seconds);
            capacity += c.capacity;
            active += w.active;
            dropped += u64::from(w.dropped);
            sources.push(w.report(&e.id, src, c));
        }
    }
    Ok(
        json!({"seconds":seconds,"source":"modeled","policy":"evenly spaced admission per lifetime window",
 "scope":"Configured GPU emitters before visibility, weather and collisions. Drops are cumulative from each start.",
 "capacity":capacity,"active":active,"drops":dropped,"sources":sources,
 "observation":{"gpuMs":null,"drawn":null,"reason":"Headless. Inspect the live renderer for GPU counters."}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_is_bounded_and_reversible() {
        for rate in [0., 0.3, 1., 6.78, 43., 100., 499.99, 500.] {
            for capacity in [1, 7, 43, 64, 213, 8192] {
                for lifetime in [0.01, 0.3, 1., 3., 30.] {
                    let c = Config {
                        lifetime,
                        capacity,
                        start: 0.625,
                        ..Default::default()
                    };
                    for t in [0., 0.625, 0.7, 1., 3.625, 5., 100., 1800., 86400.] {
                        let w = c.window(rate, t);
                        assert!(
                            w.active <= capacity && w.active <= w.requested,
                            "{c:?} {w:?} {t}"
                        );
                        assert_eq!(w.dropped + w.admitted, w.births);
                        let ord =
                            |n: u32| n / w.slots * w.period + (n % w.slots) * w.period / w.slots;
                        if w.active > 0 {
                            assert!(ord(w.first) >= w.births - w.requested);
                            assert!(ord(w.admitted - 1) < w.births);
                        }
                        if w.first > 0 {
                            assert!(ord(w.first - 1) < w.births - w.requested)
                        }
                        assert!(ord(w.admitted) >= w.births);
                    }
                }
            }
        }
    }
    #[test]
    fn exact_boundary_and_budget() {
        let c = Config {
            lifetime: 2.,
            capacity: 64,
            ..Default::default()
        };
        let w = c.window(100., 4.);
        assert_eq!(
            (w.active, w.requested, w.births, w.admitted, w.dropped),
            (64, 200, 401, 129, 272)
        );
        assert!(
            Config {
                capacity: 0,
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        let c = Config {
            collision: Some(Collision {
                floor: Some(0.),
                ..Default::default()
            }),
            ..c
        };
        assert!(c.validate().is_err());
        assert!(
            Config {
                acceleration: [0., -9.8, 0.],
                ..c
            }
            .validate()
            .is_ok()
        );
    }
}
