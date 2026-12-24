//! Fixed-tick weather state and level-local, world-space participating media.
//! The reference density field is mirrored in shaders/air.wgsl. Shading,
//! lighting and temporal reconstruction never feed authoritative decisions.
use crate::*;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub mod clouds;
pub mod field;
pub mod light;
mod inspection;
#[cfg(test)] mod tests;
pub use clouds::{CloudShadows, Clouds, ResolvedClouds};

/// GPU uniform slot count for simultaneously rendered atmosphere volumes.
pub const MAX_VOLUMES: usize = 64;
/// Maximum authored atmosphere volumes held in a scene; the renderer
/// prioritizes the nearest `MAX_VOLUMES` cleanly.
pub const MAX_SCENE_VOLUMES: usize = 4096;
#[derive(Debug, Copy, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub enum Medium {
    #[default]
    Cloud,
    Mist,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Volume {
    pub id: String,
    pub kind: Medium,
    /// Ellipsoid centre and positive half-axes in metres.
    pub center: [f32; 3],
    pub radii: [f32; 3],
    /// Peak extinction in inverse metres, correlation distance in metres.
    pub density: f32,
    pub scale: f32,
    pub erosion: f32,
    pub seed: u32,
    /// Translation of the envelope, independent of internal eddy motion.
    pub velocity: [f32; 3],
    /// Single-scattering albedo, linear RGB.
    pub albedo: [f32; 3],
}
impl Default for Volume {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: Medium::Cloud,
            center: [0., 28., 0.],
            radii: [18., 8., 12.],
            density: 0.65,
            scale: 6.,
            erosion: 0.42,
            seed: 1,
            velocity: [0.; 3],
            albedo: [0.991, 0.991, 1.],
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Atmosphere {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optics: Option<light::Optics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clouds: Option<clouds::Clouds>,
    pub volumes: Vec<Volume>,
    pub snow: f32,
    pub lightning: f32,
    pub wetness: Option<f32>,
    pub snow_cover: Option<f32>,
    /// Opt in to extinction tests for AI. Rendering never decides visibility.
    pub sight: bool,
    /// Let haze, fill light and what lies past the probe grids take their light
    /// from the clouds that are drawn, not from the cover setting.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub drawn_light: bool,
}
impl Atmosphere {
    pub fn validate(&self) -> Result<()> {
        if let Some(o)=self.optics {o.validate()?;}
        if let Some(c)=self.clouds {c.validate()?;}
        if self.volumes.len() > MAX_SCENE_VOLUMES {
            return Err(format!("at most {MAX_SCENE_VOLUMES} atmosphere volumes"));
        }
        if ![
            Some(self.snow),
            Some(self.lightning),
            self.wetness,
            self.snow_cover,
        ]
        .into_iter()
        .flatten()
        .all(unit)
        {
            return Err("snow, lightning, wetness and snowCover must lie in 0..1".into());
        }
        let mut ids = BTreeSet::new();
        for v in &self.volumes {
            if !valid_id(&v.id) || !ids.insert(&v.id) {
                return Err("atmosphere volumes require distinct valid ids".into());
            }
            if !(0.0..=4.).contains(&v.density)
                || !unit(v.erosion)
                || !(0.25..=512.).contains(&v.scale)
                || !v.center.iter().all(|x| x.is_finite() && x.abs() <= 100_000.)
                || !v.velocity.iter().all(|x| x.is_finite() && x.abs() <= 80.)
                || !v.albedo.into_iter().all(unit)
                || !v.radii.iter().all(|r| (0.1..=2000.).contains(r))
            {
                return Err(format!(
                    "invalid volume {}: density 0..4, scale 0.25..512 m, radii 0.1..2000 m, erosion and albedo 0..1, center ±100000 m, velocity ±80 m/s",
                    v.id
                ));
            }
        }
        Ok(())
    }
    pub fn visibility(&self, from: [f32; 3], to: [f32; 3], tick: u32, weather: &Weather) -> f32 {
        self.visibility_in(from, to, tick, weather, None)
    }
    /// Same eye-local coefficients as the shader. A provider modulates each
    /// finite volume at its moving centre, and samples free air at the viewer.
    pub fn visibility_in(
        &self,
        from: [f32; 3],
        to: [f32; 3],
        tick: u32,
        scripted: &Weather,
        field: Option<field::Field<'_>>,
    ) -> f32 {
        let a = Vec3::from_array(from);
        let delta = Vec3::from_array(to) - a;
        let d = delta.length();
        if d < 0.00001 {
            return 1.;
        }
        let dir = delta / d;
        let sec = tick as f32 / 60.;
        let sample = field::resolve(field, a, scripted);
        let mut weather = scripted.clone();
        sample.apply(&mut weather);
        let coefficients = light::aerial(&self.optics.unwrap_or_default(), &weather, sample.extinction);
        let mut extinction = light::optical_depth(a, Vec3::from_array(to), coefficients);
        for volume in &self.volumes {
            if let Some((near, far)) = volume.interval(a, dir, sec, d) {
                let weight = field.map_or(1., |g| g.sample(volume.origin(sec), &weather).density);
                let width = (far - near) / 12.;
                for i in 0..12 {
                    let p = a + dir * (near + (i as f32 + 0.5) * width);
                    extinction += volume.sample(p, sec, weather.wind) * weight * width;
                }
            }
        }
        // Quantize before comparing gameplay thresholds.
        (light::attenuation(extinction) * 65535.).round() / 65535.
    }
}
fn unit(x: f32) -> bool {
    (0.0..=1.0).contains(&x)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn ease(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
    ease(((x - a) / (b - a)).clamp(0., 1.))
}
fn cell(k: u32) -> f32 {
    let mut a = k;
    a = (a ^ (a >> 16)).wrapping_mul(0x7feb352d);
    a = (a ^ (a >> 15)).wrapping_mul(0x846ca68b);
    ((a ^ (a >> 16)) & 0x00ff_ffff) as f32 / 16777216.
}
fn noise(p: Vec3, seed: u32) -> f32 {
    let i = p.floor();
    let f = p - i;
    let t = f * f * (3. - 2. * f);
    let m = (i.x as i32 as u32)
        .wrapping_add((i.y as i32 as u32).wrapping_mul(199))
        .wrapping_add((i.z as i32 as u32).wrapping_mul(39119))
        .wrapping_add(seed);
    let h = |n: u32| cell(m.wrapping_add(n));
    let row = |z: u32| {
        lerp(
            lerp(h(z), h(z + 1), t.x),
            lerp(h(z + 199), h(z + 200), t.x),
            t.y,
        )
    };
    lerp(row(0), row(39119), t.z)
}
impl Volume {
    pub fn origin(&self, seconds: f32) -> Vec3 {
        Vec3::from_array(self.center) + Vec3::from_array(self.velocity) * seconds
    }
    fn interval(&self, p: Vec3, dir: Vec3, t: f32, d: f32) -> Option<(f32, f32)> {
        let r = Vec3::from_array(self.radii);
        let o = (p - self.origin(t)) / r;
        let u = dir / r;
        let a = u.length_squared();
        let b = o.dot(u);
        let c = o.length_squared() - 1.;
        let q = b * b - a * c;
        if q <= 0. {
            return None;
        }
        let front = ((-b - q.sqrt()) / a).max(0.);
        let back = ((-b + q.sqrt()) / a).min(d);
        (front < back).then_some((front, back))
    }
    pub fn sample(&self, p: Vec3, t: f32, wind: f32) -> f32 {
        let delta = p - self.origin(t);
        let r = delta / Vec3::from_array(self.radii);
        let rr = r.length_squared();
        if rr >= 1. {
            return 0.;
        }
        let advect = Vec3::new(wind * 0.23, 0.02, wind * 0.054) * t;
        let u = (delta - advect) / self.scale;
        let n = 0.74 * noise(u, self.seed) + 0.26 * noise(u * 2.37 + Vec3::splat(7.13), self.seed);
        let envelope = 1. - smooth(0.12, 1., rr);
        let coverage = match self.kind {
            Medium::Cloud => smooth(
                self.erosion - 0.14,
                self.erosion + 0.18,
                n + 0.22 * (envelope - 0.5),
            ),
            Medium::Mist => lerp(1., 0.24 + 0.76 * n, self.erosion),
        };
        envelope * coverage * self.density
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Weather {
    pub fog: f32,
    pub rain: f32,
    pub snow: f32,
    pub clouds: f32,
    pub wind: f32,
    pub lightning: f32,
    pub sun: [f32; 3],
    pub sun_strength: f32,
    pub exposure: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snow_cover: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_type: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_density: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cirrus: Option<f32>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct WeatherEdit {
    fog: Option<f32>,
    rain: Option<f32>,
    snow: Option<f32>,
    clouds: Option<f32>,
    wind: Option<f32>,
    lightning: Option<f32>,
    sun: Option<[f32; 3]>,
    sun_strength: Option<f32>,
    exposure: Option<f32>,
    wetness: Option<f32>,
    snow_cover: Option<f32>,
    cloud_type: Option<f32>,
    cloud_density: Option<f32>,
    cirrus: Option<f32>,
    duration_ticks: u32,
    linear: bool,
    auto_surface: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transition {
    pub from: Weather,
    pub target: Weather,
    pub duration_ticks: u32,
    pub elapsed: u32,
    pub linear: bool,
}
impl From<&Environment> for Weather {
    fn from(e: &Environment) -> Self {
        let sky = e.atmosphere.as_ref();
        Self {
            fog: e.fog,
            rain: e.rain,
            clouds: sky
                .and_then(|a| a.clouds)
                .and_then(|c| c.coverage)
                .unwrap_or(e.clouds),
            wind: e.wind,
            sun: e.sun,
            sun_strength: e.sun_strength,
            exposure: e.exposure,
            snow: sky.map_or(0., |a| a.snow),
            lightning: sky.map_or(0., |a| a.lightning),
            wetness: sky.and_then(|a| a.wetness),
            snow_cover: sky.and_then(|a| a.snow_cover),
            cloud_type: None,
            cloud_density: None,
            cirrus: None,
        }
    }
}
impl Weather {
    pub fn validate(&self) -> Result<()> {
        if ![self.rain, self.snow, self.clouds, self.lightning]
            .into_iter()
            .all(unit)
            || !self.wetness.is_none_or(unit)
            || !self.snow_cover.is_none_or(unit)
            || !self.cloud_type.is_none_or(unit)
            || !self.cirrus.is_none_or(unit)
            || !self.cloud_density.is_none_or(|d| (0.0..=4.).contains(&d))
            || !(0.0..=4.).contains(&self.fog)
            || !(0.1..=4.).contains(&self.exposure)
            || !(0.0..=10.).contains(&self.sun_strength)
            || !(-10.0..=10.).contains(&self.wind)
            || !light::valid_direction(self.sun)
        {
            return Err("rain, snow, clouds, lightning, wetness, snowCover, cloudType and cirrus 0..1, cloudDensity 0..4, fog 0..4, wind ±10, exposure 0.1..4, sunStrength 0..10, nonzero sun direction".into());
        }
        Ok(())
    }
    pub fn mix(&self, b: &Self, t: f32) -> Self {
        let mut out = self.clone();
        macro_rules! blend{($($n:ident),+)=>{$(out.$n=lerp(self.$n,b.$n,t));+};}
        blend!(
            rain,
            snow,
            clouds,
            wind,
            lightning,
            sun_strength,
            exposure,
            fog
        );
        for i in 0..3 {
            out.sun[i] = lerp(self.sun[i], b.sun[i], t)
        }
        let from=Vec3::from_array(self.sun).normalize_or(Vec3::Y);
        let to=Vec3::from_array(b.sun).normalize_or(Vec3::Y);
        if from.dot(to) < -0.995 && t>0. && t<1. {
            // Antipodal interpolation through zero would erase the shadow direction.
            let mid=from.any_orthonormal_vector();
            out.sun=if t<0.5 {from.lerp(mid,t*2.)} else {mid.lerp(to,t*2.-1.)}
                .normalize_or(mid).to_array();
        }
        if self.wetness.is_some() || b.wetness.is_some() {
            out.wetness = Some(lerp(
                self.wetness.unwrap_or(self.rain),
                b.wetness.unwrap_or(b.rain),
                t,
            ))
        }
        if self.snow_cover.is_some() || b.snow_cover.is_some() {
            out.snow_cover = Some(lerp(
                self.snow_cover.unwrap_or(self.snow),
                b.snow_cover.unwrap_or(b.snow),
                t,
            ))
        }
        if self.cloud_type.is_some() || b.cloud_type.is_some() {
            out.cloud_type = Some(lerp(
                self.cloud_type.unwrap_or(0.5),
                b.cloud_type.unwrap_or(0.5),
                t,
            ))
        }
        if self.cloud_density.is_some() || b.cloud_density.is_some() {
            out.cloud_density = Some(lerp(
                self.cloud_density.unwrap_or(1.0),
                b.cloud_density.unwrap_or(1.0),
                t,
            ))
        }
        if self.cirrus.is_some() || b.cirrus.is_some() {
            out.cirrus = Some(lerp(
                self.cirrus.unwrap_or(0.0),
                b.cirrus.unwrap_or(0.0),
                t,
            ))
        }
        out
    }
}
impl Arcade {
    pub fn weather<'a>(&'a self, stage: &'a Stage) -> &'a Weather {
        self.weather.as_ref().unwrap_or(&stage.weather)
    }
    pub(crate) fn set_weather(&mut self, stage: &Stage, patch: WeatherEdit) -> Result<()> {
        let from = self.weather(stage).clone();
        let mut w = from.clone();
        macro_rules! install{($($n:ident),+)=>{$(if let Some(v)=patch.$n{w.$n=v})+};}
        install!(
            rain,
            snow,
            clouds,
            wind,
            lightning,
            sun,
            sun_strength,
            exposure,
            fog
        );
        if patch.auto_surface {
            w.wetness = None;
            w.snow_cover = None;
        }
        if let Some(v) = patch.wetness {
            w.wetness = Some(v)
        }
        if let Some(v) = patch.snow_cover {
            w.snow_cover = Some(v)
        }
        if let Some(v) = patch.cloud_type {
            w.cloud_type = Some(v)
        }
        if let Some(v) = patch.cloud_density {
            w.cloud_density = Some(v)
        }
        if let Some(v) = patch.cirrus {
            w.cirrus = Some(v)
        }
        w.validate()?;
        if patch.duration_ticks > 216000 {
            return Err("weather.durationTicks must be 0..216000".into());
        }
        self.weather_blend = if patch.duration_ticks > 0 {
            Some(Transition {
                from,
                target: w,
                duration_ticks: patch.duration_ticks,
                elapsed: 0,
                linear: patch.linear,
            })
        } else {
            self.weather = Some(w);
            None
        };
        Ok(())
    }
    pub(crate) fn advance_weather(&mut self) {
        if let Some(b) = self.weather_blend.as_mut() {
            b.elapsed += 1;
            if b.elapsed >= b.duration_ticks {
                self.weather = Some(b.target.clone());
                self.weather_blend = None;
            } else {
                let t = b.elapsed as f32 / b.duration_ticks as f32;
                self.weather = Some(b.from.mix(&b.target, if b.linear { t } else { ease(t) }));
            }
        }
    }
}
