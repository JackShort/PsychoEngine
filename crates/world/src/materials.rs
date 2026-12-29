//! First-class programmable & PBR material assets, material instances, reusable
//! WGSL material functions, and deterministic named parameter values.

use crate::{Project, Result, valid_color, valid_id};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub mod presets;
pub mod shader;
#[cfg(feature = "compiler")]
pub mod bake;

pub use shader::{
    CompiledMasterShader, MAX_CUSTOM_MATERIALS, MAX_MATERIAL_FUNCTIONS, MAX_MATERIAL_PARAMS_VEC4,
    MAX_REPEAT_ITERATIONS, MasterBindingUsage, ParamLayout, ParamSlot, apply_custom_materials,
    apply_single_custom_material, bake_shader_wgsl, compile_master_shader, surface_bends_scene,
    has_programmable_materials, layout_params, master_indices, master_shader_fingerprint,
    master_shader_fingerprint_parts, pack_instance_params,
};
#[cfg(feature = "compiler")]
pub use shader::{
    check_function, is_function_vertex_safe, shader_warnings, validate_function, validate_material,
    validate_project_materials,
};
#[cfg(feature = "compiler")]
pub use bake::{BakeInputSurface, BakeOptions, BakedSurface, bake_material};

/// Maximum number of declared parameters per `MaterialAsset` (and per runtime slot).
pub const MAX_PARAMS_PER_MATERIAL: usize = 16;

/// Maximum byte length of an authored WGSL material function, surface, or mask body.
pub const MAX_MATERIAL_SOURCE_BYTES: usize = 256 * 1024;

/// Blending mode controlling pipeline routing and alpha clipping for a material.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum BlendMode {
    #[default]
    Opaque,
    Masked,
    Translucent,
}

fn is_opaque(mode: &BlendMode) -> bool {
    *mode == BlendMode::Opaque
}

/// Typed kind of a named parameter declared on a `MaterialAsset`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum ParamKind {
    Scalar,
    Vec2,
    Vec3,
    Vec4,
    Color,
    Surface,
}

impl ParamKind {
    /// Number of `f32` lanes occupied by a parameter of this kind when packed
    /// into `vec4f` slots (`Surface` carries a texture/layer index lane).
    pub const fn lane_width(self) -> usize {
        match self {
            Self::Scalar | Self::Surface => 1,
            Self::Vec2 => 2,
            Self::Vec3 | Self::Color => 3,
            Self::Vec4 => 4,
        }
    }
}

