//! Dynamic per-instance material slot overrides driven at simulation tick rate.
//!
//! Gameplay scripts and SDK behaviors can patch individual material slots on any
//! actor (by authored material name, piece index `"0"`..`"31"`, or wildcard `"*"`)
//! without splitting actors or duplicating assets.

use crate::{Result, valid_color, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum number of material override slots stored on a single actor.
pub const MAX_MATERIAL_OVERRIDES_PER_ACTOR: usize = 256;

/// Maximum byte length of a material slot key or camera texture identifier.
pub const MAX_MATERIAL_SLOT_LEN: usize = 256;

/// Authoritative per-slot runtime material overrides stored on `Presentation`.
///
/// Colors (`tint`, `emission_color`) are linear RGB. Numeric fields interpolate
/// smoothly across ticks; discrete bindings (`wetness_direct`, `render_target`) snap.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tint: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission_color: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wetness_direct: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_blend: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_blend_offset: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv_offset: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv_scale: Option<[f32; 2]>,
    /// Optional authored `RenderTarget` entity ID bound onto this material slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_target: Option<String>,
    /// Optional runtime override for top clearcoat slab weight in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coat_weight: Option<f32>,
    /// Optional runtime override for top clearcoat slab roughness in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub coat_roughness: Option<f32>,
    /// Optional runtime override for fuzz / sheen slab weight in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheen_weight: Option<f32>,
    /// Optional runtime override for fuzz / sheen slab roughness in `[0, 1]`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheen_roughness: Option<f32>,
    /// Optional runtime overrides for custom material named parameters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, crate::materials::ParamValue>,
}
crate::refill!(MaterialOverride {
    tint, emission, emission_color, opacity, roughness, metallic, wetness, wetness_direct, layer_blend, layer_blend_offset, uv_offset, uv_scale, render_target, coat_weight, coat_roughness, sheen_weight, sheen_roughness, params
});
crate::refill!(crate::materials::ParamValue);

/// The overrides of an actor by slot. A tick shares them with the one before until one changes.
pub type MaterialOverrides = crate::shared::Lent<BTreeMap<String, MaterialOverride>>;
pub(crate) fn no_overrides(slots: &MaterialOverrides) -> bool {
    slots.is_empty()
}

/// Validates a material slot selector key (`"*"`, piece index `"0"`..`"31"`,
/// or an authored material name like `"hands"` or `"screen"`).
pub fn valid_material_slot(slot: &str) -> bool {
    !slot.is_empty() && slot.len() <= MAX_MATERIAL_SLOT_LEN && !slot.chars().any(char::is_control)
}

/// Converts a `#RRGGBB` sRGB hex string into linear RGB using the engine's
/// standard gamma-2 curve (matching `arcade::parse_hex_tint`).
pub fn parse_hex_color(s: &str) -> Result<[f32; 3]> {
    if !valid_color(s) {
        return Err(format!("color {s:?} must be #RRGGBB or [r, g, b]"));
    }
    let hex = u32::from_str_radix(&s[1..], 16).map_err(|_| format!("invalid color {s:?}"))?;
    let linear = |shift: u32| {
        let c = ((hex >> shift) & 0xff) as f32 / 255.;
        c * c
    };
    Ok([linear(16), linear(8), linear(0)])
}

