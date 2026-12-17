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
}

pub const FAMILIES: [&str; 7] = [
    "standard",
    "clearcoat",
    "glass",
    "skin",
    "hair",
    "fabric",
    "foliage",
];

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
        }
    }
}
impl Shading {
    pub fn valid(self) -> bool {
        (0.0..=1.).contains(&self.weight)
            && (0.0..=1.).contains(&self.roughness)
            && (1.0..=2.5).contains(&self.ior)
    }
    /// 24 bits packed in the upper bytes of the layer reference. The exact
    /// material identity survives the flat integer varying. Zero leaves the
    /// original shader path unchanged.
    pub fn packed(self) -> u32 {
        if self.family == Family::Standard || self.weight <= 0. {
            return 0;
        }
        let q = |v: f32| (v.clamp(0., 1.) * 127.).round() as u32;
        self.family as u32
            | (q(self.weight).max(1) << 3)
            | (q(self.roughness) << 10)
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
                assert_eq!(reference >> 11 & 127, 98);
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
}
