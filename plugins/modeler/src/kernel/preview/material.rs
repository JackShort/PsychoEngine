//! A material reduced to what a small studio picture can show. Unknown names
//! fall back to neutral clay instead of failing, because a preview must always
//! appear. The exported material is decided elsewhere.
use crate::kernel::doc::Material;
use glam::Vec3;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Linear, like every colour here.
    pub color: Vec3,
    pub metal: f32,
    pub roughness: f32,
    pub glow: Vec3,
    /// Below one the material is seen through, like glass.
    pub opacity: f32,
}

/// The opacity of glass that sets none. The exporter uses the same.
pub const GLASS: f32 = 0.1;

/// Word, sRGB colour, metal, roughness. The first one that the preset or the
/// name has as a whole word wins, so in "red paint" the paint does.
/// Metal colours follow published reflectance at normal incidence.
const KNOWN: &[(&str, u32, f32, f32)] = &[
    ("gunmetal", 0x6a6e75, 1., 0.42),
    ("blued", 0x465063, 1., 0.35),
    ("parkerized", 0x5f635f, 1., 0.6),
    ("anodized", 0x54575d, 1., 0.45),
    ("anodised", 0x54575d, 1., 0.45),
    ("stainless", 0xd3cfc9, 1., 0.3),
    ("blacksteel", 0x54575d, 1., 0.45),
    ("steel", 0xc0c2c4, 1., 0.36),
    ("chrome", 0xd1d5d7, 1., 0.05),
    ("aluminium", 0xf5f6f6, 1., 0.48),
    ("aluminum", 0xf5f6f6, 1., 0.48),
    ("titanium", 0xa9a199, 1., 0.4),
    ("castiron", 0x6f7074, 1., 0.65),
    ("iron", 0xa3a19f, 1., 0.5),
    ("silver", 0xfbf9f5, 1., 0.18),
    ("brass", 0xd9b45c, 1., 0.3),
    ("bronze", 0xb08150, 1., 0.38),
    ("copper", 0xdc9478, 1., 0.32),
    ("gold", 0xf0c05a, 1., 0.25),
    ("rust", 0x7a4429, 0.1, 0.9),
    ("metal", 0xa8aaad, 1., 0.42),
    ("rubber", 0x26262a, 0., 0.85),
    ("polymer", 0x333538, 0., 0.6),
    ("plastic", 0x54575c, 0., 0.45),
    ("carbon", 0x26282b, 0., 0.35),
    ("walnut", 0x5e3d28, 0., 0.55),
    ("oak", 0xa57e52, 0., 0.6),
    ("wood", 0xa07850, 0., 0.6),
    ("leather", 0x63402a, 0., 0.65),
    ("glass", 0x9fb6bd, 0., 0.05),
    ("concrete", 0x8d8b86, 0., 0.9),
    ("plaster", 0xd9d2c3, 0., 0.88),
    ("rooftile", 0xa1583c, 0., 0.82),
    ("foliage", 0x4d6b2f, 0., 0.55),
    ("stone", 0x85827b, 0., 0.85),
    ("rock", 0x7a766f, 0., 0.9),
    ("brick", 0x8f4f3c, 0., 0.9),
    ("ceramic", 0xe4e2dc, 0., 0.2),
    ("porcelain", 0xeeece6, 0., 0.12),
    ("enamel", 0xd8d8d4, 0., 0.2),
    ("fabric", 0x6f7378, 0., 0.95),
    ("cloth", 0x6f7378, 0., 0.95),
    ("skin", 0xc9967a, 0., 0.55),
    ("bone", 0xd8cdb4, 0., 0.6),
    ("paint", 0xa9adb0, 0., 0.4),
    ("lamp", 0xfff1d0, 0., 0.4),
    ("black", 0x222326, 0., 0.5),
    ("white", 0xe8e8e6, 0., 0.5),
    ("grey", 0x85878a, 0., 0.5),
    ("gray", 0x85878a, 0., 0.5),
    ("red", 0xb3382c, 0., 0.45),
    ("orange", 0xd9782a, 0., 0.45),
    ("yellow", 0xe0b83a, 0., 0.45),
    ("green", 0x4c7a45, 0., 0.45),
    ("olive", 0x5d6040, 0., 0.55),
    ("tan", 0xb59c74, 0., 0.55),
    ("sand", 0xc2ad84, 0., 0.7),
    ("blue", 0x355f9c, 0., 0.45),
    ("purple", 0x6a4a92, 0., 0.45),
    ("brown", 0x6b4a33, 0., 0.55),
];

/// The words of a name in lower case: `DarkSteel_2` has "dark" and "steel".
fn words(s: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut before = ' ';
    for c in s.chars() {
        if !c.is_alphabetic() || c.is_uppercase() && before.is_lowercase() {
            out.push(String::new());
        }
        if c.is_alphabetic() {
            out.last_mut().expect("starts with one").extend(c.to_lowercase());
        }
        before = c;
    }
    out.retain(|w| !w.is_empty());
    out
}
/// The first known surface that `s` names, also as a plural or in two words,
/// as in "bricks" and "cast iron". A part of a word names nothing.
fn known(s: &str) -> Option<&'static (&'static str, u32, f32, f32)> {
    let words = words(s);
    let names = |w: &str, k: &str| w == k || w.strip_suffix('s') == Some(k);
    KNOWN.iter().find(|k| words.iter().any(|w| names(w, k.0)) || words.windows(2).any(|w| names(&w.concat(), k.0)))
}

