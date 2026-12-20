//! Listener-relative rendering of positional voices: distance, air, Doppler,
//! a structural head model, obstruction and propagation between rooms.
//! Geometry is evaluated on a fixed 256-sample lattice of the mix clock and
//! every derived value ramps linearly in between, so nothing steps or clicks.
//! Only IEEE arithmetic, square roots and the portable libm behind glam are
//! used. Native and Wasm produce the same samples from the same request.
use super::*;

mod air;
mod diffraction;
mod distance;
mod doppler;
mod head;
mod path;
mod portal;
mod probe;
mod voice;
pub use diffraction::{Diffraction, DiffractionPath};
pub use distance::{Distance, Model};
pub use portal::Portal;
pub use probe::{Acoustic, Material, Obstruction, Occlusion, Probe, Tracer};
pub use voice::Placed;
use portal::MAX_HOPS;
pub(super) use portal::{Rooms, Route};
pub(super) use voice::{Renderer, Scene};

/// Control lattice. A power of two below one simulation tick.
pub(super) const BLOCK: u32 = 256;
pub(super) const OPEN: f32 = 20000.;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Panning {
    /// Head-related delays, shadowing and pinna reflections for headphones.
    #[default]
    Binaural,
    /// Equal-power stereo folding for loudspeakers.
    Pan,
}

/// Per-source settings on a graph, a cue alias or one trigger. A later level
/// replaces only the fields it names.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Emitter {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panning: Option<Panning>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub distance: Option<Distance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub air: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doppler: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occlusion: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb: Option<f32>,
}
impl Emitter {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if self.distance.is_some_and(|d| !d.valid())
            || self.air.is_some_and(|v| !(0.0..=8.).contains(&v))
            || self.doppler.is_some_and(|v| !(0.0..=4.).contains(&v))
            || self.occlusion.is_some_and(|v| !(0.0..=1.).contains(&v))
            || self.reverb.is_some_and(|v| !(0.0..=4.).contains(&v))
        {
            return Err("spatial accepts distance {model,min 0.01–10000,max,rolloff 0–16 (linear 0–1)}, air 0–8, doppler 0–4, occlusion 0–1 and reverb 0–4".into());
        }
        Ok(())
    }
    pub fn over(&self, base: &Self) -> Self {
        Self {
            panning: self.panning.or(base.panning),
            distance: self.distance.or(base.distance),
            air: self.air.or(base.air),
            doppler: self.doppler.or(base.doppler),
            occlusion: self.occlusion.or(base.occlusion),
            reverb: self.reverb.or(base.reverb),
        }
    }
}

fn head_radius() -> f32 {
    0.0875
}
fn speed_of_sound() -> f32 {
    343.
}
fn one() -> f32 {
    1.
}

/// `graphMix.spatial`: the listener's renderer and the defaults of every
/// positional source. Without this block the mixer keeps its stereo panner.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Spatial {
    #[serde(default)]
    pub panning: Panning,
    #[serde(default = "head_radius")]
    pub head_radius: f32,
    #[serde(default = "speed_of_sound")]
    pub speed_of_sound: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<Distance>,
    #[serde(default = "one")]
    pub air: f32,
    #[serde(default = "one")]
    pub doppler: f32,
    #[serde(default)]
    pub occlusion: Occlusion,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub portals: Vec<Portal>,
}
impl Spatial {
    pub(super) fn validate(&self, zones: &[Zone]) -> Result<()> {
        if !(0.05..=0.15).contains(&self.head_radius)
            || !(100.0..=2000.).contains(&self.speed_of_sound)
            || !(0.0..=8.).contains(&self.air)
            || !(0.0..=4.).contains(&self.doppler)
            || self.distance.is_some_and(|d| !d.valid())
        {
            return Err("graphMix.spatial accepts headRadius 0.05–0.15 m, speedOfSound 100–2000 m/s, air 0–8, doppler 0–4 and a valid distance model".into());
        }
        self.occlusion.validate()?;
        Portal::validate(&self.portals, zones)
    }
    /// Resolve one voice against the listener defaults.
    pub(super) fn source(&self, e: &Emitter, range: f32) -> Source {
        Source {
            panning: e.panning.unwrap_or(self.panning),
            distance: e.distance.or(self.distance).unwrap_or(Distance {
                model: Model::Range,
                ..Default::default()
            }),
            range,
            air: e.air.unwrap_or(self.air),
            doppler: e.doppler.unwrap_or(self.doppler),
            occlusion: e.occlusion.unwrap_or(1.),
            reverb: e.reverb.unwrap_or(1.),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Source {
    pub panning: Panning,
    pub distance: Distance,
    pub range: f32,
    pub air: f32,
    pub doppler: f32,
    pub occlusion: f32,
    pub reverb: f32,
}
impl Source {
    /// Conservative playback-rate bounds for a source and listener that never
    /// exceed these speeds. The same bounds clamp the realized ratio, so a
    /// finite voice can reserve its slot before any sample is mixed.
    pub fn rates(&self, c: f32, source: f32, listener: f32) -> [f32; 2] {
        if self.doppler == 0. || (source == 0. && listener == 0.) {
            return [1.; 2];
        }
        let limit = 0.9 * c;
        let s = (source * self.doppler).min(limit);
        let l = (listener * self.doppler).min(limit);
        [((c - l) / (c + s)).max(0.5), ((c + l) / (c - s)).min(2.)]
    }
}

/// The listener at one instant, in world metres.
#[derive(Clone, Copy, Debug)]
pub(super) struct Head {
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub velocity: Vec3,
}
impl Head {
    pub fn up(&self) -> Vec3 {
        self.right.cross(self.forward)
    }
    pub fn lerp(&self, other: &Self, t: f32) -> Self {
        let forward = self
            .forward
            .lerp(other.forward, t)
            .try_normalize()
            .unwrap_or(other.forward);
        let side = self.right.lerp(other.right, t);
        let right = (side - forward * side.dot(forward))
            .try_normalize()
            .unwrap_or(other.right);
        Self {
            eye: self.eye.lerp(other.eye, t),
            forward,
            right,
            velocity: self.velocity.lerp(other.velocity, t),
        }
    }
}

pub(super) fn pow(x: f32, n: f32) -> f32 {
    Vec2::splat(x).powf(n).x
}
/// Angle in 0..π whose cosine is `x`, through the portable atan2.
pub(super) fn arc(x: f32) -> f32 {
    let x = x.clamp(-1., 1.);
    vec2(x, (1. - x * x).sqrt()).to_angle()
}

#[cfg(test)]
mod scene_tests;
#[cfg(test)]
pub(super) mod tests;
