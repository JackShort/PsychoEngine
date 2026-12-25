//! The lights that a shot brings along, and the lamps of the scene that it dims. The fields mean the
//! same as in offline film. They belong to the picture alone: nothing in the game sees them.
//! What is worked out here is part of the state, so it has the same bits on every platform.
use super::{
    Sequence, Shot, Track,
    aim::{Mounts, Sight},
};
use crate::{Result, illumination::Spot, valid_color, valid_id};
use glam::{DVec3, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Of one shot.
pub const MAX_FIXTURES: usize = 16;
/// Of a picture on the way from one shot to another.
pub const MAX_CUES: usize = 2 * MAX_FIXTURES;
/// The ranges of the tracks with one number.
const RANGES: [(&str, f64, f64); 6] =
    [("lumens", 0., 1e6), ("radius", 0.001, 1e6), ("scattering", 0., 4.), ("inner", 0., 88.9), ("outer", 0.1, 89.), ("dimmer", 0., 1.)];

fn no(v: &bool) -> bool {
    !*v
}

/// A light as a shot describes it. With `source` it dims a lamp of the scene instead.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fixture {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<String>,
    #[serde(default, skip_serializing_if = "no")]
    pub camera_relative: bool,
    #[serde(default, skip_serializing_if = "no")]
    pub local: bool,
    pub tracks: BTreeMap<String, Track>,
}

/// What a light does to one picture. Offline film and running games hand these to the renderer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Cue {
    /// Multiply what a lamp of the scene gives.
    Dim { id: String, source: String, dimmer: f32 },
    Add {
        id: String,
        position: [f32; 3],
        /// `position` is right, up and forward of the camera. The renderer knows best where it ends up.
        #[serde(default, skip_serializing_if = "no")]
        camera_relative: bool,
        linear_rgb: [f32; 3],
        lumens: f32,
        radius: f32,
        scattering: f32,
        spot: Option<Spot>,
        /// The spot points here, whatever its direction says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<[f32; 3]>,
    },
}

