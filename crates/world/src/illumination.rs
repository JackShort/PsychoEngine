//! Data-only photometry. Spot angles are half angles in degrees. The axis is
//! local to the owning transform. A point light has no cone.
use crate::{Light, Result, valid_color};
use glam::Vec3;
use serde::{Deserialize, Serialize};

/// Mesh-depth maps are optional presentation data. An uncached face uses
/// the shared visibility hierarchy. Gameplay perception uses simulation geometry.
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq,Default)]
#[serde(rename_all="camelCase")]
pub enum Shadow { #[default] Proxy, Map, None }

/// A spot's distribution: an imported `profile` asset, photometric (an IES
/// file) or projected (an image), turned `roll` degrees about the beam from
/// the entity's local X axis. See world::light_profile.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub asset: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub roll: f32,
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}

fn forward() -> [f32; 3] {
    [0., 0., -1.]
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Spot {
    #[serde(default = "forward")]
    pub direction: [f32; 3],
    pub inner: f32,
    pub outer: f32,
}
impl Spot {
    pub fn valid(&self) -> bool {
        (0.0..=88.9).contains(&self.inner)
            && (0.1..=89.).contains(&self.outer)
            && self.outer - self.inner >= 0.09999
            && (1e-8..=1e8).contains(&Vec3::from_array(self.direction).length_squared())
    }
}

/// The emitting surface. Without one a light is a point. A sphere keeps
/// the point's shading and softens mapped shadows with its radius. A
/// rectangle and a tube are area lights. Sizes are metres, independent of
/// the transform's scale. A rectangle spans local X by local Y and emits
/// from one side, towards local -Z. A tube lies along local X.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Source {
    Sphere { radius: f32 },
    Rect { width: f32, height: f32 },
    Tube { length: f32, #[serde(default)] radius: f32 },
}
impl Source {
    /// Farthest point of the source from its centre, in metres.
    pub fn reach(&self) -> f32 {
        match *self {
            Self::Sphere { radius } => radius,
            Self::Rect { width, height } => 0.5 * width.hypot(height),
            Self::Tube { length, radius } => 0.5 * length + radius,
        }
    }
    /// Radius of the disc or sphere that the soft shadow filter assumes:
    /// a rectangle's disc of equal area, a tube's half length plus radius.
    pub fn penumbra_radius(&self) -> f32 {
        match *self {
            Self::Sphere { radius } => radius,
            Self::Rect { width, height } => (width * height / std::f32::consts::PI).sqrt(),
            Self::Tube { length, radius } => 0.5 * length + radius,
        }
    }
    pub fn area(&self) -> bool {
        !matches!(self, Self::Sphere { .. })
    }
    /// Problem with this source on a light of `range` metres, if any.
    pub fn check(&self, range: f32, spot: bool) -> std::result::Result<(), &'static str> {
        let size = |v: f32| (0.01..=20.).contains(&v);
        let ok = match *self {
            Self::Sphere { radius } => (0.001..=2.).contains(&radius),
            Self::Rect { width, height } => size(width) && size(height),
            Self::Tube { length, radius } => size(length) && (0.0..=1.).contains(&radius),
        };
        if !ok {
            return Err("Use a sphere radius of 0.001–2 m, rectangle sides of 0.01–20 m, or a tube 0.01–20 m long with a radius of 0–1 m");
        }
        if spot && self.area() {
            return Err("A rectangle or tube light cannot also be a spot");
        }
        if self.reach() >= range {
            return Err("The light's radius must reach past its source");
        }
        Ok(())
    }
    fn interpolate(&self, old: &Self, t: f32) -> Self {
        let mix = |a: f32, b: f32| a + (b - a) * t;
        match (old, self) {
            (Self::Sphere { radius: a }, Self::Sphere { radius: b }) => Self::Sphere { radius: mix(*a, *b) },
            (Self::Rect { width: a, height: c }, Self::Rect { width: b, height: d }) => {
                Self::Rect { width: mix(*a, *b), height: mix(*c, *d) }
            }
            (Self::Tube { length: a, radius: c }, Self::Tube { length: b, radius: d }) => {
                Self::Tube { length: mix(*a, *b), radius: mix(*c, *d) }
            }
            _ => self.clone(),
        }
    }
}
/// A light that is as unsteady as a fire, in every picture and without a word from the script.
/// `lumens` and the place of the light stay their mean.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Flicker {
    /// How much brighter and darker it gets, as a share of its lumens.
    pub amount: f32,
    /// How many times a second it tends somewhere else.
    pub rate: f32,
    /// How far it strays from its place, in metres.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sway: f32,
}
impl Flicker {
    pub fn valid(&self) -> bool {
        (0.0..=1.).contains(&self.amount) && (0.1..=60.).contains(&self.rate) && (0.0..=10.).contains(&self.sway)
    }
    /// The factor for its lumens and the way from its place, `seconds` into the game. No two
    /// lights with different names flicker alike.
    pub fn at(&self, id: &str, seconds: f64) -> (f32, Vec3) {
        // Far enough into the noise that no two begin at the same place
        let seed = id.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        let t = seconds * f64::from(self.rate) + f64::from(seed % 977) * 0.618;
        let (step, part) = (t.floor(), (t - t.floor()) as f32);
        let smooth = part * part * (3. - 2. * part);
        let wave = |axis: u32| {
            let value = |step: f64| {
                let mut x = (step as i64 as u32).wrapping_mul(0x9e37_79b1) ^ seed.wrapping_add(axis.wrapping_mul(0x85eb_ca77));
                x = (x ^ (x >> 15)).wrapping_mul(0x2c1b_3c6d);
                x = (x ^ (x >> 12)).wrapping_mul(0x297a_2d39);
                (x ^ (x >> 15)) as f32 / u32::MAX as f32 * 2. - 1.
            };
            value(step) + (value(step + 1.) - value(step)) * smooth
        };
        (1. + self.amount * wave(0), Vec3::new(wave(1), wave(2), wave(3)) * self.sway)
    }
}
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(d: D) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct LightEdit {
    pub color: Option<String>,
    pub radius: Option<f32>,
    pub lumens: Option<f32>,
    pub spot: Option<Spot>,
    pub point: bool,
    pub scattering: Option<f32>,
    /// A source replaces the current one. `null` returns to a point.
    #[serde(deserialize_with = "present")]
    pub source: Option<Option<Source>>,
    /// `null` makes it steady.
    #[serde(deserialize_with = "present")]
    pub flicker: Option<Option<Flicker>>,
}
/// Reach of the largest light in metres: a blast that lights up a whole street.
pub const MAX_RADIUS: f32 = 500.;
/// The brightest light. Its radiance still fits a half float.
pub const MAX_LUMENS: f32 = 4_000_000.;
impl Light {
    /// Visibility algorithms belong to the renderer. Keep the authored mode in
    /// the project, outside driven state, replay hashes and script observations.
    pub(crate) fn runtime(&self) -> Self {
        Self { shadow: None, profile: None, ..self.clone() }
    }

