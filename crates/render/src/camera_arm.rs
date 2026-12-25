//! Presentation-only camera obstruction. Input is the interpolated request
//! and the current read-only game, never the previous frame's resolved lens.
mod forecast;
mod geometry;
#[cfg(test)]
mod tests;

use glam::{Mat4, Vec3};
use serde::Serialize;
use world::{
    CameraArm, Lens, Physics, Shape, Terrain,
    physics::{GROUND_ID, PhysicsQuery, QueryFilter},
};

use crate::{Game, JsResult, err, render::Renderer};
use wasm_bindgen::prelude::*;

// Clip planes belong to the presentation. Keep them out of the game's Lens.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    clip: Option<[f64; 2]>,
    #[serde(flatten)]
    lens: Lens,
}

struct Cast<'a> {
    eye: Vec3,
    target: Vec3,
    axis: Vec3,
    length: f32,
    arm: &'a CameraArm,
    planes: [f32; 2],
}
impl<'a> Cast<'a> {
    fn new(lens: &'a Lens) -> Result<Self, String> {
        lens.validate()?;
        let arm = lens.arm.as_deref().ok_or("missing camera.arm")?;
        let eye = Vec3::from_array(lens.eye);
        let target = Vec3::from_array(lens.target);
        let length = eye.distance(target);
        let (near, far) = world::validate_clip_planes(lens.near_meters, lens.far_meters)?;
        Ok(Self {
            eye,
            target,
            axis: (eye - target) / length,
            length,
            arm,
            planes: [near, far],
        })
    }

    fn physical(&self, physics: &Physics, terrain: &Terrain) -> Result<Option<Contact>, String> {
        let query = PhysicsQuery::Sweep {
            shape: Shape::Sphere {
                radius: self.arm.radius,
            },
            translation: self.target.to_array(),
            rotation: [0., 0., 0., 1.],
            displacement: (self.eye - self.target).to_array(),
            filter: QueryFilter {
                limit: 1,
                ignore: self.arm.ignore.clone(),
                ..Default::default()
            },
        };
        Ok(physics
            .query(terrain, &query)?
            .into_iter()
            .next()
            .map(|hit| Contact {
                distance: hit.distance,
                source: if hit.id == GROUND_ID {
                    "terrain"
                } else {
                    "body"
                },
                entity: hit.id,
            }))
    }
}

#[derive(Serialize)]
struct Contact {
    entity: String,
    source: &'static str,
    distance: f32,
}
impl Contact {
    fn record(best: &mut Option<Self>, distance: f32, entity: &str, source: &'static str) {
        if best.as_ref().is_none_or(|v| distance < v.distance) {
            *best = Some(Self {
                entity: entity.into(),
                source,
                distance,
            });
        }
    }
}

