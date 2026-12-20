//! Bounded surface lobes. Only the fields explicitly set on an instance
//! override the imported choice for its pieces (a missing layer inherits).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[repr(u8)]
pub enum Family {
    #[default]
    Standard = 0,
    Clearcoat = 1,
    Glass = 2,
    Skin = 3,
    Hair = 4,
    Fabric = 5,
    Foliage = 6,
    /// A cornea over a recessed iris, centred on the material's texture.
    Eye = 7,
}

pub const FAMILIES: [&str; 8] = [
    "standard",
    "clearcoat",
    "glass",
    "skin",
    "hair",
    "fabric",
    "foliage",
    "eye",
];
/// Radius of the iris in texture space, from the centre of the map.
pub const IRIS: f32 = 0.16;
/// Depth of the iris below the cornea's apex, as a share of the iris radius.
pub const IRIS_DEPTH: f32 = 0.45;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Shading {
    pub family: Family,
    #[serde(default = "full")]
    pub weight: f32,
    #[serde(default = "width")]
    pub roughness: f32,
    #[serde(default = "dielectric")]
    pub ior: f32,
    /// Eye only: radius of the iris in texture space, 0.05 to 0.5 of the
    /// map from its centre. The eye family stores it in place of `weight`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub iris: Option<f32>,
    /// Eye only: depth of the iris under the cornea's apex as a share of
    /// the iris radius, 0 to 1. The eye family stores it in place of `roughness`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f32>,
    /// Strength of skin reflections, independent of the diffusion distance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin_specular: Option<f32>,
}
const fn full() -> f32 {
    1.
}
const fn width() -> f32 {
    0.18
}
const fn dielectric() -> f32 {
    1.5
}
impl Default for Shading {
    fn default() -> Self {
        Self {
            family: Family::Standard,
            weight: full(),
            roughness: width(),
            ior: dielectric(),
            iris: None,
            depth: None,
            skin_specular: None,
        }
    }
}
impl Shading {
    pub fn valid(self) -> bool {
        let eye = self.family == Family::Eye;
        (0.0..=1.).contains(&self.weight)
            && (0.0..=1.).contains(&self.roughness)
            && (1.0..=2.5).contains(&self.ior)
            && self.iris.is_none_or(|v| eye && (0.05..=0.5).contains(&v))
            && self.depth.is_none_or(|v| eye && (0.0..=1.).contains(&v))
            && self
                .skin_specular
                .is_none_or(|v| self.family == Family::Skin && (0.0..=1.).contains(&v))
    }
    /// 24 bits packed in the upper bytes of the layer reference. The exact
    /// material identity survives the flat integer varying. Zero leaves the
    /// original shader path unchanged.
    pub fn packed(self) -> u32 {
        if self.family == Family::Standard || self.weight <= 0. {
            return 0;
        }
        let q = |v: f32| (v.clamp(0., 1.) * 127.).round() as u32;
        // An eye has no layer weight or roughness of its own: the cornea is
        // always smooth. Its two fields hold the iris instead. Skin takes
        // both lobe widths from the textured surface, so its width slot can
        // carry the specular factor.
        let (weight, roughness) = match self.family {
            Family::Eye => (self.iris.unwrap_or(IRIS) / 0.5, self.depth.unwrap_or(IRIS_DEPTH)),
            Family::Skin => (self.weight, self.skin_specular.unwrap_or(1.)),
            _ => (self.weight, self.roughness),
        };
        self.family as u32
            | (q(weight).max(1) << 3)
            | (q(roughness) << 10)
            | (q((self.ior - 1.) / 1.5) << 17)
    }
    /// Mean transmission at an oblique angle for light proxies and shadow
    /// visibility. Camera-facing reflectance is evaluated per fragment.
    pub fn transmission(self) -> f32 {
        if self.family == Family::Glass {
            let base = ((self.ior - 1.) / (self.ior + 1.)).powi(2);
            self.weight * (1. - base) * 0.91
        } else {
            0.
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skin_reflection_is_independent_of_scattering_and_ior() {
        let mut skin = Shading {
            family: Family::Skin,
            weight: 0.7,
            ..Default::default()
        };
        let original = skin.packed();
        let mask = 127 << 10;
        for (value, bits) in [(0., 0), (0.58, 74), (1., 127)] {
            skin.skin_specular = Some(value);
            assert!(skin.valid());
            assert_eq!(skin.packed() & mask, bits << 10);
            assert_eq!(skin.packed() & !mask, original & !mask);
        }
        skin.family = Family::Hair;
        assert!(!skin.valid());
        skin.family = Family::Skin;
        skin.skin_specular = Some(-0.01);
        assert!(!skin.valid());
    }
    #[test]
    fn packed_lobes_keep_their_id_and_do_not_alias_the_texture() {
        for (i, k) in FAMILIES.into_iter().enumerate() {
            let v: Shading = serde_json::from_value(
                serde_json::json!({"family":k,"weight":0.77,"roughness":0.85,"ior":2.5}),
            )
            .unwrap();
            let reference = (v.packed() << 8) | 128;
            assert_eq!(reference & 255, 128);
            assert_eq!(reference >> 8 & 7, i as u32);
            if i > 0 {
                assert_eq!(reference >> 25, 127);
            }
            if i > 0 && k != "eye" {
                assert_eq!(reference >> 11 & 127, 98);
                assert_eq!(
                    reference >> 18 & 127,
                    if v.family == Family::Skin { 127 } else { 108 }
                );
            }
            assert_eq!(v.transmission() > 0., k == "glass");
        }
        assert!(
            !Shading {
                ior: 0.,
                ..Default::default()
            }
            .valid()
        );
        assert!(serde_json::from_str::<Shading>(r#"{"family":"gem"}"#).is_err());
    }
    #[test]
    fn an_eye_packs_its_iris_in_place_of_weight_and_roughness() {
        let eye: Shading = serde_json::from_str(r#"{"family":"eye","iris":0.2,"depth":0.6,"ior":1.376}"#).unwrap();
        assert!(eye.valid());
        let bits = eye.packed();
        assert_eq!(bits & 7, 7);
        assert_eq!(bits >> 3 & 127, (0.4f32 * 127.).round() as u32);
        assert_eq!(bits >> 10 & 127, (0.6f32 * 127.).round() as u32);
        // Defaults stand for an adult human eye.
        let plain: Shading = serde_json::from_str(r#"{"family":"eye"}"#).unwrap();
        assert_eq!(plain.packed() >> 3 & 127, (IRIS / 0.5 * 127.).round() as u32);
        assert_eq!(plain.packed() >> 10 & 127, (IRIS_DEPTH * 127.).round() as u32);
        // The iris fields belong to the eye alone, within their ranges.
        let coat: Shading = serde_json::from_str(r#"{"family":"clearcoat","iris":0.2}"#).unwrap();
        assert!(!coat.valid());
        let wide: Shading = serde_json::from_str(r#"{"family":"eye","iris":0.7}"#).unwrap();
        assert!(!wide.valid());
    }
}