impl Cue {
    pub fn id(&self) -> &str {
        match self {
            Self::Dim { id, .. } | Self::Add { id, .. } => id,
        }
    }
    fn valid(&self) -> bool {
        let near = |p: &[f32; 3]| p.iter().all(|v| v.is_finite() && v.abs() <= 1e7);
        valid_id(self.id())
            && match self {
                Self::Dim { source, dimmer, .. } => valid_id(source) && (0.0..=1.).contains(dimmer),
                Self::Add { position, linear_rgb, lumens, radius, scattering, spot, target, .. } => {
                    near(position)
                        && target.as_ref().is_none_or(near)
                        && linear_rgb.iter().all(|v| (0.0..=1.).contains(v))
                        && (0.0..=1e6).contains(lumens)
                        && (0.001..=1e6).contains(radius)
                        && (0.0..=4.).contains(scattering)
                        && spot.as_ref().is_none_or(Spot::valid)
                }
            }
    }
    /// The same light at another time.
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Dim { source: a, .. }, Self::Dim { source: b, .. }) => a == b,
            (
                Self::Add { id: a, camera_relative: held, spot, target, .. },
                Self::Add { id: b, camera_relative: other_held, spot: other_spot, target: other_target, .. },
            ) => a == b && held == other_held && spot.is_some() == other_spot.is_some() && target.is_some() == other_target.is_some(),
            _ => false,
        }
    }
    /// With this share of its effect.
    fn faded(mut self, share: f32) -> Self {
        match &mut self {
            Self::Dim { dimmer, .. } => *dimmer = 1. + (*dimmer - 1.) * share,
            Self::Add { lumens, .. } => *lumens *= share,
        }
        self
    }
    /// On the way here from `old`, which has to match.
    fn after(&self, old: &Self, share: f32) -> Self {
        let mix = |now: &mut f32, old: &f32| *now = old + (*now - old) * share;
        let glide = |now: &mut [f32; 3], old: &[f32; 3]| *now = Vec3::from_array(*old).lerp(Vec3::from_array(*now), share).to_array();
        let mut now = self.clone();
        match (&mut now, old) {
            (Self::Dim { dimmer, .. }, Self::Dim { dimmer: old, .. }) => mix(dimmer, old),
            (Self::Add { position, linear_rgb, lumens, radius, scattering, spot, target, .. }, Self::Add { position: at, linear_rgb: rgb, lumens: power, radius: reach, scattering: haze, spot: cone, target: aim, .. }) => {
                glide(position, at);
                glide(linear_rgb, rgb);
                mix(lumens, power);
                mix(radius, reach);
                mix(scattering, haze);
                if let (Some(now), Some(old)) = (spot, cone) {
                    mix(&mut now.inner, &old.inner);
                    mix(&mut now.outer, &old.outer);
                }
                if let (Some(now), Some(old)) = (target, aim) {
                    glide(now, old);
                }
            }
            _ => {}
        }
        now
    }
    /// With its place and its direction in the world. `place` takes metres right, up and forward of
    /// the camera there. `None` if a spot stands where it points.
    pub fn placed(mut self, place: impl Fn(Vec3) -> Vec3) -> Option<Self> {
        if let Self::Add { position, camera_relative, spot, target, .. } = &mut self {
            if std::mem::take(camera_relative) {
                *position = place(Vec3::from_array(*position)).to_array();
            }
            if let (Some(spot), Some(at)) = (spot, target.take()) {
                let way = Vec3::from_array(at) - Vec3::from_array(*position);
                spot.direction = way.try_normalize().filter(|_| way.length() >= 0.001)?.to_array();
            }
        }
        Some(self)
    }
    /// The places in it that move with the origin of the world.
    pub fn places(&mut self) -> impl Iterator<Item = &mut [f32; 3]> {
        let (at, aim) = match self {
            Self::Dim { .. } => (None, None),
            Self::Add { position, camera_relative, target, .. } => ((!*camera_relative).then_some(position), target.as_mut()),
        };
        at.into_iter().chain(aim)
    }
}
pub(crate) fn validate(cues: &[Cue]) -> Result<()> {
    if cues.len() <= MAX_CUES && cues.iter().all(Cue::valid) { Ok(()) } else { Err("invalid lights of a camera".into()) }
}
/// The lights on the way from one picture to another. One that only one of them has comes or goes.
pub(crate) fn blend(now: &[Cue], old: &[Cue], share: f32) -> Vec<Cue> {
    let twin = |cue: &Cue, all: &[Cue]| all.iter().position(|other| cue.matches(other));
    let came = now.iter().map(|cue| twin(cue, old).map_or_else(|| cue.clone().faded(share), |i| cue.after(&old[i], share)));
    let gone = old.iter().filter(|cue| twin(cue, now).is_none()).map(|cue| cue.clone().faded(1. - share));
    came.chain(gone).take(MAX_CUES).collect()
}