    pub fn edit(&mut self, c: LightEdit) -> Result<()> {
        if c.point && c.spot.is_some() {
            return Err("a light cannot be both point and spot".into());
        }
        let next = Self {
            color: c.color.unwrap_or_else(|| self.color.clone()),
            radius: c.radius.unwrap_or(self.radius),
            scattering: c.scattering.or(self.scattering),
            lumens: c.lumens.unwrap_or(self.lumens),
            spot: if c.point {
                None
            } else {
                c.spot.or_else(|| self.spot.clone())
            },
            source: c.source.unwrap_or_else(|| self.source.clone()),
            flicker: c.flicker.unwrap_or_else(|| self.flicker.clone()),
            ..self.clone()
        };
        if let Some(s) = &next.source
            && let Err(message) = s.check(next.radius, next.spot.is_some())
        {
            return Err(format!("invalid Light source. {message}").into());
        }
        if next.scattering.is_some_and(|g| !(0.0..=4.).contains(&g))
            || !valid_color(&next.color)
            || !(next.radius.is_finite() && next.radius > 0.)
            || !(next.lumens.is_finite() && next.lumens >= 0.)
            || next.spot.as_ref().is_some_and(|s| !s.valid())
            || next.flicker.as_ref().is_some_and(|f| !f.valid())
        {
            return Err("invalid Light. Use #rrggbb, finite radius > 0 m, finite lumens >= 0, nonzero direction, 0 ≤ inner < outer ≤ 89° and a flicker with an amount of 0–1, a rate of 0.1–60 and a sway of 0–10 m".into());
        }
        *self = next;
        Ok(())
    }
    pub fn interpolate(&self, old: &Self, t: f32) -> Self {
        let mut value = self.clone();
        if let (Some(n), Some(o)) = (&mut value.source, &old.source) {
            *n = n.interpolate(o, t);
        }
        value.radius = old.radius + (self.radius - old.radius) * t;
        value.lumens = old.lumens + (self.lumens - old.lumens) * t;
        if let (Some(n), Some(o)) = (&mut value.spot, &old.spot) {
            let axis = Vec3::from_array(o.direction)
                .normalize()
                .lerp(Vec3::from_array(n.direction).normalize(), t);
            n.direction = axis
                .normalize_or(Vec3::from_array(n.direction).normalize())
                .to_array();
            n.inner = o.inner + (n.inner - o.inner) * t;
            n.outer = o.outer + (n.outer - o.outer) * t;
        }
        value
    }
}

