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

#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct LightEdit {
    pub color: Option<String>,
    pub radius: Option<f32>,
    pub lumens: Option<f32>,
    pub spot: Option<Spot>,
    pub point: bool,
    pub scattering: Option<f32>,
}
impl Light {
    /// Visibility algorithms belong to the renderer. Keep the authored mode in
    /// the project, outside driven state, replay hashes and script observations.
    pub(crate) fn runtime(&self) -> Self {
        Self { shadow: None, ..self.clone() }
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
            ..self.clone()
        };
        if next.scattering.is_some_and(|g| !(0.0..=4.).contains(&g))
            || !valid_color(&next.color)
            || !(0.1..=100.).contains(&next.radius)
            || !(0.0..=200000.).contains(&next.lumens)
            || next.spot.as_ref().is_some_and(|s| !s.valid())
        {
            return Err("invalid Light. Use #rrggbb, radius 0.1–100 m, 0–200000 lm, nonzero direction and 0 ≤ inner < outer ≤ 89°".into());
        }
        *self = next;
        Ok(())
    }
    pub fn interpolate(&self, old: &Self, t: f32) -> Self {
        let mut value = self.clone();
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
}
impl From<&crate::Emitter> for Emission {
    fn from(s: &crate::Emitter) -> Self {
        Self {
            color: s.color.clone(),
            rate: s.rate,
        }
    }
}
#[derive(Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct EmitterEdit {
    pub color: Option<String>,
    pub rate: Option<f32>,
}
impl Emission {
    pub fn edit(&mut self, c: EmitterEdit) -> Result<()> {
        let rate = c.rate.unwrap_or(self.rate);
        let color = c.color.unwrap_or_else(|| self.color.clone());
        if !(0.0..=500.).contains(&rate) || !valid_color(&color) {
            return Err("invalid Emitter. Use #rrggbb and rate 0–500".into());
        }
        *self = Self { color, rate };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