// An exact sphere/frustum plane test in a rolled perspective camera. Given
// |x| + r*sqrt(1+s²) <= depth*s, solve for the minimum positive slope s.
fn slope(x: f64, depth: f64, radius: f64) -> f64 {
    let d = depth * depth - radius * radius;
    (x.abs() * depth + radius * (x * x + d).sqrt()) / d
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Framing {
    subjects: usize,
    margin: f32,
    required_fov: Option<f32>,
    fit: bool,
    violations: Vec<usize>,
    clipped: Vec<usize>,
}

fn frame_subjects(
    ray: &Cast,
    lens: &Lens,
    distance: f32,
    aspect: f32,
    residual: f32,
) -> (f32, Framing) {
    let mut framing = Framing {
        subjects: ray.arm.subjects.len(),
        margin: ray.arm.margin,
        required_fov: None,
        fit: true,
        violations: vec![],
        clipped: vec![],
    };
    if ray.arm.subjects.is_empty() {
        return (lens.fov, framing);
    }
    let forward = -ray.axis;
    let up = world::upright(lens.up, forward);
    let basis = Mat4::from_rotation_z(-lens.roll) * Mat4::look_to_rh(Vec3::ZERO, forward, up);
    let usable = 1. - 2. * f64::from(ray.arm.margin);
    let mut required = [0_f32; 8];
    for (i, &[x, y, z, r]) in ray.arm.subjects.iter().enumerate() {
        let local = basis.transform_vector3(Vec3::new(x, y, z) - ray.target);
        let depth = f64::from(distance - local.z);
        let radius = f64::from(r);
        if depth - radius < f64::from(ray.planes[0]) || depth + radius > f64::from(ray.planes[1]) {
            framing.clipped.push(i);
            continue;
        }
        let horizontal = slope(f64::from(local.x), depth, radius) / f64::from(aspect);
        let vertical = slope(f64::from(local.y), depth, radius);
        required[i] = (2. * (horizontal.max(vertical) / usable).atan().to_degrees()) as f32;
    }
    let need = required.iter().copied().fold(0., f32::max);
    if framing.clipped.is_empty() {
        framing.required_fov = Some(need);
    }
    // A downward change in the cap revokes widening permission immediately.
    let cap = ray.arm.max_fov.unwrap_or(lens.fov).max(lens.fov);
    let fov = (lens.fov + residual).max(need).min(cap);
    for (i, &angle) in required.iter().take(framing.subjects).enumerate() {
        if angle > fov + 0.0001 || framing.clipped.contains(&i) {
            framing.violations.push(i);
        }
    }
    framing.fit = framing.violations.is_empty();
    (fov, framing)
}

#[derive(Serialize)]
struct Pose {
    eye: [f32; 3],
    target: [f32; 3],
    roll: f32,
    focus: f32,
    fov: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    up: Option<[f32; 3]>,
    /// The mixer hears from here, so what the shot does with the mix goes along.
    #[serde(skip_serializing_if = "Option::is_none")]
    gains: Option<world::audio::Gains>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Resolution {
    status: &'static str,
    reset: bool,
    requested_length: f32,
    length: f32,
    minimum_limited: bool,
    hit: Option<Contact>,
    #[serde(skip_serializing_if = "Option::is_none")]
    anticipation: Option<forecast::Preview>,
    resolved: Pose,
    framing: Framing,
}

struct Previous {
    time: f64,
    length: f32,
    retracted: bool,
    widened: f32,
}

fn resolve(
    previous: &mut Option<Previous>,
    ray: &Cast,
    lens: &Lens,
    hit: Option<Contact>,
    time: f64,
    cut: bool,
    aspect: f32,
    mut anticipation: Option<forecast::Preview>,
) -> Resolution {
    let prior = previous
        .as_ref()
        .filter(|p| !cut && (0.0..=0.5).contains(&(time - p.time)));
    let decay = prior.map_or(0., |p| {
        (-(time - p.time) / f64::from(ray.arm.return_half_life)).exp2() as f32
    });
    let mut limit = ray.length;
    let mut unresolved = false;
    if let Some(h) = &hit {
        // Preserve the requested minimum by giving up optional padding first.
        // If there is no usable segment, preserve the authored lens and report
        // the blocked pivot. Never place the camera at its own look target.
        if h.distance <= 0.08 {
            unresolved = true;
        } else {
            limit = (h.distance - ray.arm.padding)
                .max(ray.arm.minimum)
                .min(h.distance - 0.001)
                .min(ray.length);
        }
    }
    let release = |limit: f32| {
        let Some(p) = prior.filter(|p| p.retracted && p.length < limit && !unresolved) else {
            return limit;
        };
        // This form preserves an exactly frozen arm when there is no elapsed time.
        let length = p.length + (limit - p.length) * (1. - decay);
        if decay < 1. && limit - length < 0.0001 {
            return limit;
        }
        length
    };
    let mut length = release(limit);
    if let Some(plan) = &mut anticipation {
        if let Some(early) = plan.limit.filter(|&d| !unresolved && d < limit) {
            // Test the actual damped pose. After a hard hit the recovering
            // arm can be shorter than an otherwise well-framed prediction.
            let candidate = release(early);
            if frame_subjects(ray, lens, candidate, aspect, 0.).1.fit {
                length = candidate;
                plan.applied = true;
            } else {
                plan.reason = "framing";
            }
        }
    }
    let residual = prior.map_or(0., |p| p.widened * decay);
    let (fov, framing) = frame_subjects(
        ray,
        lens,
        length,
        aspect,
        if residual < 0.001 { 0. } else { residual },
    );
    let eye = if length == ray.length {
        lens.eye
    } else {
        (ray.target + ray.axis * length).to_array()
    };
    let reset = prior.is_none();
    *previous = Some(Previous {
        time,
        length,
        retracted: length < ray.length,
        widened: fov - lens.fov,
    });
    Resolution {
        status: if unresolved {
            "blockedOrigin"
        } else if !framing.fit {
            "cropped"
        } else if length < ray.length {
            "retracted"
        } else {
            "clear"
        },
        reset,
        requested_length: ray.length,
        length,
        minimum_limited: length < ray.arm.minimum.min(ray.length),
        hit,
        anticipation,
        resolved: Pose {
            eye,
            target: lens.target,
            roll: lens.roll,
            focus: lens.focus,
            fov,
            up: lens.up,
            gains: lens.gains,
        },
        framing,
    }
}

#[wasm_bindgen]
pub struct CameraController {
    scene: String,
    model_generation: u32,
    epoch: u32,
    geometry: Result<geometry::Index, String>,
    previous: Option<Previous>,
    predictor: Option<forecast::Predictor>,
}

#[wasm_bindgen]
impl CameraController {
    #[wasm_bindgen(js_name = foundationLimit)]
    pub fn foundation_limit() -> usize {
        geometry::MAX_BYTES
    }

    #[wasm_bindgen(constructor)]
    pub fn new(game: &Game, renderer: &Renderer, bytes: &[u8]) -> Self {
        let (scene, _, model_generation) = renderer.arm_source();
        Self {
            scene: game.project.scene.scene.clone(),
            model_generation,
            epoch: game.renderer_epoch,
            geometry: geometry::Index::build(&game.project, scene, bytes),
            previous: None,
            predictor: None,
        }
    }

    pub fn solve(
        &mut self,
        game: &Game,
        renderer: &Renderer,
        request: &str,
        seconds: f64,
        cut: bool,
    ) -> JsResult<String> {
        if !seconds.is_finite() || request.len() > 16 * 1024 {
            return Err(err("invalid camera arm time or request exceeds 16 KiB"));
        }
        let (_, [width, height, _, _], generation) = renderer.arm_source();
        if game.project.scene.scene != self.scene || generation != self.model_generation {
            return Err(err("camera scenery changed, rebuild the camera controller"));
        }
        let Request { lens, clip } = world::parse_json(request).map_err(err)?;
        let mut ray = Cast::new(&lens).map_err(err)?;
        if let Some(planes) = crate::lens::planes(clip, None, false, false).map_err(err)? {
            ray.planes = planes;
        }
        let fallback = Physics::default();
        let physics = game
            .run
            .state
            .play
            .as_ref()
            .map_or(&fallback, |host| &host.physics);
        let mut hit = ray
            .physical(physics, game.project.game.terrain())
            .map_err(err)?;
        if let Ok(index) = &mut self.geometry {
            index.shift = Vec3::from_array(game.run.frame_shift());
        }
        let coverage = self
            .geometry
            .as_ref()
            .ok()
            .map(|index| index.cast(&ray, &mut hit));
        let reset = cut || self.epoch != game.renderer_epoch;
        let anticipation = forecast::preview(
            &mut self.predictor,
            &ray,
            seconds,
            reset,
            self.previous.as_ref(),
            self.geometry
                .as_ref()
                .ok()
                .filter(|_| coverage.as_ref().is_some_and(|v| !v.bounds_fallback)),
        );
        let out = resolve(
            &mut self.previous,
            &ray,
            &lens,
            hit,
            seconds,
            reset,
            width as f32 / height as f32,
            anticipation,
        );
        self.epoch = game.renderer_epoch;
        let mut result = serde_json::to_value(out).map_err(err)?;
        result["geometry"] = serde_json::to_value(coverage).map_err(err)?;
        if let Err(reason) = &self.geometry {
            result["geometryError"] = reason.as_str().into();
        }
        Ok(result.to_string())
    }
}