/// The effect's simulation, type and capacity stay immutable for this build.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emission {
    pub color: String,
    pub rate: f32,
    /// Multiplies the radius and spawn volume of the particles born from now on.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub size: f32,
    /// Multiplies their launch velocity and its spread.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub speed: f32,
}
// The strings often stay identical for the life of a light or emitter. Reuse
// their storage when a tick copies the presentation into a spare map.
crate::refill!(Emission { color, rate, size, speed });
crate::refill!(Light { color, lumens, radius, spot, shadow, scattering, source, profile, emissive, flicker });
crate::refill!(Profile { asset, roll });
crate::refill!(Spot, Shadow, Source, Flicker);

pub(crate) fn one() -> f32 {
    1.
}
#[allow(clippy::trivially_copy_pass_by_ref)]
pub(crate) fn is_one(v: &f32) -> bool {
    *v == 1.
}
impl From<&crate::Emitter> for Emission {
    fn from(s: &crate::Emitter) -> Self {
        Self {
            color: s.color.clone(),
            rate: s.rate,
            size: 1.,
            speed: 1.,
        }
    }
}
#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct EmitterEdit {
    pub color: Option<String>,
    pub rate: Option<f32>,
    pub size: Option<f32>,
    pub speed: Option<f32>,
}
impl Emission {
    pub fn edit(&mut self, c: EmitterEdit) -> Result<()> {
        let rate = c.rate.unwrap_or(self.rate);
        let color = c.color.unwrap_or_else(|| self.color.clone());
        let size = c.size.unwrap_or(self.size);
        let speed = c.speed.unwrap_or(self.speed);
        if !(0.0..=crate::particles::MAX_RATE).contains(&rate)
            || !valid_color(&color)
            || !(0.01..=100.).contains(&size)
            || !(0.0..=100.).contains(&speed)
        {
            return Err("invalid Emitter. Use #rrggbb, rate 0–20000, size 0.01–100 and speed 0–100".into());
        }
        *self = Self {
            color,
            rate,
            size,
            speed,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flicker_keeps_its_mean_and_never_jumps() {
        let fire = Flicker { amount: 0.4, rate: 9., sway: 0.25 };
        let (mut sum, mut least, mut most, mut last) = (0., f32::MAX, 0f32, fire.at("hearth3", 100.));
        for i in 1..=60_000 {
            let now = fire.at("hearth3", 100. + f64::from(i) / 600.);
            // A picture later it has barely changed, for any length of the game.
            assert!((now.0 - last.0).abs() < 0.03 && now.1.distance(last.1) < 0.03);
            assert!(now.1.abs().max_element() <= 0.25);
            (sum, least, most, last) = (sum + f64::from(now.0), least.min(now.0), most.max(now.0), now);
        }
        assert!((sum / 60_000. - 1.).abs() < 0.03 && least < 0.65 && most > 1.35 && least >= 0.6 && most <= 1.4);
        assert_ne!(fire.at("hearth3", 100.), fire.at("hearth4", 100.));
        assert_eq!(fire.at("hearth3", 77.7), fire.at("hearth3", 77.7));
    }
    #[test]
    fn a_script_can_change_the_flicker() {
        let mut lamp: Light = serde_json::from_value(json!({"color":"#ffffff","lumens":9,"radius":4,"flicker":{"amount":0.2,"rate":9}})).unwrap();
        lamp.edit(serde_json::from_value(json!({"flicker":null})).unwrap()).unwrap();
        assert!(lamp.flicker.is_none() && !serde_json::to_string(&lamp).unwrap().contains("flicker"));
        lamp.edit(serde_json::from_value(json!({"flicker":{"amount":1,"rate":2,"sway":1}})).unwrap()).unwrap();
        assert_eq!(lamp.flicker.as_ref().unwrap().sway, 1.);
        assert!(lamp.edit(serde_json::from_value(json!({"flicker":{"amount":2,"rate":2}})).unwrap()).is_err());
    }
    use serde_json::json;
    #[test]
    fn cone_edit_interpolates_without_nan_and_rejects_out_of_bounds() {
        let old: Light = serde_json::from_value(
            json!({"color":"#888888","radius":5,"lumens":1600,"spot":{"inner":23,"outer":33}}),
        )
        .unwrap();
        let mut new = old.clone();
        for spot in [
            json!({"inner":22,"outer":22}),
            json!({"inner":0,"outer":90}),
            json!({"inner":1,"outer":33,"direction":[0,0,0]}),
        ] {
            let c = serde_json::from_value(json!({"radius":7,"spot":spot})).unwrap();
            assert!(new.edit(c).is_err());
            assert_eq!(new, old)
        }
        new.edit(
            serde_json::from_value(
                json!({"lumens":0,"spot":{"inner":5,"outer":25,"direction":[0,0,1]}}),
            )
            .unwrap(),
        )
        .unwrap();
        let mid = new.interpolate(&old, 0.5);
        assert_eq!(mid.lumens, 800.);
        assert!(mid.spot.unwrap().valid());
        new.edit(LightEdit {
            point: true,
            ..Default::default()
        })
        .unwrap();
        assert!(new.spot.is_none());
    }
    #[test]
    fn sources_validate_edit_and_interpolate() {
        let mut lamp: Light = serde_json::from_value(
            json!({"color":"#ffffff","radius":4,"lumens":800,"source":{"kind":"rect","width":1.2,"height":0.4}}),
        )
        .unwrap();
        assert_eq!(lamp.source, Some(Source::Rect { width: 1.2, height: 0.4 }));
        let tube: Source = serde_json::from_value(json!({"kind":"tube","length":1})).unwrap();
        assert_eq!(tube, Source::Tube { length: 1., radius: 0. });
        for bad in [
            json!({"kind":"rect","width":0,"height":1}),
            json!({"kind":"sphere","radius":3}),
            json!({"kind":"tube","length":2,"radius":2}),
        ] {
            let source: Source = serde_json::from_value(bad).unwrap();
            assert!(source.check(4., false).is_err());
        }
        assert!(serde_json::from_value::<Source>(json!({"kind":"disc","radius":1})).is_err());
        assert!(serde_json::from_value::<Source>(json!({"kind":"rect","width":1,"height":1,"depth":1})).is_err());
        // An area light cannot be a spot and its range must reach past it.
        let spot = json!({"spot":{"inner":10,"outer":20}});
        assert!(lamp.edit(serde_json::from_value(spot).unwrap()).is_err());
        assert!(lamp.edit(serde_json::from_value(json!({"radius":0.5})).unwrap()).is_err());
        assert_eq!(lamp.radius, 4.);
        let old = lamp.clone();
        lamp.edit(serde_json::from_value(json!({"source":{"kind":"rect","width":2.2,"height":0.6}})).unwrap()).unwrap();
        assert_eq!(lamp.interpolate(&old, 0.5).source, Some(Source::Rect { width: 1.7, height: 0.5 }));
        lamp.edit(serde_json::from_value(json!({"source":null})).unwrap()).unwrap();
        assert!(lamp.source.is_none());
        lamp.edit(serde_json::from_value(json!({"source":{"kind":"sphere","radius":0.1},"spot":{"inner":10,"outer":20}})).unwrap()).unwrap();
        assert_eq!(lamp.source.as_ref().map(Source::penumbra_radius), Some(0.1));
        // An edit without a source keeps it.
        lamp.edit(serde_json::from_value(json!({"lumens":10})).unwrap()).unwrap();
        assert!(lamp.source.is_some());
    }
    #[test]
    fn large_light_edit_matches_schema_without_500m_or_4m_lm_cap() {
        let mut sun_lamp: Light = serde_json::from_value(
            json!({"color":"#ffffff","radius":2000,"lumens":10000000}),
        )
        .unwrap();
        sun_lamp
            .edit(serde_json::from_value(json!({"color":"#ffd080"})).unwrap())
            .unwrap();
        assert_eq!(sun_lamp.color, "#ffd080");
        assert_eq!(sun_lamp.radius, 2000.);
        assert_eq!(sun_lamp.lumens, 10_000_000.);
        assert!(sun_lamp.edit(serde_json::from_value(json!({"radius":0})).unwrap()).is_err());
        assert!(sun_lamp.edit(serde_json::from_value(json!({"lumens":-1})).unwrap()).is_err());
    }
}