impl Look {
    pub fn clear(&self) -> bool {
        self.opacity < 0.95
    }
    pub fn clay() -> Self {
        Self { color: hex(0xb4b2ad), metal: 0., roughness: 0.6, glow: Vec3::ZERO, opacity: 1. }
    }
    pub fn of(m: &Material) -> Self {
        let find = |s: &str| {
            known(s).map(|&(_, c, metal, roughness)| Self {
                color: hex(c),
                metal,
                roughness,
                glow: Vec3::ZERO,
                opacity: if metal == 0. && roughness < 0.06 { GLASS } else { 1. },
            })
        };
        if m.shared.is_some() {
            return m.stand_in.unwrap_or_else(Self::clay);
        }
        let mut out = m.preset.as_deref().and_then(find).or_else(|| find(&m.name)).unwrap_or_else(Self::clay);
        let get = |names: &[&str]| names.iter().find_map(|n| m.settings.get(*n));
        let number = |names: &[&str]| get(names).and_then(Value::as_f64).map(|x| x.clamp(0., 1.) as f32);
        if let Some(c) = get(&["color", "colour", "baseColor", "albedo", "tint"]).and_then(color) {
            out.color = c;
        }
        if let Some(x) = number(&["metal", "metallic", "metalness"]) {
            out.metal = x;
        }
        if let Some(x) = number(&["roughness", "rough"]) {
            out.roughness = x;
        }
        if let Some(x) = number(&["opacity"]) {
            out.opacity = x;
        }
        if let Some(c) = get(&["emissive", "emission", "glow"]).and_then(color) {
            let strength = get(&["emissiveStrength", "strength", "intensity"]).and_then(Value::as_f64).unwrap_or(1.);
            out.glow = c * strength.clamp(0., 4.) as f32;
        }
        out
    }
}

/// `"#4a4e54"`, a known word, `[r, g, b]` from 0 to 1 in linear light, or a
/// single grey level.
fn color(v: &Value) -> Option<Vec3> {
    match v {
        Value::String(s) => {
            let digits = s.trim_start_matches('#');
            if digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
                return u32::from_str_radix(digits, 16).ok().map(hex);
            }
            if digits.len() == 3 && s.starts_with('#') {
                let n = u32::from_str_radix(digits, 16).ok()?;
                return Some(hex((n >> 8 & 15) * 0x11_0000 + (n >> 4 & 15) * 0x1100 + (n & 15) * 0x11));
            }
            known(s).map(|k| hex(k.1))
        }
        Value::Array(a) => {
            let x: Vec<f32> = a.iter().filter_map(Value::as_f64).map(|x| x.clamp(0., 1.) as f32).collect();
            (x.len() >= 3).then(|| Vec3::new(x[0], x[1], x[2]))
        }
        Value::Number(n) => n.as_f64().map(|x| Vec3::splat(x.clamp(0., 1.) as f32)),
        _ => None,
    }
}

pub fn hex(c: u32) -> Vec3 {
    Vec3::from_array([c >> 16 & 255, c >> 8 & 255, c & 255].map(|x| linear(x as f32 / 255.)))
}
pub fn linear(x: f32) -> f32 {
    if x <= 0.04045 { x / 12.92 } else { libm::powf((x + 0.055) / 1.055, 2.4) }
}
pub fn encode(x: f32) -> f32 {
    let x = x.clamp(0., 1.);
    if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * libm::powf(x, 1. / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn made(name: &str, preset: Option<&str>, settings: Value) -> Look {
        let settings = settings.as_object().cloned().unwrap_or_default();
        Look::of(&Material { name: name.into(), preset: preset.map(Into::into), settings, ..Material::default() })
    }
    #[test]
    fn settings_beat_the_preset_and_the_preset_beats_the_name() {
        let steel = made("body", Some("steel"), Value::Null);
        assert!(steel.metal == 1. && steel.color.x > 0.3);
        assert_eq!(made("rubber grip", Some("steel"), Value::Null), steel);
        let red =
            made("x", Some("Brushed Steel"), serde_json::json!({"color": "#ff0000", "metal": 0, "roughness": 0.9}));
        assert_eq!((red.color, red.metal, red.roughness), (Vec3::X, 0., 0.9));
        assert_eq!(made("mystery", None, Value::Null), Look::clay());
    }
    #[test]
    fn a_name_gives_a_look_by_whole_words() {
        let named = |n: &str| made(n, None, Value::Null);
        // Each hides a known word: red, tan, red, tan, gold, oak, iron, rust.
        for plain in ["weathered", "standard", "layered", "tank", "marigold", "cloak", "environment", "trusted", "m1", "body"] {
            assert_eq!(named(plain), Look::clay(), "{plain}");
        }
        for (name, like) in [("red_paint", "paint"), ("DarkSteel", "steel"), ("steel2", "steel"), ("cast iron", "castiron"), ("cast_iron", "castiron"),
            ("old-bricks", "brick"), ("Anodized", "anodised"), ("aluminum", "aluminium"), ("blued steel", "blued"), ("GOLD", "gold")] {
            assert_eq!(named(name), named(like), "{name}");
            assert_ne!(named(name), Look::clay(), "{name}");
        }
    }
    #[test]
    fn colours_survive_the_round_trip() {
        for i in 0..=255u8 {
            assert_eq!((encode(linear(f32::from(i) / 255.)) * 255.).round() as u8, i);
        }
        assert_eq!(color(&serde_json::json!("#f00")), Some(Vec3::X));
        assert_eq!(color(&serde_json::json!([0.5, 0.25, 1.0])), Some(Vec3::new(0.5, 0.25, 1.)));
    }
}