#[inline]
fn strip_neg_zero(v: &mut f32) {
    if *v == 0.0 {
        *v = 0.0;
    }
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn lerp_opt_f32(old: Option<f32>, cur: Option<f32>, t: f32) -> Option<f32> {
    match (old, cur) {
        (Some(a), Some(b)) => Some(lerp_f32(a, b, t)),
        (_, cur) => cur,
    }
}

#[inline]
fn lerp_opt_arr<const N: usize>(
    old: Option<[f32; N]>,
    cur: Option<[f32; N]>,
    t: f32,
) -> Option<[f32; N]> {
    match (old, cur) {
        (Some(a), Some(b)) => Some(std::array::from_fn(|i| lerp_f32(a[i], b[i], t))),
        (_, cur) => cur,
    }
}

impl MaterialOverride {
    /// Returns `true` when no override field is set.
    pub fn is_empty(&self) -> bool {
        self.tint.is_none()
            && self.emission.is_none()
            && self.emission_color.is_none()
            && self.opacity.is_none()
            && self.roughness.is_none()
            && self.metallic.is_none()
            && self.wetness.is_none()
            && self.wetness_direct.is_none()
            && self.layer_blend.is_none()
            && self.layer_blend_offset.is_none()
            && self.uv_offset.is_none()
            && self.uv_scale.is_none()
            && self.render_target.is_none()
            && self.coat_weight.is_none()
            && self.coat_roughness.is_none()
            && self.sheen_weight.is_none()
            && self.sheen_roughness.is_none()
            && self.params.is_empty()
    }

    /// Strips `-0.0` to `+0.0` across all float fields for deterministic
    /// hashing, serialization, and replay digests.
    pub fn canonicalize(&mut self) {
        if let Some(v) = &mut self.tint {
            for c in v {
                strip_neg_zero(c);
            }
        }
        if let Some(v) = &mut self.emission {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.emission_color {
            for c in v {
                strip_neg_zero(c);
            }
        }
        if let Some(v) = &mut self.opacity {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.roughness {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.metallic {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.wetness {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.layer_blend {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.layer_blend_offset {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.uv_offset {
            for c in v {
                strip_neg_zero(c);
            }
        }
        if let Some(v) = &mut self.uv_scale {
            for c in v {
                strip_neg_zero(c);
            }
        }
        if let Some(v) = &mut self.coat_weight {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.coat_roughness {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.sheen_weight {
            strip_neg_zero(v);
        }
        if let Some(v) = &mut self.sheen_roughness {
            strip_neg_zero(v);
        }
        for v in self.params.values_mut() {
            v.canonicalize();
        }
    }

    /// Validates all present override fields against deterministic bounds.
    pub fn validate(&self) -> Result<()> {
        if let Some(v) = self.tint {
            if !v.iter().all(|c| (0.0..=64.0).contains(c)) {
                return Err("tint components must be finite in [0, 64]".into());
            }
        }
        if let Some(v) = self.emission {
            if !(0.0..=1e4).contains(&v) {
                return Err("emission must be finite in [0, 10000]".into());
            }
        }
        if let Some(v) = self.emission_color {
            if !v.iter().all(|c| (0.0..=16.0).contains(c)) {
                return Err("emissionColor components must be finite in [0, 16]".into());
            }
        }
        if let Some(v) = self.opacity {
            if !(0.0..=1.0).contains(&v) {
                return Err("opacity must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.roughness {
            if !(0.0..=1.0).contains(&v) {
                return Err("roughness must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.metallic {
            if !(0.0..=1.0).contains(&v) {
                return Err("metallic must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.wetness {
            if !(0.0..=1.0).contains(&v) {
                return Err("wetness must be finite in [0, 1]".into());
            }
        }
        if self.layer_blend.is_some() && self.layer_blend_offset.is_some() {
            return Err("cannot set both layerBlend and layerBlendOffset on one slot".into());
        }
        if let Some(v) = self.layer_blend {
            if !(0.0..=1.0).contains(&v) {
                return Err("layerBlend must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.layer_blend_offset {
            if !(-1.0..=1.0).contains(&v) {
                return Err("layerBlendOffset must be finite in [-1, 1]".into());
            }
        }
        if let Some(v) = self.uv_offset {
            if !v.iter().all(|c| (-1000.0..=1000.0).contains(c)) {
                return Err("uvOffset components must be finite in [-1000, 1000]".into());
            }
        }
        if let Some(v) = self.uv_scale {
            if !v
                .iter()
                .all(|c| (-1000.0..=1000.0).contains(c) && c.abs() >= 1e-4)
            {
                return Err(
                    "uvScale components must be finite in [-1000, 1000] with |scale| >= 1e-4"
                        .into(),
                );
            }
        }
        if let Some(id) = &self.render_target {
            if id.len() > MAX_MATERIAL_SLOT_LEN || !valid_id(id) {
                return Err(format!(
                    "renderTarget {id:?} must be a valid identifier up to {MAX_MATERIAL_SLOT_LEN} characters"
                ));
            }
        }
        if let Some(v) = self.coat_weight {
            if !(0.0..=1.0).contains(&v) {
                return Err("coatWeight must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.coat_roughness {
            if !(0.0..=1.0).contains(&v) {
                return Err("coatRoughness must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.sheen_weight {
            if !(0.0..=1.0).contains(&v) {
                return Err("sheenWeight must be finite in [0, 1]".into());
            }
        }
        if let Some(v) = self.sheen_roughness {
            if !(0.0..=1.0).contains(&v) {
                return Err("sheenRoughness must be finite in [0, 1]".into());
            }
        }
        if self.params.len() > crate::materials::MAX_PARAMS_PER_MATERIAL {
            return Err(format!(
                "at most {} custom material params per slot (got {})",
                crate::materials::MAX_PARAMS_PER_MATERIAL,
                self.params.len()
            ));
        }
        for (name, val) in &self.params {
            if !crate::materials::valid_wgsl_ident(name) {
                return Err(format!("params.{name}: invalid material parameter name"));
            }
            val.validate_untyped()
                .map_err(|e| format!("params.{name}: {e}"))?;
        }
        Ok(())
    }

    /// Overwrites every field set in `patch` onto `self`.
    pub fn merge(&mut self, patch: &MaterialOverride) {
        if patch.tint.is_some() {
            self.tint = patch.tint;
        }
        if patch.emission.is_some() {
            self.emission = patch.emission;
        }
        if patch.emission_color.is_some() {
            self.emission_color = patch.emission_color;
        }
        if patch.opacity.is_some() {
            self.opacity = patch.opacity;
        }
        if patch.roughness.is_some() {
            self.roughness = patch.roughness;
        }
        if patch.metallic.is_some() {
            self.metallic = patch.metallic;
        }
        if patch.wetness.is_some() {
            self.wetness = patch.wetness;
        }
        if patch.wetness_direct.is_some() {
            self.wetness_direct = patch.wetness_direct;
        }
        if patch.layer_blend.is_some() {
            self.layer_blend = patch.layer_blend;
            self.layer_blend_offset = None;
        }
        if patch.layer_blend_offset.is_some() {
            self.layer_blend_offset = patch.layer_blend_offset;
            self.layer_blend = None;
        }
        if patch.uv_offset.is_some() {
            self.uv_offset = patch.uv_offset;
        }
        if patch.uv_scale.is_some() {
            self.uv_scale = patch.uv_scale;
        }
        if patch.render_target.is_some() {
            self.render_target = patch.render_target.clone();
        }
        if patch.coat_weight.is_some() {
            self.coat_weight = patch.coat_weight;
        }
        if patch.coat_roughness.is_some() {
            self.coat_roughness = patch.coat_roughness;
        }
        if patch.sheen_weight.is_some() {
            self.sheen_weight = patch.sheen_weight;
        }
        if patch.sheen_roughness.is_some() {
            self.sheen_roughness = patch.sheen_roughness;
        }
        for (k, v) in &patch.params {
            self.params.insert(k.clone(), v.clone());
        }
    }

    /// Smoothly interpolates numeric fields from `old` to `self` at fraction `alpha`;
    /// discrete bindings (`wetness_direct`, `render_target`) snap to `self`.
    pub fn interpolated(&self, old: &MaterialOverride, alpha: f32) -> MaterialOverride {
        if alpha >= 1.0 {
            return self.clone();
        }
        let params = if self.params.is_empty() {
            BTreeMap::new()
        } else {
            self.params
                .iter()
                .map(|(k, cur)| {
                    let val = match old.params.get(k) {
                        Some(prev) => {
                            crate::materials::ParamValue::interpolate_untyped(prev, cur, alpha)
                        }
                        None => {
                            let mut c = cur.clone();
                            c.canonicalize();
                            c
                        }
                    };
                    (k.clone(), val)
                })
                .collect()
        };
        let mut out = MaterialOverride {
            tint: lerp_opt_arr(old.tint, self.tint, alpha),
            emission: lerp_opt_f32(old.emission, self.emission, alpha),
            emission_color: lerp_opt_arr(old.emission_color, self.emission_color, alpha),
            opacity: lerp_opt_f32(old.opacity, self.opacity, alpha),
            roughness: lerp_opt_f32(old.roughness, self.roughness, alpha),
            metallic: lerp_opt_f32(old.metallic, self.metallic, alpha),
            wetness: lerp_opt_f32(old.wetness, self.wetness, alpha),
            wetness_direct: self.wetness_direct,
            layer_blend: lerp_opt_f32(old.layer_blend, self.layer_blend, alpha),
            layer_blend_offset: lerp_opt_f32(old.layer_blend_offset, self.layer_blend_offset, alpha),
            uv_offset: lerp_opt_arr(old.uv_offset, self.uv_offset, alpha),
            uv_scale: lerp_opt_arr(old.uv_scale, self.uv_scale, alpha),
            render_target: self.render_target.clone(),
            coat_weight: lerp_opt_f32(old.coat_weight, self.coat_weight, alpha),
            coat_roughness: lerp_opt_f32(old.coat_roughness, self.coat_roughness, alpha),
            sheen_weight: lerp_opt_f32(old.sheen_weight, self.sheen_weight, alpha),
            sheen_roughness: lerp_opt_f32(old.sheen_roughness, self.sheen_roughness, alpha),
            params,
        };
        out.canonicalize();
        out
    }
}

/// Validates an actor's entire material override map (slot count, slot keys, and values).
pub fn validate_material_overrides(map: &BTreeMap<String, MaterialOverride>) -> Result<()> {
    if map.len() > MAX_MATERIAL_OVERRIDES_PER_ACTOR {
        return Err(format!(
            "at most {MAX_MATERIAL_OVERRIDES_PER_ACTOR} material overrides per actor (got {})",
            map.len()
        ));
    }
    for (slot, entry) in map {
        if !valid_material_slot(slot) {
            return Err(format!("invalid material override slot {slot:?}"));
        }
        entry
            .validate()
            .map_err(|e| format!("materials.{slot}: {e}"))?;
    }
    Ok(())
}

/// Interpolates every active slot in `current` against its previous-tick entry in `old`.
pub fn interpolate_material_overrides(current: &MaterialOverrides, old: &MaterialOverrides, alpha: f32) -> MaterialOverrides {
    // Most actors keep theirs, and then both are the same value in memory.
    if alpha >= 1.0 || current.is_empty() || current == old {
        return current.clone();
    }
    current
        .iter()
        .map(|(slot, cur)| {
            let value = match old.get(slot) {
                Some(prev) => cur.interpolated(prev, alpha),
                None => cur.clone(),
            };
            (slot.clone(), value)
        })
        .collect::<BTreeMap<_, _>>()
        .into()
}

fn deserialize_patch_field<'de, T, D>(
    d: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: serde::Deserializer<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

fn deserialize_patch_color<'de, D>(
    d: D,
) -> std::result::Result<Option<Option<[f32; 3]>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct ColorPatchVisitor;
    impl<'de> serde::de::Visitor<'de> for ColorPatchVisitor {
        type Value = Option<Option<[f32; 3]>>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("null, a #RRGGBB color string, or [r, g, b] linear RGB array")
        }
        fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(Some(None))
        }
        fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Self::Value, E> {
            Ok(Some(None))
        }
        fn visit_some<D: serde::Deserializer<'de>>(
            self,
            d: D,
        ) -> std::result::Result<Self::Value, D::Error> {
            deserialize_patch_color(d)
        }
        fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Self::Value, E> {
            parse_hex_color(v).map(|c| Some(Some(c))).map_err(E::custom)
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let Some(r) = seq.next_element::<f32>()? else {
                return Err(serde::de::Error::invalid_length(0, &self));
            };
            let Some(g) = seq.next_element::<f32>()? else {
                return Err(serde::de::Error::invalid_length(1, &self));
            };
            let Some(b) = seq.next_element::<f32>()? else {
                return Err(serde::de::Error::invalid_length(2, &self));
            };
            if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                return Err(serde::de::Error::invalid_length(4, &self));
            }
            Ok(Some(Some([r, g, b])))
        }
    }
    d.deserialize_any(ColorPatchVisitor)
}

/// Incremental patch accepted by `Change.materials` in gameplay step outputs.
///
/// - Omitted field (`None`): keeps existing slot value unchanged.
/// - Explicit `null` (`Some(None)`): clears that sub-field back to authored default.
/// - Explicit value (`Some(Some(v))`): updates that sub-field.
/// - `tint` and `emissionColor` accept either `#RRGGBB` hex strings or linear `[r, g, b]` arrays.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MaterialOverridePatch {
    #[serde(default, deserialize_with = "deserialize_patch_color")]
    pub tint: Option<Option<[f32; 3]>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub emission: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_color")]
    pub emission_color: Option<Option<[f32; 3]>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub opacity: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub roughness: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub metallic: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub wetness: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub wetness_direct: Option<Option<bool>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub layer_blend: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub layer_blend_offset: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub uv_offset: Option<Option<[f32; 2]>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub uv_scale: Option<Option<[f32; 2]>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub render_target: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub coat_weight: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub coat_roughness: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub sheen_weight: Option<Option<f32>>,
    #[serde(default, deserialize_with = "deserialize_patch_field")]
    pub sheen_roughness: Option<Option<f32>>,
    #[serde(default)]
    pub params: Option<BTreeMap<String, Option<crate::materials::ParamValue>>>,
}

impl MaterialOverridePatch {
    /// Applies this patch in place onto `target` and canonicalizes float zeros.
    pub fn apply(self, target: &mut MaterialOverride) -> Result<()> {
        if self.layer_blend.flatten().is_some() && self.layer_blend_offset.flatten().is_some() {
            return Err("cannot set both layerBlend and layerBlendOffset in the same patch".into());
        }
        if let Some(v) = self.tint {
            target.tint = v;
        }
        if let Some(v) = self.emission {
            target.emission = v;
        }
        if let Some(v) = self.emission_color {
            target.emission_color = v;
        }
        if let Some(v) = self.opacity {
            target.opacity = v;
        }
        if let Some(v) = self.roughness {
            target.roughness = v;
        }
        if let Some(v) = self.metallic {
            target.metallic = v;
        }
        if let Some(v) = self.wetness {
            target.wetness = v;
        }
        if let Some(v) = self.wetness_direct {
            target.wetness_direct = v;
        }
        if let Some(v) = self.layer_blend {
            target.layer_blend = v;
            if v.is_some() {
                target.layer_blend_offset = None;
            }
        }
        if let Some(v) = self.layer_blend_offset {
            target.layer_blend_offset = v;
            if v.is_some() {
                target.layer_blend = None;
            }
        }
        if let Some(v) = self.uv_offset {
            target.uv_offset = v;
        }
        if let Some(v) = self.uv_scale {
            target.uv_scale = v;
        }
        if let Some(v) = self.render_target {
            target.render_target = v;
        }
        if let Some(v) = self.coat_weight {
            target.coat_weight = v;
        }
        if let Some(v) = self.coat_roughness {
            target.coat_roughness = v;
        }
        if let Some(v) = self.sheen_weight {
            target.sheen_weight = v;
        }
        if let Some(v) = self.sheen_roughness {
            target.sheen_roughness = v;
        }
        if let Some(params) = self.params {
            for (k, v) in params {
                if !crate::materials::valid_wgsl_ident(&k) {
                    return Err(format!("params.{k}: invalid material parameter name"));
                }
                match v {
                    Some(val) => {
                        target.params.insert(k, val);
                    }
                    None => {
                        target.params.remove(&k);
                    }
                }
            }
        }
        target.canonicalize();
        Ok(())
    }
}

/// Applies a map of slot edits (`null` removes the slot, object merges fields)
/// onto `target`, enforcing slot key, slot count, and field validation.
pub fn apply_material_edits(
    target: &mut BTreeMap<String, MaterialOverride>,
    edits: BTreeMap<String, Option<MaterialOverridePatch>>,
) -> Result<()> {
    for (slot, edit) in edits {
        if !valid_material_slot(&slot) {
            return Err(format!("invalid material override slot {slot:?}"));
        }
        match edit {
            None => {
                target.remove(&slot);
            }
            Some(patch) => {
                let mut entry = target.get(&slot).cloned().unwrap_or_default();
                patch
                    .apply(&mut entry)
                    .map_err(|e| format!("materials.{slot}: {e}"))?;
                if entry.is_empty() {
                    target.remove(&slot);
                } else {
                    entry
                        .validate()
                        .map_err(|e| format!("materials.{slot}: {e}"))?;
                    target.insert(slot, entry);
                }
            }
        }
    }
    validate_material_overrides(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn material_override_validation_bounds_and_canonicalization() {
        let mut ok = MaterialOverride {
            tint: Some([-0.0, 0.5, 1.0]),
            emission: Some(2.5),
            emission_color: Some([0.0, 4.0, 16.0]),
            opacity: Some(0.75),
            roughness: Some(0.2),
            metallic: Some(0.8),
            wetness: Some(0.9),
            wetness_direct: Some(true),
            layer_blend: Some(0.4),
            layer_blend_offset: None,
            uv_offset: Some([-0.0, 12.5]),
            uv_scale: Some([2.0, -1.0]),
            render_target: Some("cctv_cam-1".into()),
            coat_weight: Some(0.75),
            coat_roughness: Some(0.1),
            sheen_weight: Some(0.45),
            sheen_roughness: Some(0.6),
            params: BTreeMap::new(),
        };
        ok.validate().unwrap();
        assert!(!ok.is_empty());
        ok.canonicalize();
        assert!(!ok.tint.unwrap()[0].is_sign_negative());
        assert!(!ok.uv_offset.unwrap()[0].is_sign_negative());

        // Round-trip serialization preserves exact camelCase schema.
        let encoded = serde_json::to_value(&ok).unwrap();
        assert_eq!(encoded["emissionColor"], json!([0.0, 4.0, 16.0]));
        assert_eq!(encoded["wetnessDirect"], json!(true));
        assert_eq!(encoded["layerBlend"], json!(0.4f32));
        assert_eq!(encoded["uvOffset"], json!([0.0, 12.5]));
        assert_eq!(encoded["uvScale"], json!([2.0, -1.0]));
        assert_eq!(encoded["renderTarget"], json!("cctv_cam-1"));
        let decoded: MaterialOverride = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, ok);

        // Empty override serializes to `{}`.
        let empty = MaterialOverride::default();
        assert!(empty.is_empty());
        assert_eq!(serde_json::to_value(&empty).unwrap(), json!({}));

        // Invalid bounds are rejected.
        let bad_cases = [
            MaterialOverride { tint: Some([-0.1, 0.5, 0.5]), ..Default::default() },
            MaterialOverride { tint: Some([65.0, 0.0, 0.0]), ..Default::default() },
            MaterialOverride { tint: Some([f32::NAN, 0.0, 0.0]), ..Default::default() },
            MaterialOverride { emission: Some(-0.1), ..Default::default() },
            MaterialOverride { emission: Some(10_001.0), ..Default::default() },
            MaterialOverride { emission_color: Some([17.0, 0.0, 0.0]), ..Default::default() },
            MaterialOverride { emission_color: Some([-1.0, 0.0, 0.0]), ..Default::default() },
            MaterialOverride { opacity: Some(1.01), ..Default::default() },
            MaterialOverride { roughness: Some(-0.01), ..Default::default() },
            MaterialOverride { metallic: Some(f32::INFINITY), ..Default::default() },
            MaterialOverride { wetness: Some(1.5), ..Default::default() },
            MaterialOverride { layer_blend: Some(1.1), ..Default::default() },
            MaterialOverride { layer_blend_offset: Some(-1.1), ..Default::default() },
            MaterialOverride { layer_blend: Some(0.5), layer_blend_offset: Some(0.1), ..Default::default() },
            MaterialOverride { uv_offset: Some([1001.0, 0.0]), ..Default::default() },
            MaterialOverride { uv_scale: Some([0.0, 1.0]), ..Default::default() },
            MaterialOverride { uv_scale: Some([1e-5, 1.0]), ..Default::default() },
            MaterialOverride { uv_scale: Some([1001.0, 1.0]), ..Default::default() },
            MaterialOverride { render_target: Some("".into()), ..Default::default() },
            MaterialOverride { render_target: Some("bad space".into()), ..Default::default() },
            MaterialOverride { render_target: Some("a".repeat(257)), ..Default::default() },
            MaterialOverride { coat_weight: Some(-0.01), ..Default::default() },
            MaterialOverride { coat_weight: Some(1.01), ..Default::default() },
            MaterialOverride { coat_roughness: Some(f32::NAN), ..Default::default() },
            MaterialOverride { sheen_weight: Some(1.5), ..Default::default() },
            MaterialOverride { sheen_roughness: Some(-0.2), ..Default::default() },
        ];
        for bad in bad_cases {
            assert!(bad.validate().is_err(), "expected invalid: {bad:?}");
        }
    }

    #[test]
    fn patch_supports_hex_and_linear_colors_merge_and_null_clear() {
        let mut map = BTreeMap::new();
        let edits: BTreeMap<String, Option<MaterialOverridePatch>> = serde_json::from_value(json!({
            "hands": {
                "tint": "#ff8000",
                "emissionColor": "#00ff40",
                "emission": 3.0,
                "wetness": 0.85,
                "wetnessDirect": true,
                "layerBlend": 0.6,
                "uvOffset": [0.25, -0.5],
                "renderTarget": "wrist_cam"
            },
            "*": { "roughness": 0.4 }
        }))
        .unwrap();
        apply_material_edits(&mut map, edits).unwrap();
        let hands = &map["hands"];
        let g128 = (128.0 / 255.0_f32).powi(2);
        let b64 = (64.0 / 255.0_f32).powi(2);
        assert!((hands.tint.unwrap()[0] - 1.0).abs() < 1e-6);
        assert!((hands.tint.unwrap()[1] - g128).abs() < 1e-6);
        assert!(hands.tint.unwrap()[2].abs() < 1e-6);
        assert!(hands.emission_color.unwrap()[0].abs() < 1e-6);
        assert!((hands.emission_color.unwrap()[1] - 1.0).abs() < 1e-6);
        assert!((hands.emission_color.unwrap()[2] - b64).abs() < 1e-6);
        assert_eq!(hands.wetness, Some(0.85));
        assert_eq!(hands.wetness_direct, Some(true));
        assert_eq!(hands.layer_blend, Some(0.6));
        assert_eq!(hands.render_target.as_deref(), Some("wrist_cam"));

        // Partial patch merges without wiping untouched fields, and explicit null clears one sub-field.
        let patch2: BTreeMap<String, Option<MaterialOverridePatch>> = serde_json::from_value(json!({
            "hands": {
                "tint": [0.5, 0.25, 0.125],
                "emissionColor": null,
                "metallic": 0.3,
                "layerBlendOffset": -0.25
            },
            "*": null
        }))
        .unwrap();
        apply_material_edits(&mut map, patch2).unwrap();
        assert!(!map.contains_key("*"));
        let hands = &map["hands"];
        assert_eq!(hands.tint, Some([0.5, 0.25, 0.125]));
        assert_eq!(hands.emission_color, None);
        assert_eq!(hands.emission, Some(3.0));
        assert_eq!(hands.wetness, Some(0.85));
        assert_eq!(hands.metallic, Some(0.3));
        assert_eq!(hands.layer_blend, None);
        assert_eq!(hands.layer_blend_offset, Some(-0.25));
        assert_eq!(hands.render_target.as_deref(), Some("wrist_cam"));

        // Clearing every remaining field removes the slot cleanly.
        let clear_all: BTreeMap<String, Option<MaterialOverridePatch>> = serde_json::from_value(json!({
            "hands": null
        }))
        .unwrap();
        apply_material_edits(&mut map, clear_all).unwrap();
        assert!(map.is_empty());

        // Reject unknown fields and malformed hex strings.
        assert!(serde_json::from_value::<MaterialOverridePatch>(json!({"bogus": 1})).is_err());
        assert!(serde_json::from_value::<MaterialOverridePatch>(json!({"tint": "red"})).is_err());
        assert!(serde_json::from_value::<MaterialOverridePatch>(json!({"emissionColor": "#fff"})).is_err());
    }

    #[test]
    fn interpolation_lerps_numerics_and_snaps_camera_texture() {
        let old = MaterialOverride {
            tint: Some([1.0, 1.0, 1.0]),
            emission: Some(0.0),
            emission_color: Some([0.0, 0.0, 1.0]),
            opacity: Some(1.0),
            roughness: Some(0.8),
            metallic: Some(0.0),
            wetness: Some(0.0),
            wetness_direct: Some(false),
            layer_blend: Some(0.0),
            layer_blend_offset: None,
            uv_offset: Some([0.0, 0.0]),
            uv_scale: Some([1.0, 1.0]),
            render_target: Some("cam_a".into()),
            coat_weight: Some(0.0),
            coat_roughness: Some(0.6),
            sheen_weight: Some(0.2),
            sheen_roughness: Some(0.8),
            params: BTreeMap::new(),
        };
        let cur = MaterialOverride {
            tint: Some([0.0, 0.5, 0.5]),
            emission: Some(4.0),
            emission_color: Some([1.0, 0.0, 0.0]),
            opacity: Some(0.5),
            roughness: Some(0.2),
            metallic: Some(1.0),
            wetness: Some(1.0),
            wetness_direct: Some(true),
            layer_blend: Some(0.8),
            layer_blend_offset: None,
            uv_offset: Some([0.4, -0.2]),
            uv_scale: Some([3.0, 5.0]),
            render_target: Some("cam_b".into()),
            coat_weight: Some(1.0),
            coat_roughness: Some(0.2),
            sheen_weight: Some(1.0),
            sheen_roughness: Some(0.4),
            params: BTreeMap::new(),
        };
        let mid = cur.interpolated(&old, 0.25);
        assert_eq!(mid.tint, Some([0.75, 0.875, 0.875]));
        assert_eq!(mid.emission, Some(1.0));
        assert_eq!(mid.emission_color, Some([0.25, 0.0, 0.75]));
        assert_eq!(mid.opacity, Some(0.875));
        assert!((mid.roughness.unwrap() - 0.65).abs() < 1e-6);
        assert_eq!(mid.metallic, Some(0.25));
        assert_eq!(mid.wetness, Some(0.25));
        assert_eq!(mid.wetness_direct, Some(true));
        assert!((mid.layer_blend.unwrap() - 0.2).abs() < 1e-6);
        assert!((mid.uv_offset.unwrap()[0] - 0.1).abs() < 1e-6);
        assert!((mid.uv_offset.unwrap()[1] - -0.05).abs() < 1e-6);
        assert_eq!(mid.uv_scale, Some([1.5, 2.0]));
        assert_eq!(mid.render_target.as_deref(), Some("cam_b"));
        assert!((mid.coat_weight.unwrap() - 0.25).abs() < 1e-6);
        assert!((mid.coat_roughness.unwrap() - 0.5).abs() < 1e-6);
        assert!((mid.sheen_weight.unwrap() - 0.4).abs() < 1e-6);
        assert!((mid.sheen_roughness.unwrap() - 0.7).abs() < 1e-6);
    }

    #[test]
    fn slot_limits_and_key_validation() {
        let mut map = BTreeMap::new();
        for i in 0..MAX_MATERIAL_OVERRIDES_PER_ACTOR {
            map.insert(
                format!("slot_{i}"),
                MaterialOverride {
                    wetness: Some(0.5),
                    ..Default::default()
                },
            );
        }
        validate_material_overrides(&map).unwrap();
        map.insert(
            "overflow".into(),
            MaterialOverride {
                wetness: Some(0.5),
                ..Default::default()
            },
        );
        assert!(validate_material_overrides(&map).is_err());

        assert!(valid_material_slot("*"));
        assert!(valid_material_slot("0"));
        assert!(valid_material_slot("hands"));
        assert!(valid_material_slot("Mat.001 Left"));
        assert!(!valid_material_slot(""));
        assert!(!valid_material_slot("bad\nkey"));
        assert!(valid_material_slot(&"x".repeat(256)));
        assert!(!valid_material_slot(&"x".repeat(257)));
    }
}
