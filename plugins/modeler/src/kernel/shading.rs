//! How a material answers light beyond colour, metal and roughness: the
//! engine's `shading` with its families and slabs, and anisotropy. The names,
//! ranges and defaults are those of docs/materials.md, and an engine test keeps
//! them equal. A field that was not given stays absent, because the importer
//! treats it differently from one that was: skin without `roughness`, for
//! instance, keeps the roughness of its surface.
use crate::kernel::fault::{Fault, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

type Unit = Option<f64>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Family {
    #[default]
    Standard,
    Clearcoat,
    Glass,
    Skin,
    Hair,
    Fabric,
    Foliage,
    Eye,
}
impl Family {
    pub const ALL: [Self; 8] = [
        Self::Standard, Self::Clearcoat, Self::Glass, Self::Skin, Self::Hair, Self::Fabric, Self::Foliage, Self::Eye,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Clearcoat => "clearcoat",
            Self::Glass => "glass",
            Self::Skin => "skin",
            Self::Hair => "hair",
            Self::Fabric => "fabric",
            Self::Foliage => "foliage",
            Self::Eye => "eye",
        }
    }
    /// The families that draw a stretched highlight.
    pub fn brushed(self) -> bool {
        matches!(self, Self::Standard | Self::Clearcoat)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Shading {
    pub family: Family,
    /// 0 to 1, 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Unit,
    /// Of the layer, 0 to 1, 0.18 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Unit,
    /// 1 to 2.5, 1.5 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ior: Unit,
    /// Eye only: radius of the iris in the texture, 0.05 to 0.5, 0.16 when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iris: Unit,
    /// Eye only: how far the iris lies under the cornea as a share of its
    /// radius, 0 to 1, 0.45 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Unit,
    /// Skin only: strength of its reflections, 0 to 1, 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_specular: Unit,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coat: Option<Coat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen: Option<Sheen>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend_mask: Option<BlendMask>,
    /// Metres, 0 to 0.25.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displacement_scale: Unit,
    /// Cycles per metre, 0.5 to 32, 4 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displacement_frequency: Unit,
}
/// A clear layer on top of everything else.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Coat {
    /// 0 to 1, 1 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Unit,
    /// 0 to 1, 0.12 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Unit,
    /// 1 to 2.5, 1.5 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ior: Unit,
    /// Linear red, green and blue from 0 to 1. White when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f64; 3]>,
    /// How much of the base's relief the coat follows, 0 to 1, 1 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normal_scale: Unit,
}
/// Fine fibres over the base and under a coat.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Sheen {
    /// 0 to 1, 1 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Unit,
    /// 0 to 1, 0.5 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Unit,
    /// Linear red, green and blue from 0 to 1. White when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<[f64; 3]>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BlendMode {
    #[default]
    Scalar,
    Height,
    Slope,
    HeightSlope,
    VertexR,
    Noise,
}
/// Where a second layer covers the first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct BlendMask {
    /// `scalar` when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<BlendMode>,
    /// 0 to 1, 0.5 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contrast: Unit,
    /// -1 to 1, 0.5 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slope_bias: Unit,
    /// 0 to 1, 0.5 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slope_sharpness: Unit,
    /// -1 to 1, 0 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height_bias: Unit,
}

/// A highlight stretched along a direction, as on brushed metal. The names
/// are those of the import setting. Its `map` names a file, which a recipe
/// does not have.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Anisotropy {
    /// 0 to 1, 1 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strength: Unit,
    /// Radians counter-clockwise from the texture's U direction, 0 when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation: Unit,
}

