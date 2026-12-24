//! Shot-local light cues. Gameplay lamps and their authored shadow policy
//! survive. Extra fixtures are resolved on the same shutter clock as the lens.
use super::*;
use clock::{Camera, bounded};
use glam::DVec3;
use std::collections::{BTreeMap, BTreeSet};
use timeline::{Shot, Track};

/// Matches `render::lighting::clusters::MAX_LAMPS` (`1024`), the renderer's
/// active local light capacity. A game may place more, of which it then shows
/// all but eight, the rows left for a film.
pub(super) const MAX_LOCAL_LIGHTS: usize = 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Fixture {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    follow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    look_at: Option<String>,
    #[serde(default)]
    camera_relative: bool,
    #[serde(default)]
    local: bool,
    tracks: BTreeMap<String, Track>,
}
impl Fixture {
    pub fn binds(&self) -> impl Iterator<Item = &String> {
        self.follow.iter().chain(self.look_at.iter())
    }
    fn spot(&self) -> bool {
        self.look_at.is_some() || self.tracks.contains_key("target")
    }
    fn validate(&self, range: [u32; 2], p: &Project) -> Result<()> {
        if let Some(source) = &self.source {
            ensure!(
                p.by_id(source)
                    .is_some_and(|e| e.components.light.is_some()),
                "unknown Light source {source}"
            );
            ensure!(
                self.tracks.len() == 1
                    && self.tracks.contains_key("dimmer")
                    && self.color.is_none()
                    && self.follow.is_none()
                    && self.look_at.is_none()
                    && !self.camera_relative
                    && !self.local,
                "an existing Light source accepts only a dimmer track"
            );
            return self.tracks["dimmer"].validate(range, 1);
        }
        ensure!(
            !self.camera_relative || self.follow.is_none(),
            "cameraRelative and follow both control the fixture position"
        );
        ensure!(
            !self.local || self.follow.is_some(),
            "local offsets need a follow binding"
        );
        ensure!(self.tracks.contains_key("lumens"), "missing lumens");
        ensure!(
            self.follow.is_some() || self.tracks.contains_key("position"),
            "supply a position or follow binding"
        );
        if let Some(color) = &self.color {
            ensure!(
                world::valid_color(color),
                "expected a #rrggbb fixture color"
            );
            ensure!(
                !self.tracks.contains_key("linearRgb"),
                "color conflicts with linearRgb"
            );
        }
        for (name, track) in &self.tracks {
            let dimension = match name.as_str() {
                "position" | "target" | "linearRgb" => 3,
                "radius" | "lumens" | "scattering" => 1,
                "inner" | "outer" if self.spot() => 1,
                "inner" | "outer" => bail!("spot angles require target or lookAt"),
                _ => bail!("unknown fixture track {name}"),
            };
            track
                .validate(range, dimension)
                .with_context(|| name.clone())?;
        }
        Ok(())
    }
    fn number(&self, name: &str, frame: f64, default: f64, min: f64, max: f64) -> Result<f64> {
        bounded(
            name,
            self.tracks.get(name).map_or(default, |t| t.value(frame).x),
            min,
            max,
        )
    }
    fn vector(&self, name: &str, frame: f64, fallback: DVec3) -> DVec3 {
        self.tracks
            .get(name)
            .map_or(fallback, |t| t.value(frame).truncate())
    }
    fn sample(
        &self,
        id: &str,
        d: &Director<'_>,
        shot: &Shot,
        c: &Camera,
        frame: f64,
    ) -> Result<Value> {
        if let Some(source) = &self.source {
            // A streamed world holds its lamps wherever they are. One in a cell
            // that is not live is dark anyway.
            let scene = if world::levels::stream::enabled(d.p) { d.p } else { d.take.levels.scene(c.tick).project(d.p) };
            ensure!(
                scene
                    .by_id(source)
                    .is_some_and(|e| e.components.light.is_some()),
                "source {source} unavailable at tick {}",
                c.tick
            );
            let dimmer = self.number("dimmer", frame, 1., 0., 1.)?;
            return Ok(json!({"mode":"dim","id":id,"source":source,"dimmer":dimmer}));
        }
        let offset = self.vector("position", frame, DVec3::ZERO);
        let anchor = |name: &str| d.take.anchor(name, c.raw, shot, frame);
        let position = if let Some(id) = &self.follow {
            let a = anchor(id)?;
            a.at + if self.local { a.q * offset } else { offset }
        } else if self.camera_relative {
            // Camera-relative offsets are right, up, forward in metres. Use
            // the resolved central lens so the source never jitters per ray.
            let forward = (c.target - c.eye).normalize();
            let (right, up) = c.axes();
            c.eye + right * offset.x + up * offset.y + forward * offset.z
        } else {
            offset + d.moved(shot, c.tick)
        };
        ensure!(position.is_finite(), "invalid position");
        let color = art::linear(art::to_rgb(self.color.as_deref().unwrap_or("#ffffff")));
        let rgb = self.vector("linearRgb", frame, color.as_dvec3());
        ensure!(
            rgb.is_finite() && rgb.min_element() >= 0. && rgb.max_element() <= 1.,
            "linearRgb must be in 0–1"
        );
        let spot = if self.spot() {
            let mut target = self.vector("target", frame, DVec3::ZERO);
            if let Some(name) = &self.look_at {
                target += anchor(name)?.at;
            } else {
                target += d.moved(shot, c.tick);
            }
            ensure!(
                target.is_finite() && target.distance(position) >= 0.001,
                "a spotlight target must be finite and at least 1 mm from its origin"
            );
            let spot = world::illumination::Spot {
                direction: (target - position).normalize().as_vec3().to_array(),
                inner: self.number("inner", frame, 15., 0., 88.9)? as f32,
                outer: self.number("outer", frame, 30., 0.1, 89.)? as f32,
            };
            ensure!(
                spot.valid(),
                "spot requires 0 ≤ inner < outer ≤ 89 degrees and at least 0.1 degree of falloff"
            );
            Some(spot)
        } else {
            None
        };
        Ok(
            json!({"mode":"add","id":id,"position":position.to_array(),"linearRgb":rgb.to_array(),
            "lumens":self.number("lumens",frame,0.,0.,f64::MAX)?,
            "radius":self.number("radius",frame,8.,0.001,f64::MAX)?,
            "scattering":self.number("scattering",frame,0.,0.,f64::MAX)?,"spot":spot}),
        )
    }
}
pub(super) fn check(shot: &Shot, p: &Project) -> Result<()> {
    let mut targets = BTreeSet::new();
    for (name, lamp) in &shot.lights {
        ensure!(world::valid_id(name), "invalid film light ID {name}");
        if let Some(source) = &lamp.source {
            ensure!(
                targets.insert(source),
                "two dimmers control source {source}"
            );
        }
        lamp.validate(shot.range, p)
            .with_context(|| format!("light {name}"))?;
    }
    Ok(())
}

pub(super) fn sample(d: &Director<'_>, shot: &Shot, frame: f64, c: &mut Camera) -> Result<()> {
    if shot.lights.is_empty() {
        return Ok(());
    }
    let scope = d.take.levels.scene(c.tick);
    let adds = shot
        .lights
        .values()
        .filter(|lamp| lamp.source.is_none())
        .count();
    let shown = if scope.light_count > MAX_LOCAL_LIGHTS { MAX_LOCAL_LIGHTS - 8 } else { scope.light_count };
    ensure!(
        adds + shown <= MAX_LOCAL_LIGHTS,
        "game and film exceed {MAX_LOCAL_LIGHTS} local lights at tick {}",
        c.tick
    );
    let cues = shot
        .lights
        .iter()
        .map(|(id, lamp)| {
            lamp.sample(id, d, shot, c, frame)
                .with_context(|| format!("light {id}"))
        })
        .collect::<Result<Vec<_>>>()?;
    c.lighting["filmLights"] = Value::Array(cues);
    Ok(())
}
