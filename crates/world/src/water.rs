//! Bounded free surfaces shared by physics, gameplay queries and WebGPU.
//! Position and dimensions are metres, flow is metres per second, angles
//! are radians. Horizontal coordinates use XZ and Y points up.
use crate::{Physics, Result, Terrain, valid_id};
use glam::{Quat, Vec2, Vec3, Vec3Swizzles, vec2, vec3};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, f32::consts::TAU};

mod gpu;
mod query;
mod surface;
pub use gpu::{GPU_BYTES, GPU_WORDS, WGSL, pack};
pub(crate) use query::Queries;
pub use query::validate_point;
pub use surface::{Field, Kind, Sample, Surface};

pub const MAX_TILES: usize = 24;
pub const MAX_WAVES: usize = 32;
pub const MAX_DRY: usize = 12;
pub const MAX_WAKES: usize = 16;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Config {
    pub bodies: Vec<Body>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dry: Vec<Deck>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Body {
    pub id: String,
    #[serde(default)]
    pub flow: [f32; 2],
    #[serde(default = "one")]
    pub density: f32,
    #[serde(default = "drag")]
    pub drag: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waves: Vec<Wave>,
    #[serde(flatten)]
    pub shape: Shape,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
pub enum Shape {
    Ocean {
        #[serde(default)]
        height: Option<f32>,
    },
    Lake {
        #[serde(default)]
        height: Option<f32>,
        center: [f32; 2],
        radius: [f32; 2],
        #[serde(default)]
        yaw: f32,
    },
    River {
        points: Vec<[f32; 3]>,
        width: f32,
        #[serde(default = "one")]
        speed: f32,
    },
    Waterfall {
        edge: [[f32; 2]; 2],
        top: f32,
        bottom: f32,
        #[serde(default = "thickness")]
        thickness: f32,
        #[serde(default = "drop_speed")]
        speed: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Wave {
    pub amplitude: f32,
    pub direction: [f32; 2],
    pub wavelength: f32,
    /// Deep-water phase speed is used when absent.
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub phase: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Deck {
    pub center: [f32; 3],
    /// Full extents. A water sheet is clipped wherever it crosses the box.
    pub size: [f32; 3],
    #[serde(default)]
    pub yaw: f32,
    /// Use body-local coordinates for decks moving with a vessel.
    #[serde(default)]
    pub follow: Option<String>,
}

fn one() -> f32 {
    1.
}
fn drag() -> f32 {
    2.5
}
fn thickness() -> f32 {
    0.25
}
fn drop_speed() -> f32 {
    4.
}
fn xy(v: [f32; 2]) -> bool {
    v.into_iter().all(|v| v.abs() <= 10000.)
}
fn altitude(v: f32) -> bool {
    v.abs() <= 10000.
}
fn size(v: f32) -> bool {
    (0.01..=10000.).contains(&v)
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        if self.bodies.is_empty() || self.bodies.len() > MAX_TILES || self.dry.len() > MAX_DRY {
            return Err("hydrology requires 1–24 water bodies and up to 12 dry boxes".into());
        }
        let mut names = BTreeSet::new();
        let mut tiles = 0;
        let mut waves = 0;
        for b in &self.bodies {
            let id = &b.id;
            if !valid_id(id)
                || !names.insert(id)
                || !b.flow.iter().all(|v| v.abs() <= 100.)
                || !(0.01..=10.).contains(&b.density)
                || !(0.0..=100.).contains(&b.drag)
            {
                return Err(format!(
                    "water {id}: expected unique ID, flow within ±100 m/s, density 0.01–10 and drag 0–100"
                ));
            }
            let valid = match &b.shape {
                Shape::Ocean { height } => height.is_none_or(altitude),
                Shape::Lake {
                    height,
                    center,
                    radius,
                    yaw,
                } => {
                    height.is_none_or(altitude)
                        && xy(*center)
                        && radius.iter().copied().all(size)
                        && yaw.abs() <= 100.
                }
                Shape::River {
                    points,
                    width,
                    speed,
                } => {
                    if !(2..=MAX_TILES + 1).contains(&points.len()) {
                        return Err(format!("water {id}: expected 2–25 river points"));
                    }
                    tiles += points.len() - 2;
                    size(*width)
                        && speed.abs() <= 100.
                        && points.iter().all(|p| p.iter().copied().all(altitude))
                        && points.windows(2).all(|p| {
                            let d = Vec3::from(p[1]) - Vec3::from(p[0]);
                            let length = d.xz().length();
                            length >= 0.01 && d.y.abs() <= length * 4.
                        })
                }
                Shape::Waterfall {
                    edge,
                    top,
                    bottom,
                    thickness,
                    speed,
                } => {
                    edge.iter().copied().all(xy)
                        && (Vec2::from(edge[1]) - Vec2::from(edge[0])).length() >= 0.01
                        && altitude(*top)
                        && altitude(*bottom)
                        && top - bottom >= 0.01
                        && (0.01..=10.).contains(thickness)
                        && (0.0..=100.).contains(speed)
                        && b.waves.is_empty()
                }
            };
            if !valid {
                return Err(format!(
                    "water {id}: invalid finite geometry or flow. Use distinct horizontal points and waterfall top above bottom"
                ));
            }
            tiles += 1;
            waves += b.waves.len();
            if tiles > MAX_TILES || waves > MAX_WAVES || b.waves.len() > 4 {
                return Err("hydrology supports 24 patches including river segments and 32 waves with at most 4 per body".into());
            }
            let mut steepness = 0.;
            for w in &b.waves {
                if !(0.0..=10.).contains(&w.amplitude)
                    || !(0.1..=10000.).contains(&w.wavelength)
                    || !xy(w.direction)
                    || Vec2::from(w.direction).length() < 0.0001
                    || !w.speed.is_none_or(|s| s.abs() <= 100.)
                    || w.phase.abs() > 1000.
                {
                    return Err(format!(
                        "water {id}: invalid wave amplitude, direction, wavelength, phase or speed"
                    ));
                }
                steepness += w.amplitude * TAU / w.wavelength;
            }
            if steepness > 1.0 {
                return Err(format!("water {id}: combined wave steepness exceeds one"));
            }
        }
        for (i, d) in self.dry.iter().enumerate() {
            if !d.center.iter().copied().all(altitude)
                || !d.size.iter().copied().all(size)
                || !d.yaw.is_finite()
                || d.yaw.abs() > 100.
                || d.follow.as_ref().is_some_and(|k| !valid_id(k))
            {
                return Err(format!(
                    "hydrology.dry[{i}]: expected finite center, positive size, yaw and an optional body ID"
                ));
            }
        }
        Ok(())
    }
    pub fn validate_owners(&self, p: &crate::Project) -> Result<()> {
        for d in &self.dry {
            if let Some(id) = &d.follow
                && !p.by_id(id).is_some_and(|e| e.components.body.is_some())
            {
                return Err(format!("hydrology deck requires Body {id}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