impl Shading {
    pub fn new(family: Family) -> Self {
        Self { family, ..Self::default() }
    }
    /// Refuse what the engine would. `name` is the material's.
    pub fn check(&self, name: &str) -> Result<()> {
        let family = self.family;
        for (key, value, only) in
            [("iris", self.iris, Family::Eye), ("depth", self.depth, Family::Eye), ("skinSpecular", self.skin_specular, Family::Skin)]
        {
            if value.is_some() && family != only {
                return Err(Fault::new(
                    "unknown_option",
                    format!("Material `{name}`: shading.{key} is only for the family \"{}\", not \"{}\".", only.name(), family.name()),
                )
                .fix(format!("shading: {{ family: \"{}\", {key}: {} }}", only.name(), value.unwrap_or_default())));
            }
        }
        let within = |key: &str, value: Unit, least: f64, most: f64| match value {
            Some(v) if !(least..=most).contains(&v) => Err(Fault::new(
                "out_of_range",
                format!("Material `{name}`: shading.{key} is {v}. It needs a number from {least} to {most}."),
            )
            .fix(format!("{}: {}", key.rsplit('.').next().unwrap_or(key), if v > most { most } else { least }))),
            _ => Ok(()),
        };
        let rgb = |key: &str, value: Option<[f64; 3]>| value.into_iter().flatten().try_for_each(|x| within(key, Some(x), 0., 1.));
        within("weight", self.weight, 0., 1.)?;
        within("roughness", self.roughness, 0., 1.)?;
        within("ior", self.ior, 1., 2.5)?;
        within("iris", self.iris, 0.05, 0.5)?;
        within("depth", self.depth, 0., 1.)?;
        within("skinSpecular", self.skin_specular, 0., 1.)?;
        within("displacementScale", self.displacement_scale, 0., 0.25)?;
        within("displacementFrequency", self.displacement_frequency, 0.5, 32.)?;
        if let Some(c) = &self.coat {
            within("coat.weight", c.weight, 0., 1.)?;
            within("coat.roughness", c.roughness, 0., 1.)?;
            within("coat.ior", c.ior, 1., 2.5)?;
            within("coat.normalScale", c.normal_scale, 0., 1.)?;
            rgb("coat.tint", c.tint)?;
        }
        if let Some(s) = &self.sheen {
            within("sheen.weight", s.weight, 0., 1.)?;
            within("sheen.roughness", s.roughness, 0., 1.)?;
            rgb("sheen.color", s.color)?;
        }
        if let Some(b) = &self.blend_mask {
            within("blendMask.contrast", b.contrast, 0., 1.)?;
            within("blendMask.slopeBias", b.slope_bias, -1., 1.)?;
            within("blendMask.slopeSharpness", b.slope_sharpness, 0., 1.)?;
            within("blendMask.heightBias", b.height_bias, -1., 1.)?;
        }
        Ok(())
    }
    /// As the engine's import settings hold it.
    pub fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }
}

impl Anisotropy {
    pub fn check(&self, name: &str, family: Family) -> Result<()> {
        if !family.brushed() {
            return Err(Fault::new(
                "unknown_option",
                format!("Material `{name}`: anisotropy shows on the families standard and clearcoat, not on {}.", family.name()),
            )
            .fix("Remove anisotropy, or use shading: { family: \"standard\" }."));
        }
        match (self.strength, self.rotation) {
            (Some(s), _) if !(0. ..=1.).contains(&s) => {
                Err(Fault::new("out_of_range", format!("Material `{name}`: anisotropy.strength is {s}. It needs a number from 0 to 1."))
                    .fix("anisotropy: { strength: 0.8, rotation: 0 }"))
            }
            (_, Some(r)) if !r.is_finite() => {
                Err(Fault::new("not_a_number", format!("Material `{name}`: anisotropy.rotation must be a number of radians."))
                    .fix("anisotropy: { strength: 0.8, rotation: 0 }"))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn what_was_not_given_stays_absent() {
        let all = json!({"family":"eye","weight":0.5,"roughness":0.4,"ior":1.376,"iris":0.2,"depth":0.6,
            "coat":{"weight":0.5,"roughness":0.1,"ior":1.55,"tint":[1.0,0.25,0.2],"normalScale":0.15},
            "sheen":{"weight":0.65,"roughness":0.4,"color":[0.9,0.85,0.7]},
            "blendMask":{"mode":"heightSlope","contrast":0.8,"slopeBias":-0.5,"slopeSharpness":0.8,"heightBias":-0.1},
            "displacementScale":0.04,"displacementFrequency":6.0});
        for v in [all, json!({"family":"skin"}), json!({"family":"skin","skinSpecular":0.6}), json!({"family":"fabric","sheen":{},"coat":{}})] {
            let s: Shading = serde_json::from_value(v.clone()).unwrap();
            s.check("m").unwrap();
            assert_eq!(s.value(), v);
        }
        for f in Family::ALL {
            assert_eq!(Shading::new(f).value(), json!({"family": f.name()}));
        }
    }
    #[test]
    fn what_the_engine_would_refuse_is_refused() {
        for (v, code, word) in [
            (json!({"family":"skin","iris":0.2}), "unknown_option", "shading.iris"),
            (json!({"family":"standard","skinSpecular":1.0}), "unknown_option", "\"skin\""),
            (json!({"family":"eye","iris":0.01}), "out_of_range", "0.05 to 0.5"),
            (json!({"family":"standard","coat":{"ior":0.9}}), "out_of_range", "coat.ior"),
            (json!({"family":"standard","sheen":{"color":[1.0,1.2,0.0]}}), "out_of_range", "sheen.color"),
            (json!({"family":"standard","displacementScale":0.3}), "out_of_range", "0.25"),
        ] {
            let f = serde_json::from_value::<Shading>(v).unwrap().check("m").unwrap_err();
            assert!(f.code == code && f.message.contains(word) && !f.fix.is_empty(), "{f:?}");
        }
        let brushed = Anisotropy { strength: Some(0.8), rotation: None };
        brushed.check("m", Family::Clearcoat).unwrap();
        assert_eq!(brushed.check("m", Family::Skin).unwrap_err().code, "unknown_option");
        assert_eq!(Anisotropy { strength: Some(2.), rotation: None }.check("m", Family::Standard).unwrap_err().code, "out_of_range");
    }
}