/// Concrete value for a named material parameter (authored default, instance
/// override, or 60 Hz runtime override).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ParamValue {
    Scalar(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Vec4([f32; 4]),
    Text(String),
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

impl ParamValue {
    /// Normalizes `-0.0` to `+0.0` across all float components for deterministic
    /// serialization, hashing, and replay digests.
    pub fn canonicalize(&mut self) {
        match self {
            Self::Scalar(v) => strip_neg_zero(v),
            Self::Vec2(v) => {
                for c in v {
                    strip_neg_zero(c);
                }
            }
            Self::Vec3(v) => {
                for c in v {
                    strip_neg_zero(c);
                }
            }
            Self::Vec4(v) => {
                for c in v {
                    strip_neg_zero(c);
                }
            }
            Self::Text(_) => {}
        }
    }

    /// Validates this value against an expected `ParamKind` and optional numeric
    /// `min`/`max` bounds.
    pub fn validate_as(&self, kind: ParamKind, min: Option<f32>, max: Option<f32>) -> Result<()> {
        let check_scalar = |v: f32| -> Result<()> {
            if !v.is_finite() || v.abs() > 1.0e6 {
                return Err("material parameter value must be finite within ±1e6".into());
            }
            if let Some(lo) = min
                && v < lo
            {
                return Err(format!("material parameter value {v} is below min {lo}"));
            }
            if let Some(hi) = max
                && v > hi
            {
                return Err(format!("material parameter value {v} exceeds max {hi}"));
            }
            Ok(())
        };

        match (kind, self) {
            (ParamKind::Scalar, Self::Scalar(v)) => check_scalar(*v),
            (ParamKind::Vec2, Self::Vec2(v)) => {
                for &c in v {
                    check_scalar(c)?;
                }
                Ok(())
            }
            (ParamKind::Vec3, Self::Vec3(v)) => {
                for &c in v {
                    check_scalar(c)?;
                }
                Ok(())
            }
            (ParamKind::Vec4, Self::Vec4(v)) => {
                for &c in v {
                    check_scalar(c)?;
                }
                Ok(())
            }
            (ParamKind::Color, Self::Text(s)) => {
                let rgb = crate::visual::parse_hex_color(s)
                    .map_err(|_| format!("color parameter {s:?} must be #RRGGBB or [r, g, b] in [0, 64]"))?;
                if min.is_some() || max.is_some() {
                    for c in rgb {
                        check_scalar(c)?;
                    }
                }
                Ok(())
            }
            (ParamKind::Color, Self::Vec3(v)) => {
                if !v.iter().all(|c| c.is_finite() && (0.0..=64.0).contains(c)) {
                    return Err("color parameter [r, g, b] components must be finite in [0, 64]".into());
                }
                if min.is_some() || max.is_some() {
                    for &c in v {
                        check_scalar(c)?;
                    }
                }
                Ok(())
            }
            (ParamKind::Surface, Self::Text(s)) => {
                if s.is_empty() || valid_id(s) {
                    Ok(())
                } else {
                    Err(format!(
                        "surface parameter {s:?} must be empty or a valid surface asset ID"
                    ))
                }
            }
            _ => Err(format!("material parameter value does not match kind {kind:?}")),
        }
    }

    /// Validates this value without a `ParamSpec` (used by `MaterialOverride` and
    /// `State::invariant` where the material schema is not present).
    pub fn validate_untyped(&self) -> Result<()> {
        let check = |vals: &[f32]| -> Result<()> {
            if vals.iter().all(|v| v.is_finite() && v.abs() <= 1.0e6) {
                Ok(())
            } else {
                Err("material parameter components must be finite within ±1e6".into())
            }
        };
        match self {
            Self::Scalar(v) => check(&[*v]),
            Self::Vec2(v) => check(v),
            Self::Vec3(v) => check(v),
            Self::Vec4(v) => check(v),
            Self::Text(s) => {
                if s.is_empty() || valid_color(s) || valid_id(s) {
                    Ok(())
                } else {
                    Err(format!(
                        "text material parameter {s:?} must be empty, #RRGGBB, or a valid asset ID"
                    ))
                }
            }
        }
    }

    /// Converts a `#RRGGBB` string (using gamma-2 linear conversion matching
    /// `visual::parse_hex_color`) or linear `Vec3` in `[0, 64]` into linear RGB.
    pub fn as_linear_rgb(&self) -> Result<[f32; 3]> {
        match self {
            Self::Text(s) => crate::visual::parse_hex_color(s),
            Self::Vec3(v) => {
                if v.iter().all(|c| c.is_finite() && (0.0..=64.0).contains(c)) {
                    Ok(*v)
                } else {
                    Err("color parameter [r, g, b] components must be finite in [0, 64]".into())
                }
            }
            _ => Err("color parameter requires #RRGGBB or [r, g, b] linear RGB".into()),
        }
    }

    /// Smoothly interpolates numeric and color parameters from `prev` to `cur`
    /// at fraction `alpha` in `[0, 1]`; snaps `Surface` parameters and
    /// mismatched variants to `cur`, and canonicalizes `-0.0` to `+0.0`.
    pub fn interpolate(prev: &Self, cur: &Self, kind: ParamKind, alpha: f32) -> Self {
        let t = alpha.clamp(0.0, 1.0);
        if kind == ParamKind::Surface || t >= 1.0 {
            let mut out = cur.clone();
            out.canonicalize();
            return out;
        }
        let mut out = match (kind, prev, cur) {
            (ParamKind::Scalar, Self::Scalar(a), Self::Scalar(b)) => {
                Self::Scalar(lerp_f32(*a, *b, t))
            }
            (ParamKind::Vec2, Self::Vec2(a), Self::Vec2(b)) => {
                Self::Vec2(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (ParamKind::Vec3, Self::Vec3(a), Self::Vec3(b)) => {
                Self::Vec3(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (ParamKind::Vec4, Self::Vec4(a), Self::Vec4(b)) => {
                Self::Vec4(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (ParamKind::Color, a, b) => match (a.as_linear_rgb(), b.as_linear_rgb()) {
                (Ok(ca), Ok(cb)) => Self::Vec3(std::array::from_fn(|i| lerp_f32(ca[i], cb[i], t))),
                _ => cur.clone(),
            },
            _ => cur.clone(),
        };
        out.canonicalize();
        out
    }

    /// Untyped variant of `interpolate` for per-actor `MaterialOverride.params`
    /// where the `ParamKind` schema is not attached.
    pub fn interpolate_untyped(prev: &Self, cur: &Self, alpha: f32) -> Self {
        let t = alpha.clamp(0.0, 1.0);
        if t >= 1.0 {
            let mut out = cur.clone();
            out.canonicalize();
            return out;
        }
        let mut out = match (prev, cur) {
            (Self::Scalar(a), Self::Scalar(b)) => Self::Scalar(lerp_f32(*a, *b, t)),
            (Self::Vec2(a), Self::Vec2(b)) => {
                Self::Vec2(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (Self::Vec3(a), Self::Vec3(b)) => {
                Self::Vec3(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (Self::Vec4(a), Self::Vec4(b)) => {
                Self::Vec4(std::array::from_fn(|i| lerp_f32(a[i], b[i], t)))
            }
            (Self::Text(a), Self::Text(b)) if valid_color(a) && valid_color(b) => {
                match (prev.as_linear_rgb(), cur.as_linear_rgb()) {
                    (Ok(ca), Ok(cb)) => {
                        Self::Vec3(std::array::from_fn(|i| lerp_f32(ca[i], cb[i], t)))
                    }
                    _ => cur.clone(),
                }
            }
            (Self::Text(a), Self::Vec3(_)) if valid_color(a) => {
                match (prev.as_linear_rgb(), cur.as_linear_rgb()) {
                    (Ok(ca), Ok(cb)) => {
                        Self::Vec3(std::array::from_fn(|i| lerp_f32(ca[i], cb[i], t)))
                    }
                    _ => cur.clone(),
                }
            }
            (Self::Vec3(_), Self::Text(b)) if valid_color(b) => {
                match (prev.as_linear_rgb(), cur.as_linear_rgb()) {
                    (Ok(ca), Ok(cb)) => {
                        Self::Vec3(std::array::from_fn(|i| lerp_f32(ca[i], cb[i], t)))
                    }
                    _ => cur.clone(),
                }
            }
            _ => cur.clone(),
        };
        out.canonicalize();
        out
    }
}

/// Declaration of one typed parameter on a `MaterialAsset`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ParamSpec {
    pub kind: ParamKind,
    pub default: ParamValue,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Portable WGSL value types supported in `MaterialFunction` signatures.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum WgslType {
    F32,
    Vec2f,
    Vec3f,
    Vec4f,
    U32,
    Bool,
}

impl WgslType {
    pub fn wgsl(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::Vec2f => "vec2f",
            Self::Vec3f => "vec3f",
            Self::Vec4f => "vec4f",
            Self::U32 => "u32",
            Self::Bool => "bool",
        }
    }
}

/// Named parameter of a reusable `MaterialFunction`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FnParam {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: WgslType,
}

/// Reusable WGSL helper function imported by `MaterialAsset.functions`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialFunction {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<FnParam>,
    pub returns: WgslType,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// First-class master material definition stored in `Project.materials`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialAsset {
    #[serde(skip_serializing_if = "is_opaque")]
    pub blend: BlendMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cutoff: Option<f32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub two_sided: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unlit: bool,
    /// A translucent layer that lies on opaque surfaces, such as snow, dust or
    /// paint. It is blended into the surface under it before that is lit, so
    /// the pixel is lit once.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub on_surface: bool,
    /// A see-through surface that the fog of the air leaves as it is, such as
    /// a wall of smoke that has to stay dark behind a bright haze.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_fog: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<crate::shading::Shading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repeat: Option<f32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, ParamSpec>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vertex: Option<String>,
    #[serde(rename = "maxDisplacementMeters", skip_serializing_if = "Option::is_none")]
    pub max_displacement_m: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

impl MaterialAsset {
    /// Coatings use the underlying surface's lighting and shading. Check the
    /// same rule for a standalone preview as for a material in a project.
    pub fn validate_surface_layer(&self, label: &str) -> Result<()> {
        if self.no_fog && (self.blend != BlendMode::Translucent || self.on_surface) {
            return Err(format!("{label}: noFog needs blend \"translucent\" and no onSurface, since only see-through surfaces are drawn over the fog"));
        }
        if !self.on_surface {
            return Ok(());
        }
        let reason = if self.blend != BlendMode::Translucent {
            "needs blend \"translucent\""
        } else if self.surface.is_none() {
            "needs a surface hook that gives its opacity"
        } else if self.unlit {
            "takes the light of the surface under it, so it cannot be unlit"
        } else if self.shading.is_some() {
            "takes the shading of the surface under it, so it cannot have its own"
        } else {
            return Ok(());
        };
        Err(format!("{label}: onSurface {reason}"))
    }

    /// Returns `true` when this material defines a custom WGSL `vertex` (WPO) hook.
    pub fn has_vertex(&self) -> bool {
        self.vertex.is_some()
    }

    /// Returns `true` when this material defines a custom WGSL `surface` or `mask` hook.
    pub fn has_fragment(&self) -> bool {
        self.surface.is_some() || self.mask.is_some()
    }

    /// Returns `true` when this material defines any custom WGSL hook (`surface`, `mask`, or `vertex`).
    pub fn is_programmable(&self) -> bool {
        self.has_fragment() || self.has_vertex()
    }

    /// Collects all `"surface"` asset IDs referenced directly by `base_surface`
    /// or by `ParamKind::Surface` parameter defaults.
    pub fn referenced_surfaces(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        if let Some(s) = &self.base_surface
            && !s.is_empty()
        {
            out.insert(s.clone());
        }
        for spec in self.params.values() {
            if spec.kind == ParamKind::Surface
                && let ParamValue::Text(s) = &spec.default
                && !s.is_empty()
            {
                out.insert(s.clone());
            }
        }
        out
    }
}

/// Lightweight variant inheriting shader code & parameter declarations from a
/// parent `MaterialAsset` in `Project.materials`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct MaterialInstance {
    pub parent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutoff: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub two_sided: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shading: Option<crate::shading::Shading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_surface: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emission: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<f32>,
    #[serde(default, rename = "maxDisplacementMeters", skip_serializing_if = "Option::is_none")]
    pub max_displacement_m: Option<f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, ParamValue>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Effective material state resolved from either a `MaterialAsset` directly or
/// a `MaterialInstance` merged over its parent `MaterialAsset`.
#[derive(Clone, Debug, PartialEq)]
pub struct ResolvedMaterial<'a> {
    pub id: &'a str,
    pub master_id: &'a str,
    pub master: &'a MaterialAsset,
    pub instance: Option<&'a MaterialInstance>,
    pub blend: BlendMode,
    pub cutoff: f32,
    pub two_sided: bool,
    pub unlit: bool,
    pub shading: Option<crate::shading::Shading>,
    pub base_surface: Option<&'a str>,
    pub color: Option<&'a str>,
    pub roughness: Option<f32>,
    pub metallic: Option<f32>,
    pub opacity: Option<f32>,
    pub emission: Option<f32>,
    pub wetness: Option<f32>,
    pub repeat: Option<f32>,
    pub max_displacement_m: Option<f32>,
    pub params: BTreeMap<String, ParamValue>,
}

impl ResolvedMaterial<'_> {
    pub fn is_programmable(&self) -> bool {
        self.master.is_programmable()
    }

    pub fn has_vertex(&self) -> bool {
        self.master.has_vertex()
    }

    pub fn has_fragment(&self) -> bool {
        self.master.has_fragment()
    }
}

/// Resolves `id` against `project.materials` or `project.material_instances`,
/// merging instance overrides onto the parent `MaterialAsset` and computing
/// effective blend mode, cutoff (`0.5` default for `Masked`, `0.0` otherwise),
/// and merged parameter values.
pub fn resolve<'a>(project: &'a Project, id: &str) -> Option<ResolvedMaterial<'a>> {
    if let Some((master_id, master)) = project.materials.get_key_value(id) {
        let blend = master.blend;
        let cutoff = master
            .cutoff
            .unwrap_or(if blend == BlendMode::Masked { 0.5 } else { 0.0 });
        let params = master
            .params
            .iter()
            .map(|(k, spec)| (k.clone(), spec.default.clone()))
            .collect();
        return Some(ResolvedMaterial {
            id: master_id.as_str(),
            master_id: master_id.as_str(),
            master,
            instance: None,
            blend,
            cutoff,
            two_sided: master.two_sided,
            unlit: master.unlit,
            shading: master.shading,
            base_surface: master.base_surface.as_deref(),
            color: master.color.as_deref(),
            roughness: master.roughness,
            metallic: master.metallic,
            opacity: master.opacity,
            emission: master.emission,
            wetness: master.wetness,
            repeat: master.repeat,
            max_displacement_m: master.max_displacement_m,
            params,
        });
    }
    if let Some((inst_id, inst)) = project.material_instances.get_key_value(id) {
        let (master_id, master) = project.materials.get_key_value(&inst.parent)?;
        let blend = inst.blend.unwrap_or(master.blend);
        let cutoff = inst
            .cutoff
            .or(master.cutoff)
            .unwrap_or(if blend == BlendMode::Masked { 0.5 } else { 0.0 });
        let mut params: BTreeMap<String, ParamValue> = master
            .params
            .iter()
            .map(|(k, spec)| (k.clone(), spec.default.clone()))
            .collect();
        for (k, v) in &inst.params {
            if master.params.contains_key(k) {
                params.insert(k.clone(), v.clone());
            }
        }
        return Some(ResolvedMaterial {
            id: inst_id.as_str(),
            master_id: master_id.as_str(),
            master,
            instance: Some(inst),
            blend,
            cutoff,
            two_sided: inst.two_sided.unwrap_or(master.two_sided),
            unlit: inst.unlit.unwrap_or(master.unlit),
            shading: inst.shading.or(master.shading),
            base_surface: inst
                .base_surface
                .as_deref()
                .or(master.base_surface.as_deref()),
            color: inst.color.as_deref().or(master.color.as_deref()),
            roughness: inst.roughness.or(master.roughness),
            metallic: inst.metallic.or(master.metallic),
            opacity: inst.opacity.or(master.opacity),
            emission: inst.emission.or(master.emission),
            wetness: inst.wetness.or(master.wetness),
            repeat: inst.repeat.or(master.repeat),
            max_displacement_m: inst.max_displacement_m.or(master.max_displacement_m),
            params,
        });
    }
    None
}

/// Returns all `"surface"` asset IDs referenced by `material_id` (whether it is
/// a direct `"surface"` asset, a `MaterialAsset`, or a `MaterialInstance`).
pub fn surfaces_used_by(project: &Project, material_id: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if project
        .assets
        .get(material_id)
        .is_some_and(|a| a.format == "surface")
    {
        out.insert(material_id.to_string());
        return out;
    }
    if let Some(resolved) = resolve(project, material_id) {
        if let Some(s) = resolved.base_surface
            && !s.is_empty()
        {
            out.insert(s.to_string());
        }
        for (name, spec) in &resolved.master.params {
            if spec.kind == ParamKind::Surface
                && let Some(ParamValue::Text(s)) = resolved.params.get(name)
                && !s.is_empty()
            {
                out.insert(s.clone());
            }
        }
    }
    out
}

/// Collects every `"surface"` asset ID referenced across all `project.materials`
/// and `project.material_instances`.
pub fn referenced_surfaces_in_project(project: &Project) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for mat in project.materials.values() {
        out.extend(mat.referenced_surfaces());
    }
    for inst in project.material_instances.values() {
        if let Some(s) = &inst.base_surface
            && !s.is_empty()
        {
            out.insert(s.clone());
        }
        if let Some(parent) = project.materials.get(&inst.parent) {
            for (name, val) in &inst.params {
                if parent
                    .params
                    .get(name)
                    .is_some_and(|spec| spec.kind == ParamKind::Surface)
                    && let ParamValue::Text(s) = val
                    && !s.is_empty()
                {
                    out.insert(s.clone());
                }
            }
        }
    }
    out
}

/// Checks whether `name` is a valid non-reserved ASCII WGSL identifier for
/// material parameter and helper function names.
pub fn valid_wgsl_ident(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name == "_" || name.starts_with("__") {
        return false;
    }
    let bytes = name.as_bytes();
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    !is_wgsl_keyword(name)
}

fn is_wgsl_keyword(name: &str) -> bool {
    matches!(
        name,
        // WGSL keywords
        "alias"
            | "break"
            | "case"
            | "const"
            | "const_assert"
            | "continue"
            | "continuing"
            | "default"
            | "diagnostic"
            | "discard"
            | "else"
            | "enable"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "let"
            | "loop"
            | "override"
            | "requires"
            | "return"
            | "struct"
            | "switch"
            | "true"
            | "var"
            | "while"
            // WGSL reserved words
            | "NULL"
            | "Self"
            | "abstract"
            | "active"
            | "alignas"
            | "alignof"
            | "as"
            | "asm"
            | "asm_fragment"
            | "async"
            | "attribute"
            | "auto"
            | "await"
            | "become"
            | "cast"
            | "catch"
            | "class"
            | "co_await"
            | "co_return"
            | "co_yield"
            | "coherent"
            | "column_major"
            | "common"
            | "compile"
            | "compile_fragment"
            | "concept"
            | "const_cast"
            | "consteval"
            | "constexpr"
            | "constinit"
            | "crate"
            | "debugger"
            | "decltype"
            | "delete"
            | "demote"
            | "demote_to_helper"
            | "do"
            | "dynamic_cast"
            | "enum"
            | "explicit"
            | "export"
            | "extends"
            | "extern"
            | "external"
            | "fallthrough"
            | "filter"
            | "final"
            | "finally"
            | "friend"
            | "from"
            | "fxgroup"
            | "get"
            | "goto"
            | "groupshared"
            | "highp"
            | "impl"
            | "implements"
            | "import"
            | "inline"
            | "instanceof"
            | "interface"
            | "layout"
            | "lowp"
            | "macro"
            | "macro_rules"
            | "match"
            | "mediump"
            | "meta"
            | "mod"
            | "module"
            | "move"
            | "mut"
            | "mutable"
            | "namespace"
            | "new"
            | "nil"
            | "noexcept"
            | "noinline"
            | "nointerpolation"
            | "non_coherent"
            | "noncoherent"
            | "noperspective"
            | "null"
            | "nullptr"
            | "of"
            | "operator"
            | "package"
            | "packoffset"
            | "partition"
            | "pass"
            | "patch"
            | "pixelfragment"
            | "precise"
            | "precision"
            | "premerge"
            | "priv"
            | "protected"
            | "pub"
            | "public"
            | "readonly"
            | "ref"
            | "regardless"
            | "register"
            | "reinterpret_cast"
            | "require"
            | "resource"
            | "restrict"
            | "self"
            | "set"
            | "shared"
            | "sizeof"
            | "smooth"
            | "snorm"
            | "static"
            | "static_assert"
            | "static_cast"
            | "std"
            | "subroutine"
            | "super"
            | "target"
            | "template"
            | "this"
            | "thread_local"
            | "throw"
            | "trait"
            | "try"
            | "type"
            | "typedef"
            | "typeid"
            | "typename"
            | "typeof"
            | "union"
            | "unless"
            | "unorm"
            | "unsafe"
            | "unsized"
            | "use"
            | "using"
            | "varying"
            | "virtual"
            | "volatile"
            | "wgsl"
            | "where"
            | "with"
            | "writeonly"
            | "yield"
            // WGSL predeclared types that should not be shadowed
            | "bool"
            | "f16"
            | "f32"
            | "i32"
            | "u32"
            | "vec2"
            | "vec3"
            | "vec4"
            | "vec2f"
            | "vec3f"
            | "vec4f"
            | "vec2i"
            | "vec3i"
            | "vec4i"
            | "vec2u"
            | "vec3u"
            | "vec4u"
            | "vec2h"
            | "vec3h"
            | "vec4h"
            | "mat2x2"
            | "mat2x3"
            | "mat2x4"
            | "mat3x2"
            | "mat3x3"
            | "mat3x4"
            | "mat4x2"
            | "mat4x3"
            | "mat4x4"
            | "mat2x2f"
            | "mat2x3f"
            | "mat2x4f"
            | "mat3x2f"
            | "mat3x3f"
            | "mat3x4f"
            | "mat4x2f"
            | "mat4x3f"
            | "mat4x4f"
            | "array"
            | "atomic"
            | "ptr"
            | "sampler"
            | "sampler_comparison"
    )
}

fn validate_wgsl_source(label: &str, src: &str) -> Result<()> {
    if src.is_empty()
        || src.len() > MAX_MATERIAL_SOURCE_BYTES
        || !src.is_ascii()
        || src.contains('@')
    {
        return Err(format!(
            "{label} requires a nonempty ASCII WGSL body up to {MAX_MATERIAL_SOURCE_BYTES} bytes, without '@' attributes"
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_common_fields(
    label: &str,
    cutoff: Option<f32>,
    shading: Option<crate::shading::Shading>,
    base_surface: Option<&str>,
    color: Option<&str>,
    roughness: Option<f32>,
    metallic: Option<f32>,
    opacity: Option<f32>,
    emission: Option<f32>,
    wetness: Option<f32>,
    repeat: Option<f32>,
    max_displacement_m: Option<f32>,
    surface_assets: &BTreeSet<&str>,
) -> Result<()> {
    if let Some(v) = cutoff
        && !(0.0..=1.0).contains(&v)
    {
        return Err(format!("{label}: cutoff must be finite in [0, 1]"));
    }
    if let Some(v) = roughness
        && !(0.0..=1.0).contains(&v)
    {
        return Err(format!("{label}: roughness must be finite in [0, 1]"));
    }
    if let Some(v) = metallic
        && !(0.0..=1.0).contains(&v)
    {
        return Err(format!("{label}: metallic must be finite in [0, 1]"));
    }
    if let Some(v) = opacity
        && !(0.0..=1.0).contains(&v)
    {
        return Err(format!("{label}: opacity must be finite in [0, 1]"));
    }
    if let Some(v) = wetness
        && !(0.0..=1.0).contains(&v)
    {
        return Err(format!("{label}: wetness must be finite in [0, 1]"));
    }
    if let Some(v) = emission
        && !(0.0..=100_000.0).contains(&v)
    {
        return Err(format!("{label}: emission must be finite in [0, 100000]"));
    }
    if let Some(v) = repeat
        && !(0.001..=65_536.0).contains(&v)
    {
        return Err(format!("{label}: repeat must be finite in [0.001, 65536]"));
    }
    if let Some(v) = max_displacement_m
        && (!v.is_finite() || !(0.0..=1000.0).contains(&v))
    {
        return Err(format!(
            "{label}: maxDisplacementMeters must be finite in [0, 1000]"
        ));
    }
    if let Some(c) = color
        && !valid_color(c)
    {
        return Err(format!("{label}: color {c:?} must be #RRGGBB"));
    }
    if let Some(s) = shading
        && !s.valid()
    {
        return Err(format!("{label}: invalid shading configuration"));
    }
    if let Some(surf) = base_surface
        && !surface_assets.contains(surf)
    {
        return Err(format!(
            "{label}: baseSurface {surf:?} must reference an imported surface asset"
        ));
    }
    Ok(())
}

fn packed_vec4_count(params: &BTreeMap<String, ParamSpec>) -> usize {
    if params.is_empty() {
        return 0;
    }
    let mut vec4s: usize = 0;
    let mut used_lanes: usize = 0;
    for spec in params.values() {
        let w = spec.kind.lane_width();
        if used_lanes == 0 {
            vec4s += 1;
            used_lanes = w;
        } else if used_lanes + w <= 4 {
            used_lanes += w;
        } else {
            vec4s += 1;
            used_lanes = w;
        }
    }
    vec4s
}

/// Validates all structural invariants of `project.material_functions`,
/// `project.materials`, and `project.material_instances` without requiring the
/// `compiler` (naga) feature.
pub fn validate_structure(project: &Project) -> Result<()> {
    if project.material_functions.is_empty()
        && project.materials.is_empty()
        && project.material_instances.is_empty()
    {
        return Ok(());
    }

    let surface_assets: BTreeSet<&str> = project
        .assets
        .iter()
        .filter(|(_, a)| a.format == "surface")
        .map(|(id, _)| id.as_str())
        .collect();

    if project.material_functions.len() > MAX_MATERIAL_FUNCTIONS {
        return Err(format!(
            "at most {MAX_MATERIAL_FUNCTIONS} materialFunctions per project (got {})",
            project.material_functions.len()
        ));
    }

    // 1. Validate reusable material functions.
    for (fn_name, func) in &project.material_functions {
        if !valid_wgsl_ident(fn_name) {
            return Err(format!(
                "materialFunctions.{fn_name}: invalid WGSL function identifier"
            ));
        }
        if func.params.len() > MAX_PARAMS_PER_MATERIAL {
            return Err(format!(
                "materialFunctions.{fn_name}: at most {MAX_PARAMS_PER_MATERIAL} parameters"
            ));
        }
        let mut seen_params = BTreeSet::new();
        for p in &func.params {
            if !valid_wgsl_ident(&p.name) {
                return Err(format!(
                    "materialFunctions.{fn_name}: invalid WGSL parameter name {:?}",
                    p.name
                ));
            }
            if !seen_params.insert(p.name.as_str()) {
                return Err(format!(
                    "materialFunctions.{fn_name}: duplicate parameter name {:?}",
                    p.name
                ));
            }
        }
        validate_wgsl_source(&format!("materialFunctions.{fn_name}.body"), &func.body)?;
    }

    // 2. Validate master materials and pairwise ID disjointness.
    let mut total_param_vec4s = 0usize;

    for (id, mat) in &project.materials {
        if !valid_id(id) {
            return Err(format!("materials.{id}: invalid material ID"));
        }
        if surface_assets.contains(id.as_str()) {
            return Err(format!(
                "materials.{id}: ID collides with an existing surface asset"
            ));
        }
        if project.material_instances.contains_key(id) {
            return Err(format!(
                "materials.{id}: ID collides with an existing materialInstance"
            ));
        }
        let label = format!("materials.{id}");
        validate_common_fields(
            &label,
            mat.cutoff,
            mat.shading,
            mat.base_surface.as_deref(),
            mat.color.as_deref(),
            mat.roughness,
            mat.metallic,
            mat.opacity,
            mat.emission,
            mat.wetness,
            mat.repeat,
            mat.max_displacement_m,
            &surface_assets,
        )?;
        mat.validate_surface_layer(&label)?;
        if mat.on_surface {
            if let Some((name, _)) = project.material_instances.iter().find(|(_, inst)| {
                inst.parent == *id
                    && (inst.blend.is_some_and(|b| b != BlendMode::Translucent) || inst.unlit == Some(true) || inst.shading.is_some())
            }) {
                return Err(format!(
                    "materialInstances.{name}: its parent {id:?} lies on surfaces (onSurface), so blend, unlit and shading cannot change"
                ));
            }
        }
        if mat.no_fog
            && let Some((name, _)) = project.material_instances.iter().find(|(_, inst)| {
                inst.parent == *id && inst.blend.is_some_and(|b| b != BlendMode::Translucent)
            })
        {
            return Err(format!(
                "materialInstances.{name}: its parent {id:?} is left out of the fog (noFog), so blend cannot change"
            ));
        }
        if mat.params.len() > MAX_PARAMS_PER_MATERIAL {
            return Err(format!(
                "{label}: at most {MAX_PARAMS_PER_MATERIAL} parameters (got {})",
                mat.params.len()
            ));
        }
        for (pname, spec) in &mat.params {
            if !valid_wgsl_ident(pname) {
                return Err(format!(
                    "{label}.params.{pname}: invalid WGSL parameter identifier"
                ));
            }
            if let Some(lo) = spec.min
                && (!lo.is_finite() || lo.abs() > 1.0e6)
            {
                return Err(format!(
                    "{label}.params.{pname}: min must be finite within ±1e6"
                ));
            }
            if let Some(hi) = spec.max
                && (!hi.is_finite() || hi.abs() > 1.0e6)
            {
                return Err(format!(
                    "{label}.params.{pname}: max must be finite within ±1e6"
                ));
            }
            if let (Some(lo), Some(hi)) = (spec.min, spec.max)
                && lo > hi
            {
                return Err(format!("{label}.params.{pname}: min ({lo}) exceeds max ({hi})"));
            }
            spec.default
                .validate_as(spec.kind, spec.min, spec.max)
                .map_err(|e| format!("{label}.params.{pname}: {e}"))?;
            if spec.kind == ParamKind::Surface
                && let ParamValue::Text(s) = &spec.default
                && !s.is_empty()
                && !surface_assets.contains(s.as_str())
            {
                return Err(format!(
                    "{label}.params.{pname}: surface {s:?} must reference an imported surface asset"
                ));
            }
        }
        if mat.functions.len() > MAX_MATERIAL_FUNCTIONS {
            return Err(format!(
                "{label}: at most {MAX_MATERIAL_FUNCTIONS} imported functions"
            ));
        }
        for fn_name in &mat.functions {
            if !project.material_functions.contains_key(fn_name) {
                return Err(format!(
                    "{label}: references unknown materialFunction {fn_name:?}"
                ));
            }
        }
        if let Some(src) = &mat.surface {
            validate_wgsl_source(&format!("{label}.surface"), src)?;
        }
        if let Some(src) = &mat.mask {
            validate_wgsl_source(&format!("{label}.mask"), src)?;
        }
        if let Some(src) = &mat.vertex {
            validate_wgsl_source(&format!("{label}.vertex"), src)?;
        }
        total_param_vec4s = total_param_vec4s.saturating_add(packed_vec4_count(&mat.params));
    }

    // 3. Validate material instances.
    for (id, inst) in &project.material_instances {
        if !valid_id(id) {
            return Err(format!("materialInstances.{id}: invalid materialInstance ID"));
        }
        if surface_assets.contains(id.as_str()) {
            return Err(format!(
                "materialInstances.{id}: ID collides with an existing surface asset"
            ));
        }
        let label = format!("materialInstances.{id}");
        let Some(parent) = project.materials.get(&inst.parent) else {
            return Err(format!(
                "{label}: references missing parent material {:?}",
                inst.parent
            ));
        };
        validate_common_fields(
            &label,
            inst.cutoff,
            inst.shading,
            inst.base_surface.as_deref(),
            inst.color.as_deref(),
            inst.roughness,
            inst.metallic,
            inst.opacity,
            inst.emission,
            inst.wetness,
            inst.repeat,
            inst.max_displacement_m,
            &surface_assets,
        )?;
        for (pname, val) in &inst.params {
            let Some(spec) = parent.params.get(pname) else {
                return Err(format!(
                    "{label}.params.{pname}: unknown parameter not declared on parent {:?}",
                    inst.parent
                ));
            };
            val.validate_as(spec.kind, spec.min, spec.max)
                .map_err(|e| format!("{label}.params.{pname}: {e}"))?;
            if spec.kind == ParamKind::Surface
                && let ParamValue::Text(s) = val
                && !s.is_empty()
                && !surface_assets.contains(s.as_str())
            {
                return Err(format!(
                    "{label}.params.{pname}: surface {s:?} must reference an imported surface asset"
                ));
            }
        }
        total_param_vec4s = total_param_vec4s.saturating_add(packed_vec4_count(&parent.params));
    }

    if total_param_vec4s > MAX_MATERIAL_PARAMS_VEC4 {
        return Err(format!(
            "total packed material parameter vec4f count ({total_param_vec4s}) exceeds limit {MAX_MATERIAL_PARAMS_VEC4}"
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_on_surfaces_must_be_translucent_and_lit_like_them() {
        let project = |change: fn(&mut MaterialAsset), inst: Option<MaterialInstance>| {
            let mut p = crate::fixtures::example();
            let mut m = MaterialAsset {
                blend: BlendMode::Translucent,
                on_surface: true,
                surface: Some("var o = oe_surface(p); o.opacity = 0.5; return o;".into()),
                ..Default::default()
            };
            change(&mut m);
            p.materials.insert("slush".into(), m);
            if let Some(i) = inst {
                p.material_instances.insert("slush_dark".into(), i);
            }
            p
        };
        let of = |inst: MaterialInstance| Some(MaterialInstance { parent: "slush".into(), ..inst });
        assert_eq!(validate_structure(&project(|_| {}, None)), Ok(()));
        assert_eq!(validate_structure(&project(|_| {}, of(Default::default()))), Ok(()));
        let refused = |p: &crate::Project, what: &str| {
            let e = validate_structure(p).unwrap_err();
            assert!(e.contains("onSurface") && e.contains(what), "{e}");
        };
        refused(&project(|m| m.blend = BlendMode::Opaque, None), "translucent");
        refused(&project(|m| m.blend = BlendMode::Masked, None), "translucent");
        refused(&project(|m| m.surface = None, None), "surface hook");
        refused(&project(|m| m.unlit = true, None), "unlit");
        refused(&project(|m| m.shading = Some(Default::default()), None), "shading");
        refused(&project(|_| {}, of(MaterialInstance { blend: Some(BlendMode::Opaque), ..Default::default() })), "slush_dark");
        refused(&project(|_| {}, of(MaterialInstance { unlit: Some(true), ..Default::default() })), "slush_dark");
        // The setting is written only where it is on.
        let text = serde_json::to_string(&MaterialAsset::default()).unwrap();
        assert!(!text.contains("onSurface"), "{text}");
        let back: MaterialAsset = serde_json::from_str(r#"{"blend":"translucent","onSurface":true}"#).unwrap();
        assert!(back.on_surface);
    }

    #[test]
    fn only_see_through_materials_stay_out_of_the_fog() {
        let check = |change: fn(&mut MaterialAsset), blend: Option<BlendMode>| {
            let mut p = crate::fixtures::example();
            let mut m = MaterialAsset {
                blend: BlendMode::Translucent,
                unlit: true,
                no_fog: true,
                surface: Some("var o = oe_surface(p); o.opacity = 0.5; return o;".into()),
                ..Default::default()
            };
            change(&mut m);
            p.materials.insert("smoke".into(), m);
            p.material_instances.insert("smoke_dark".into(), MaterialInstance { parent: "smoke".into(), blend, ..Default::default() });
            validate_structure(&p)
        };
        assert_eq!(check(|_| {}, None), Ok(()));
        assert_eq!(check(|m| m.unlit = false, Some(BlendMode::Translucent)), Ok(()));
        for e in [
            check(|m| m.blend = BlendMode::Opaque, None),
            check(|m| m.blend = BlendMode::Masked, None),
            check(|m| (m.unlit, m.on_surface) = (false, true), None),
            check(|_| {}, Some(BlendMode::Opaque)),
        ] {
            assert!(e.as_ref().is_err_and(|e| e.contains("noFog")), "{e:?}");
        }
        assert!(!serde_json::to_string(&MaterialAsset::default()).unwrap().contains("noFog"));
        let back: MaterialAsset = serde_json::from_str(r#"{"blend":"translucent","noFog":true}"#).unwrap();
        assert!(back.no_fog);
    }

    use crate::run::PoseMode;
    use serde_json::json;

    fn surface_asset() -> crate::Asset {
        serde_json::from_value(json!({
            "format": "surface",
            "digest": "surf001",
            "source": "file",
            "license": "fixture",
            "settings": { "flags": 1 }
        }))
        .unwrap()
    }

    fn base_scripted_project(script: &str) -> Project {
        let mut p = crate::fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.terrain = Some(crate::Terrain::default());
        p.game.play = Some(crate::Play::default());
        p.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": p.game.scene,
            "entities": [
                {"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,5,10]},"Camera":{"target":[0,0,0],"fov":50}}},
                {"id":"mover","name":"Mover","components":{"Transform":{"translation":[0,1,0]},"Driver":{},"Visual":{"kind":"box"}}}
            ]
        }))
        .unwrap();
        p.scripts.insert(p.game.rules.clone(), script.into());
        p
    }

    #[test]
    fn empty_materials_produce_zero_digest_and_json_drift() {
        let p = crate::fixtures::example();
        let encoded = serde_json::to_string(&p).unwrap();
        assert!(!encoded.contains("materialFunctions"));
        assert!(!encoded.contains("\"materials\""));
        assert!(!encoded.contains("materialInstances"));
        let sim_before = p.simulation_id();
        assert!(validate_structure(&p).is_ok());
        assert_eq!(p.simulation_id(), sim_before);

        // Adding a material changes simulation_id; removing it restores exact digest.
        let mut with_mat = p.clone();
        with_mat.materials.insert(
            "brass".into(),
            MaterialAsset {
                color: Some("#d4af37".into()),
                roughness: Some(0.3),
                metallic: Some(0.95),
                ..Default::default()
            },
        );
        assert_ne!(with_mat.simulation_id(), sim_before);
        with_mat.materials.clear();
        assert_eq!(with_mat.simulation_id(), sim_before);
    }

    #[test]
    fn param_value_validation_linear_rgb_interpolation_and_neg_zero() {
        let mut s = ParamValue::Scalar(-0.0);
        s.canonicalize();
        let ParamValue::Scalar(sv) = s else { panic!() };
        assert!(!sv.is_sign_negative());

        let mut v4 = ParamValue::Vec4([-0.0, 1.0, -0.0, 2.0]);
        v4.canonicalize();
        let ParamValue::Vec4(arr) = v4 else { panic!() };
        assert!(!arr[0].is_sign_negative() && !arr[2].is_sign_negative());

        // Color gamma-2 linear conversion matches visual::parse_hex_color.
        let hex = ParamValue::Text("#ff8000".into());
        let lin = hex.as_linear_rgb().unwrap();
        let expected = crate::visual::parse_hex_color("#ff8000").unwrap();
        assert_eq!(lin, expected);
        hex.validate_as(ParamKind::Color, None, None).unwrap();
        ParamValue::Vec3([0.0, 1.0, 64.0])
            .validate_as(ParamKind::Color, None, None)
            .unwrap();
        assert!(
            ParamValue::Vec3([0.0, -0.1, 1.0])
                .validate_as(ParamKind::Color, None, None)
                .is_err()
        );
        assert!(
            ParamValue::Vec3([65.0, 0.0, 0.0])
                .validate_as(ParamKind::Color, None, None)
                .is_err()
        );
        assert!(
            ParamValue::Text("#fff".into())
                .validate_as(ParamKind::Color, None, None)
                .is_err()
        );

        // Surface allows valid ID or empty "".
        ParamValue::Text("".into())
            .validate_as(ParamKind::Surface, None, None)
            .unwrap();
        ParamValue::Text("brick_wall".into())
            .validate_as(ParamKind::Surface, None, None)
            .unwrap();
        assert!(
            ParamValue::Text("bad space".into())
                .validate_as(ParamKind::Surface, None, None)
                .is_err()
        );

        // Bounds & non-finite rejection.
        assert!(
            ParamValue::Scalar(f32::NAN)
                .validate_as(ParamKind::Scalar, None, None)
                .is_err()
        );
        assert!(
            ParamValue::Scalar(2.0e6)
                .validate_as(ParamKind::Scalar, None, None)
                .is_err()
        );
        assert!(
            ParamValue::Scalar(5.0)
                .validate_as(ParamKind::Scalar, Some(0.0), Some(4.0))
                .is_err()
        );

        // Interpolation: numerics lerp, colors lerp in linear RGB, surfaces & mismatches snap.
        assert_eq!(
            ParamValue::interpolate(
                &ParamValue::Scalar(1.0),
                &ParamValue::Scalar(3.0),
                ParamKind::Scalar,
                0.25
            ),
            ParamValue::Scalar(1.5)
        );
        assert_eq!(
            ParamValue::interpolate(
                &ParamValue::Vec2([0.0, 4.0]),
                &ParamValue::Vec2([2.0, 0.0]),
                ParamKind::Vec2,
                0.5
            ),
            ParamValue::Vec2([1.0, 2.0])
        );
        let mid_col = ParamValue::interpolate(
            &ParamValue::Text("#000000".into()),
            &ParamValue::Text("#ffffff".into()),
            ParamKind::Color,
            0.5,
        );
        assert_eq!(mid_col, ParamValue::Vec3([0.5, 0.5, 0.5]));
        let snapped_surf = ParamValue::interpolate(
            &ParamValue::Text("tex_a".into()),
            &ParamValue::Text("tex_b".into()),
            ParamKind::Surface,
            0.25,
        );
        assert_eq!(snapped_surf, ParamValue::Text("tex_b".into()));
        let snapped_mismatch = ParamValue::interpolate(
            &ParamValue::Scalar(1.0),
            &ParamValue::Vec2([2.0, 3.0]),
            ParamKind::Vec2,
            0.5,
        );
        assert_eq!(snapped_mismatch, ParamValue::Vec2([2.0, 3.0]));
        let zero_interp = ParamValue::interpolate(
            &ParamValue::Scalar(-0.0),
            &ParamValue::Scalar(-0.0),
            ParamKind::Scalar,
            0.5,
        );
        let ParamValue::Scalar(zv) = zero_interp else { panic!() };
        assert!(!zv.is_sign_negative());
    }

    #[test]
    fn schema_resolution_disjoint_ids_and_surface_collection() {
        let mut p = crate::fixtures::example();
        p.assets.insert("stone".into(), surface_asset());
        p.assets.insert("moss".into(), surface_asset());

        p.material_functions.insert(
            "pulse_wave".into(),
            MaterialFunction {
                params: vec![FnParam {
                    name: "t".into(),
                    ty: WgslType::F32,
                }],
                returns: WgslType::F32,
                body: "return 0.5 + 0.5 * sin(t);".into(),
                description: Some("Sine wave in [0, 1]".into()),
            },
        );

        let mut params = BTreeMap::new();
        params.insert(
            "moss_amount".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(0.25),
                min: Some(0.0),
                max: Some(1.0),
                description: None,
            },
        );
        params.insert(
            "detail_surf".into(),
            ParamSpec {
                kind: ParamKind::Surface,
                default: ParamValue::Text("moss".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        p.materials.insert(
            "ruin_stone".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                two_sided: true,
                base_surface: Some("stone".into()),
                roughness: Some(0.8),
                params,
                functions: vec!["pulse_wave".into()],
                ..Default::default()
            },
        );
        let mut inst_params = BTreeMap::new();
        inst_params.insert("moss_amount".into(), ParamValue::Scalar(0.9));
        p.material_instances.insert(
            "wet_ruin_stone".into(),
            MaterialInstance {
                parent: "ruin_stone".into(),
                wetness: Some(0.85),
                cutoff: Some(0.35),
                params: inst_params,
                ..Default::default()
            },
        );

        validate_structure(&p).unwrap();

        // JSON round-trip preserves everything cleanly.
        let encoded = serde_json::to_string(&p).unwrap();
        let decoded: Project = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, p);

        // Resolution merges parent + instance and computes Masked default cutoff 0.5.
        let r_master = resolve(&p, "ruin_stone").unwrap();
        assert_eq!(r_master.blend, BlendMode::Masked);
        assert_eq!(r_master.cutoff, 0.5);
        assert!(r_master.two_sided);
        assert_eq!(r_master.params["moss_amount"], ParamValue::Scalar(0.25));

        let r_inst = resolve(&p, "wet_ruin_stone").unwrap();
        assert_eq!(r_inst.master_id, "ruin_stone");
        assert_eq!(r_inst.cutoff, 0.35);
        assert_eq!(r_inst.wetness, Some(0.85));
        assert_eq!(r_inst.roughness, Some(0.8));
        assert_eq!(r_inst.params["moss_amount"], ParamValue::Scalar(0.9));

        // Referenced surfaces collected accurately.
        let expected_surfs = BTreeSet::from(["stone".to_string(), "moss".to_string()]);
        assert_eq!(referenced_surfaces_in_project(&p), expected_surfs);
        assert_eq!(surfaces_used_by(&p, "wet_ruin_stone"), expected_surfs);
        assert_eq!(
            surfaces_used_by(&p, "stone"),
            BTreeSet::from(["stone".to_string()])
        );

        // Disjoint ID collisions rejected.
        let mut dup_surf = p.clone();
        dup_surf
            .materials
            .insert("stone".into(), MaterialAsset::default());
        assert!(validate_structure(&dup_surf).is_err());

        let mut dup_inst = p.clone();
        dup_inst.material_instances.insert(
            "ruin_stone".into(),
            MaterialInstance {
                parent: "ruin_stone".into(),
                ..Default::default()
            },
        );
        assert!(validate_structure(&dup_inst).is_err());

        let mut inst_collides_surf = p.clone();
        inst_collides_surf.material_instances.insert(
            "moss".into(),
            MaterialInstance {
                parent: "ruin_stone".into(),
                ..Default::default()
            },
        );
        assert!(validate_structure(&inst_collides_surf).is_err());

        // Missing parent, unknown instance param, WGSL keyword param, '@' in body rejected.
        let mut bad_parent = p.clone();
        bad_parent.material_instances.insert(
            "orphan".into(),
            MaterialInstance {
                parent: "nonexistent".into(),
                ..Default::default()
            },
        );
        assert!(validate_structure(&bad_parent).is_err());

        let mut bad_kw = p.clone();
        bad_kw
            .materials
            .get_mut("ruin_stone")
            .unwrap()
            .params
            .insert(
                "return".into(),
                ParamSpec {
                    kind: ParamKind::Scalar,
                    default: ParamValue::Scalar(0.0),
                    min: None,
                    max: None,
                    description: None,
                },
            );
        assert!(validate_structure(&bad_kw).is_err());

        let mut bad_at = p.clone();
        bad_at.materials.get_mut("ruin_stone").unwrap().surface =
            Some("@group(0) @binding(0) var x: f32;".into());
        assert!(validate_structure(&bad_at).is_err());
    }

    #[test]
    fn structural_limits_and_field_bounds_enforced() {
        let base = crate::fixtures::example();

        // 1. MAX_MATERIAL_FUNCTIONS exceeded.
        let mut too_many_fns = base.clone();
        for i in 0..=MAX_MATERIAL_FUNCTIONS {
            too_many_fns.material_functions.insert(
                format!("fn_{i}"),
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: "return 1.0;".into(),
                    description: None,
                },
            );
        }
        assert!(validate_structure(&too_many_fns).is_err());

        // 2. Phase 2 per-Master specialization lifts the old 64-master hard cap:
        // >64 programmable masters pass structural validation (uniform table limit still enforced).
        let mut many_prog = base.clone();
        for i in 0..70 {
            many_prog.materials.insert(
                format!("prog_{i:02}"),
                MaterialAsset {
                    surface: Some("return oe_surface(p);".into()),
                    ..Default::default()
                },
            );
        }
        validate_structure(&many_prog).unwrap();
        assert_eq!(master_indices(&many_prog).len(), 70);

        // 3. MAX_PARAMS_PER_MATERIAL (16) exceeded.
        let mut too_many_params = base.clone();
        let mut mat = MaterialAsset::default();
        for i in 0..=MAX_PARAMS_PER_MATERIAL {
            mat.params.insert(
                format!("p_{i}"),
                ParamSpec {
                    kind: ParamKind::Scalar,
                    default: ParamValue::Scalar(0.0),
                    min: None,
                    max: None,
                    description: None,
                },
            );
        }
        too_many_params.materials.insert("big".into(), mat);
        assert!(validate_structure(&too_many_params).is_err());

        // 4. MAX_MATERIAL_PARAMS_VEC4 (2048) exceeded across instances.
        let mut too_many_vec4s = base.clone();
        let mut heavy = MaterialAsset::default();
        for i in 0..16 {
            heavy.params.insert(
                format!("v_{i}"),
                ParamSpec {
                    kind: ParamKind::Vec4,
                    default: ParamValue::Vec4([0.0; 4]),
                    min: None,
                    max: None,
                    description: None,
                },
            );
        }
        too_many_vec4s.materials.insert("heavy".into(), heavy);
        // 1 master (16 vec4s) + 128 instances (2048 vec4s) = 2064 > 2048.
        for i in 0..128 {
            too_many_vec4s.material_instances.insert(
                format!("inst_{i}"),
                MaterialInstance {
                    parent: "heavy".into(),
                    ..Default::default()
                },
            );
        }
        assert!(validate_structure(&too_many_vec4s).is_err());

        // 5. MaterialFunction validation: bad name, duplicate param, empty/non-ASCII/'@'/oversized body.
        for bad_fn in [
            (
                "123bad",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: "return 0.0;".into(),
                    description: None,
                },
            ),
            (
                "for",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: "return 0.0;".into(),
                    description: None,
                },
            ),
            (
                "dup_param",
                MaterialFunction {
                    params: vec![
                        FnParam { name: "x".into(), ty: WgslType::F32 },
                        FnParam { name: "x".into(), ty: WgslType::F32 },
                    ],
                    returns: WgslType::F32,
                    body: "return x;".into(),
                    description: None,
                },
            ),
            (
                "empty_body",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: String::new(),
                    description: None,
                },
            ),
            (
                "at_body",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: "@builtin(position) return 0.0;".into(),
                    description: None,
                },
            ),
            (
                "unicode_body",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: "// π\nreturn 3.14;".into(),
                    description: None,
                },
            ),
            (
                "huge_body",
                MaterialFunction {
                    params: vec![],
                    returns: WgslType::F32,
                    body: " ".repeat(MAX_MATERIAL_SOURCE_BYTES + 1),
                    description: None,
                },
            ),
        ] {
            let mut p = base.clone();
            p.material_functions.insert(bad_fn.0.into(), bad_fn.1);
            assert!(
                validate_structure(&p).is_err(),
                "expected error for materialFunction {}",
                bad_fn.0
            );
        }

        // 6. MaterialAsset numeric/color/shading/surface/function bounds.
        let bad_mats = [
            MaterialAsset { cutoff: Some(1.5), ..Default::default() },
            MaterialAsset { roughness: Some(-0.1), ..Default::default() },
            MaterialAsset { metallic: Some(1.1), ..Default::default() },
            MaterialAsset { opacity: Some(f32::NAN), ..Default::default() },
            MaterialAsset { wetness: Some(-0.01), ..Default::default() },
            MaterialAsset { emission: Some(100_001.0), ..Default::default() },
            MaterialAsset { repeat: Some(0.0001), ..Default::default() },
            MaterialAsset { repeat: Some(70_000.0), ..Default::default() },
            MaterialAsset { color: Some("red".into()), ..Default::default() },
            MaterialAsset {
                shading: Some(crate::shading::Shading { ior: 0.5, ..Default::default() }),
                ..Default::default()
            },
            MaterialAsset { base_surface: Some("missing_surf".into()), ..Default::default() },
            MaterialAsset { functions: vec!["missing_fn".into()], ..Default::default() },
        ];
        for (idx, bad_mat) in bad_mats.into_iter().enumerate() {
            let mut p = base.clone();
            p.materials.insert(format!("bad_{idx}"), bad_mat);
            assert!(
                validate_structure(&p).is_err(),
                "expected error for bad MaterialAsset #{idx}"
            );
        }
    }

    #[test]
    fn visual_ground_interior_and_material_override_hooks_work() {
        let mut p = crate::fixtures::example();
        p.assets.insert("stone".into(), surface_asset());
        p.materials.insert(
            "foliage_mat".into(),
            MaterialAsset {
                blend: BlendMode::Masked,
                base_surface: Some("stone".into()),
                ..Default::default()
            },
        );
        p.materials.insert(
            "opaque_mat".into(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                ..Default::default()
            },
        );
        p.material_instances.insert(
            "foliage_inst".into(),
            MaterialInstance {
                parent: "foliage_mat".into(),
                ..Default::default()
            },
        );

        // Visual.material & Visual.materials accept MaterialAsset / MaterialInstance / surface.
        let v: crate::Visual = serde_json::from_value(json!({
            "kind": "box",
            "material": "foliage_inst",
            "materials": { "*": "opaque_mat", "trim": "stone" }
        }))
        .unwrap();
        v.validate(&p).unwrap();
        assert!(v.uses("foliage_inst") && v.uses("opaque_mat") && v.uses("stone"));

        // Visual.materials forbidden on group and capped at 32 slots.
        let bad_group: crate::Visual = serde_json::from_value(json!({
            "kind": "group",
            "materials": { "*": "opaque_mat" },
            "parts": [{ "kind": "box" }]
        }))
        .unwrap();
        assert!(bad_group.validate(&p).is_err());

        let mut too_many_slots = crate::Visual {
            kind: "box".into(),
            ..Default::default()
        };
        for i in 0..=crate::visual::MAX_MATERIAL_OVERRIDES_PER_ACTOR {
            too_many_slots
                .materials
                .insert(format!("slot_{i}"), "opaque_mat".into());
        }
        assert!(too_many_slots.validate(&p).is_err());

        // Ground tiles accept any material; cover requires Masked material or cutout surface.
        let ok_ground: crate::ground::Surfaces = serde_json::from_value(json!({
            "ground": { "material": "opaque_mat", "meters": 4.0 },
            "cover": [{ "material": "foliage_inst", "density": 2.0, "height": [0.1, 0.3] }]
        }))
        .unwrap();
        ok_ground.check_assets(&p).unwrap();

        let bad_cover: crate::ground::Surfaces = serde_json::from_value(json!({
            "ground": { "material": "opaque_mat", "meters": 4.0 },
            "cover": [{ "material": "opaque_mat", "density": 2.0, "height": [0.1, 0.3] }]
        }))
        .unwrap();
        assert!(bad_cover.check_assets(&p).is_err());

        // MaterialOverride.params patch, interpolation, validation, and null clearing.
        let mut slots = BTreeMap::new();
        let edits: BTreeMap<String, Option<crate::visual::MaterialOverridePatch>> =
            serde_json::from_value(json!({
                "*": { "params": { "heat": -0.0, "tint_col": "#000000" } }
            }))
            .unwrap();
        crate::visual::apply_material_edits(&mut slots, edits).unwrap();
        let ParamValue::Scalar(h0) = slots["*"].params["heat"] else {
            panic!()
        };
        assert!(!h0.is_sign_negative());
        let prev = slots["*"].clone();
        let edits2: BTreeMap<String, Option<crate::visual::MaterialOverridePatch>> =
            serde_json::from_value(json!({
                "*": { "params": { "heat": 1.0, "tint_col": "#ffffff" } }
            }))
            .unwrap();
        crate::visual::apply_material_edits(&mut slots, edits2).unwrap();
        let mid = slots["*"].interpolated(&prev, 0.5);
        assert_eq!(mid.params["heat"], ParamValue::Scalar(0.5));
        assert_eq!(mid.params["tint_col"], ParamValue::Vec3([0.5, 0.5, 0.5]));
        // Clearing all params removes the slot cleanly.
        let clear: BTreeMap<String, Option<crate::visual::MaterialOverridePatch>> =
            serde_json::from_value(json!({
                "*": { "params": { "heat": null, "tint_col": null } }
            }))
            .unwrap();
        crate::visual::apply_material_edits(&mut slots, clear).unwrap();
        assert!(slots.is_empty());

        // Reject invalid param name and out-of-range value on MaterialOverride.params.
        let mut bad_ov = crate::visual::MaterialOverride::default();
        bad_ov.params.insert("return".into(), ParamValue::Scalar(1.0));
        assert!(bad_ov.validate().is_err());
        let mut bad_val = crate::visual::MaterialOverride::default();
        bad_val.params.insert("heat".into(), ParamValue::Scalar(2.0e6));
        assert!(bad_val.validate().is_err());
    }

    #[test]
    fn arcade_named_material_params_interpolate_replay_and_reload_prune() {
        let src = r##"return { step(f) {
            if (f.tick === 1) return {
                materials: { legacy_pulse: [1, 2, 3, 4] },
                materialParams: { glow_inst: { pulse: 0.2, tint: "#000000", tex: "surf_b" } }
            }
            if (f.tick === 2) return { materialParams: { glow_inst: { pulse: 0.8, tint: "#ffffff" } } }
            if (f.tick === 3) return { materialParams: { glow_inst: { pulse: null } } }
            return {}
        }}"##;
        let mut p = base_scripted_project(src);
        p.assets.insert("surf_a".into(), surface_asset());
        p.assets.insert("surf_b".into(), surface_asset());
        p.game.gpu = Some(
            serde_json::from_value(json!({
                "version": 1,
                "budget": { "width": 512, "height": 512, "bytes": 16777216, "operationsPerPixel": 256 },
                "materials": [{
                    "id": "legacy_pulse",
                    "entities": ["mover"],
                    "params": [0.0, 0.0, 0.0, 0.0],
                    "source": "return SurfaceOutput(p.base, p.roughness, p.metallic, vec3f(0.));"
                }]
            }))
            .unwrap(),
        );
        let mut params = BTreeMap::new();
        params.insert(
            "pulse".into(),
            ParamSpec {
                kind: ParamKind::Scalar,
                default: ParamValue::Scalar(0.1),
                min: Some(0.0),
                max: Some(1.0),
                description: None,
            },
        );
        params.insert(
            "tint".into(),
            ParamSpec {
                kind: ParamKind::Color,
                default: ParamValue::Text("#ff0000".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        params.insert(
            "tex".into(),
            ParamSpec {
                kind: ParamKind::Surface,
                default: ParamValue::Text("surf_a".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        p.materials.insert(
            "glow_master".into(),
            MaterialAsset {
                params,
                ..Default::default()
            },
        );
        p.material_instances.insert(
            "glow_inst".into(),
            MaterialInstance {
                parent: "glow_master".into(),
                ..Default::default()
            },
        );

        let code = crate::cook_rules(src).unwrap();
        let mut run = crate::Run::new(&p, &code, p.game.seed, 0).unwrap();
        let resolved = resolve(&p, "glow_inst").unwrap();

        run.step().unwrap();
        let p1 = run
            .state
            .named_material_params("glow_inst", resolved.master, &resolved.params, 1.0);
        assert_eq!(p1["pulse"], ParamValue::Scalar(0.2));
        assert_eq!(p1["tint"], ParamValue::Text("#000000".into()));
        assert_eq!(p1["tex"], ParamValue::Text("surf_b".into()));
        assert!(!run.state.play.as_ref().unwrap().material_params.is_empty());

        run.step().unwrap();
        let mid = run
            .state
            .named_material_params("glow_inst", resolved.master, &resolved.params, 0.5);
        assert_eq!(mid["pulse"], ParamValue::Scalar(0.5));
        assert_eq!(mid["tint"], ParamValue::Vec3([0.5, 0.5, 0.5]));
        assert_eq!(mid["tex"], ParamValue::Text("surf_b".into()));

        let saved = run.recording();
        run.step().unwrap();
        let p3 = run
            .state
            .named_material_params("glow_inst", resolved.master, &resolved.params, 1.0);
        assert_eq!(p3["pulse"], ParamValue::Scalar(0.1)); // reverted to default
        assert_eq!(p3["tint"], ParamValue::Text("#ffffff".into()));

        // Replay & restore parity.
        let end = run.state.digest();
        run.seek(0).unwrap();
        run.advance(3).unwrap();
        assert_eq!(run.state.digest(), end);
        run.restore(&saved).unwrap();
        run.step().unwrap();
        assert_eq!(run.state.digest(), end);

        // Reload pruning: removing game.gpu clears legacy GPU params, and
        // removing/retyping params prunes named_material_params + previous_named_material_params.
        let mut p_pruned = p.clone();
        p_pruned.game.gpu = None;
        p_pruned
            .materials
            .get_mut("glow_master")
            .unwrap()
            .params
            .remove("tint");
        p_pruned
            .materials
            .get_mut("glow_master")
            .unwrap()
            .params
            .get_mut("tex")
            .unwrap()
            .kind = ParamKind::Scalar;
        p_pruned
            .materials
            .get_mut("glow_master")
            .unwrap()
            .params
            .get_mut("tex")
            .unwrap()
            .default = ParamValue::Scalar(0.0);
        run.swap_scene(&p_pruned, "r1", "r2", PoseMode::Preserve)
            .unwrap();
        let host = run.state.play.as_ref().unwrap();
        assert!(host.material_params.is_empty());
        assert!(host.previous_material_params.is_empty());
        assert!(host.pass_params.is_empty());
        assert!(host.previous_pass_params.is_empty());
        assert!(host.named_material_params.is_empty());
        // Removed ("tint") and retyped ("tex") keys are pruned from previous_named_material_params,
        // while still-valid ("pulse") survives until the instance/param itself is removed.
        let prev_glow = host.previous_named_material_params.get("glow_inst").unwrap();
        assert!(!prev_glow.contains_key("tint"));
        assert!(!prev_glow.contains_key("tex"));
        assert_eq!(prev_glow.get("pulse"), Some(&ParamValue::Scalar(0.8)));

        let mut p_empty = p_pruned.clone();
        p_empty.material_instances.remove("glow_inst");
        run.swap_scene(&p_empty, "r2", "r3", PoseMode::Preserve)
            .unwrap();
        assert!(run.state.play.as_ref().unwrap().previous_named_material_params.is_empty());

        // Atomic error rejection for unknown material, unknown param, out-of-range, wrong kind, unknown surface.
        for bad in [
            r#"{ materialParams: { missing: { pulse: 0.5 } } }"#,
            r#"{ materialParams: { glow_inst: { nope: 0.5 } } }"#,
            r#"{ materialParams: { glow_inst: { pulse: 5.0 } } }"#,
            r#"{ materialParams: { glow_inst: { pulse: [1, 2] } } }"#,
            r#"{ materialParams: { glow_inst: { tex: "missing_surf" } } }"#,
        ] {
            let bsrc = format!("return {{ step() {{ return {bad} }} }}");
            let mut bp = p.clone();
            bp.scripts.insert(bp.game.rules.clone(), bsrc.clone());
            let mut br =
                crate::Run::new(&bp, &crate::cook_rules(&bsrc).unwrap(), bp.game.seed, 0).unwrap();
            let before = br.state.digest();
            assert!(br.step().is_err(), "expected error for {bad}");
            assert_eq!(br.state.digest(), before);
        }
    }

    #[test]
    fn wpo_schema_serde_resolution_and_validation() {
        let mut p = crate::fixtures::example();

        // Truth table for has_vertex / has_fragment / is_programmable.
        let plain = MaterialAsset::default();
        assert!(!plain.has_vertex() && !plain.has_fragment() && !plain.is_programmable());

        let vert_only = MaterialAsset {
            vertex: Some("return oe_vertex(v);".into()),
            max_displacement_m: Some(1.25),
            ..Default::default()
        };
        assert!(vert_only.has_vertex() && !vert_only.has_fragment() && vert_only.is_programmable());

        let frag_only = MaterialAsset {
            surface: Some("return oe_surface(p);".into()),
            ..Default::default()
        };
        assert!(!frag_only.has_vertex() && frag_only.has_fragment() && frag_only.is_programmable());

        let both = MaterialAsset {
            surface: Some("return oe_surface(p);".into()),
            vertex: Some("return oe_vertex(v);".into()),
            max_displacement_m: Some(0.5),
            ..Default::default()
        };
        assert!(both.has_vertex() && both.has_fragment() && both.is_programmable());

        // Serde JSON key MUST be "maxDisplacementMeters" (NOT "maxDisplacementM") on both Asset and Instance.
        let mat_val = serde_json::to_value(&vert_only).unwrap();
        assert_eq!(mat_val["maxDisplacementMeters"], json!(1.25));
        assert!(mat_val.get("maxDisplacementM").is_none());
        let mat_rt: MaterialAsset = serde_json::from_value(mat_val).unwrap();
        assert_eq!(mat_rt, vert_only);

        let inst = MaterialInstance {
            parent: "flag_master".into(),
            max_displacement_m: Some(2.5),
            ..Default::default()
        };
        let inst_val = serde_json::to_value(&inst).unwrap();
        assert_eq!(inst_val["maxDisplacementMeters"], json!(2.5));
        assert!(inst_val.get("maxDisplacementM").is_none());
        let inst_rt: MaterialInstance = serde_json::from_value(inst_val).unwrap();
        assert_eq!(inst_rt, inst);

        // MaterialInstance must NEVER accept `vertex` (deny_unknown_fields).
        let bad_inst_vertex: std::result::Result<MaterialInstance, _> = serde_json::from_value(json!({
            "parent": "flag_master",
            "vertex": "return oe_vertex(v);"
        }));
        assert!(bad_inst_vertex.is_err());

        // Resolution merges inst.max_displacement_m.or(master.max_displacement_m).
        p.materials.insert("flag_master".into(), vert_only.clone());
        p.material_instances.insert("flag_override".into(), inst);
        p.material_instances.insert(
            "flag_inherit".into(),
            MaterialInstance {
                parent: "flag_master".into(),
                ..Default::default()
            },
        );
        validate_structure(&p).unwrap();

        assert_eq!(resolve(&p, "flag_master").unwrap().max_displacement_m, Some(1.25));
        assert_eq!(resolve(&p, "flag_override").unwrap().max_displacement_m, Some(2.5));
        assert_eq!(resolve(&p, "flag_inherit").unwrap().max_displacement_m, Some(1.25));

        // Boundary values [0.0, 64.0] pass.
        for valid_d in [0.0, 0.001, 64.0] {
            let mut ok_p = crate::fixtures::example();
            ok_p.materials.insert(
                "ok_d".into(),
                MaterialAsset {
                    max_displacement_m: Some(valid_d),
                    ..Default::default()
                },
            );
            validate_structure(&ok_p).unwrap();
        }

        // Out-of-range / non-finite maxDisplacementMeters rejected on both Master & Instance.
        for bad_d in [-0.01, -10.0, 1000.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut bad_m = crate::fixtures::example();
            bad_m.materials.insert(
                "bad_d".into(),
                MaterialAsset {
                    max_displacement_m: Some(bad_d),
                    ..Default::default()
                },
            );
            let err = validate_structure(&bad_m).unwrap_err();
            assert!(
                err.contains("maxDisplacementMeters"),
                "error should mention maxDisplacementMeters: {err}"
            );

            let mut bad_i = p.clone();
            bad_i.material_instances.insert(
                "bad_inst_d".into(),
                MaterialInstance {
                    parent: "flag_master".into(),
                    max_displacement_m: Some(bad_d),
                    ..Default::default()
                },
            );
            let ierr = validate_structure(&bad_i).unwrap_err();
            assert!(
                ierr.contains("maxDisplacementMeters"),
                "instance error should mention maxDisplacementMeters: {ierr}"
            );
        }

        // Vertex WGSL structural guards (empty, '@', non-ASCII, oversized).
        for bad_v in [
            String::new(),
            "@vertex fn bad() {}".into(),
            "// π\nreturn oe_vertex(v);".into(),
            " ".repeat(MAX_MATERIAL_SOURCE_BYTES + 1),
        ] {
            let mut bad_vp = crate::fixtures::example();
            bad_vp.materials.insert(
                "bad_v".into(),
                MaterialAsset {
                    vertex: Some(bad_v),
                    ..Default::default()
                },
            );
            assert!(validate_structure(&bad_vp).is_err());
        }
    }
}