impl Fixture {
    pub fn binds(&self) -> impl Iterator<Item = &String> {
        self.follow.iter().chain(&self.look_at)
    }
    fn spot(&self) -> bool {
        self.look_at.is_some() || self.tracks.contains_key("target")
    }
    fn validate(&self, range: [u32; 2]) -> Result<()> {
        let has = |key: &str| self.tracks.contains_key(key);
        let wrong = if let Some(source) = &self.source {
            let bare = self.color.is_none() && self.follow.is_none() && self.look_at.is_none() && !self.camera_relative && !self.local;
            if !valid_id(source) {
                "source takes the id of an entity with a Light"
            } else if !bare || self.tracks.len() != 1 || !has("dimmer") {
                "with source it takes a track for dimmer and nothing else"
            } else {
                ""
            }
        } else if self.camera_relative && self.follow.is_some() {
            "cameraRelative and follow would both place it"
        } else if self.local && self.follow.is_none() {
            "local needs follow"
        } else if !has("lumens") {
            "it needs a track for lumens"
        } else if !has("position") && self.follow.is_none() {
            "it needs a track for position, or follow"
        } else if self.color.as_ref().is_some_and(|c| !valid_color(c)) {
            "color is #rrggbb"
        } else if self.color.is_some() && has("linearRgb") {
            "color and linearRgb would both color it"
        } else if !self.spot() && (has("inner") || has("outer")) {
            "inner and outer need lookAt or a track for target"
        } else {
            ""
        };
        if !wrong.is_empty() {
            return Err(wrong.into());
        }
        for (key, track) in &self.tracks {
            let size = match key.as_str() {
                "position" | "target" | "linearRgb" => 3,
                "dimmer" if self.source.is_some() => 1,
                "lumens" | "radius" | "scattering" | "inner" | "outer" => 1,
                _ => return Err(format!("unknown track {key}")),
            };
            track.validate(range, size, false).map_err(|e| format!("track {key}: {e}"))?;
        }
        Ok(())
    }
    fn number(&self, key: &str, t: f64, default: f64) -> f64 {
        self.tracks.get(key).map_or(default, |track| track.value(t).x)
    }
    fn vector(&self, key: &str, t: f64, default: DVec3) -> DVec3 {
        self.tracks.get(key).map_or(default, |track| track.value(t).truncate())
    }
    fn cone(&self, t: f64) -> [f64; 2] {
        [self.number("inner", t, 15.), self.number("outer", t, 30.)]
    }
    /// What is out of range at a frame. The game itself takes the nearest value that is allowed.
    pub(crate) fn check(&self, t: f64) -> Result<()> {
        for (key, lo, hi) in RANGES {
            let v = self.number(key, t, lo);
            if !(lo..=hi).contains(&v) {
                return Err(format!("{key} is {v} and has to be {lo} to {hi}"));
            }
        }
        let rgb = self.vector("linearRgb", t, DVec3::ONE);
        if rgb.min_element() < 0. || rgb.max_element() > 1. {
            return Err("linearRgb takes three values from 0 to 1".into());
        }
        let [inner, outer] = self.cone(t);
        if self.spot() && outer - inner < 0.09999 {
            return Err("outer has to be at least 0.1 degrees more than inner".into());
        }
        Ok(())
    }
    /// The light at a frame. `None` if a thing that it follows or looks at isn't there.
    fn cue(&self, id: &str, t: f64, (seq, mounts, see): (&Sequence, &Mounts, &Sight)) -> Option<Cue> {
        let id = id.to_string();
        let number = |key: &str, default: f64| {
            let (_, lo, hi) = RANGES.iter().find(|r| r.0 == key).copied().unwrap_or(("", 0., 1e6));
            self.number(key, t, default).clamp(lo, hi) as f32
        };
        if let Some(source) = &self.source {
            return Some(Cue::Dim { id, source: source.clone(), dimmer: number("dimmer", 1.) });
        }
        let shift = see.shift.as_dvec3();
        let offset = self.vector("position", t, DVec3::ZERO);
        let position = match &self.follow {
            Some(name) => {
                let spot = seq.spot(mounts, name, see)?;
                spot.at + if self.local { spot.turn * offset } else { offset }
            }
            None if self.camera_relative => offset,
            None => offset + shift,
        };
        let target = match &self.look_at {
            Some(name) => Some(seq.spot(mounts, name, see)?.at + self.vector("target", t, DVec3::ZERO)),
            None => self.tracks.get("target").map(|track| track.value(t).truncate() + shift),
        };
        let [inner, outer] = self.cone(t);
        let inner = inner.clamp(0., 88.9);
        let color = Vec3::from_array(crate::arcade::hex_to_linear(self.color.as_deref().unwrap_or("#ffffff"))).as_dvec3();
        Some(Cue::Add {
            id,
            position: position.as_vec3().to_array(),
            camera_relative: self.camera_relative,
            linear_rgb: self.vector("linearRgb", t, color).clamp(DVec3::ZERO, DVec3::ONE).as_vec3().to_array(),
            lumens: number("lumens", 0.),
            radius: number("radius", 8.),
            scattering: number("scattering", 0.),
            spot: target.map(|_| Spot { direction: [0., 0., -1.], inner: inner as f32, outer: outer.clamp(inner + 0.1, 89.) as f32 }),
            target: target.map(|at| at.as_vec3().to_array()),
        })
    }
}

impl Shot {
    /// The lights of a frame.
    pub(super) fn lit(&self, t: f64, scene: (&Sequence, &Mounts, &Sight)) -> impl Iterator<Item = Cue> {
        self.lights.iter().filter_map(move |(id, light)| light.cue(id, t, scene)).filter(Cue::valid)
    }
    pub(super) fn check_lights(&self) -> Result<()> {
        if self.lights.len() > MAX_FIXTURES {
            return Err(format!("{} lights, at most {MAX_FIXTURES} are allowed in a shot", self.lights.len()));
        }
        let mut dimmed = BTreeSet::new();
        for (id, light) in &self.lights {
            if !valid_id(id) {
                return Err(format!("invalid name of a light {id:?}"));
            }
            light.validate(self.range).map_err(|e| format!("light {id}: {e}"))?;
            if light.source.as_ref().is_some_and(|source| !dimmed.insert(source)) {
                return Err(format!("light {id}: another one dims the same source"));
            }
        }
        Ok(())
    }
}
