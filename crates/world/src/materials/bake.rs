//! Deterministic CPU Naga 31 IR 2×2-quad material baker.
//!
//! Evaluates `MaterialAsset` and `MaterialInstance` definitions offline with zero GPU
//! dependency and bit-for-bit determinism across macOS, Linux, Windows, and CI.
//! Programmable materials compile via `super::shader::bake_shader_wgsl` into Naga 31 IR
//! and run in lockstep across 2×2 pixel quads so screen-space derivatives (`dpdx`,
//! `dpdy`, `fwidth`) used by `oe_bump_height`, `oe_sample`, and `oe_triplanar` match
//! GPU fragment shading.

use super::{BlendMode, ParamKind, ParamValue, ResolvedMaterial, shader};
use naga::{
    ArraySize, BinaryOperator, DerivativeAxis, Expression as E, Handle, ImageQuery, Literal,
    MathFunction, RelationalFunction, ScalarKind, ShaderStage, Statement as S, SwitchValue,
    SwizzleComponent, TypeInner, UnaryOperator, VectorSize,
    valid::{Capabilities, ValidationFlags, Validator},
};
use std::collections::{BTreeMap, BTreeSet};

const UNBOUND_SURFACE_SLOT: u32 = 2016;
const MAX_LOOP_ITERS: u32 = 65_536;
const MAX_CALL_DEPTH: usize = 128;
const DEFAULT_ROUGHNESS: f32 = 0.55;

/// Input surface texture layer supplied to `bake_material` for `base_surface` or
/// `ParamKind::Surface` material parameters.
#[derive(Clone, Debug)]
pub struct BakeInputSurface {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8 base color (gamma-2 RGB + linear alpha)
    pub color: Vec<u8>,
    /// Tightly packed RGBA8 tangent normal XY (0.5 + 0.5*n.xy), roughness, metallic
    pub response: Vec<u8>,
}

/// Resolution and simulation environment parameters for baking a material tile.
#[derive(Clone, Copy, Debug)]
pub struct BakeOptions {
    pub edge: u32,
    pub time: f32,
    pub wetness: f32,
    pub tile_scale: f32,
}

/// Deterministically baked PBR surface planes emitted by `bake_material`.
#[derive(Clone, Debug)]
pub struct BakedSurface {
    pub edge: u32,
    /// Tightly packed RGBA8 (gamma-2 RGB + alpha), len = edge * edge * 4
    pub color: Vec<u8>,
    /// Tightly packed RGBA8 (tangent normal X, Y, 255, 255), len = edge * edge * 4
    pub normal: Vec<u8>,
    /// Tightly packed RGBA8 (roughness in R/G/B, 255), len = edge * edge * 4
    pub roughness: Vec<u8>,
    /// Tightly packed RGBA8 (metallic in R/G/B, 255), len = edge * edge * 4
    pub metallic: Vec<u8>,
    /// Tightly packed RGBA8 (alpha in R/G/B/A), len = edge * edge * 4
    pub alpha: Vec<u8>,
    /// Tightly packed RGBA8 (ao in R/G/B, 255), len = edge * edge * 4
    pub ao: Vec<u8>,
    /// Tightly packed linear f32 RGB emission, len = edge * edge * 3
    pub emission_linear: Vec<f32>,
    pub has_emission: bool,
    pub has_alpha: bool,
}

/// Bakes a `MaterialAsset` or `MaterialInstance` (`target_id`) over `[0, 1]^2` UV space
/// into deterministic PBR texture planes on CPU without requiring any GPU driver.
pub fn bake_material(
    project: &crate::Project,
    target_id: &str,
    surfaces: &BTreeMap<String, BakeInputSurface>,
    opts: &BakeOptions,
) -> crate::Result<BakedSurface> {
    validate_options(opts)?;

    let resolved = super::resolve(project, target_id)
        .ok_or_else(|| format!("unknown material {target_id:?}"))?;

    let (layers, slot_map) = collect_bake_layers(&resolved, surfaces)?;
    let base_color_rgb = match resolved.color {
        Some(hex) => crate::visual::parse_hex_color(hex)?,
        None => [1.0, 1.0, 1.0],
    };
    let rough = resolved.roughness.unwrap_or(DEFAULT_ROUGHNESS).clamp(0.04, 1.0);
    let metal = resolved.metallic.unwrap_or(0.0).clamp(0.0, 1.0);
    let opacity = resolved.opacity.unwrap_or(1.0).clamp(0.0, 1.0);
    let base_slot = resolved
        .base_surface
        .filter(|s| !s.is_empty())
        .and_then(|s| slot_map.get(s).copied());

    if !resolved.master.has_fragment() {
        return Ok(bake_fast_path(
            &resolved,
            &layers,
            base_slot,
            base_color_rgb,
            rough,
            metal,
            opacity,
            opts,
        ));
    }

    let layout = shader::layout_params(&resolved.master.params);
    let packed_params = shader::pack_instance_params(&layout, &resolved.params, |id| {
        slot_map.get(id).copied().unwrap_or(UNBOUND_SURFACE_SLOT)
    });

    let effective_wetness = (opts.wetness * resolved.wetness.unwrap_or(1.0)).clamp(0.0, 1.0);
    let pbr_w = base_slot.map_or(-1.0_f32, |s| s as f32);
    let bake_uniform = Val::Struct(
        vec![
            Val::F32(opts.tile_scale),
            Val::F32(opts.time),
            Val::F32(effective_wetness),
            Val::U32(0),
            Val::Vec4f([base_color_rgb[0], base_color_rgb[1], base_color_rgb[2], 1.0]),
            Val::Vec4f([rough, metal, opacity, pbr_w]),
        ]
        .into_boxed_slice(),
    );

    let env = BakeEnv {
        bake_uniform,
        bake_layers: Val::Vec4u([layers.len() as u32, 0, 0, 0]),
        params_table: packed_params,
        layers,
    };

    let wgsl = shader::bake_shader_wgsl(project, target_id)?;
    let module = naga::front::wgsl::parse_str(&wgsl)
        .map_err(|e| format!("bake shader WGSL parse failed for {target_id:?}:\n{}", e.emit_to_string(&wgsl)))?;
    Validator::new(ValidationFlags::all(), Capabilities::CUBE_ARRAY_TEXTURES)
        .validate(&module)
        .map_err(|e| {
            format!(
                "bake shader Naga validation failed for {target_id:?}:\n{}",
                e.emit_to_string(&wgsl)
            )
        })?;

    let compiled = CompiledModule::build(&module)?;
    bake_naga_quads(&compiled, &env, resolved.blend, opts.edge)
}

fn validate_options(opts: &BakeOptions) -> crate::Result<()> {
    if opts.edge < 8 || opts.edge > 16384 || !opts.edge.is_multiple_of(2) {
        return Err(format!(
            "bake edge must be an even integer in 8..=16384 (got {})",
            opts.edge
        ));
    }
    if !opts.time.is_finite() {
        return Err("bake time must be finite".into());
    }
    if !opts.wetness.is_finite() || !(0.0..=1.0).contains(&opts.wetness) {
        return Err(format!(
            "bake wetness must be finite in [0, 1] (got {})",
            opts.wetness
        ));
    }
    if !opts.tile_scale.is_finite() || opts.tile_scale <= 0.0 {
        return Err(format!(
            "bake tile_scale must be finite and > 0 (got {})",
            opts.tile_scale
        ));
    }
    Ok(())
}

struct BakeLayer<'a> {
    width: u32,
    height: u32,
    color: &'a [u8],
    response: &'a [u8],
}

fn collect_bake_layers<'a>(
    resolved: &ResolvedMaterial<'_>,
    surfaces: &'a BTreeMap<String, BakeInputSurface>,
) -> crate::Result<(Vec<BakeLayer<'a>>, BTreeMap<String, u32>)> {
    let mut referenced = BTreeSet::new();
    if let Some(s) = resolved.base_surface
        && !s.is_empty()
    {
        referenced.insert(s.to_string());
    }
    for (name, spec) in &resolved.master.params {
        if spec.kind == ParamKind::Surface
            && let Some(ParamValue::Text(s)) = resolved.params.get(name)
            && !s.is_empty()
        {
            referenced.insert(s.clone());
        }
    }

    let mut layers = Vec::new();
    let mut slot_map = BTreeMap::new();
    for id in referenced {
        if let Some(surf) = surfaces.get(&id) {
            if surf.width == 0 || surf.height == 0 {
                return Err(format!(
                    "input surface {id:?} has zero dimension ({}x{})",
                    surf.width, surf.height
                ));
            }
            let expected = (surf.width as usize)
                .checked_mul(surf.height as usize)
                .and_then(|n| n.checked_mul(4))
                .ok_or_else(|| format!("input surface {id:?} dimensions overflow"))?;
            if surf.color.len() != expected || surf.response.len() != expected {
                return Err(format!(
                    "input surface {id:?} buffer size mismatch: expected {expected} bytes for {}x{} RGBA8, got color={} response={}",
                    surf.width,
                    surf.height,
                    surf.color.len(),
                    surf.response.len()
                ));
            }
            let slot = layers.len() as u32;
            if slot >= UNBOUND_SURFACE_SLOT {
                return Err(format!(
                    "material references more than {UNBOUND_SURFACE_SLOT} input surfaces"
                ));
            }
            layers.push(BakeLayer {
                width: surf.width,
                height: surf.height,
                color: &surf.color,
                response: &surf.response,
            });
            slot_map.insert(id, slot);
        }
    }
    Ok((layers, slot_map))
}

#[inline]
fn f32_to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

#[inline]
fn wgsl_fract(x: f32) -> f32 {
    x - x.floor()
}

#[inline]
fn sample_rgba8_bilinear(
    data: &[u8],
    width: u32,
    height: u32,
    u: f32,
    v: f32,
    offset: [i32; 2],
    clamp_to_edge: bool,
) -> [f32; 4] {
    let w = width as i32;
    let h = height as i32;
    let (fu, fv) = if clamp_to_edge {
        (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
    } else {
        (wgsl_fract(u), wgsl_fract(v))
    };
    let tx = fu * (width as f32) - 0.5;
    let ty = fv * (height as f32) - 0.5;
    let x0 = tx.floor() as i32;
    let y0 = ty.floor() as i32;
    let fx = tx - (x0 as f32);
    let fy = ty - (y0 as f32);

    let wrap = |c: i32, lim: i32| -> usize {
        if clamp_to_edge {
            c.clamp(0, lim - 1) as usize
        } else {
            c.rem_euclid(lim) as usize
        }
    };

    let ix0 = wrap(x0.wrapping_add(offset[0]), w);
    let ix1 = wrap(x0.wrapping_add(1).wrapping_add(offset[0]), w);
    let iy0 = wrap(y0.wrapping_add(offset[1]), h);
    let iy1 = wrap(y0.wrapping_add(1).wrapping_add(offset[1]), h);

    let wu = width as usize;
    let fetch = |x: usize, y: usize| -> [f32; 4] {
        let base = (y * wu + x) * 4;
        [
            data[base] as f32 * (1.0 / 255.0),
            data[base + 1] as f32 * (1.0 / 255.0),
            data[base + 2] as f32 * (1.0 / 255.0),
            data[base + 3] as f32 * (1.0 / 255.0),
        ]
    };

    let c00 = fetch(ix0, iy0);
    let c10 = fetch(ix1, iy0);
    let c01 = fetch(ix0, iy1);
    let c11 = fetch(ix1, iy1);

    let w00 = (1.0 - fx) * (1.0 - fy);
    let w10 = fx * (1.0 - fy);
    let w01 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    [
        c00[0] * w00 + c10[0] * w10 + c01[0] * w01 + c11[0] * w11,
        c00[1] * w00 + c10[1] * w10 + c01[1] * w01 + c11[1] * w11,
        c00[2] * w00 + c10[2] * w10 + c01[2] * w01 + c11[2] * w11,
        c00[3] * w00 + c10[3] * w10 + c01[3] * w01 + c11[3] * w11,
    ]
}

#[allow(clippy::too_many_arguments)]
fn bake_fast_path(
    resolved: &ResolvedMaterial<'_>,
    layers: &[BakeLayer<'_>],
    base_slot: Option<u32>,
    base_color_rgb: [f32; 3],
    rough_base: f32,
    metal_base: f32,
    opacity_base: f32,
    opts: &BakeOptions,
) -> BakedSurface {
    let edge = opts.edge as usize;
    let px_count = edge * edge;
    let mut color = vec![0u8; px_count * 4];
    let mut normal = vec![0u8; px_count * 4];
    let mut roughness = vec![0u8; px_count * 4];
    let mut metallic = vec![0u8; px_count * 4];
    let mut alpha = vec![0u8; px_count * 4];
    let mut ao = vec![0u8; px_count * 4];
    let mut emission_linear = vec![0.0_f32; px_count * 3];

    let em_scale = resolved.emission.unwrap_or(0.0).max(0.0);
    let tile_scale = opts.tile_scale.max(1e-4);
    let inv_edge = 1.0 / (opts.edge as f32);
    let layer = base_slot.and_then(|s| layers.get(s as usize));

    let mut max_em = 0.0_f32;
    let mut min_alpha = 255u8;

    for py in 0..edge {
        let v = (py as f32 + 0.5) * inv_edge * tile_scale;
        for px in 0..edge {
            let u = (px as f32 + 0.5) * inv_edge * tile_scale;
            let mut base = base_color_rgb;
            let mut r = rough_base;
            let mut m = metal_base;
            let mut op = opacity_base;
            let mut nt = [0.0_f32, 0.0_f32];

            if let Some(l) = layer {
                let tex = sample_rgba8_bilinear(l.color, l.width, l.height, u, v, [0, 0], false);
                let nrm = sample_rgba8_bilinear(l.response, l.width, l.height, u, v, [0, 0], false);
                base[0] *= tex[0] * tex[0];
                base[1] *= tex[1] * tex[1];
                base[2] *= tex[2] * tex[2];
                op = (op * tex[3]).clamp(0.0, 1.0);
                r = (r * nrm[2]).clamp(0.04, 1.0);
                m = (m * nrm[3]).clamp(0.0, 1.0);
                let dx = ((nrm[0] * 255.0 - 128.0) / 127.0).max(-1.0);
                let dy = ((nrm[1] * 255.0 - 128.0) / 127.0).max(-1.0);
                let dz = (1.0 - (dx * dx + dy * dy)).max(0.035).sqrt();
                let inv_len = 1.0 / (dx * dx + dy * dy + dz * dz).sqrt();
                nt = [(dx * inv_len).clamp(-1.0, 1.0), (dy * inv_len).clamp(-1.0, 1.0)];
            }

            let out_em = [base[0] * em_scale, base[1] * em_scale, base[2] * em_scale];
            let r8 = f32_to_u8(base[0].clamp(0.0, 1.0).sqrt());
            let g8 = f32_to_u8(base[1].clamp(0.0, 1.0).sqrt());
            let b8 = f32_to_u8(base[2].clamp(0.0, 1.0).sqrt());
            let a8 = f32_to_u8(op);
            let nx8 = f32_to_u8(0.5 + 0.5 * nt[0]);
            let ny8 = f32_to_u8(0.5 + 0.5 * nt[1]);
            let rough8 = f32_to_u8(r);
            let metal8 = f32_to_u8(m);

            max_em = max_em.max(out_em[0]).max(out_em[1]).max(out_em[2]);
            min_alpha = min_alpha.min(a8);

            let p = py * edge + px;
            let i4 = p * 4;
            let i3 = p * 3;
            color[i4..i4 + 4].copy_from_slice(&[r8, g8, b8, a8]);
            normal[i4..i4 + 4].copy_from_slice(&[nx8, ny8, 255, 255]);
            roughness[i4..i4 + 4].copy_from_slice(&[rough8, rough8, rough8, 255]);
            metallic[i4..i4 + 4].copy_from_slice(&[metal8, metal8, metal8, 255]);
            alpha[i4..i4 + 4].copy_from_slice(&[a8, a8, a8, a8]);
            ao[i4..i4 + 4].copy_from_slice(&[255, 255, 255, 255]);
            emission_linear[i3..i3 + 3].copy_from_slice(&out_em);
        }
    }

    BakedSurface {
        edge: opts.edge,
        color,
        normal,
        roughness,
        metallic,
        alpha,
        ao,
        emission_linear,
        has_emission: max_em > 1e-4,
        has_alpha: min_alpha < 254 || resolved.blend != BlendMode::Opaque,
    }
}

// ============================================================================
// Compact Runtime Value & Pointer Representation
// ============================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageKind {
    BakeRgb,
    BakeOrm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PtrVal {
    base: u16,
    is_global: bool,
    len: u8,
    path: [u16; 6],
}

impl PtrVal {
    #[inline]
    fn local(index: usize) -> Self {
        Self {
            base: index as u16,
            is_global: false,
            len: 0,
            path: [0; 6],
        }
    }

    #[inline]
    fn global(index: usize) -> Self {
        Self {
            base: index as u16,
            is_global: true,
            len: 0,
            path: [0; 6],
        }
    }

    #[inline]
    fn push(mut self, idx: u32) -> crate::Result<Self> {
        let len = self.len as usize;
        if len >= self.path.len() {
            return Err("pointer access chain exceeds maximum depth of 6".into());
        }
        self.path[len] = idx.min(u32::from(u16::MAX)) as u16;
        self.len += 1;
        Ok(self)
    }

    #[inline]
    fn slice(&self) -> &[u16] {
        &self.path[..self.len as usize]
    }
}

#[derive(Clone, Debug)]
struct MatRectData {
    cols: u8,
    rows: u8,
    data: [[f32; 4]; 4],
}

#[derive(Clone, Debug)]
enum Val {
    Unit,
    Bool(bool),
    F32(f32),
    U32(u32),
    I32(i32),
    Vec2f([f32; 2]),
    Vec3f([f32; 3]),
    Vec4f([f32; 4]),
    Vec2u([u32; 2]),
    Vec3u([u32; 3]),
    Vec4u([u32; 4]),
    Vec2i([i32; 2]),
    Vec3i([i32; 3]),
    Vec4i([i32; 4]),
    Vec2b([bool; 2]),
    Vec3b([bool; 3]),
    Vec4b([bool; 4]),
    Mat2f([[f32; 2]; 2]),
    Mat3f(Box<[[f32; 3]; 3]>),
    Mat4f(Box<[[f32; 4]; 4]>),
    MatRect(Box<MatRectData>),
    Ptr(PtrVal),
    Image(ImageKind),
    Sampler,
    Struct(Box<[Val]>),
    Array(Box<[Val]>),
}

impl Val {
    #[inline]
    fn as_f32(&self) -> crate::Result<f32> {
        match *self {
            Self::F32(v) => Ok(v),
            _ => Err(format!("expected f32, got {self:?}")),
        }
    }

    #[inline]
    fn as_u32(&self) -> crate::Result<u32> {
        match *self {
            Self::U32(v) => Ok(v),
            _ => Err(format!("expected u32, got {self:?}")),
        }
    }

    #[inline]
    fn as_i32(&self) -> crate::Result<i32> {
        match *self {
            Self::I32(v) => Ok(v),
            _ => Err(format!("expected i32, got {self:?}")),
        }
    }

    #[inline]
    fn as_bool(&self) -> crate::Result<bool> {
        match *self {
            Self::Bool(v) => Ok(v),
            _ => Err(format!("expected bool, got {self:?}")),
        }
    }

    #[inline]
    fn as_index(&self) -> crate::Result<u32> {
        match *self {
            Self::U32(v) => Ok(v),
            Self::I32(v) => Ok(v.max(0) as u32),
            _ => Err(format!("expected integer index, got {self:?}")),
        }
    }

    #[inline]
    fn as_vec2f(&self) -> crate::Result<[f32; 2]> {
        match *self {
            Self::Vec2f(v) => Ok(v),
            _ => Err(format!("expected vec2f, got {self:?}")),
        }
    }

    #[inline]
    fn as_vec3f(&self) -> crate::Result<[f32; 3]> {
        match *self {
            Self::Vec3f(v) => Ok(v),
            _ => Err(format!("expected vec3f, got {self:?}")),
        }
    }

    #[inline]
    fn as_vec4f(&self) -> crate::Result<[f32; 4]> {
        match *self {
            Self::Vec4f(v) => Ok(v),
            _ => Err(format!("expected vec4f, got {self:?}")),
        }
    }

    #[inline]
    fn as_ptr(&self) -> crate::Result<PtrVal> {
        match *self {
            Self::Ptr(p) => Ok(p),
            _ => Err(format!("expected pointer, got {self:?}")),
        }
    }

    #[inline]
    fn as_mat_dims(&self) -> Option<(usize, usize, [[f32; 4]; 4])> {
        match self {
            Self::Mat2f(m) => {
                let mut d = [[0.0; 4]; 4];
                for c in 0..2 {
                    for r in 0..2 {
                        d[c][r] = m[c][r];
                    }
                }
                Some((2, 2, d))
            }
            Self::Mat3f(m) => {
                let mut d = [[0.0; 4]; 4];
                for c in 0..3 {
                    for r in 0..3 {
                        d[c][r] = m[c][r];
                    }
                }
                Some((3, 3, d))
            }
            Self::Mat4f(m) => Some((4, 4, **m)),
            Self::MatRect(m) => Some((m.cols as usize, m.rows as usize, m.data)),
            _ => None,
        }
    }

    fn from_mat_dims(cols: usize, rows: usize, data: [[f32; 4]; 4]) -> Self {
        match (cols, rows) {
            (2, 2) => Self::Mat2f([[data[0][0], data[0][1]], [data[1][0], data[1][1]]]),
            (3, 3) => Self::Mat3f(Box::new([
                [data[0][0], data[0][1], data[0][2]],
                [data[1][0], data[1][1], data[1][2]],
                [data[2][0], data[2][1], data[2][2]],
            ])),
            (4, 4) => Self::Mat4f(Box::new(data)),
            _ => Self::MatRect(Box::new(MatRectData {
                cols: cols as u8,
                rows: rows as u8,
                data,
            })),
        }
    }

    #[inline]
    fn float_slice(&self) -> Option<(&[f32], usize)> {
        match self {
            Self::F32(x) => Some((std::slice::from_ref(x), 1)),
            Self::Vec2f(v) => Some((v, 2)),
            Self::Vec3f(v) => Some((v, 3)),
            Self::Vec4f(v) => Some((v, 4)),
            _ => None,
        }
    }

    #[inline]
    fn from_floats(len: usize, buf: [f32; 4]) -> Self {
        match len {
            1 => Self::F32(buf[0]),
            2 => Self::Vec2f([buf[0], buf[1]]),
            3 => Self::Vec3f([buf[0], buf[1], buf[2]]),
            _ => Self::Vec4f(buf),
        }
    }
}

// ============================================================================
// Pre-Compiled Naga 31 Module & Environment
// ============================================================================

struct BakeEnv<'a> {
    bake_uniform: Val,
    bake_layers: Val,
    params_table: Vec<[f32; 4]>,
    layers: Vec<BakeLayer<'a>>,
}

impl BakeEnv<'_> {
    fn image_dims(&self, level: u32) -> [u32; 2] {
        let mut max_w = 0u32;
        let mut max_h = 0u32;
        for l in &self.layers {
            max_w = max_w.max(l.width);
            max_h = max_h.max(l.height);
        }
        if max_w == 0 || max_h == 0 {
            return [1, 1];
        }
        let shift = level.min(31);
        [(max_w >> shift).max(1), (max_h >> shift).max(1)]
    }
}

#[derive(Clone, Debug)]
enum GlobalKind {
    BakeUniform,
    MatParams,
    BakeRgb,
    BakeOrm,
    BakeSampler,
    BakeLayers,
    Static(Val),
}

struct CompiledFunction {
    /// Pre-evaluated constant/implicit expressions (`Literal`, `Constant`, `ZeroValue`,
    /// `GlobalVariable`, `LocalVariable`) indexed by `Handle<Expression>::index()`.
    const_exprs: Vec<Option<Val>>,
    /// `(expr_index, arg_index)` pairs for `Expression::FunctionArgument`.
    arg_exprs: Vec<(usize, usize)>,
    /// Initial values for each `LocalVariable` in `func.local_variables`.
    local_inits: Vec<Val>,
    /// Zero value for this function's return type (`Val::Unit` if void).
    ret_zero: Val,
}

struct CompiledModule<'a> {
    module: &'a naga::Module,
    globals: Vec<GlobalKind>,
    functions: Vec<CompiledFunction>,
    fs_bake_index: usize,
    fs_bake_compiled: CompiledFunction,
}

impl<'a> CompiledModule<'a> {
    fn build(module: &'a naga::Module) -> crate::Result<Self> {
        // 1. Pre-evaluate all module-scope global expressions in topological order.
        let mut global_exprs: Vec<Val> = Vec::with_capacity(module.global_expressions.len());
        for (_, expr) in module.global_expressions.iter() {
            let val = eval_const_expr(module, expr, &global_exprs, &global_exprs)?;
            global_exprs.push(val);
        }

        // 2. Classify global variables.
        let mut globals = Vec::with_capacity(module.global_variables.len());
        for (_, gv) in module.global_variables.iter() {
            let kind = match gv.binding {
                Some(naga::ResourceBinding { group: 0, binding: 0 }) => GlobalKind::BakeUniform,
                Some(naga::ResourceBinding { group: 0, binding: 1 }) => GlobalKind::MatParams,
                Some(naga::ResourceBinding { group: 0, binding: 2 }) => GlobalKind::BakeRgb,
                Some(naga::ResourceBinding { group: 0, binding: 3 }) => GlobalKind::BakeOrm,
                Some(naga::ResourceBinding { group: 0, binding: 4 }) => GlobalKind::BakeSampler,
                Some(naga::ResourceBinding { group: 0, binding: 5 }) => GlobalKind::BakeLayers,
                _ => match gv.name.as_deref() {
                    Some("bake") => GlobalKind::BakeUniform,
                    Some("oe_mat_params") => GlobalKind::MatParams,
                    Some("bake_rgb") => GlobalKind::BakeRgb,
                    Some("bake_orm") => GlobalKind::BakeOrm,
                    Some("bake_sampler") => GlobalKind::BakeSampler,
                    Some("bake_layers") => GlobalKind::BakeLayers,
                    _ => {
                        let init = if let Some(h) = gv.init {
                            global_exprs[h.index()].clone()
                        } else {
                            zero_value(module, gv.ty)?
                        };
                        GlobalKind::Static(init)
                    }
                },
            };
            globals.push(kind);
        }

        // 3. Compile regular functions.
        let mut functions = Vec::with_capacity(module.functions.len());
        for (_, func) in module.functions.iter() {
            functions.push(compile_function(module, func, &global_exprs, &globals)?);
        }

        // 4. Locate `@fragment fn fs_bake` entry point.
        let (fs_bake_index, ep) = module
            .entry_points
            .iter()
            .enumerate()
            .find(|(_, ep)| ep.stage == ShaderStage::Fragment && ep.name == "fs_bake")
            .ok_or_else(|| "bake shader is missing @fragment fn fs_bake entry point".to_string())?;
        let fs_bake_compiled = compile_function(module, &ep.function, &global_exprs, &globals)?;

        Ok(Self {
            module,
            globals,
            functions,
            fs_bake_index,
            fs_bake_compiled,
        })
    }

    #[inline]
    fn fs_bake(&self) -> (&naga::Function, &CompiledFunction) {
        (
            &self.module.entry_points[self.fs_bake_index].function,
            &self.fs_bake_compiled,
        )
    }
}

fn compile_function(
    module: &naga::Module,
    func: &naga::Function,
    global_exprs: &[Val],
    globals: &[GlobalKind],
) -> crate::Result<CompiledFunction> {
    let mut const_exprs: Vec<Option<Val>> = vec![None; func.expressions.len()];
    let mut arg_exprs = Vec::new();

    for (h, expr) in func.expressions.iter() {
        let idx = h.index();
        match expr {
            E::Literal(lit) => const_exprs[idx] = Some(eval_literal(*lit)),
            E::Constant(ch) => {
                let init_h = module.constants[*ch].init;
                const_exprs[idx] = Some(global_exprs[init_h.index()].clone());
            }
            E::Override(oh) => {
                let ov = &module.overrides[*oh];
                let val = if let Some(init_h) = ov.init {
                    global_exprs[init_h.index()].clone()
                } else {
                    zero_value(module, ov.ty)?
                };
                const_exprs[idx] = Some(val);
            }
            E::ZeroValue(ty) => {
                const_exprs[idx] = Some(zero_value(module, *ty)?);
            }
            E::GlobalVariable(gv_h) => {
                let gv_idx = gv_h.index();
                let val = match &globals[gv_idx] {
                    GlobalKind::BakeRgb => Val::Image(ImageKind::BakeRgb),
                    GlobalKind::BakeOrm => Val::Image(ImageKind::BakeOrm),
                    GlobalKind::BakeSampler => Val::Sampler,
                    _ => Val::Ptr(PtrVal::global(gv_idx)),
                };
                const_exprs[idx] = Some(val);
            }
            E::LocalVariable(lv_h) => {
                const_exprs[idx] = Some(Val::Ptr(PtrVal::local(lv_h.index())));
            }
            E::FunctionArgument(arg_idx) => {
                arg_exprs.push((idx, *arg_idx as usize));
            }
            _ => {}
        }
    }

    let mut local_inits = Vec::with_capacity(func.local_variables.len());
    for (_, lv) in func.local_variables.iter() {
        let init = if let Some(init_h) = lv.init {
            eval_func_const_expr(module, func, init_h, global_exprs, &const_exprs)?
        } else {
            zero_value(module, lv.ty)?
        };
        local_inits.push(init);
    }

    let ret_zero = if let Some(res) = &func.result {
        zero_value(module, res.ty)?
    } else {
        Val::Unit
    };

    Ok(CompiledFunction {
        const_exprs,
        arg_exprs,
        local_inits,
        ret_zero,
    })
}

fn eval_func_const_expr(
    module: &naga::Module,
    func: &naga::Function,
    h: Handle<E>,
    global_exprs: &[Val],
    const_exprs: &[Option<Val>],
) -> crate::Result<Val> {
    if let Some(v) = &const_exprs[h.index()] {
        return Ok(v.clone());
    }
    let expr = &func.expressions[h];
    // Recursively resolve subexpressions from func.expressions for constant local initializers.
    let mut cache: BTreeMap<usize, Val> = BTreeMap::new();
    fn rec(
        module: &naga::Module,
        func: &naga::Function,
        h: Handle<E>,
        global_exprs: &[Val],
        const_exprs: &[Option<Val>],
        cache: &mut BTreeMap<usize, Val>,
    ) -> crate::Result<Val> {
        let idx = h.index();
        if let Some(v) = &const_exprs[idx] {
            return Ok(v.clone());
        }
        if let Some(v) = cache.get(&idx) {
            return Ok(v.clone());
        }
        let get = |child: Handle<E>, cache: &mut BTreeMap<usize, Val>| {
            rec(module, func, child, global_exprs, const_exprs, cache)
        };
        let v = match &func.expressions[h] {
            E::Literal(lit) => eval_literal(*lit),
            E::Constant(ch) => global_exprs[module.constants[*ch].init.index()].clone(),
            E::ZeroValue(ty) => zero_value(module, *ty)?,
            E::Compose { ty, components } => {
                let mut vals = Vec::with_capacity(components.len());
                for &c in components {
                    vals.push(get(c, cache)?);
                }
                eval_compose(module, *ty, vals.len(), |i| &vals[i])?
            }
            E::Splat { size, value } => {
                let sv = get(*value, cache)?;
                eval_splat(*size, &sv)?
            }
            E::Swizzle {
                size,
                vector,
                pattern,
            } => {
                let vv = get(*vector, cache)?;
                eval_swizzle(*size, &vv, *pattern)?
            }
            E::Access { base, index } => {
                let bv = get(*base, cache)?;
                let iv = get(*index, cache)?.as_index()?;
                eval_access(&bv, iv)?
            }
            E::AccessIndex { base, index } => {
                let bv = get(*base, cache)?;
                eval_access(&bv, *index)?
            }
            E::Unary { op, expr } => {
                let ev = get(*expr, cache)?;
                eval_unary(*op, &ev)?
            }
            E::Binary { op, left, right } => {
                let lv = get(*left, cache)?;
                let rv = get(*right, cache)?;
                eval_binary(*op, &lv, &rv)?
            }
            E::Select {
                condition,
                accept,
                reject,
            } => {
                let cv = get(*condition, cache)?;
                let av = get(*accept, cache)?;
                let rv = get(*reject, cache)?;
                eval_select(&cv, &av, &rv)?
            }
            E::Relational { fun, argument } => {
                let av = get(*argument, cache)?;
                eval_relational(*fun, &av)?
            }
            E::As { expr, target } => {
                let ev = get(*expr, cache)?;
                eval_as(&ev, target.kind)?
            }
            E::Bitcast { expr, ty } => {
                let ev = get(*expr, cache)?;
                eval_bitcast(module, &ev, *ty)?
            }
            E::Math {
                fun,
                arg,
                arg1,
                arg2,
                arg3,
            } => {
                let a0 = get(*arg, cache)?;
                let a1 = arg1.map(|x| get(x, cache)).transpose()?;
                let a2 = arg2.map(|x| get(x, cache)).transpose()?;
                let a3 = arg3.map(|x| get(x, cache)).transpose()?;
                eval_math(*fun, &a0, a1.as_ref(), a2.as_ref(), a3.as_ref())?
            }
            other => {
                return Err(format!(
                    "unsupported constant local initializer expression: {other:?}"
                ));
            }
        };
        cache.insert(idx, v.clone());
        Ok(v)
    }
    let _ = expr;
    rec(module, func, h, global_exprs, const_exprs, &mut cache)
}

fn eval_const_expr(
    module: &naga::Module,
    expr: &E,
    arena_vals: &[Val],
    global_vals: &[Val],
) -> crate::Result<Val> {
    match expr {
        E::Literal(lit) => Ok(eval_literal(*lit)),
        E::Constant(ch) => Ok(global_vals[module.constants[*ch].init.index()].clone()),
        E::Override(oh) => {
            let ov = &module.overrides[*oh];
            if let Some(init_h) = ov.init {
                Ok(global_vals[init_h.index()].clone())
            } else {
                zero_value(module, ov.ty)
            }
        }
        E::ZeroValue(ty) => zero_value(module, *ty),
        E::Compose { ty, components } => {
            eval_compose(module, *ty, components.len(), |i| &arena_vals[components[i].index()])
        }
        E::Splat { size, value } => eval_splat(*size, &arena_vals[value.index()]),
        E::Swizzle {
            size,
            vector,
            pattern,
        } => eval_swizzle(*size, &arena_vals[vector.index()], *pattern),
        E::Access { base, index } => {
            let idx = arena_vals[index.index()].as_index()?;
            eval_access(&arena_vals[base.index()], idx)
        }
        E::AccessIndex { base, index } => eval_access(&arena_vals[base.index()], *index),
        E::Unary { op, expr } => eval_unary(*op, &arena_vals[expr.index()]),
        E::Binary { op, left, right } => {
            eval_binary(*op, &arena_vals[left.index()], &arena_vals[right.index()])
        }
        E::Select {
            condition,
            accept,
            reject,
        } => eval_select(
            &arena_vals[condition.index()],
            &arena_vals[accept.index()],
            &arena_vals[reject.index()],
        ),
        E::Relational { fun, argument } => eval_relational(*fun, &arena_vals[argument.index()]),
        E::As { expr, target } => eval_as(&arena_vals[expr.index()], target.kind),
        E::Bitcast { expr, ty } => eval_bitcast(module, &arena_vals[expr.index()], *ty),
        E::Math {
            fun,
            arg,
            arg1,
            arg2,
            arg3,
        } => eval_math(
            *fun,
            &arena_vals[arg.index()],
            arg1.map(|h| &arena_vals[h.index()]),
            arg2.map(|h| &arena_vals[h.index()]),
            arg3.map(|h| &arena_vals[h.index()]),
        ),
        other => Err(format!("unsupported constant expression: {other:?}")),
    }
}

fn eval_literal(lit: Literal) -> Val {
    match lit {
        Literal::F32(v) => Val::F32(v),
        Literal::F64(v) => Val::F32(v as f32),
        Literal::F16(v) => Val::F32(v.to_f32()),
        Literal::U32(v) => Val::U32(v),
        Literal::I32(v) => Val::I32(v),
        Literal::U16(v) => Val::U32(u32::from(v)),
        Literal::I16(v) => Val::I32(i32::from(v)),
        Literal::U64(v) => Val::U32(v as u32),
        Literal::I64(v) => Val::I32(v as i32),
        Literal::Bool(v) => Val::Bool(v),
        Literal::AbstractInt(v) => Val::I32(v as i32),
        Literal::AbstractFloat(v) => Val::F32(v as f32),
    }
}

fn zero_value(module: &naga::Module, ty: Handle<naga::Type>) -> crate::Result<Val> {
    match &module.types[ty].inner {
        TypeInner::Scalar(s) => Ok(match s.kind {
            ScalarKind::Float | ScalarKind::AbstractFloat => Val::F32(0.0),
            ScalarKind::Uint => Val::U32(0),
            ScalarKind::Sint | ScalarKind::AbstractInt => Val::I32(0),
            ScalarKind::Bool => Val::Bool(false),
        }),
        TypeInner::Vector { size, scalar } => Ok(match (size, scalar.kind) {
            (VectorSize::Bi, ScalarKind::Float | ScalarKind::AbstractFloat) => Val::Vec2f([0.0; 2]),
            (VectorSize::Tri, ScalarKind::Float | ScalarKind::AbstractFloat) => Val::Vec3f([0.0; 3]),
            (VectorSize::Quad, ScalarKind::Float | ScalarKind::AbstractFloat) => Val::Vec4f([0.0; 4]),
            (VectorSize::Bi, ScalarKind::Uint) => Val::Vec2u([0; 2]),
            (VectorSize::Tri, ScalarKind::Uint) => Val::Vec3u([0; 3]),
            (VectorSize::Quad, ScalarKind::Uint) => Val::Vec4u([0; 4]),
            (VectorSize::Bi, ScalarKind::Sint | ScalarKind::AbstractInt) => Val::Vec2i([0; 2]),
            (VectorSize::Tri, ScalarKind::Sint | ScalarKind::AbstractInt) => Val::Vec3i([0; 3]),
            (VectorSize::Quad, ScalarKind::Sint | ScalarKind::AbstractInt) => Val::Vec4i([0; 4]),
            (VectorSize::Bi, ScalarKind::Bool) => Val::Vec2b([false; 2]),
            (VectorSize::Tri, ScalarKind::Bool) => Val::Vec3b([false; 3]),
            (VectorSize::Quad, ScalarKind::Bool) => Val::Vec4b([false; 4]),
        }),
        TypeInner::Matrix { columns, rows, .. } => {
            Ok(Val::from_mat_dims(*columns as usize, *rows as usize, [[0.0; 4]; 4]))
        }
        TypeInner::Struct { members, .. } => {
            let mut fields = Vec::with_capacity(members.len());
            for m in members {
                fields.push(zero_value(module, m.ty)?);
            }
            Ok(Val::Struct(fields.into_boxed_slice()))
        }
        TypeInner::Array {
            base,
            size: ArraySize::Constant(n),
            ..
        } => {
            let elem = zero_value(module, *base)?;
            Ok(Val::Array(vec![elem; n.get() as usize].into_boxed_slice()))
        }
        other => Err(format!("cannot zero-initialize unsupported type: {other:?}")),
    }
}

// ============================================================================
// Parallel 2×2-Quad Driver
// ============================================================================

fn bake_naga_quads(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    blend: BlendMode,
    edge_u32: u32,
) -> crate::Result<BakedSurface> {
    let edge = edge_u32 as usize;
    let quad_rows = edge / 2;
    let px_count = edge * edge;

    let mut color = vec![0u8; px_count * 4];
    let mut normal = vec![0u8; px_count * 4];
    let mut roughness = vec![0u8; px_count * 4];
    let mut metallic = vec![0u8; px_count * 4];
    let mut alpha = vec![0u8; px_count * 4];
    let mut ao = vec![0u8; px_count * 4];
    let mut emission_linear = vec![0.0_f32; px_count * 3];

    let avail = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .min(8);
    let threads = if quad_rows < 4 { 1 } else { avail.min(quad_rows) };
    let strip_qrows = quad_rows.div_ceil(threads);
    let strip_pixels = strip_qrows * 2 * edge;

    let (max_em, min_alpha) = if threads <= 1 {
        let mut pool = Vec::new();
        bake_strip(
            compiled,
            env,
            edge_u32,
            0,
            quad_rows,
            &mut color,
            &mut normal,
            &mut roughness,
            &mut metallic,
            &mut alpha,
            &mut ao,
            &mut emission_linear,
            &mut pool,
        )?
    } else {
        std::thread::scope(|scope| -> crate::Result<(f32, u8)> {
            let mut handles = Vec::with_capacity(threads);
            let iter = color
                .chunks_mut(strip_pixels * 4)
                .zip(normal.chunks_mut(strip_pixels * 4))
                .zip(roughness.chunks_mut(strip_pixels * 4))
                .zip(metallic.chunks_mut(strip_pixels * 4))
                .zip(alpha.chunks_mut(strip_pixels * 4))
                .zip(ao.chunks_mut(strip_pixels * 4))
                .zip(emission_linear.chunks_mut(strip_pixels * 3))
                .enumerate();

            for (strip_idx, ((((((c, n), r), m), a), o), e)) in iter {
                let qy_start = strip_idx * strip_qrows;
                let qy_count = c.len() / (4 * 2 * edge);
                handles.push(scope.spawn(move || {
                    let mut pool = Vec::new();
                    bake_strip(
                        compiled,
                        env,
                        edge_u32,
                        qy_start,
                        qy_count,
                        c,
                        n,
                        r,
                        m,
                        a,
                        o,
                        e,
                        &mut pool,
                    )
                }));
            }

            let mut max_em = 0.0_f32;
            let mut min_alpha = 255u8;
            for h in handles {
                let (strip_em, strip_a) = h
                    .join()
                    .map_err(|_| "material baker worker thread panicked".to_string())??;
                max_em = max_em.max(strip_em);
                min_alpha = min_alpha.min(strip_a);
            }
            Ok((max_em, min_alpha))
        })?
    };

    Ok(BakedSurface {
        edge: edge_u32,
        color,
        normal,
        roughness,
        metallic,
        alpha,
        ao,
        emission_linear,
        has_emission: max_em > 1e-4,
        has_alpha: min_alpha < 254 || blend != BlendMode::Opaque,
    })
}

#[allow(clippy::too_many_arguments)]
fn bake_strip(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    edge_u32: u32,
    qy_start: usize,
    qy_count: usize,
    color: &mut [u8],
    normal: &mut [u8],
    roughness: &mut [u8],
    metallic: &mut [u8],
    alpha: &mut [u8],
    ao: &mut [u8],
    emission_linear: &mut [f32],
    pool: &mut Vec<QuadFrame>,
) -> crate::Result<(f32, u8)> {
    let edge = edge_u32 as usize;
    let quad_cols = edge / 2;
    let inv_edge = 1.0 / (edge_u32 as f32);
    let (fs_fn, fs_compiled) = compiled.fs_bake();

    let mut max_em = 0.0_f32;
    let mut min_alpha = 255u8;

    for local_qy in 0..qy_count {
        let py0 = (qy_start + local_qy) * 2;
        let py1 = py0 + 1;
        let y0 = py0 as f32 + 0.5;
        let y1 = py1 as f32 + 0.5;
        let v0 = y0 * inv_edge;
        let v1 = y1 * inv_edge;

        let local_row0 = local_qy * 2;
        let local_row1 = local_row0 + 1;

        for qx in 0..quad_cols {
            let px0 = qx * 2;
            let px1 = px0 + 1;
            let x0 = px0 as f32 + 0.5;
            let x1 = px1 as f32 + 0.5;
            let u0 = x0 * inv_edge;
            let u1 = x1 * inv_edge;

            // Construct OEBakeVert for the 4 quad lanes: [tl, tr, bl, br].
            let arg_vert: [Val; 4] = [
                Val::Struct(Box::new([Val::Vec4f([x0, y0, 0.0, 1.0]), Val::Vec2f([u0, v0])])),
                Val::Struct(Box::new([Val::Vec4f([x1, y0, 0.0, 1.0]), Val::Vec2f([u1, v0])])),
                Val::Struct(Box::new([Val::Vec4f([x0, y1, 0.0, 1.0]), Val::Vec2f([u0, v1])])),
                Val::Struct(Box::new([Val::Vec4f([x1, y1, 0.0, 1.0]), Val::Vec2f([u1, v1])])),
            ];

            let out = eval_function(
                compiled,
                env,
                fs_fn,
                fs_compiled,
                std::slice::from_ref(&arg_vert),
                [true; 4],
                0,
                pool,
            )?;

            let coords = [
                (local_row0, px0),
                (local_row0, px1),
                (local_row1, px0),
                (local_row1, px1),
            ];

            for (lane, (row, col)) in coords.into_iter().enumerate() {
                let Val::Struct(fields) = &out[lane] else {
                    return Err("fs_bake did not return OEBakeOut struct".into());
                };
                if fields.len() < 3 {
                    return Err("OEBakeOut struct has fewer than 3 fields".into());
                }
                let ca = fields[0].as_vec4f()?;
                let norm_orm = fields[1].as_vec4f()?;
                let em_ao = fields[2].as_vec4f()?;

                let r8 = f32_to_u8(ca[0]);
                let g8 = f32_to_u8(ca[1]);
                let b8 = f32_to_u8(ca[2]);
                let a8 = f32_to_u8(ca[3]);
                let nx8 = f32_to_u8(norm_orm[0]);
                let ny8 = f32_to_u8(norm_orm[1]);
                let rough8 = f32_to_u8(norm_orm[2]);
                let metal8 = f32_to_u8(norm_orm[3]);
                let ao8 = f32_to_u8(em_ao[3]);

                let em_r = if em_ao[0].is_finite() { em_ao[0].max(0.0) } else { 0.0 };
                let em_g = if em_ao[1].is_finite() { em_ao[1].max(0.0) } else { 0.0 };
                let em_b = if em_ao[2].is_finite() { em_ao[2].max(0.0) } else { 0.0 };

                max_em = max_em.max(em_r).max(em_g).max(em_b);
                min_alpha = min_alpha.min(a8);

                let p = row * edge + col;
                let i4 = p * 4;
                let i3 = p * 3;
                color[i4..i4 + 4].copy_from_slice(&[r8, g8, b8, a8]);
                normal[i4..i4 + 4].copy_from_slice(&[nx8, ny8, 255, 255]);
                roughness[i4..i4 + 4].copy_from_slice(&[rough8, rough8, rough8, 255]);
                metallic[i4..i4 + 4].copy_from_slice(&[metal8, metal8, metal8, 255]);
                alpha[i4..i4 + 4].copy_from_slice(&[a8, a8, a8, a8]);
                ao[i4..i4 + 4].copy_from_slice(&[ao8, ao8, ao8, 255]);
                emission_linear[i3..i3 + 3].copy_from_slice(&[em_r, em_g, em_b]);
            }
        }
    }

    Ok((max_em, min_alpha))
}

// ============================================================================
// 4-Lane SIMT Quad Evaluator
// ============================================================================

#[derive(Default)]
struct QuadFrame {
    exprs: Vec<[Val; 4]>,
    locals: Vec<[Val; 4]>,
}

#[inline]
fn any_active(mask: [bool; 4]) -> bool {
    mask[0] || mask[1] || mask[2] || mask[3]
}

#[inline]
fn splat4(v: Val) -> [Val; 4] {
    [v.clone(), v.clone(), v.clone(), v]
}

#[inline]
fn get_expr_lane<'a>(
    cfunc: &'a CompiledFunction,
    frame: &'a QuadFrame,
    h: Handle<E>,
    lane: usize,
) -> &'a Val {
    let idx = h.index();
    if let Some(c) = &cfunc.const_exprs[idx] {
        c
    } else {
        &frame.exprs[idx][lane]
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_function(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    func: &naga::Function,
    cfunc: &CompiledFunction,
    args: &[[Val; 4]],
    mut active: [bool; 4],
    depth: usize,
    pool: &mut Vec<QuadFrame>,
) -> crate::Result<[Val; 4]> {
    if depth >= MAX_CALL_DEPTH {
        return Err(format!(
            "material shader exceeded maximum call depth ({MAX_CALL_DEPTH})"
        ));
    }

    let mut frame = pool.pop().unwrap_or_default();
    let expr_len = func.expressions.len();
    if frame.exprs.len() < expr_len {
        frame.exprs.resize_with(expr_len, || [Val::Unit, Val::Unit, Val::Unit, Val::Unit]);
    }
    frame.locals.clear();
    frame.locals.reserve(cfunc.local_inits.len());
    for init in &cfunc.local_inits {
        frame.locals.push(splat4(init.clone()));
    }

    for &(expr_idx, arg_idx) in &cfunc.arg_exprs {
        frame.exprs[expr_idx] = args[arg_idx].clone();
    }

    let mut ret_val = splat4(cfunc.ret_zero.clone());

    let res = exec_block(
        compiled,
        env,
        func,
        cfunc,
        &func.body,
        &mut frame,
        &mut active,
        &mut ret_val,
        None,
        None,
        depth,
        pool,
    );

    pool.push(frame);
    res?;
    Ok(ret_val)
}

#[allow(clippy::too_many_arguments)]
fn exec_block(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    func: &naga::Function,
    cfunc: &CompiledFunction,
    stmts: &[S],
    frame: &mut QuadFrame,
    active: &mut [bool; 4],
    ret_val: &mut [Val; 4],
    mut break_target: Option<&mut [bool; 4]>,
    mut continue_target: Option<&mut [bool; 4]>,
    depth: usize,
    pool: &mut Vec<QuadFrame>,
) -> crate::Result<()> {
    for stmt in stmts {
        if !any_active(*active) {
            break;
        }
        match stmt {
            S::Emit(range) => {
                for expr_h in range.clone() {
                    let idx = expr_h.index();
                    if cfunc.const_exprs[idx].is_some() {
                        continue;
                    }
                    let val4 = eval_expr_quad(compiled, env, func, cfunc, frame, expr_h)?;
                    frame.exprs[idx] = val4;
                }
            }
            S::Block(inner) => {
                exec_block(
                    compiled,
                    env,
                    func,
                    cfunc,
                    inner,
                    frame,
                    active,
                    ret_val,
                    break_target.as_deref_mut(),
                    continue_target.as_deref_mut(),
                    depth,
                    pool,
                )?;
            }
            S::Store { pointer, value } => {
                for (lane, &is_active) in active.iter().enumerate() {
                    if !is_active {
                        continue;
                    }
                    let ptr = get_expr_lane(cfunc, frame, *pointer, lane).as_ptr()?;
                    if ptr.is_global {
                        return Err("cannot store to read-only global variable in bake shader".into());
                    }
                    let val = get_expr_lane(cfunc, frame, *value, lane).clone();
                    store_at_path(&mut frame.locals[ptr.base as usize][lane], ptr.slice(), val)?;
                }
            }
            S::If {
                condition,
                accept,
                reject,
            } => {
                let mut accept_active = [false; 4];
                let mut reject_active = [false; 4];
                for lane in 0..4 {
                    if active[lane] {
                        if get_expr_lane(cfunc, frame, *condition, lane).as_bool()? {
                            accept_active[lane] = true;
                        } else {
                            reject_active[lane] = true;
                        }
                    }
                }
                if any_active(accept_active) {
                    exec_block(
                        compiled,
                        env,
                        func,
                        cfunc,
                        accept,
                        frame,
                        &mut accept_active,
                        ret_val,
                        break_target.as_deref_mut(),
                        continue_target.as_deref_mut(),
                        depth,
                        pool,
                    )?;
                }
                if any_active(reject_active) {
                    exec_block(
                        compiled,
                        env,
                        func,
                        cfunc,
                        reject,
                        frame,
                        &mut reject_active,
                        ret_val,
                        break_target.as_deref_mut(),
                        continue_target.as_deref_mut(),
                        depth,
                        pool,
                    )?;
                }
                for lane in 0..4 {
                    active[lane] = accept_active[lane] || reject_active[lane];
                }
            }
            S::Switch { selector, cases } => {
                let default_idx = cases
                    .iter()
                    .position(|c| matches!(c.value, SwitchValue::Default));
                let mut entry_case: [Option<usize>; 4] = [None; 4];
                for lane in 0..4 {
                    if !active[lane] {
                        continue;
                    }
                    let sel = get_expr_lane(cfunc, frame, *selector, lane);
                    let matched = cases.iter().position(|c| match (sel, c.value) {
                        (Val::I32(v), SwitchValue::I32(k)) => *v == k,
                        (Val::U32(v), SwitchValue::U32(k)) => *v == k,
                        _ => false,
                    });
                    entry_case[lane] = matched.or(default_idx);
                }

                let mut switch_broken = [false; 4];
                let mut fallthrough = [false; 4];
                for (ci, case) in cases.iter().enumerate() {
                    let mut case_active = fallthrough;
                    for lane in 0..4 {
                        if active[lane] && entry_case[lane] == Some(ci) {
                            case_active[lane] = true;
                        }
                    }
                    if any_active(case_active) {
                        exec_block(
                            compiled,
                            env,
                            func,
                            cfunc,
                            &case.body,
                            frame,
                            &mut case_active,
                            ret_val,
                            Some(&mut switch_broken),
                            continue_target.as_deref_mut(),
                            depth,
                            pool,
                        )?;
                    }
                    if case.fall_through {
                        fallthrough = case_active;
                    } else {
                        for lane in 0..4 {
                            if case_active[lane] {
                                switch_broken[lane] = true;
                            }
                        }
                        fallthrough = [false; 4];
                    }
                }
                for lane in 0..4 {
                    if fallthrough[lane] {
                        switch_broken[lane] = true;
                    }
                }
                *active = switch_broken;
            }
            S::Loop {
                body,
                continuing,
                break_if,
            } => {
                let mut loop_active = *active;
                let mut broken = [false; 4];
                let mut iters = 0u32;

                while any_active(loop_active) {
                    if iters >= MAX_LOOP_ITERS {
                        return Err(format!(
                            "material shader exceeded maximum loop iterations ({MAX_LOOP_ITERS})"
                        ));
                    }
                    iters += 1;

                    let mut continued = [false; 4];
                    let mut body_active = loop_active;
                    exec_block(
                        compiled,
                        env,
                        func,
                        cfunc,
                        body,
                        frame,
                        &mut body_active,
                        ret_val,
                        Some(&mut broken),
                        Some(&mut continued),
                        depth,
                        pool,
                    )?;

                    let mut cont_active = [
                        body_active[0] || continued[0],
                        body_active[1] || continued[1],
                        body_active[2] || continued[2],
                        body_active[3] || continued[3],
                    ];
                    if any_active(cont_active) {
                        exec_block(
                            compiled,
                            env,
                            func,
                            cfunc,
                            continuing,
                            frame,
                            &mut cont_active,
                            ret_val,
                            None,
                            None,
                            depth,
                            pool,
                        )?;
                        if let Some(cond_h) = break_if {
                            for lane in 0..4 {
                                if cont_active[lane]
                                    && get_expr_lane(cfunc, frame, *cond_h, lane).as_bool()?
                                {
                                    broken[lane] = true;
                                    cont_active[lane] = false;
                                }
                            }
                        }
                    }
                    loop_active = cont_active;
                }
                *active = broken;
            }
            S::Break => {
                let bt = break_target
                    .as_deref_mut()
                    .ok_or_else(|| "break outside loop or switch".to_string())?;
                for lane in 0..4 {
                    if active[lane] {
                        bt[lane] = true;
                        active[lane] = false;
                    }
                }
            }
            S::Continue => {
                let ct = continue_target
                    .as_deref_mut()
                    .ok_or_else(|| "continue outside loop".to_string())?;
                for lane in 0..4 {
                    if active[lane] {
                        ct[lane] = true;
                        active[lane] = false;
                    }
                }
            }
            S::Return { value } => {
                for lane in 0..4 {
                    if active[lane] {
                        if let Some(vh) = value {
                            ret_val[lane] = get_expr_lane(cfunc, frame, *vh, lane).clone();
                        }
                        active[lane] = false;
                    }
                }
            }
            S::Kill => {
                *active = [false; 4];
            }
            S::Call {
                function,
                arguments,
                result,
            } => {
                let callee_idx = function.index();
                let callee_fn = &compiled.module.functions[*function];
                let callee_compiled = &compiled.functions[callee_idx];
                let mut arg_vals: Vec<[Val; 4]> = Vec::with_capacity(arguments.len());
                for &ah in arguments {
                    arg_vals.push([
                        get_expr_lane(cfunc, frame, ah, 0).clone(),
                        get_expr_lane(cfunc, frame, ah, 1).clone(),
                        get_expr_lane(cfunc, frame, ah, 2).clone(),
                        get_expr_lane(cfunc, frame, ah, 3).clone(),
                    ]);
                }
                let out = eval_function(
                    compiled,
                    env,
                    callee_fn,
                    callee_compiled,
                    &arg_vals,
                    *active,
                    depth + 1,
                    pool,
                )?;
                if let Some(res_h) = result {
                    frame.exprs[res_h.index()] = out;
                }
            }
            other => {
                return Err(format!("unsupported Naga statement in bake shader: {other:?}"));
            }
        }
    }
    Ok(())
}

fn eval_expr_quad(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    func: &naga::Function,
    cfunc: &CompiledFunction,
    frame: &QuadFrame,
    h: Handle<E>,
) -> crate::Result<[Val; 4]> {
    let module = compiled.module;
    match &func.expressions[h] {
        E::Derivative { axis, expr, .. } => {
            let v0 = get_expr_lane(cfunc, frame, *expr, 0);
            let v1 = get_expr_lane(cfunc, frame, *expr, 1);
            let v2 = get_expr_lane(cfunc, frame, *expr, 2);
            let v3 = get_expr_lane(cfunc, frame, *expr, 3);
            eval_derivative(*axis, [v0, v1, v2, v3])
        }
        E::Load { pointer } => Ok([
            eval_load(compiled, env, frame, get_expr_lane(cfunc, frame, *pointer, 0), 0)?,
            eval_load(compiled, env, frame, get_expr_lane(cfunc, frame, *pointer, 1), 1)?,
            eval_load(compiled, env, frame, get_expr_lane(cfunc, frame, *pointer, 2), 2)?,
            eval_load(compiled, env, frame, get_expr_lane(cfunc, frame, *pointer, 3), 3)?,
        ]),
        E::Access { base, index } => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                let bv = get_expr_lane(cfunc, frame, *base, lane);
                let iv = get_expr_lane(cfunc, frame, *index, lane).as_index()?;
                *slot = eval_access(bv, iv)?;
            }
            Ok(out)
        }
        E::AccessIndex { base, index } => Ok([
            eval_access(get_expr_lane(cfunc, frame, *base, 0), *index)?,
            eval_access(get_expr_lane(cfunc, frame, *base, 1), *index)?,
            eval_access(get_expr_lane(cfunc, frame, *base, 2), *index)?,
            eval_access(get_expr_lane(cfunc, frame, *base, 3), *index)?,
        ]),
        E::Compose { ty, components } => Ok([
            eval_compose(module, *ty, components.len(), |i| {
                get_expr_lane(cfunc, frame, components[i], 0)
            })?,
            eval_compose(module, *ty, components.len(), |i| {
                get_expr_lane(cfunc, frame, components[i], 1)
            })?,
            eval_compose(module, *ty, components.len(), |i| {
                get_expr_lane(cfunc, frame, components[i], 2)
            })?,
            eval_compose(module, *ty, components.len(), |i| {
                get_expr_lane(cfunc, frame, components[i], 3)
            })?,
        ]),
        E::Splat { size, value } => Ok([
            eval_splat(*size, get_expr_lane(cfunc, frame, *value, 0))?,
            eval_splat(*size, get_expr_lane(cfunc, frame, *value, 1))?,
            eval_splat(*size, get_expr_lane(cfunc, frame, *value, 2))?,
            eval_splat(*size, get_expr_lane(cfunc, frame, *value, 3))?,
        ]),
        E::Swizzle {
            size,
            vector,
            pattern,
        } => Ok([
            eval_swizzle(*size, get_expr_lane(cfunc, frame, *vector, 0), *pattern)?,
            eval_swizzle(*size, get_expr_lane(cfunc, frame, *vector, 1), *pattern)?,
            eval_swizzle(*size, get_expr_lane(cfunc, frame, *vector, 2), *pattern)?,
            eval_swizzle(*size, get_expr_lane(cfunc, frame, *vector, 3), *pattern)?,
        ]),
        E::Unary { op, expr } => Ok([
            eval_unary(*op, get_expr_lane(cfunc, frame, *expr, 0))?,
            eval_unary(*op, get_expr_lane(cfunc, frame, *expr, 1))?,
            eval_unary(*op, get_expr_lane(cfunc, frame, *expr, 2))?,
            eval_unary(*op, get_expr_lane(cfunc, frame, *expr, 3))?,
        ]),
        E::Binary { op, left, right } => Ok([
            eval_binary(
                *op,
                get_expr_lane(cfunc, frame, *left, 0),
                get_expr_lane(cfunc, frame, *right, 0),
            )?,
            eval_binary(
                *op,
                get_expr_lane(cfunc, frame, *left, 1),
                get_expr_lane(cfunc, frame, *right, 1),
            )?,
            eval_binary(
                *op,
                get_expr_lane(cfunc, frame, *left, 2),
                get_expr_lane(cfunc, frame, *right, 2),
            )?,
            eval_binary(
                *op,
                get_expr_lane(cfunc, frame, *left, 3),
                get_expr_lane(cfunc, frame, *right, 3),
            )?,
        ]),
        E::Select {
            condition,
            accept,
            reject,
        } => Ok([
            eval_select(
                get_expr_lane(cfunc, frame, *condition, 0),
                get_expr_lane(cfunc, frame, *accept, 0),
                get_expr_lane(cfunc, frame, *reject, 0),
            )?,
            eval_select(
                get_expr_lane(cfunc, frame, *condition, 1),
                get_expr_lane(cfunc, frame, *accept, 1),
                get_expr_lane(cfunc, frame, *reject, 1),
            )?,
            eval_select(
                get_expr_lane(cfunc, frame, *condition, 2),
                get_expr_lane(cfunc, frame, *accept, 2),
                get_expr_lane(cfunc, frame, *reject, 2),
            )?,
            eval_select(
                get_expr_lane(cfunc, frame, *condition, 3),
                get_expr_lane(cfunc, frame, *accept, 3),
                get_expr_lane(cfunc, frame, *reject, 3),
            )?,
        ]),
        E::Relational { fun, argument } => Ok([
            eval_relational(*fun, get_expr_lane(cfunc, frame, *argument, 0))?,
            eval_relational(*fun, get_expr_lane(cfunc, frame, *argument, 1))?,
            eval_relational(*fun, get_expr_lane(cfunc, frame, *argument, 2))?,
            eval_relational(*fun, get_expr_lane(cfunc, frame, *argument, 3))?,
        ]),
        E::As { expr, target } => Ok([
            eval_as(get_expr_lane(cfunc, frame, *expr, 0), target.kind)?,
            eval_as(get_expr_lane(cfunc, frame, *expr, 1), target.kind)?,
            eval_as(get_expr_lane(cfunc, frame, *expr, 2), target.kind)?,
            eval_as(get_expr_lane(cfunc, frame, *expr, 3), target.kind)?,
        ]),
        E::Bitcast { expr, ty } => Ok([
            eval_bitcast(module, get_expr_lane(cfunc, frame, *expr, 0), *ty)?,
            eval_bitcast(module, get_expr_lane(cfunc, frame, *expr, 1), *ty)?,
            eval_bitcast(module, get_expr_lane(cfunc, frame, *expr, 2), *ty)?,
            eval_bitcast(module, get_expr_lane(cfunc, frame, *expr, 3), *ty)?,
        ]),
        E::Math {
            fun,
            arg,
            arg1,
            arg2,
            arg3,
        } => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                *slot = eval_math(
                    *fun,
                    get_expr_lane(cfunc, frame, *arg, lane),
                    arg1.map(|x| get_expr_lane(cfunc, frame, x, lane)),
                    arg2.map(|x| get_expr_lane(cfunc, frame, x, lane)),
                    arg3.map(|x| get_expr_lane(cfunc, frame, x, lane)),
                )?;
            }
            Ok(out)
        }
        E::ImageQuery { image, query } => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                let _img = get_expr_lane(cfunc, frame, *image, lane);
                *slot = match query {
                    ImageQuery::Size { level } => {
                        let lvl = if let Some(lh) = level {
                            get_expr_lane(cfunc, frame, *lh, lane).as_index()?
                        } else {
                            0
                        };
                        Val::Vec2u(env.image_dims(lvl))
                    }
                    ImageQuery::NumLevels => Val::U32(1),
                    ImageQuery::NumLayers => Val::U32(env.layers.len() as u32),
                    ImageQuery::NumSamples => Val::U32(1),
                };
            }
            Ok(out)
        }
        E::ImageSample {
            image,
            gather,
            coordinate,
            array_index,
            offset,
            clamp_to_edge,
            ..
        } => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                let Val::Image(img_kind) = *get_expr_lane(cfunc, frame, *image, lane) else {
                    return Err("ImageSample target is not an image handle".into());
                };
                let uv = get_expr_lane(cfunc, frame, *coordinate, lane).as_vec2f()?;
                let layer_idx = if let Some(ah) = array_index {
                    match *get_expr_lane(cfunc, frame, *ah, lane) {
                        Val::I32(i) => i,
                        Val::U32(u) => u as i32,
                        _ => -1,
                    }
                } else {
                    0
                };
                let off = if let Some(oh) = offset {
                    match *get_expr_lane(cfunc, frame, *oh, lane) {
                        Val::Vec2i(v) => v,
                        Val::Vec2u(v) => [v[0] as i32, v[1] as i32],
                        _ => [0, 0],
                    }
                } else {
                    [0, 0]
                };
                *slot = eval_image_sample(env, img_kind, uv, layer_idx, off, *clamp_to_edge, *gather);
            }
            Ok(out)
        }
        E::ImageLoad {
            image,
            coordinate,
            array_index,
            ..
        } => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                let Val::Image(img_kind) = *get_expr_lane(cfunc, frame, *image, lane) else {
                    return Err("ImageLoad target is not an image handle".into());
                };
                let coord = match *get_expr_lane(cfunc, frame, *coordinate, lane) {
                    Val::Vec2i(v) => v,
                    Val::Vec2u(v) => [v[0] as i32, v[1] as i32],
                    _ => return Err("ImageLoad expects vec2i/vec2u coordinate".into()),
                };
                let layer_idx = if let Some(ah) = array_index {
                    match *get_expr_lane(cfunc, frame, *ah, lane) {
                        Val::I32(i) => i,
                        Val::U32(u) => u as i32,
                        _ => -1,
                    }
                } else {
                    0
                };
                *slot = eval_image_load(env, img_kind, coord, layer_idx);
            }
            Ok(out)
        }
        E::ArrayLength(ptr_h) => {
            let mut out = [Val::Unit, Val::Unit, Val::Unit, Val::Unit];
            for (lane, slot) in out.iter_mut().enumerate() {
                let ptr = get_expr_lane(cfunc, frame, *ptr_h, lane).as_ptr()?;
                let len = if ptr.is_global {
                    match &compiled.globals[ptr.base as usize] {
                        GlobalKind::MatParams => shader::MAX_MATERIAL_PARAMS_VEC4 as u32,
                        _ => 0,
                    }
                } else {
                    match load_at_path(&frame.locals[ptr.base as usize][lane], ptr.slice())? {
                        Val::Array(a) => a.len() as u32,
                        _ => 0,
                    }
                };
                *slot = Val::U32(len);
            }
            Ok(out)
        }
        other => Err(format!(
            "unsupported Naga expression in bake shader: {other:?}"
        )),
    }
}

// ============================================================================
// Pure Expression Evaluators
// ============================================================================

fn eval_derivative(axis: DerivativeAxis, lanes: [&Val; 4]) -> crate::Result<[Val; 4]> {
    let Some((s0, len)) = lanes[0].float_slice() else {
        return Err(format!(
            "derivative requires float scalar or vector, got {:?}",
            lanes[0]
        ));
    };
    let s1 = lanes[1]
        .float_slice()
        .ok_or_else(|| "mismatched derivative lane types".to_string())?
        .0;
    let s2 = lanes[2]
        .float_slice()
        .ok_or_else(|| "mismatched derivative lane types".to_string())?
        .0;
    let s3 = lanes[3]
        .float_slice()
        .ok_or_else(|| "mismatched derivative lane types".to_string())?
        .0;

    let mut dx_top = [0.0_f32; 4];
    let mut dx_bot = [0.0_f32; 4];
    let mut dy_left = [0.0_f32; 4];
    let mut dy_right = [0.0_f32; 4];

    for i in 0..len {
        dx_top[i] = s1[i] - s0[i];
        dx_bot[i] = s3[i] - s2[i];
        dy_left[i] = s2[i] - s0[i];
        dy_right[i] = s3[i] - s1[i];
    }

    match axis {
        DerivativeAxis::X => {
            let top = Val::from_floats(len, dx_top);
            let bot = Val::from_floats(len, dx_bot);
            Ok([top.clone(), top, bot.clone(), bot])
        }
        DerivativeAxis::Y => {
            let left = Val::from_floats(len, dy_left);
            let right = Val::from_floats(len, dy_right);
            Ok([left.clone(), right.clone(), left, right])
        }
        DerivativeAxis::Width => {
            let mut w0 = [0.0_f32; 4];
            let mut w1 = [0.0_f32; 4];
            let mut w2 = [0.0_f32; 4];
            let mut w3 = [0.0_f32; 4];
            for i in 0..len {
                w0[i] = dx_top[i].abs() + dy_left[i].abs();
                w1[i] = dx_top[i].abs() + dy_right[i].abs();
                w2[i] = dx_bot[i].abs() + dy_left[i].abs();
                w3[i] = dx_bot[i].abs() + dy_right[i].abs();
            }
            Ok([
                Val::from_floats(len, w0),
                Val::from_floats(len, w1),
                Val::from_floats(len, w2),
                Val::from_floats(len, w3),
            ])
        }
    }
}

fn eval_image_sample(
    env: &BakeEnv<'_>,
    kind: ImageKind,
    uv: [f32; 2],
    layer_idx: i32,
    offset: [i32; 2],
    clamp_to_edge: bool,
    gather: Option<SwizzleComponent>,
) -> Val {
    if layer_idx < 0 || (layer_idx as usize) >= env.layers.len() {
        return match kind {
            ImageKind::BakeRgb => Val::Vec4f([1.0, 1.0, 1.0, 1.0]),
            ImageKind::BakeOrm => Val::Vec4f([0.5, 0.5, 0.5, 0.0]),
        };
    }
    let layer = &env.layers[layer_idx as usize];
    let buf = match kind {
        ImageKind::BakeRgb => layer.color,
        ImageKind::BakeOrm => layer.response,
    };
    if let Some(comp) = gather {
        let c = comp as usize;
        let w = layer.width as i32;
        let h = layer.height as i32;
        let (fu, fv) = if clamp_to_edge {
            (uv[0].clamp(0.0, 1.0), uv[1].clamp(0.0, 1.0))
        } else {
            (wgsl_fract(uv[0]), wgsl_fract(uv[1]))
        };
        let x0 = (fu * layer.width as f32 - 0.5).floor() as i32;
        let y0 = (fv * layer.height as f32 - 0.5).floor() as i32;
        let wrap = |v: i32, lim: i32| -> usize {
            if clamp_to_edge {
                v.clamp(0, lim - 1) as usize
            } else {
                v.rem_euclid(lim) as usize
            }
        };
        let ix0 = wrap(x0.wrapping_add(offset[0]), w);
        let ix1 = wrap(x0.wrapping_add(1).wrapping_add(offset[0]), w);
        let iy0 = wrap(y0.wrapping_add(offset[1]), h);
        let iy1 = wrap(y0.wrapping_add(1).wrapping_add(offset[1]), h);
        let wu = layer.width as usize;
        let ch = |x: usize, y: usize| buf[(y * wu + x) * 4 + c] as f32 * (1.0 / 255.0);
        return Val::Vec4f([ch(ix0, iy1), ch(ix1, iy1), ch(ix1, iy0), ch(ix0, iy0)]);
    }

    Val::Vec4f(sample_rgba8_bilinear(
        buf,
        layer.width,
        layer.height,
        uv[0],
        uv[1],
        offset,
        clamp_to_edge,
    ))
}

fn eval_image_load(env: &BakeEnv<'_>, kind: ImageKind, coord: [i32; 2], layer_idx: i32) -> Val {
    if layer_idx < 0 || (layer_idx as usize) >= env.layers.len() {
        return Val::Vec4f([0.0; 4]);
    }
    let layer = &env.layers[layer_idx as usize];
    if coord[0] < 0
        || coord[1] < 0
        || coord[0] >= layer.width as i32
        || coord[1] >= layer.height as i32
    {
        return Val::Vec4f([0.0; 4]);
    }
    let buf = match kind {
        ImageKind::BakeRgb => layer.color,
        ImageKind::BakeOrm => layer.response,
    };
    let base = (coord[1] as usize * layer.width as usize + coord[0] as usize) * 4;
    Val::Vec4f([
        buf[base] as f32 * (1.0 / 255.0),
        buf[base + 1] as f32 * (1.0 / 255.0),
        buf[base + 2] as f32 * (1.0 / 255.0),
        buf[base + 3] as f32 * (1.0 / 255.0),
    ])
}

fn eval_load(
    compiled: &CompiledModule<'_>,
    env: &BakeEnv<'_>,
    frame: &QuadFrame,
    ptr_val: &Val,
    lane: usize,
) -> crate::Result<Val> {
    let ptr = ptr_val.as_ptr()?;
    if ptr.is_global {
        let path = ptr.slice();
        match &compiled.globals[ptr.base as usize] {
            GlobalKind::BakeUniform => load_at_path(&env.bake_uniform, path),
            GlobalKind::BakeLayers => load_at_path(&env.bake_layers, path),
            GlobalKind::MatParams => match path {
                [0, row] => {
                    let r = (*row as usize).min(shader::MAX_MATERIAL_PARAMS_VEC4 - 1);
                    Ok(Val::Vec4f(env.params_table.get(r).copied().unwrap_or([0.0; 4])))
                }
                [0, row, comp] => {
                    let r = (*row as usize).min(shader::MAX_MATERIAL_PARAMS_VEC4 - 1);
                    let c = (*comp as usize).min(3);
                    Ok(Val::F32(
                        env.params_table.get(r).copied().unwrap_or([0.0; 4])[c],
                    ))
                }
                [0] => {
                    let mut arr = vec![Val::Vec4f([0.0; 4]); shader::MAX_MATERIAL_PARAMS_VEC4];
                    for (dst, src) in arr.iter_mut().zip(&env.params_table) {
                        *dst = Val::Vec4f(*src);
                    }
                    Ok(Val::Array(arr.into_boxed_slice()))
                }
                [] => {
                    let mut arr = vec![Val::Vec4f([0.0; 4]); shader::MAX_MATERIAL_PARAMS_VEC4];
                    for (dst, src) in arr.iter_mut().zip(&env.params_table) {
                        *dst = Val::Vec4f(*src);
                    }
                    Ok(Val::Struct(Box::new([Val::Array(arr.into_boxed_slice())])))
                }
                _ => Err(format!("invalid access path into oe_mat_params: {path:?}")),
            },
            GlobalKind::Static(v) => load_at_path(v, path),
            GlobalKind::BakeRgb | GlobalKind::BakeOrm | GlobalKind::BakeSampler => {
                Err("cannot load from opaque handle global".into())
            }
        }
    } else {
        load_at_path(&frame.locals[ptr.base as usize][lane], ptr.slice())
    }
}

fn load_at_path(root: &Val, path: &[u16]) -> crate::Result<Val> {
    let mut cur = root.clone();
    for &idx in path {
        cur = eval_access(&cur, u32::from(idx))?;
    }
    Ok(cur)
}

fn store_at_path(target: &mut Val, path: &[u16], val: Val) -> crate::Result<()> {
    if path.is_empty() {
        *target = val;
        return Ok(());
    }
    let idx = path[0] as usize;
    let rest = &path[1..];
    match target {
        Val::Struct(fields) => {
            let slot = idx.min(fields.len().saturating_sub(1));
            store_at_path(&mut fields[slot], rest, val)
        }
        Val::Array(elems) => {
            let slot = idx.min(elems.len().saturating_sub(1));
            store_at_path(&mut elems[slot], rest, val)
        }
        Val::Vec2f(v) => {
            v[idx.min(1)] = val.as_f32()?;
            Ok(())
        }
        Val::Vec3f(v) => {
            v[idx.min(2)] = val.as_f32()?;
            Ok(())
        }
        Val::Vec4f(v) => {
            v[idx.min(3)] = val.as_f32()?;
            Ok(())
        }
        Val::Vec2u(v) => {
            v[idx.min(1)] = val.as_u32()?;
            Ok(())
        }
        Val::Vec3u(v) => {
            v[idx.min(2)] = val.as_u32()?;
            Ok(())
        }
        Val::Vec4u(v) => {
            v[idx.min(3)] = val.as_u32()?;
            Ok(())
        }
        Val::Vec2i(v) => {
            v[idx.min(1)] = val.as_i32()?;
            Ok(())
        }
        Val::Vec3i(v) => {
            v[idx.min(2)] = val.as_i32()?;
            Ok(())
        }
        Val::Vec4i(v) => {
            v[idx.min(3)] = val.as_i32()?;
            Ok(())
        }
        Val::Vec2b(v) => {
            v[idx.min(1)] = val.as_bool()?;
            Ok(())
        }
        Val::Vec3b(v) => {
            v[idx.min(2)] = val.as_bool()?;
            Ok(())
        }
        Val::Vec4b(v) => {
            v[idx.min(3)] = val.as_bool()?;
            Ok(())
        }
        Val::Mat2f(m) => {
            let c = idx.min(1);
            if rest.is_empty() {
                m[c] = val.as_vec2f()?;
            } else {
                m[c][(rest[0] as usize).min(1)] = val.as_f32()?;
            }
            Ok(())
        }
        Val::Mat3f(m) => {
            let c = idx.min(2);
            if rest.is_empty() {
                m[c] = val.as_vec3f()?;
            } else {
                m[c][(rest[0] as usize).min(2)] = val.as_f32()?;
            }
            Ok(())
        }
        Val::Mat4f(m) => {
            let c = idx.min(3);
            if rest.is_empty() {
                m[c] = val.as_vec4f()?;
            } else {
                m[c][(rest[0] as usize).min(3)] = val.as_f32()?;
            }
            Ok(())
        }
        Val::MatRect(m) => {
            let c = idx.min((m.cols as usize).saturating_sub(1));
            let rows = m.rows as usize;
            if rest.is_empty() {
                let (s, _) = val
                    .float_slice()
                    .ok_or_else(|| "expected float vector for matrix column store".to_string())?;
                m.data[c][..rows].copy_from_slice(&s[..rows]);
            } else {
                let r = (rest[0] as usize).min(rows.saturating_sub(1));
                m.data[c][r] = val.as_f32()?;
            }
            Ok(())
        }
        other => Err(format!("cannot store through path {path:?} into {other:?}")),
    }
}

fn eval_access(base: &Val, index: u32) -> crate::Result<Val> {
    if let Val::Ptr(ptr) = *base {
        return Ok(Val::Ptr(ptr.push(index)?));
    }
    let idx = index as usize;
    match base {
        Val::Vec2f(v) => Ok(Val::F32(v[idx.min(1)])),
        Val::Vec3f(v) => Ok(Val::F32(v[idx.min(2)])),
        Val::Vec4f(v) => Ok(Val::F32(v[idx.min(3)])),
        Val::Vec2u(v) => Ok(Val::U32(v[idx.min(1)])),
        Val::Vec3u(v) => Ok(Val::U32(v[idx.min(2)])),
        Val::Vec4u(v) => Ok(Val::U32(v[idx.min(3)])),
        Val::Vec2i(v) => Ok(Val::I32(v[idx.min(1)])),
        Val::Vec3i(v) => Ok(Val::I32(v[idx.min(2)])),
        Val::Vec4i(v) => Ok(Val::I32(v[idx.min(3)])),
        Val::Vec2b(v) => Ok(Val::Bool(v[idx.min(1)])),
        Val::Vec3b(v) => Ok(Val::Bool(v[idx.min(2)])),
        Val::Vec4b(v) => Ok(Val::Bool(v[idx.min(3)])),
        Val::Mat2f(m) => Ok(Val::Vec2f(m[idx.min(1)])),
        Val::Mat3f(m) => Ok(Val::Vec3f(m[idx.min(2)])),
        Val::Mat4f(m) => Ok(Val::Vec4f(m[idx.min(3)])),
        Val::MatRect(m) => {
            let c = idx.min((m.cols as usize).saturating_sub(1));
            Ok(Val::from_floats(m.rows as usize, m.data[c]))
        }
        Val::Struct(fields) => Ok(fields[idx.min(fields.len().saturating_sub(1))].clone()),
        Val::Array(elems) => Ok(elems[idx.min(elems.len().saturating_sub(1))].clone()),
        other => Err(format!("cannot index into {other:?} at {index}")),
    }
}

fn eval_compose<'a>(
    module: &naga::Module,
    ty: Handle<naga::Type>,
    count: usize,
    get: impl Fn(usize) -> &'a Val,
) -> crate::Result<Val> {
    match &module.types[ty].inner {
        TypeInner::Vector { size, scalar } => {
            let n = *size as usize;
            match scalar.kind {
                ScalarKind::Float | ScalarKind::AbstractFloat => {
                    let mut buf = [0.0_f32; 4];
                    let mut pos = 0usize;
                    for i in 0..count {
                        match get(i) {
                            Val::F32(x) => {
                                if pos < n { buf[pos] = *x; pos += 1; }
                            }
                            Val::Vec2f(v) => {
                                for &x in v { if pos < n { buf[pos] = x; pos += 1; } }
                            }
                            Val::Vec3f(v) => {
                                for &x in v { if pos < n { buf[pos] = x; pos += 1; } }
                            }
                            Val::Vec4f(v) => {
                                for &x in v { if pos < n { buf[pos] = x; pos += 1; } }
                            }
                            other => return Err(format!("invalid float vector component: {other:?}")),
                        }
                    }
                    Ok(Val::from_floats(n, buf))
                }
                ScalarKind::Uint => {
                    let mut buf = [0u32; 4];
                    let mut pos = 0usize;
                    for i in 0..count {
                        match get(i) {
                            Val::U32(x) => { if pos < n { buf[pos] = *x; pos += 1; } }
                            Val::Vec2u(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec3u(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec4u(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            other => return Err(format!("invalid u32 vector component: {other:?}")),
                        }
                    }
                    Ok(match n {
                        2 => Val::Vec2u([buf[0], buf[1]]),
                        3 => Val::Vec3u([buf[0], buf[1], buf[2]]),
                        _ => Val::Vec4u(buf),
                    })
                }
                ScalarKind::Sint | ScalarKind::AbstractInt => {
                    let mut buf = [0i32; 4];
                    let mut pos = 0usize;
                    for i in 0..count {
                        match get(i) {
                            Val::I32(x) => { if pos < n { buf[pos] = *x; pos += 1; } }
                            Val::Vec2i(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec3i(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec4i(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            other => return Err(format!("invalid i32 vector component: {other:?}")),
                        }
                    }
                    Ok(match n {
                        2 => Val::Vec2i([buf[0], buf[1]]),
                        3 => Val::Vec3i([buf[0], buf[1], buf[2]]),
                        _ => Val::Vec4i(buf),
                    })
                }
                ScalarKind::Bool => {
                    let mut buf = [false; 4];
                    let mut pos = 0usize;
                    for i in 0..count {
                        match get(i) {
                            Val::Bool(x) => { if pos < n { buf[pos] = *x; pos += 1; } }
                            Val::Vec2b(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec3b(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            Val::Vec4b(v) => { for &x in v { if pos < n { buf[pos] = x; pos += 1; } } }
                            other => return Err(format!("invalid bool vector component: {other:?}")),
                        }
                    }
                    Ok(match n {
                        2 => Val::Vec2b([buf[0], buf[1]]),
                        3 => Val::Vec3b([buf[0], buf[1], buf[2]]),
                        _ => Val::Vec4b(buf),
                    })
                }
            }
        }
        TypeInner::Matrix { columns, rows, .. } => {
            let cols = *columns as usize;
            let rws = *rows as usize;
            let mut flat = [0.0_f32; 16];
            let mut pos = 0usize;
            for i in 0..count {
                let c = get(i);
                let Some((s, len)) = c.float_slice() else {
                    return Err(format!("invalid matrix component: {c:?}"));
                };
                for &x in &s[..len] {
                    if pos < 16 {
                        flat[pos] = x;
                        pos += 1;
                    }
                }
            }
            let mut data = [[0.0_f32; 4]; 4];
            for c in 0..cols {
                for r in 0..rws {
                    data[c][r] = flat[c * rws + r];
                }
            }
            Ok(Val::from_mat_dims(cols, rws, data))
        }
        TypeInner::Struct { .. } => {
            let mut fields = Vec::with_capacity(count);
            for i in 0..count {
                fields.push(get(i).clone());
            }
            Ok(Val::Struct(fields.into_boxed_slice()))
        }
        TypeInner::Array { .. } => {
            let mut elems = Vec::with_capacity(count);
            for i in 0..count {
                elems.push(get(i).clone());
            }
            Ok(Val::Array(elems.into_boxed_slice()))
        }
        other => Err(format!("unsupported Compose target type: {other:?}")),
    }
}

fn eval_splat(size: VectorSize, value: &Val) -> crate::Result<Val> {
    Ok(match (size, value) {
        (VectorSize::Bi, &Val::F32(v)) => Val::Vec2f([v; 2]),
        (VectorSize::Tri, &Val::F32(v)) => Val::Vec3f([v; 3]),
        (VectorSize::Quad, &Val::F32(v)) => Val::Vec4f([v; 4]),
        (VectorSize::Bi, &Val::U32(v)) => Val::Vec2u([v; 2]),
        (VectorSize::Tri, &Val::U32(v)) => Val::Vec3u([v; 3]),
        (VectorSize::Quad, &Val::U32(v)) => Val::Vec4u([v; 4]),
        (VectorSize::Bi, &Val::I32(v)) => Val::Vec2i([v; 2]),
        (VectorSize::Tri, &Val::I32(v)) => Val::Vec3i([v; 3]),
        (VectorSize::Quad, &Val::I32(v)) => Val::Vec4i([v; 4]),
        (VectorSize::Bi, &Val::Bool(v)) => Val::Vec2b([v; 2]),
        (VectorSize::Tri, &Val::Bool(v)) => Val::Vec3b([v; 3]),
        (VectorSize::Quad, &Val::Bool(v)) => Val::Vec4b([v; 4]),
        _ => return Err(format!("cannot splat {value:?} into {size:?}")),
    })
}

fn eval_swizzle(size: VectorSize, vector: &Val, pattern: [SwizzleComponent; 4]) -> crate::Result<Val> {
    let i0 = pattern[0] as usize;
    let i1 = pattern[1] as usize;
    let i2 = pattern[2] as usize;
    let i3 = pattern[3] as usize;
    let n = size as usize;

    macro_rules! swiz {
        ($src:expr, $v2:ident, $v3:ident, $v4:ident) => {
            Ok(match n {
                2 => Val::$v2([$src[i0], $src[i1]]),
                3 => Val::$v3([$src[i0], $src[i1], $src[i2]]),
                _ => Val::$v4([$src[i0], $src[i1], $src[i2], $src[i3]]),
            })
        };
    }

    match vector {
        Val::Vec2f(s) => swiz!(s, Vec2f, Vec3f, Vec4f),
        Val::Vec3f(s) => swiz!(s, Vec2f, Vec3f, Vec4f),
        Val::Vec4f(s) => swiz!(s, Vec2f, Vec3f, Vec4f),
        Val::Vec2u(s) => swiz!(s, Vec2u, Vec3u, Vec4u),
        Val::Vec3u(s) => swiz!(s, Vec2u, Vec3u, Vec4u),
        Val::Vec4u(s) => swiz!(s, Vec2u, Vec3u, Vec4u),
        Val::Vec2i(s) => swiz!(s, Vec2i, Vec3i, Vec4i),
        Val::Vec3i(s) => swiz!(s, Vec2i, Vec3i, Vec4i),
        Val::Vec4i(s) => swiz!(s, Vec2i, Vec3i, Vec4i),
        Val::Vec2b(s) => swiz!(s, Vec2b, Vec3b, Vec4b),
        Val::Vec3b(s) => swiz!(s, Vec2b, Vec3b, Vec4b),
        Val::Vec4b(s) => swiz!(s, Vec2b, Vec3b, Vec4b),
        other => Err(format!("cannot swizzle non-vector {other:?}")),
    }
}

fn eval_unary(op: UnaryOperator, val: &Val) -> crate::Result<Val> {
    Ok(match (op, val) {
        (UnaryOperator::Negate, Val::F32(x)) => Val::F32(-x),
        (UnaryOperator::Negate, Val::I32(x)) => Val::I32(x.wrapping_neg()),
        (UnaryOperator::Negate, Val::Vec2f(v)) => Val::Vec2f([-v[0], -v[1]]),
        (UnaryOperator::Negate, Val::Vec3f(v)) => Val::Vec3f([-v[0], -v[1], -v[2]]),
        (UnaryOperator::Negate, Val::Vec4f(v)) => Val::Vec4f([-v[0], -v[1], -v[2], -v[3]]),
        (UnaryOperator::Negate, Val::Vec2i(v)) => {
            Val::Vec2i([v[0].wrapping_neg(), v[1].wrapping_neg()])
        }
        (UnaryOperator::Negate, Val::Vec3i(v)) => {
            Val::Vec3i([v[0].wrapping_neg(), v[1].wrapping_neg(), v[2].wrapping_neg()])
        }
        (UnaryOperator::Negate, Val::Vec4i(v)) => Val::Vec4i([
            v[0].wrapping_neg(),
            v[1].wrapping_neg(),
            v[2].wrapping_neg(),
            v[3].wrapping_neg(),
        ]),
        (UnaryOperator::LogicalNot, Val::Bool(b)) => Val::Bool(!b),
        (UnaryOperator::LogicalNot, Val::Vec2b(v)) => Val::Vec2b([!v[0], !v[1]]),
        (UnaryOperator::LogicalNot, Val::Vec3b(v)) => Val::Vec3b([!v[0], !v[1], !v[2]]),
        (UnaryOperator::LogicalNot, Val::Vec4b(v)) => Val::Vec4b([!v[0], !v[1], !v[2], !v[3]]),
        (UnaryOperator::BitwiseNot, Val::U32(x)) => Val::U32(!x),
        (UnaryOperator::BitwiseNot, Val::I32(x)) => Val::I32(!x),
        (UnaryOperator::BitwiseNot, Val::Vec2u(v)) => Val::Vec2u([!v[0], !v[1]]),
        (UnaryOperator::BitwiseNot, Val::Vec3u(v)) => Val::Vec3u([!v[0], !v[1], !v[2]]),
        (UnaryOperator::BitwiseNot, Val::Vec4u(v)) => Val::Vec4u([!v[0], !v[1], !v[2], !v[3]]),
        (UnaryOperator::BitwiseNot, Val::Vec2i(v)) => Val::Vec2i([!v[0], !v[1]]),
        (UnaryOperator::BitwiseNot, Val::Vec3i(v)) => Val::Vec3i([!v[0], !v[1], !v[2]]),
        (UnaryOperator::BitwiseNot, Val::Vec4i(v)) => Val::Vec4i([!v[0], !v[1], !v[2], !v[3]]),
        _ => return Err(format!("unsupported unary op {op:?} on {val:?}")),
    })
}

#[inline]
fn wgsl_div_u32(a: u32, b: u32) -> u32 {
    a.checked_div(b).unwrap_or(a)
}
#[inline]
fn wgsl_mod_u32(a: u32, b: u32) -> u32 {
    a.checked_rem(b).unwrap_or(0)
}
#[inline]
fn wgsl_div_i32(a: i32, b: i32) -> i32 {
    a.checked_div(b).unwrap_or(a)
}
#[inline]
fn wgsl_mod_i32(a: i32, b: i32) -> i32 {
    a.checked_rem(b).unwrap_or(0)
}

fn eval_binary_f32_elem(op: BinaryOperator, a: f32, b: f32) -> crate::Result<f32> {
    Ok(match op {
        BinaryOperator::Add => a + b,
        BinaryOperator::Subtract => a - b,
        BinaryOperator::Multiply => a * b,
        BinaryOperator::Divide => a / b,
        BinaryOperator::Modulo => a % b,
        _ => return Err(format!("invalid float binary op {op:?}")),
    })
}

fn eval_cmp_f32(op: BinaryOperator, a: f32, b: f32) -> bool {
    match op {
        BinaryOperator::Equal => a == b,
        BinaryOperator::NotEqual => a != b,
        BinaryOperator::Less => a < b,
        BinaryOperator::LessEqual => a <= b,
        BinaryOperator::Greater => a > b,
        BinaryOperator::GreaterEqual => a >= b,
        _ => false,
    }
}

fn eval_binary_u32_elem(op: BinaryOperator, a: u32, b: u32) -> crate::Result<u32> {
    Ok(match op {
        BinaryOperator::Add => a.wrapping_add(b),
        BinaryOperator::Subtract => a.wrapping_sub(b),
        BinaryOperator::Multiply => a.wrapping_mul(b),
        BinaryOperator::Divide => wgsl_div_u32(a, b),
        BinaryOperator::Modulo => wgsl_mod_u32(a, b),
        BinaryOperator::And => a & b,
        BinaryOperator::InclusiveOr => a | b,
        BinaryOperator::ExclusiveOr => a ^ b,
        BinaryOperator::ShiftLeft => a.wrapping_shl(b),
        BinaryOperator::ShiftRight => a.wrapping_shr(b),
        _ => return Err(format!("invalid u32 binary op {op:?}")),
    })
}

fn eval_cmp_u32(op: BinaryOperator, a: u32, b: u32) -> bool {
    match op {
        BinaryOperator::Equal => a == b,
        BinaryOperator::NotEqual => a != b,
        BinaryOperator::Less => a < b,
        BinaryOperator::LessEqual => a <= b,
        BinaryOperator::Greater => a > b,
        BinaryOperator::GreaterEqual => a >= b,
        _ => false,
    }
}

fn eval_binary_i32_elem(op: BinaryOperator, a: i32, b: i32) -> crate::Result<i32> {
    Ok(match op {
        BinaryOperator::Add => a.wrapping_add(b),
        BinaryOperator::Subtract => a.wrapping_sub(b),
        BinaryOperator::Multiply => a.wrapping_mul(b),
        BinaryOperator::Divide => wgsl_div_i32(a, b),
        BinaryOperator::Modulo => wgsl_mod_i32(a, b),
        BinaryOperator::And => a & b,
        BinaryOperator::InclusiveOr => a | b,
        BinaryOperator::ExclusiveOr => a ^ b,
        BinaryOperator::ShiftLeft => a.wrapping_shl(b as u32),
        BinaryOperator::ShiftRight => a.wrapping_shr(b as u32),
        _ => return Err(format!("invalid i32 binary op {op:?}")),
    })
}

fn eval_cmp_i32(op: BinaryOperator, a: i32, b: i32) -> bool {
    match op {
        BinaryOperator::Equal => a == b,
        BinaryOperator::NotEqual => a != b,
        BinaryOperator::Less => a < b,
        BinaryOperator::LessEqual => a <= b,
        BinaryOperator::Greater => a > b,
        BinaryOperator::GreaterEqual => a >= b,
        _ => false,
    }
}

fn eval_binary_bool_elem(op: BinaryOperator, a: bool, b: bool) -> crate::Result<bool> {
    Ok(match op {
        BinaryOperator::Equal => a == b,
        BinaryOperator::NotEqual => a != b,
        BinaryOperator::LogicalAnd | BinaryOperator::And => a && b,
        BinaryOperator::LogicalOr | BinaryOperator::InclusiveOr => a || b,
        BinaryOperator::ExclusiveOr => a ^ b,
        _ => return Err(format!("invalid bool binary op {op:?}")),
    })
}

fn is_comparison(op: BinaryOperator) -> bool {
    matches!(
        op,
        BinaryOperator::Equal
            | BinaryOperator::NotEqual
            | BinaryOperator::Less
            | BinaryOperator::LessEqual
            | BinaryOperator::Greater
            | BinaryOperator::GreaterEqual
    )
}

fn eval_binary(op: BinaryOperator, left: &Val, right: &Val) -> crate::Result<Val> {
    // Fast scalar & same-shape float path (hottest path in material shaders).
    match (left, right) {
        (Val::F32(a), Val::F32(b)) => {
            return if is_comparison(op) {
                Ok(Val::Bool(eval_cmp_f32(op, *a, *b)))
            } else {
                Ok(Val::F32(eval_binary_f32_elem(op, *a, *b)?))
            };
        }
        (Val::Vec2f(a), Val::Vec2f(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec2b([eval_cmp_f32(op, a[0], b[0]), eval_cmp_f32(op, a[1], b[1])]))
            } else {
                Ok(Val::Vec2f([
                    eval_binary_f32_elem(op, a[0], b[0])?,
                    eval_binary_f32_elem(op, a[1], b[1])?,
                ]))
            };
        }
        (Val::Vec3f(a), Val::Vec3f(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec3b([
                    eval_cmp_f32(op, a[0], b[0]),
                    eval_cmp_f32(op, a[1], b[1]),
                    eval_cmp_f32(op, a[2], b[2]),
                ]))
            } else {
                Ok(Val::Vec3f([
                    eval_binary_f32_elem(op, a[0], b[0])?,
                    eval_binary_f32_elem(op, a[1], b[1])?,
                    eval_binary_f32_elem(op, a[2], b[2])?,
                ]))
            };
        }
        (Val::Vec4f(a), Val::Vec4f(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec4b([
                    eval_cmp_f32(op, a[0], b[0]),
                    eval_cmp_f32(op, a[1], b[1]),
                    eval_cmp_f32(op, a[2], b[2]),
                    eval_cmp_f32(op, a[3], b[3]),
                ]))
            } else {
                Ok(Val::Vec4f([
                    eval_binary_f32_elem(op, a[0], b[0])?,
                    eval_binary_f32_elem(op, a[1], b[1])?,
                    eval_binary_f32_elem(op, a[2], b[2])?,
                    eval_binary_f32_elem(op, a[3], b[3])?,
                ]))
            };
        }
        // Mixed float vector / scalar (Multiply and defensively other arithmetic ops).
        (Val::Vec2f(a), Val::F32(s)) => {
            return Ok(Val::Vec2f([
                eval_binary_f32_elem(op, a[0], *s)?,
                eval_binary_f32_elem(op, a[1], *s)?,
            ]));
        }
        (Val::Vec3f(a), Val::F32(s)) => {
            return Ok(Val::Vec3f([
                eval_binary_f32_elem(op, a[0], *s)?,
                eval_binary_f32_elem(op, a[1], *s)?,
                eval_binary_f32_elem(op, a[2], *s)?,
            ]));
        }
        (Val::Vec4f(a), Val::F32(s)) => {
            return Ok(Val::Vec4f([
                eval_binary_f32_elem(op, a[0], *s)?,
                eval_binary_f32_elem(op, a[1], *s)?,
                eval_binary_f32_elem(op, a[2], *s)?,
                eval_binary_f32_elem(op, a[3], *s)?,
            ]));
        }
        (Val::F32(s), Val::Vec2f(b)) => {
            return Ok(Val::Vec2f([
                eval_binary_f32_elem(op, *s, b[0])?,
                eval_binary_f32_elem(op, *s, b[1])?,
            ]));
        }
        (Val::F32(s), Val::Vec3f(b)) => {
            return Ok(Val::Vec3f([
                eval_binary_f32_elem(op, *s, b[0])?,
                eval_binary_f32_elem(op, *s, b[1])?,
                eval_binary_f32_elem(op, *s, b[2])?,
            ]));
        }
        (Val::F32(s), Val::Vec4f(b)) => {
            return Ok(Val::Vec4f([
                eval_binary_f32_elem(op, *s, b[0])?,
                eval_binary_f32_elem(op, *s, b[1])?,
                eval_binary_f32_elem(op, *s, b[2])?,
                eval_binary_f32_elem(op, *s, b[3])?,
            ]));
        }
        // u32
        (Val::U32(a), Val::U32(b)) => {
            return if is_comparison(op) {
                Ok(Val::Bool(eval_cmp_u32(op, *a, *b)))
            } else {
                Ok(Val::U32(eval_binary_u32_elem(op, *a, *b)?))
            };
        }
        (Val::Vec2u(a), Val::Vec2u(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec2b([eval_cmp_u32(op, a[0], b[0]), eval_cmp_u32(op, a[1], b[1])]))
            } else {
                Ok(Val::Vec2u([
                    eval_binary_u32_elem(op, a[0], b[0])?,
                    eval_binary_u32_elem(op, a[1], b[1])?,
                ]))
            };
        }
        (Val::Vec3u(a), Val::Vec3u(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec3b([
                    eval_cmp_u32(op, a[0], b[0]),
                    eval_cmp_u32(op, a[1], b[1]),
                    eval_cmp_u32(op, a[2], b[2]),
                ]))
            } else {
                Ok(Val::Vec3u([
                    eval_binary_u32_elem(op, a[0], b[0])?,
                    eval_binary_u32_elem(op, a[1], b[1])?,
                    eval_binary_u32_elem(op, a[2], b[2])?,
                ]))
            };
        }
        (Val::Vec4u(a), Val::Vec4u(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec4b([
                    eval_cmp_u32(op, a[0], b[0]),
                    eval_cmp_u32(op, a[1], b[1]),
                    eval_cmp_u32(op, a[2], b[2]),
                    eval_cmp_u32(op, a[3], b[3]),
                ]))
            } else {
                Ok(Val::Vec4u([
                    eval_binary_u32_elem(op, a[0], b[0])?,
                    eval_binary_u32_elem(op, a[1], b[1])?,
                    eval_binary_u32_elem(op, a[2], b[2])?,
                    eval_binary_u32_elem(op, a[3], b[3])?,
                ]))
            };
        }
        (Val::Vec2u(a), Val::U32(s)) => {
            return Ok(Val::Vec2u([
                eval_binary_u32_elem(op, a[0], *s)?,
                eval_binary_u32_elem(op, a[1], *s)?,
            ]));
        }
        (Val::Vec3u(a), Val::U32(s)) => {
            return Ok(Val::Vec3u([
                eval_binary_u32_elem(op, a[0], *s)?,
                eval_binary_u32_elem(op, a[1], *s)?,
                eval_binary_u32_elem(op, a[2], *s)?,
            ]));
        }
        (Val::Vec4u(a), Val::U32(s)) => {
            return Ok(Val::Vec4u([
                eval_binary_u32_elem(op, a[0], *s)?,
                eval_binary_u32_elem(op, a[1], *s)?,
                eval_binary_u32_elem(op, a[2], *s)?,
                eval_binary_u32_elem(op, a[3], *s)?,
            ]));
        }
        (Val::U32(s), Val::Vec2u(b)) => {
            return Ok(Val::Vec2u([
                eval_binary_u32_elem(op, *s, b[0])?,
                eval_binary_u32_elem(op, *s, b[1])?,
            ]));
        }
        (Val::U32(s), Val::Vec3u(b)) => {
            return Ok(Val::Vec3u([
                eval_binary_u32_elem(op, *s, b[0])?,
                eval_binary_u32_elem(op, *s, b[1])?,
                eval_binary_u32_elem(op, *s, b[2])?,
            ]));
        }
        (Val::U32(s), Val::Vec4u(b)) => {
            return Ok(Val::Vec4u([
                eval_binary_u32_elem(op, *s, b[0])?,
                eval_binary_u32_elem(op, *s, b[1])?,
                eval_binary_u32_elem(op, *s, b[2])?,
                eval_binary_u32_elem(op, *s, b[3])?,
            ]));
        }
        // i32 (including ShiftLeft / ShiftRight with u32 right-hand side!)
        (Val::I32(a), Val::I32(b)) => {
            return if is_comparison(op) {
                Ok(Val::Bool(eval_cmp_i32(op, *a, *b)))
            } else {
                Ok(Val::I32(eval_binary_i32_elem(op, *a, *b)?))
            };
        }
        (Val::I32(a), Val::U32(b)) if matches!(op, BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight) => {
            return Ok(Val::I32(eval_binary_i32_elem(op, *a, *b as i32)?));
        }
        (Val::Vec2i(a), Val::Vec2i(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec2b([eval_cmp_i32(op, a[0], b[0]), eval_cmp_i32(op, a[1], b[1])]))
            } else {
                Ok(Val::Vec2i([
                    eval_binary_i32_elem(op, a[0], b[0])?,
                    eval_binary_i32_elem(op, a[1], b[1])?,
                ]))
            };
        }
        (Val::Vec3i(a), Val::Vec3i(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec3b([
                    eval_cmp_i32(op, a[0], b[0]),
                    eval_cmp_i32(op, a[1], b[1]),
                    eval_cmp_i32(op, a[2], b[2]),
                ]))
            } else {
                Ok(Val::Vec3i([
                    eval_binary_i32_elem(op, a[0], b[0])?,
                    eval_binary_i32_elem(op, a[1], b[1])?,
                    eval_binary_i32_elem(op, a[2], b[2])?,
                ]))
            };
        }
        (Val::Vec4i(a), Val::Vec4i(b)) => {
            return if is_comparison(op) {
                Ok(Val::Vec4b([
                    eval_cmp_i32(op, a[0], b[0]),
                    eval_cmp_i32(op, a[1], b[1]),
                    eval_cmp_i32(op, a[2], b[2]),
                    eval_cmp_i32(op, a[3], b[3]),
                ]))
            } else {
                Ok(Val::Vec4i([
                    eval_binary_i32_elem(op, a[0], b[0])?,
                    eval_binary_i32_elem(op, a[1], b[1])?,
                    eval_binary_i32_elem(op, a[2], b[2])?,
                    eval_binary_i32_elem(op, a[3], b[3])?,
                ]))
            };
        }
        (Val::Vec2i(a), Val::Vec2u(b)) if matches!(op, BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight) => {
            return Ok(Val::Vec2i([
                eval_binary_i32_elem(op, a[0], b[0] as i32)?,
                eval_binary_i32_elem(op, a[1], b[1] as i32)?,
            ]));
        }
        (Val::Vec3i(a), Val::Vec3u(b)) if matches!(op, BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight) => {
            return Ok(Val::Vec3i([
                eval_binary_i32_elem(op, a[0], b[0] as i32)?,
                eval_binary_i32_elem(op, a[1], b[1] as i32)?,
                eval_binary_i32_elem(op, a[2], b[2] as i32)?,
            ]));
        }
        (Val::Vec4i(a), Val::Vec4u(b)) if matches!(op, BinaryOperator::ShiftLeft | BinaryOperator::ShiftRight) => {
            return Ok(Val::Vec4i([
                eval_binary_i32_elem(op, a[0], b[0] as i32)?,
                eval_binary_i32_elem(op, a[1], b[1] as i32)?,
                eval_binary_i32_elem(op, a[2], b[2] as i32)?,
                eval_binary_i32_elem(op, a[3], b[3] as i32)?,
            ]));
        }
        (Val::Vec2i(a), Val::I32(s)) => {
            return Ok(Val::Vec2i([
                eval_binary_i32_elem(op, a[0], *s)?,
                eval_binary_i32_elem(op, a[1], *s)?,
            ]));
        }
        (Val::Vec3i(a), Val::I32(s)) => {
            return Ok(Val::Vec3i([
                eval_binary_i32_elem(op, a[0], *s)?,
                eval_binary_i32_elem(op, a[1], *s)?,
                eval_binary_i32_elem(op, a[2], *s)?,
            ]));
        }
        (Val::Vec4i(a), Val::I32(s)) => {
            return Ok(Val::Vec4i([
                eval_binary_i32_elem(op, a[0], *s)?,
                eval_binary_i32_elem(op, a[1], *s)?,
                eval_binary_i32_elem(op, a[2], *s)?,
                eval_binary_i32_elem(op, a[3], *s)?,
            ]));
        }
        (Val::I32(s), Val::Vec2i(b)) => {
            return Ok(Val::Vec2i([
                eval_binary_i32_elem(op, *s, b[0])?,
                eval_binary_i32_elem(op, *s, b[1])?,
            ]));
        }
        (Val::I32(s), Val::Vec3i(b)) => {
            return Ok(Val::Vec3i([
                eval_binary_i32_elem(op, *s, b[0])?,
                eval_binary_i32_elem(op, *s, b[1])?,
                eval_binary_i32_elem(op, *s, b[2])?,
            ]));
        }
        (Val::I32(s), Val::Vec4i(b)) => {
            return Ok(Val::Vec4i([
                eval_binary_i32_elem(op, *s, b[0])?,
                eval_binary_i32_elem(op, *s, b[1])?,
                eval_binary_i32_elem(op, *s, b[2])?,
                eval_binary_i32_elem(op, *s, b[3])?,
            ]));
        }
        // bool
        (Val::Bool(a), Val::Bool(b)) => return Ok(Val::Bool(eval_binary_bool_elem(op, *a, *b)?)),
        (Val::Vec2b(a), Val::Vec2b(b)) => {
            return Ok(Val::Vec2b([
                eval_binary_bool_elem(op, a[0], b[0])?,
                eval_binary_bool_elem(op, a[1], b[1])?,
            ]));
        }
        (Val::Vec3b(a), Val::Vec3b(b)) => {
            return Ok(Val::Vec3b([
                eval_binary_bool_elem(op, a[0], b[0])?,
                eval_binary_bool_elem(op, a[1], b[1])?,
                eval_binary_bool_elem(op, a[2], b[2])?,
            ]));
        }
        (Val::Vec4b(a), Val::Vec4b(b)) => {
            return Ok(Val::Vec4b([
                eval_binary_bool_elem(op, a[0], b[0])?,
                eval_binary_bool_elem(op, a[1], b[1])?,
                eval_binary_bool_elem(op, a[2], b[2])?,
                eval_binary_bool_elem(op, a[3], b[3])?,
            ]));
        }
        // Fast path for mat2x2f * vec2f (hot in oe_fbm2 / oe_ridged_fbm2!)
        (Val::Mat2f(m), Val::Vec2f(v)) if op == BinaryOperator::Multiply => {
            return Ok(Val::Vec2f([
                m[0][0] * v[0] + m[1][0] * v[1],
                m[0][1] * v[0] + m[1][1] * v[1],
            ]));
        }
        _ => {}
    }

    // General matrix operations (Mat +/- Mat, Mat * scalar, scalar * Mat, Mat * Vec, Vec * Mat, Mat * Mat).
    if let (Some((lc, lr, ld)), Some((rc, rr, rd))) = (left.as_mat_dims(), right.as_mat_dims()) {
        return match op {
            BinaryOperator::Add | BinaryOperator::Subtract if lc == rc && lr == rr => {
                let mut out = [[0.0_f32; 4]; 4];
                for c in 0..lc {
                    for r in 0..lr {
                        out[c][r] = if op == BinaryOperator::Add {
                            ld[c][r] + rd[c][r]
                        } else {
                            ld[c][r] - rd[c][r]
                        };
                    }
                }
                Ok(Val::from_mat_dims(lc, lr, out))
            }
            BinaryOperator::Multiply if lc == rr => {
                let mut out = [[0.0_f32; 4]; 4];
                for c in 0..rc {
                    for r in 0..lr {
                        let mut s = 0.0_f32;
                        for k in 0..lc {
                            s += ld[k][r] * rd[c][k];
                        }
                        out[c][r] = s;
                    }
                }
                Ok(Val::from_mat_dims(rc, lr, out))
            }
            _ => Err(format!("invalid matrix binary op {op:?} on {lc}x{lr} and {rc}x{rr}")),
        };
    }

    if op == BinaryOperator::Multiply
        && let Some((c, r, mut d, s)) = match (left.as_mat_dims(), right, left, right.as_mat_dims())
        {
            (Some((c, r, d)), &Val::F32(s), _, _) | (_, _, &Val::F32(s), Some((c, r, d))) => {
                Some((c, r, d, s))
            }
            _ => None,
        }
    {
        for col in &mut d[..c] {
            for cell in &mut col[..r] {
                *cell *= s;
            }
        }
        return Ok(Val::from_mat_dims(c, r, d));
    }

    if let (Some((cols, rows, d)), Some((vs, vlen))) = (left.as_mat_dims(), right.float_slice())
        && op == BinaryOperator::Multiply
        && cols == vlen
    {
        let mut out = [0.0_f32; 4];
        for r in 0..rows {
            let mut s = 0.0_f32;
            for c in 0..cols {
                s += d[c][r] * vs[c];
            }
            out[r] = s;
        }
        return Ok(Val::from_floats(rows, out));
    }

    if let (Some((vs, vlen)), Some((cols, rows, d))) = (left.float_slice(), right.as_mat_dims())
        && op == BinaryOperator::Multiply
        && rows == vlen
    {
        let mut out = [0.0_f32; 4];
        for c in 0..cols {
            let mut s = 0.0_f32;
            for r in 0..rows {
                s += vs[r] * d[c][r];
            }
            out[c] = s;
        }
        return Ok(Val::from_floats(cols, out));
    }

    Err(format!(
        "unsupported binary op {op:?} for {left:?} and {right:?}"
    ))
}

fn eval_select(condition: &Val, accept: &Val, reject: &Val) -> crate::Result<Val> {
    match condition {
        Val::Bool(c) => Ok(if *c { accept.clone() } else { reject.clone() }),
        Val::Vec2b(c) => match (accept, reject) {
            (Val::Vec2f(a), Val::Vec2f(r)) => {
                Ok(Val::Vec2f([if c[0] { a[0] } else { r[0] }, if c[1] { a[1] } else { r[1] }]))
            }
            (Val::Vec2u(a), Val::Vec2u(r)) => {
                Ok(Val::Vec2u([if c[0] { a[0] } else { r[0] }, if c[1] { a[1] } else { r[1] }]))
            }
            (Val::Vec2i(a), Val::Vec2i(r)) => {
                Ok(Val::Vec2i([if c[0] { a[0] } else { r[0] }, if c[1] { a[1] } else { r[1] }]))
            }
            (Val::Vec2b(a), Val::Vec2b(r)) => {
                Ok(Val::Vec2b([if c[0] { a[0] } else { r[0] }, if c[1] { a[1] } else { r[1] }]))
            }
            _ => Err(format!("mismatched select operands: {accept:?} / {reject:?}")),
        },
        Val::Vec3b(c) => match (accept, reject) {
            (Val::Vec3f(a), Val::Vec3f(r)) => Ok(Val::Vec3f([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
            ])),
            (Val::Vec3u(a), Val::Vec3u(r)) => Ok(Val::Vec3u([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
            ])),
            (Val::Vec3i(a), Val::Vec3i(r)) => Ok(Val::Vec3i([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
            ])),
            (Val::Vec3b(a), Val::Vec3b(r)) => Ok(Val::Vec3b([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
            ])),
            _ => Err(format!("mismatched select operands: {accept:?} / {reject:?}")),
        },
        Val::Vec4b(c) => match (accept, reject) {
            (Val::Vec4f(a), Val::Vec4f(r)) => Ok(Val::Vec4f([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
                if c[3] { a[3] } else { r[3] },
            ])),
            (Val::Vec4u(a), Val::Vec4u(r)) => Ok(Val::Vec4u([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
                if c[3] { a[3] } else { r[3] },
            ])),
            (Val::Vec4i(a), Val::Vec4i(r)) => Ok(Val::Vec4i([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
                if c[3] { a[3] } else { r[3] },
            ])),
            (Val::Vec4b(a), Val::Vec4b(r)) => Ok(Val::Vec4b([
                if c[0] { a[0] } else { r[0] },
                if c[1] { a[1] } else { r[1] },
                if c[2] { a[2] } else { r[2] },
                if c[3] { a[3] } else { r[3] },
            ])),
            _ => Err(format!("mismatched select operands: {accept:?} / {reject:?}")),
        },
        other => Err(format!("select condition must be bool or vecNb, got {other:?}")),
    }
}

fn eval_relational(fun: RelationalFunction, arg: &Val) -> crate::Result<Val> {
    Ok(match (fun, arg) {
        (RelationalFunction::All, Val::Bool(b)) => Val::Bool(*b),
        (RelationalFunction::All, Val::Vec2b(v)) => Val::Bool(v[0] && v[1]),
        (RelationalFunction::All, Val::Vec3b(v)) => Val::Bool(v[0] && v[1] && v[2]),
        (RelationalFunction::All, Val::Vec4b(v)) => Val::Bool(v[0] && v[1] && v[2] && v[3]),
        (RelationalFunction::Any, Val::Bool(b)) => Val::Bool(*b),
        (RelationalFunction::Any, Val::Vec2b(v)) => Val::Bool(v[0] || v[1]),
        (RelationalFunction::Any, Val::Vec3b(v)) => Val::Bool(v[0] || v[1] || v[2]),
        (RelationalFunction::Any, Val::Vec4b(v)) => Val::Bool(v[0] || v[1] || v[2] || v[3]),
        (RelationalFunction::IsNan, Val::F32(x)) => Val::Bool(x.is_nan()),
        (RelationalFunction::IsNan, Val::Vec2f(v)) => Val::Vec2b([v[0].is_nan(), v[1].is_nan()]),
        (RelationalFunction::IsNan, Val::Vec3f(v)) => {
            Val::Vec3b([v[0].is_nan(), v[1].is_nan(), v[2].is_nan()])
        }
        (RelationalFunction::IsNan, Val::Vec4f(v)) => {
            Val::Vec4b([v[0].is_nan(), v[1].is_nan(), v[2].is_nan(), v[3].is_nan()])
        }
        (RelationalFunction::IsInf, Val::F32(x)) => Val::Bool(x.is_infinite()),
        (RelationalFunction::IsInf, Val::Vec2f(v)) => {
            Val::Vec2b([v[0].is_infinite(), v[1].is_infinite()])
        }
        (RelationalFunction::IsInf, Val::Vec3f(v)) => {
            Val::Vec3b([v[0].is_infinite(), v[1].is_infinite(), v[2].is_infinite()])
        }
        (RelationalFunction::IsInf, Val::Vec4f(v)) => Val::Vec4b([
            v[0].is_infinite(),
            v[1].is_infinite(),
            v[2].is_infinite(),
            v[3].is_infinite(),
        ]),
        _ => return Err(format!("unsupported relational {fun:?} on {arg:?}")),
    })
}

fn eval_as(val: &Val, target: ScalarKind) -> crate::Result<Val> {
    macro_rules! map_f {
        ($src:expr, $n:expr) => {
            match target {
                ScalarKind::Float | ScalarKind::AbstractFloat => Ok(val.clone()),
                ScalarKind::Uint => Ok(match $n {
                    1 => Val::U32($src[0] as u32),
                    2 => Val::Vec2u([$src[0] as u32, $src[1] as u32]),
                    3 => Val::Vec3u([$src[0] as u32, $src[1] as u32, $src[2] as u32]),
                    _ => Val::Vec4u([$src[0] as u32, $src[1] as u32, $src[2] as u32, $src[3] as u32]),
                }),
                ScalarKind::Sint | ScalarKind::AbstractInt => Ok(match $n {
                    1 => Val::I32($src[0] as i32),
                    2 => Val::Vec2i([$src[0] as i32, $src[1] as i32]),
                    3 => Val::Vec3i([$src[0] as i32, $src[1] as i32, $src[2] as i32]),
                    _ => Val::Vec4i([$src[0] as i32, $src[1] as i32, $src[2] as i32, $src[3] as i32]),
                }),
                ScalarKind::Bool => Ok(match $n {
                    1 => Val::Bool($src[0] != 0.0),
                    2 => Val::Vec2b([$src[0] != 0.0, $src[1] != 0.0]),
                    3 => Val::Vec3b([$src[0] != 0.0, $src[1] != 0.0, $src[2] != 0.0]),
                    _ => Val::Vec4b([$src[0] != 0.0, $src[1] != 0.0, $src[2] != 0.0, $src[3] != 0.0]),
                }),
            }
        };
    }

    macro_rules! map_u {
        ($src:expr, $n:expr) => {
            match target {
                ScalarKind::Uint => Ok(val.clone()),
                ScalarKind::Float | ScalarKind::AbstractFloat => Ok(match $n {
                    1 => Val::F32($src[0] as f32),
                    2 => Val::Vec2f([$src[0] as f32, $src[1] as f32]),
                    3 => Val::Vec3f([$src[0] as f32, $src[1] as f32, $src[2] as f32]),
                    _ => Val::Vec4f([$src[0] as f32, $src[1] as f32, $src[2] as f32, $src[3] as f32]),
                }),
                ScalarKind::Sint | ScalarKind::AbstractInt => Ok(match $n {
                    1 => Val::I32($src[0] as i32),
                    2 => Val::Vec2i([$src[0] as i32, $src[1] as i32]),
                    3 => Val::Vec3i([$src[0] as i32, $src[1] as i32, $src[2] as i32]),
                    _ => Val::Vec4i([$src[0] as i32, $src[1] as i32, $src[2] as i32, $src[3] as i32]),
                }),
                ScalarKind::Bool => Ok(match $n {
                    1 => Val::Bool($src[0] != 0),
                    2 => Val::Vec2b([$src[0] != 0, $src[1] != 0]),
                    3 => Val::Vec3b([$src[0] != 0, $src[1] != 0, $src[2] != 0]),
                    _ => Val::Vec4b([$src[0] != 0, $src[1] != 0, $src[2] != 0, $src[3] != 0]),
                }),
            }
        };
    }

    macro_rules! map_i {
        ($src:expr, $n:expr) => {
            match target {
                ScalarKind::Sint | ScalarKind::AbstractInt => Ok(val.clone()),
                ScalarKind::Float | ScalarKind::AbstractFloat => Ok(match $n {
                    1 => Val::F32($src[0] as f32),
                    2 => Val::Vec2f([$src[0] as f32, $src[1] as f32]),
                    3 => Val::Vec3f([$src[0] as f32, $src[1] as f32, $src[2] as f32]),
                    _ => Val::Vec4f([$src[0] as f32, $src[1] as f32, $src[2] as f32, $src[3] as f32]),
                }),
                ScalarKind::Uint => Ok(match $n {
                    1 => Val::U32($src[0] as u32),
                    2 => Val::Vec2u([$src[0] as u32, $src[1] as u32]),
                    3 => Val::Vec3u([$src[0] as u32, $src[1] as u32, $src[2] as u32]),
                    _ => Val::Vec4u([$src[0] as u32, $src[1] as u32, $src[2] as u32, $src[3] as u32]),
                }),
                ScalarKind::Bool => Ok(match $n {
                    1 => Val::Bool($src[0] != 0),
                    2 => Val::Vec2b([$src[0] != 0, $src[1] != 0]),
                    3 => Val::Vec3b([$src[0] != 0, $src[1] != 0, $src[2] != 0]),
                    _ => Val::Vec4b([$src[0] != 0, $src[1] != 0, $src[2] != 0, $src[3] != 0]),
                }),
            }
        };
    }

    macro_rules! map_b {
        ($src:expr, $n:expr) => {
            match target {
                ScalarKind::Bool => Ok(val.clone()),
                ScalarKind::Float | ScalarKind::AbstractFloat => Ok(match $n {
                    1 => Val::F32(f32::from($src[0])),
                    2 => Val::Vec2f([f32::from($src[0]), f32::from($src[1])]),
                    3 => Val::Vec3f([f32::from($src[0]), f32::from($src[1]), f32::from($src[2])]),
                    _ => Val::Vec4f([
                        f32::from($src[0]),
                        f32::from($src[1]),
                        f32::from($src[2]),
                        f32::from($src[3]),
                    ]),
                }),
                ScalarKind::Uint => Ok(match $n {
                    1 => Val::U32(u32::from($src[0])),
                    2 => Val::Vec2u([u32::from($src[0]), u32::from($src[1])]),
                    3 => Val::Vec3u([u32::from($src[0]), u32::from($src[1]), u32::from($src[2])]),
                    _ => Val::Vec4u([
                        u32::from($src[0]),
                        u32::from($src[1]),
                        u32::from($src[2]),
                        u32::from($src[3]),
                    ]),
                }),
                ScalarKind::Sint | ScalarKind::AbstractInt => Ok(match $n {
                    1 => Val::I32(i32::from($src[0])),
                    2 => Val::Vec2i([i32::from($src[0]), i32::from($src[1])]),
                    3 => Val::Vec3i([i32::from($src[0]), i32::from($src[1]), i32::from($src[2])]),
                    _ => Val::Vec4i([
                        i32::from($src[0]),
                        i32::from($src[1]),
                        i32::from($src[2]),
                        i32::from($src[3]),
                    ]),
                }),
            }
        };
    }

    match val {
        Val::F32(x) => map_f!([*x, 0.0, 0.0, 0.0], 1),
        Val::Vec2f(v) => map_f!([v[0], v[1], 0.0, 0.0], 2),
        Val::Vec3f(v) => map_f!([v[0], v[1], v[2], 0.0], 3),
        Val::Vec4f(v) => map_f!(v, 4),
        Val::U32(x) => map_u!([*x, 0, 0, 0], 1),
        Val::Vec2u(v) => map_u!([v[0], v[1], 0, 0], 2),
        Val::Vec3u(v) => map_u!([v[0], v[1], v[2], 0], 3),
        Val::Vec4u(v) => map_u!(v, 4),
        Val::I32(x) => map_i!([*x, 0, 0, 0], 1),
        Val::Vec2i(v) => map_i!([v[0], v[1], 0, 0], 2),
        Val::Vec3i(v) => map_i!([v[0], v[1], v[2], 0], 3),
        Val::Vec4i(v) => map_i!(v, 4),
        Val::Bool(x) => map_b!([*x, false, false, false], 1),
        Val::Vec2b(v) => map_b!([v[0], v[1], false, false], 2),
        Val::Vec3b(v) => map_b!([v[0], v[1], v[2], false], 3),
        Val::Vec4b(v) => map_b!(v, 4),
        Val::Mat2f(_) | Val::Mat3f(_) | Val::Mat4f(_) | Val::MatRect(_)
            if matches!(target, ScalarKind::Float | ScalarKind::AbstractFloat) =>
        {
            Ok(val.clone())
        }
        other => Err(format!("unsupported As conversion from {other:?} to {target:?}")),
    }
}

fn eval_bitcast(module: &naga::Module, val: &Val, ty: Handle<naga::Type>) -> crate::Result<Val> {
    let (bits, n): ([u32; 4], usize) = match val {
        Val::F32(x) => ([x.to_bits(), 0, 0, 0], 1),
        Val::U32(x) => ([*x, 0, 0, 0], 1),
        Val::I32(x) => ([*x as u32, 0, 0, 0], 1),
        Val::Vec2f(v) => ([v[0].to_bits(), v[1].to_bits(), 0, 0], 2),
        Val::Vec3f(v) => ([v[0].to_bits(), v[1].to_bits(), v[2].to_bits(), 0], 3),
        Val::Vec4f(v) => ([v[0].to_bits(), v[1].to_bits(), v[2].to_bits(), v[3].to_bits()], 4),
        Val::Vec2u(v) => ([v[0], v[1], 0, 0], 2),
        Val::Vec3u(v) => ([v[0], v[1], v[2], 0], 3),
        Val::Vec4u(v) => (*v, 4),
        Val::Vec2i(v) => ([v[0] as u32, v[1] as u32, 0, 0], 2),
        Val::Vec3i(v) => ([v[0] as u32, v[1] as u32, v[2] as u32, 0], 3),
        Val::Vec4i(v) => ([v[0] as u32, v[1] as u32, v[2] as u32, v[3] as u32], 4),
        other => return Err(format!("unsupported Bitcast source {other:?}")),
    };

    match &module.types[ty].inner {
        TypeInner::Scalar(s) if n == 1 => Ok(match s.kind {
            ScalarKind::Float => Val::F32(f32::from_bits(bits[0])),
            ScalarKind::Uint => Val::U32(bits[0]),
            ScalarKind::Sint => Val::I32(bits[0] as i32),
            _ => return Err(format!("invalid scalar Bitcast target {s:?}")),
        }),
        TypeInner::Vector { size, scalar } if *size as usize == n => Ok(match (n, scalar.kind) {
            (2, ScalarKind::Float) => Val::Vec2f([f32::from_bits(bits[0]), f32::from_bits(bits[1])]),
            (3, ScalarKind::Float) => Val::Vec3f([
                f32::from_bits(bits[0]),
                f32::from_bits(bits[1]),
                f32::from_bits(bits[2]),
            ]),
            (4, ScalarKind::Float) => Val::Vec4f([
                f32::from_bits(bits[0]),
                f32::from_bits(bits[1]),
                f32::from_bits(bits[2]),
                f32::from_bits(bits[3]),
            ]),
            (2, ScalarKind::Uint) => Val::Vec2u([bits[0], bits[1]]),
            (3, ScalarKind::Uint) => Val::Vec3u([bits[0], bits[1], bits[2]]),
            (4, ScalarKind::Uint) => Val::Vec4u(bits),
            (2, ScalarKind::Sint) => Val::Vec2i([bits[0] as i32, bits[1] as i32]),
            (3, ScalarKind::Sint) => Val::Vec3i([bits[0] as i32, bits[1] as i32, bits[2] as i32]),
            (4, ScalarKind::Sint) => {
                Val::Vec4i([bits[0] as i32, bits[1] as i32, bits[2] as i32, bits[3] as i32])
            }
            _ => return Err(format!("invalid vector Bitcast target {scalar:?}")),
        }),
        other => Err(format!("unsupported Bitcast target type {other:?}")),
    }
}

#[inline]
fn wgsl_sign_f32(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

#[inline]
fn wgsl_smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let span = hi - lo;
    if span == 0.0 {
        return if x < lo { 0.0 } else { 1.0 };
    }
    let t = ((x - lo) / span).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn wgsl_frexp(x: f32) -> (f32, i32) {
    if x == 0.0 || !x.is_finite() {
        return (x, 0);
    }
    let bits = x.to_bits();
    let sign = bits & 0x8000_0000;
    let exp_bits = ((bits >> 23) & 0xff) as i32;
    if exp_bits == 0 {
        // Subnormal: rescale into normal range.
        let scaled = x * (1u64 << 24) as f32;
        let (f, e) = wgsl_frexp(scaled);
        return (f, e - 24);
    }
    let exp = exp_bits - 126;
    let mant = (bits & 0x007f_ffff) | sign | (126u32 << 23);
    (f32::from_bits(mant), exp)
}

#[inline]
fn wgsl_ldexp(x: f32, exp: i32) -> f32 {
    x * 2.0_f32.powi(exp)
}

#[inline]
fn apply_unary_f32(arg: &Val, f: impl Fn(f32) -> f32) -> crate::Result<Val> {
    let Some((s, n)) = arg.float_slice() else {
        return Err(format!("expected float scalar/vector, got {arg:?}"));
    };
    let mut out = [0.0_f32; 4];
    for i in 0..n {
        out[i] = f(s[i]);
    }
    Ok(Val::from_floats(n, out))
}

#[inline]
fn apply_binary_f32(a: &Val, b: &Val, f: impl Fn(f32, f32) -> f32) -> crate::Result<Val> {
    let Some((sa, na)) = a.float_slice() else {
        return Err(format!("expected float scalar/vector, got {a:?}"));
    };
    let Some((sb, nb)) = b.float_slice() else {
        return Err(format!("expected float scalar/vector, got {b:?}"));
    };
    let n = na.max(nb);
    let mut out = [0.0_f32; 4];
    for i in 0..n {
        let va = if na == 1 { sa[0] } else { sa[i] };
        let vb = if nb == 1 { sb[0] } else { sb[i] };
        out[i] = f(va, vb);
    }
    Ok(Val::from_floats(n, out))
}

#[inline]
fn apply_ternary_f32(
    a: &Val,
    b: &Val,
    c: &Val,
    f: impl Fn(f32, f32, f32) -> f32,
) -> crate::Result<Val> {
    let Some((sa, na)) = a.float_slice() else {
        return Err(format!("expected float scalar/vector, got {a:?}"));
    };
    let Some((sb, nb)) = b.float_slice() else {
        return Err(format!("expected float scalar/vector, got {b:?}"));
    };
    let Some((sc, nc)) = c.float_slice() else {
        return Err(format!("expected float scalar/vector, got {c:?}"));
    };
    let n = na.max(nb).max(nc);
    let mut out = [0.0_f32; 4];
    for i in 0..n {
        let va = if na == 1 { sa[0] } else { sa[i] };
        let vb = if nb == 1 { sb[0] } else { sb[i] };
        let vc = if nc == 1 { sc[0] } else { sc[i] };
        out[i] = f(va, vb, vc);
    }
    Ok(Val::from_floats(n, out))
}

fn eval_math(
    fun: MathFunction,
    arg: &Val,
    arg1: Option<&Val>,
    arg2: Option<&Val>,
    arg3: Option<&Val>,
) -> crate::Result<Val> {
    let req1 = || arg1.ok_or_else(|| format!("math {fun:?} missing arg1"));
    let req2 = || arg2.ok_or_else(|| format!("math {fun:?} missing arg2"));

    match fun {
        MathFunction::Abs => match arg {
            Val::F32(_) | Val::Vec2f(_) | Val::Vec3f(_) | Val::Vec4f(_) => {
                apply_unary_f32(arg, f32::abs)
            }
            Val::I32(x) => Ok(Val::I32(x.wrapping_abs())),
            Val::Vec2i(v) => Ok(Val::Vec2i([v[0].wrapping_abs(), v[1].wrapping_abs()])),
            Val::Vec3i(v) => Ok(Val::Vec3i([
                v[0].wrapping_abs(),
                v[1].wrapping_abs(),
                v[2].wrapping_abs(),
            ])),
            Val::Vec4i(v) => Ok(Val::Vec4i([
                v[0].wrapping_abs(),
                v[1].wrapping_abs(),
                v[2].wrapping_abs(),
                v[3].wrapping_abs(),
            ])),
            Val::U32(_) | Val::Vec2u(_) | Val::Vec3u(_) | Val::Vec4u(_) => Ok(arg.clone()),
            other => Err(format!("abs unsupported on {other:?}")),
        },
        MathFunction::Min => {
            let b = req1()?;
            match (arg, b) {
                (Val::F32(_) | Val::Vec2f(_) | Val::Vec3f(_) | Val::Vec4f(_), _) => {
                    apply_binary_f32(arg, b, f32::min)
                }
                (Val::U32(x), Val::U32(y)) => Ok(Val::U32((*x).min(*y))),
                (Val::Vec2u(x), Val::Vec2u(y)) => Ok(Val::Vec2u([x[0].min(y[0]), x[1].min(y[1])])),
                (Val::Vec3u(x), Val::Vec3u(y)) => {
                    Ok(Val::Vec3u([x[0].min(y[0]), x[1].min(y[1]), x[2].min(y[2])]))
                }
                (Val::Vec4u(x), Val::Vec4u(y)) => Ok(Val::Vec4u([
                    x[0].min(y[0]),
                    x[1].min(y[1]),
                    x[2].min(y[2]),
                    x[3].min(y[3]),
                ])),
                (Val::I32(x), Val::I32(y)) => Ok(Val::I32((*x).min(*y))),
                (Val::Vec2i(x), Val::Vec2i(y)) => Ok(Val::Vec2i([x[0].min(y[0]), x[1].min(y[1])])),
                (Val::Vec3i(x), Val::Vec3i(y)) => {
                    Ok(Val::Vec3i([x[0].min(y[0]), x[1].min(y[1]), x[2].min(y[2])]))
                }
                (Val::Vec4i(x), Val::Vec4i(y)) => Ok(Val::Vec4i([
                    x[0].min(y[0]),
                    x[1].min(y[1]),
                    x[2].min(y[2]),
                    x[3].min(y[3]),
                ])),
                _ => Err(format!("min unsupported on {arg:?} and {b:?}")),
            }
        }
        MathFunction::Max => {
            let b = req1()?;
            match (arg, b) {
                (Val::F32(_) | Val::Vec2f(_) | Val::Vec3f(_) | Val::Vec4f(_), _) => {
                    apply_binary_f32(arg, b, f32::max)
                }
                (Val::U32(x), Val::U32(y)) => Ok(Val::U32((*x).max(*y))),
                (Val::Vec2u(x), Val::Vec2u(y)) => Ok(Val::Vec2u([x[0].max(y[0]), x[1].max(y[1])])),
                (Val::Vec3u(x), Val::Vec3u(y)) => {
                    Ok(Val::Vec3u([x[0].max(y[0]), x[1].max(y[1]), x[2].max(y[2])]))
                }
                (Val::Vec4u(x), Val::Vec4u(y)) => Ok(Val::Vec4u([
                    x[0].max(y[0]),
                    x[1].max(y[1]),
                    x[2].max(y[2]),
                    x[3].max(y[3]),
                ])),
                (Val::I32(x), Val::I32(y)) => Ok(Val::I32((*x).max(*y))),
                (Val::Vec2i(x), Val::Vec2i(y)) => Ok(Val::Vec2i([x[0].max(y[0]), x[1].max(y[1])])),
                (Val::Vec3i(x), Val::Vec3i(y)) => {
                    Ok(Val::Vec3i([x[0].max(y[0]), x[1].max(y[1]), x[2].max(y[2])]))
                }
                (Val::Vec4i(x), Val::Vec4i(y)) => Ok(Val::Vec4i([
                    x[0].max(y[0]),
                    x[1].max(y[1]),
                    x[2].max(y[2]),
                    x[3].max(y[3]),
                ])),
                _ => Err(format!("max unsupported on {arg:?} and {b:?}")),
            }
        }
        MathFunction::Clamp => {
            let lo = req1()?;
            let hi = req2()?;
            match (arg, lo, hi) {
                (Val::F32(_) | Val::Vec2f(_) | Val::Vec3f(_) | Val::Vec4f(_), _, _) => {
                    apply_ternary_f32(arg, lo, hi, |x, l, h| x.max(l).min(h))
                }
                (Val::U32(x), Val::U32(l), Val::U32(h)) => Ok(Val::U32((*x).max(*l).min(*h))),
                (Val::Vec2u(x), Val::Vec2u(l), Val::Vec2u(h)) => {
                    Ok(Val::Vec2u([x[0].max(l[0]).min(h[0]), x[1].max(l[1]).min(h[1])]))
                }
                (Val::Vec3u(x), Val::Vec3u(l), Val::Vec3u(h)) => Ok(Val::Vec3u([
                    x[0].max(l[0]).min(h[0]),
                    x[1].max(l[1]).min(h[1]),
                    x[2].max(l[2]).min(h[2]),
                ])),
                (Val::Vec4u(x), Val::Vec4u(l), Val::Vec4u(h)) => Ok(Val::Vec4u([
                    x[0].max(l[0]).min(h[0]),
                    x[1].max(l[1]).min(h[1]),
                    x[2].max(l[2]).min(h[2]),
                    x[3].max(l[3]).min(h[3]),
                ])),
                (Val::I32(x), Val::I32(l), Val::I32(h)) => Ok(Val::I32((*x).max(*l).min(*h))),
                (Val::Vec2i(x), Val::Vec2i(l), Val::Vec2i(h)) => {
                    Ok(Val::Vec2i([x[0].max(l[0]).min(h[0]), x[1].max(l[1]).min(h[1])]))
                }
                (Val::Vec3i(x), Val::Vec3i(l), Val::Vec3i(h)) => Ok(Val::Vec3i([
                    x[0].max(l[0]).min(h[0]),
                    x[1].max(l[1]).min(h[1]),
                    x[2].max(l[2]).min(h[2]),
                ])),
                (Val::Vec4i(x), Val::Vec4i(l), Val::Vec4i(h)) => Ok(Val::Vec4i([
                    x[0].max(l[0]).min(h[0]),
                    x[1].max(l[1]).min(h[1]),
                    x[2].max(l[2]).min(h[2]),
                    x[3].max(l[3]).min(h[3]),
                ])),
                _ => Err(format!("clamp unsupported on {arg:?}, {lo:?}, {hi:?}")),
            }
        }
        MathFunction::Saturate => apply_unary_f32(arg, |x| x.clamp(0.0, 1.0)),
        MathFunction::Cos => apply_unary_f32(arg, f32::cos),
        MathFunction::Cosh => apply_unary_f32(arg, f32::cosh),
        MathFunction::Sin => apply_unary_f32(arg, f32::sin),
        MathFunction::Sinh => apply_unary_f32(arg, f32::sinh),
        MathFunction::Tan => apply_unary_f32(arg, f32::tan),
        MathFunction::Tanh => apply_unary_f32(arg, f32::tanh),
        MathFunction::Acos => apply_unary_f32(arg, f32::acos),
        MathFunction::Asin => apply_unary_f32(arg, f32::asin),
        MathFunction::Atan => apply_unary_f32(arg, f32::atan),
        MathFunction::Atan2 => apply_binary_f32(arg, req1()?, f32::atan2),
        MathFunction::Asinh => apply_unary_f32(arg, f32::asinh),
        MathFunction::Acosh => apply_unary_f32(arg, f32::acosh),
        MathFunction::Atanh => apply_unary_f32(arg, f32::atanh),
        MathFunction::Radians => apply_unary_f32(arg, f32::to_radians),
        MathFunction::Degrees => apply_unary_f32(arg, f32::to_degrees),
        MathFunction::Ceil => apply_unary_f32(arg, f32::ceil),
        MathFunction::Floor => apply_unary_f32(arg, f32::floor),
        MathFunction::Round => apply_unary_f32(arg, f32::round_ties_even),
        MathFunction::Fract => apply_unary_f32(arg, wgsl_fract),
        MathFunction::Trunc => apply_unary_f32(arg, f32::trunc),
        MathFunction::Exp => apply_unary_f32(arg, f32::exp),
        MathFunction::Exp2 => apply_unary_f32(arg, f32::exp2),
        MathFunction::Log => apply_unary_f32(arg, f32::ln),
        MathFunction::Log2 => apply_unary_f32(arg, f32::log2),
        MathFunction::Pow => apply_binary_f32(arg, req1()?, f32::powf),
        MathFunction::Sqrt => apply_unary_f32(arg, f32::sqrt),
        MathFunction::InverseSqrt => apply_unary_f32(arg, |x| 1.0 / x.sqrt()),
        MathFunction::Sign => match arg {
            Val::F32(_) | Val::Vec2f(_) | Val::Vec3f(_) | Val::Vec4f(_) => {
                apply_unary_f32(arg, wgsl_sign_f32)
            }
            Val::I32(x) => Ok(Val::I32(x.signum())),
            Val::Vec2i(v) => Ok(Val::Vec2i([v[0].signum(), v[1].signum()])),
            Val::Vec3i(v) => Ok(Val::Vec3i([v[0].signum(), v[1].signum(), v[2].signum()])),
            Val::Vec4i(v) => Ok(Val::Vec4i([
                v[0].signum(),
                v[1].signum(),
                v[2].signum(),
                v[3].signum(),
            ])),
            other => Err(format!("sign unsupported on {other:?}")),
        },
        MathFunction::Fma => apply_ternary_f32(arg, req1()?, req2()?, f32::mul_add),
        MathFunction::Mix => apply_ternary_f32(arg, req1()?, req2()?, |a, b, t| a * (1.0 - t) + b * t),
        MathFunction::Step => {
            apply_binary_f32(arg, req1()?, |edge, x| if x < edge { 0.0 } else { 1.0 })
        }
        MathFunction::SmoothStep => apply_ternary_f32(arg, req1()?, req2()?, wgsl_smoothstep),
        MathFunction::Dot => {
            let b = req1()?;
            match (arg, b) {
                (Val::Vec2f(u), Val::Vec2f(v)) => Ok(Val::F32(u[0] * v[0] + u[1] * v[1])),
                (Val::Vec3f(u), Val::Vec3f(v)) => {
                    Ok(Val::F32(u[0] * v[0] + u[1] * v[1] + u[2] * v[2]))
                }
                (Val::Vec4f(u), Val::Vec4f(v)) => {
                    Ok(Val::F32(u[0] * v[0] + u[1] * v[1] + u[2] * v[2] + u[3] * v[3]))
                }
                (Val::Vec2i(u), Val::Vec2i(v)) => {
                    Ok(Val::I32(u[0].wrapping_mul(v[0]).wrapping_add(u[1].wrapping_mul(v[1]))))
                }
                (Val::Vec3i(u), Val::Vec3i(v)) => Ok(Val::I32(
                    u[0].wrapping_mul(v[0])
                        .wrapping_add(u[1].wrapping_mul(v[1]))
                        .wrapping_add(u[2].wrapping_mul(v[2])),
                )),
                (Val::Vec4i(u), Val::Vec4i(v)) => Ok(Val::I32(
                    u[0].wrapping_mul(v[0])
                        .wrapping_add(u[1].wrapping_mul(v[1]))
                        .wrapping_add(u[2].wrapping_mul(v[2]))
                        .wrapping_add(u[3].wrapping_mul(v[3])),
                )),
                (Val::Vec2u(u), Val::Vec2u(v)) => {
                    Ok(Val::U32(u[0].wrapping_mul(v[0]).wrapping_add(u[1].wrapping_mul(v[1]))))
                }
                (Val::Vec3u(u), Val::Vec3u(v)) => Ok(Val::U32(
                    u[0].wrapping_mul(v[0])
                        .wrapping_add(u[1].wrapping_mul(v[1]))
                        .wrapping_add(u[2].wrapping_mul(v[2])),
                )),
                (Val::Vec4u(u), Val::Vec4u(v)) => Ok(Val::U32(
                    u[0].wrapping_mul(v[0])
                        .wrapping_add(u[1].wrapping_mul(v[1]))
                        .wrapping_add(u[2].wrapping_mul(v[2]))
                        .wrapping_add(u[3].wrapping_mul(v[3])),
                )),
                _ => Err(format!("dot unsupported on {arg:?} and {b:?}")),
            }
        }
        MathFunction::Cross => {
            let a = arg.as_vec3f()?;
            let b = req1()?.as_vec3f()?;
            Ok(Val::Vec3f([
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]))
        }
        MathFunction::Length => {
            let Some((s, n)) = arg.float_slice() else {
                return Err(format!("length unsupported on {arg:?}"));
            };
            if n == 1 {
                Ok(Val::F32(s[0].abs()))
            } else {
                let mut sum = 0.0_f32;
                for &x in &s[..n] {
                    sum += x * x;
                }
                Ok(Val::F32(sum.sqrt()))
            }
        }
        MathFunction::Distance => {
            let b = req1()?;
            let Some((sa, na)) = arg.float_slice() else {
                return Err(format!("distance unsupported on {arg:?}"));
            };
            let Some((sb, nb)) = b.float_slice() else {
                return Err(format!("distance unsupported on {b:?}"));
            };
            if na != nb {
                return Err("distance operands must have matching vector length".into());
            }
            if na == 1 {
                Ok(Val::F32((sa[0] - sb[0]).abs()))
            } else {
                let mut sum = 0.0_f32;
                for i in 0..na {
                    let d = sa[i] - sb[i];
                    sum += d * d;
                }
                Ok(Val::F32(sum.sqrt()))
            }
        }
        MathFunction::Normalize => {
            let Some((s, n)) = arg.float_slice() else {
                return Err(format!("normalize unsupported on {arg:?}"));
            };
            let mut sum = 0.0_f32;
            for &x in &s[..n] {
                sum += x * x;
            }
            let len = sum.sqrt();
            let mut out = [0.0_f32; 4];
            if len > 0.0 {
                let inv = 1.0 / len;
                for i in 0..n {
                    out[i] = s[i] * inv;
                }
            } else {
                out[..n].copy_from_slice(&s[..n]);
            }
            Ok(Val::from_floats(n, out))
        }
        MathFunction::Reflect => {
            let e2 = req1()?;
            let Some((s1, n1)) = arg.float_slice() else {
                return Err(format!("reflect unsupported on {arg:?}"));
            };
            let Some((s2, n2)) = e2.float_slice() else {
                return Err(format!("reflect unsupported on {e2:?}"));
            };
            if n1 != n2 {
                return Err("reflect operand mismatch".into());
            }
            let mut d = 0.0_f32;
            for i in 0..n1 {
                d += s2[i] * s1[i];
            }
            let mut out = [0.0_f32; 4];
            for i in 0..n1 {
                out[i] = s1[i] - 2.0 * d * s2[i];
            }
            Ok(Val::from_floats(n1, out))
        }
        MathFunction::Refract => {
            let n_val = req1()?;
            let eta = req2()?.as_f32()?;
            let Some((si, ni)) = arg.float_slice() else {
                return Err(format!("refract unsupported on {arg:?}"));
            };
            let Some((sn, nn)) = n_val.float_slice() else {
                return Err(format!("refract unsupported on {n_val:?}"));
            };
            if ni != nn {
                return Err("refract operand mismatch".into());
            }
            let mut ndoti = 0.0_f32;
            for i in 0..ni {
                ndoti += sn[i] * si[i];
            }
            let k = 1.0 - eta * eta * (1.0 - ndoti * ndoti);
            let mut out = [0.0_f32; 4];
            if k >= 0.0 {
                let scale = eta * ndoti + k.sqrt();
                for i in 0..ni {
                    out[i] = eta * si[i] - scale * sn[i];
                }
            }
            Ok(Val::from_floats(ni, out))
        }
        MathFunction::FaceForward => {
            let e2 = req1()?;
            let e3 = req2()?;
            let Some((s1, n1)) = arg.float_slice() else {
                return Err(format!("faceForward unsupported on {arg:?}"));
            };
            let Some((s2, n2)) = e2.float_slice() else {
                return Err(format!("faceForward unsupported on {e2:?}"));
            };
            let Some((s3, n3)) = e3.float_slice() else {
                return Err(format!("faceForward unsupported on {e3:?}"));
            };
            if n1 != n2 || n1 != n3 {
                return Err("faceForward operand mismatch".into());
            }
            let mut d = 0.0_f32;
            for i in 0..n1 {
                d += s3[i] * s2[i];
            }
            let sign = if d < 0.0 { 1.0 } else { -1.0 };
            let mut out = [0.0_f32; 4];
            for i in 0..n1 {
                out[i] = sign * s1[i];
            }
            Ok(Val::from_floats(n1, out))
        }
        MathFunction::Modf => {
            let Some((s, n)) = arg.float_slice() else {
                return Err(format!("modf unsupported on {arg:?}"));
            };
            let mut frac = [0.0_f32; 4];
            let mut whole = [0.0_f32; 4];
            for i in 0..n {
                whole[i] = s[i].trunc();
                frac[i] = s[i] - whole[i];
            }
            Ok(Val::Struct(Box::new([
                Val::from_floats(n, frac),
                Val::from_floats(n, whole),
            ])))
        }
        MathFunction::Frexp => {
            let Some((s, n)) = arg.float_slice() else {
                return Err(format!("frexp unsupported on {arg:?}"));
            };
            let mut frac = [0.0_f32; 4];
            let mut exp = [0i32; 4];
            for i in 0..n {
                let (f, e) = wgsl_frexp(s[i]);
                frac[i] = f;
                exp[i] = e;
            }
            let exp_val = match n {
                1 => Val::I32(exp[0]),
                2 => Val::Vec2i([exp[0], exp[1]]),
                3 => Val::Vec3i([exp[0], exp[1], exp[2]]),
                _ => Val::Vec4i(exp),
            };
            Ok(Val::Struct(Box::new([Val::from_floats(n, frac), exp_val])))
        }
        MathFunction::Ldexp => {
            let e_val = req1()?;
            let Some((s, n)) = arg.float_slice() else {
                return Err(format!("ldexp unsupported on {arg:?}"));
            };
            let exp: [i32; 4] = match *e_val {
                Val::I32(e) => [e, e, e, e],
                Val::Vec2i(v) => [v[0], v[1], 0, 0],
                Val::Vec3i(v) => [v[0], v[1], v[2], 0],
                Val::Vec4i(v) => v,
                _ => return Err(format!("ldexp exponent must be i32/vecNi, got {e_val:?}")),
            };
            let mut out = [0.0_f32; 4];
            for i in 0..n {
                out[i] = wgsl_ldexp(s[i], exp[i]);
            }
            Ok(Val::from_floats(n, out))
        }
        MathFunction::Transpose => {
            let Some((cols, rows, d)) = arg.as_mat_dims() else {
                return Err(format!("transpose requires matrix, got {arg:?}"));
            };
            let mut out = [[0.0_f32; 4]; 4];
            for c in 0..cols {
                for r in 0..rows {
                    out[r][c] = d[c][r];
                }
            }
            Ok(Val::from_mat_dims(rows, cols, out))
        }
        MathFunction::Determinant => match arg {
            Val::Mat2f(m) => Ok(Val::F32(glam::Mat2::from_cols_array_2d(m).determinant())),
            Val::Mat3f(m) => Ok(Val::F32(glam::Mat3::from_cols_array_2d(m).determinant())),
            Val::Mat4f(m) => Ok(Val::F32(glam::Mat4::from_cols_array_2d(m).determinant())),
            other => Err(format!("determinant requires square matrix, got {other:?}")),
        },
        MathFunction::Inverse => match arg {
            Val::Mat2f(m) => Ok(Val::Mat2f(glam::Mat2::from_cols_array_2d(m).inverse().to_cols_array_2d())),
            Val::Mat3f(m) => Ok(Val::Mat3f(Box::new(
                glam::Mat3::from_cols_array_2d(m).inverse().to_cols_array_2d(),
            ))),
            Val::Mat4f(m) => Ok(Val::Mat4f(Box::new(
                glam::Mat4::from_cols_array_2d(m).inverse().to_cols_array_2d(),
            ))),
            other => Err(format!("inverse requires square matrix, got {other:?}")),
        },
        MathFunction::Outer => {
            let b = req1()?;
            let Some((sa, rows)) = arg.float_slice() else {
                return Err(format!("outer unsupported on {arg:?}"));
            };
            let Some((sb, cols)) = b.float_slice() else {
                return Err(format!("outer unsupported on {b:?}"));
            };
            let mut out = [[0.0_f32; 4]; 4];
            for c in 0..cols {
                for r in 0..rows {
                    out[c][r] = sa[r] * sb[c];
                }
            }
            Ok(Val::from_mat_dims(cols, rows, out))
        }
        MathFunction::CountTrailingZeros => map_int_bits(arg, |x| x.trailing_zeros()),
        MathFunction::CountLeadingZeros => map_int_bits(arg, |x| x.leading_zeros()),
        MathFunction::CountOneBits => map_int_bits(arg, |x| x.count_ones()),
        MathFunction::ReverseBits => map_int_bits(arg, |x| x.reverse_bits()),
        MathFunction::FirstTrailingBit => map_int_bits(arg, |x| {
            if x == 0 { u32::MAX } else { x.trailing_zeros() }
        }),
        MathFunction::FirstLeadingBit => match arg {
            Val::U32(_) | Val::Vec2u(_) | Val::Vec3u(_) | Val::Vec4u(_) => {
                map_int_bits(arg, |x| if x == 0 { u32::MAX } else { 31 - x.leading_zeros() })
            }
            Val::I32(_) | Val::Vec2i(_) | Val::Vec3i(_) | Val::Vec4i(_) => {
                map_signed_bits(arg, |x| {
                    if x == 0 || x == -1 {
                        -1
                    } else if x < 0 {
                        (31 - (!x).leading_zeros()) as i32
                    } else {
                        (31 - x.leading_zeros()) as i32
                    }
                })
            }
            other => Err(format!("firstLeadingBit unsupported on {other:?}")),
        },
        MathFunction::ExtractBits => {
            let off = req1()?.as_u32()?.min(32);
            let cnt = req2()?.as_u32()?.min(32 - off);
            match arg {
                Val::U32(_) | Val::Vec2u(_) | Val::Vec3u(_) | Val::Vec4u(_) => map_int_bits(arg, |x| {
                    if cnt == 0 {
                        0
                    } else if cnt == 32 {
                        x
                    } else {
                        (x >> off) & ((1u32 << cnt) - 1)
                    }
                }),
                Val::I32(_) | Val::Vec2i(_) | Val::Vec3i(_) | Val::Vec4i(_) => {
                    map_signed_bits(arg, |x| {
                        if cnt == 0 {
                            0
                        } else if cnt == 32 {
                            x
                        } else {
                            let shift = 32 - cnt;
                            (x << (shift - off)) >> shift
                        }
                    })
                }
                other => Err(format!("extractBits unsupported on {other:?}")),
            }
        }
        MathFunction::InsertBits => {
            let new_bits = req1()?;
            let off = req2()?.as_u32()?.min(32);
            let cnt = arg3
                .ok_or_else(|| "insertBits missing arg3".to_string())?
                .as_u32()?
                .min(32 - off);
            let mask: u32 = if cnt == 0 {
                0
            } else if cnt == 32 {
                u32::MAX
            } else {
                ((1u32 << cnt) - 1) << off
            };
            let ins = |base: u32, ins_v: u32| (base & !mask) | ((ins_v.wrapping_shl(off)) & mask);
            match (arg, new_bits) {
                (Val::U32(a), Val::U32(b)) => Ok(Val::U32(ins(*a, *b))),
                (Val::I32(a), Val::I32(b)) => Ok(Val::I32(ins(*a as u32, *b as u32) as i32)),
                (Val::Vec2u(a), Val::Vec2u(b)) => Ok(Val::Vec2u([ins(a[0], b[0]), ins(a[1], b[1])])),
                (Val::Vec3u(a), Val::Vec3u(b)) => {
                    Ok(Val::Vec3u([ins(a[0], b[0]), ins(a[1], b[1]), ins(a[2], b[2])]))
                }
                (Val::Vec4u(a), Val::Vec4u(b)) => Ok(Val::Vec4u([
                    ins(a[0], b[0]),
                    ins(a[1], b[1]),
                    ins(a[2], b[2]),
                    ins(a[3], b[3]),
                ])),
                (Val::Vec2i(a), Val::Vec2i(b)) => Ok(Val::Vec2i([
                    ins(a[0] as u32, b[0] as u32) as i32,
                    ins(a[1] as u32, b[1] as u32) as i32,
                ])),
                (Val::Vec3i(a), Val::Vec3i(b)) => Ok(Val::Vec3i([
                    ins(a[0] as u32, b[0] as u32) as i32,
                    ins(a[1] as u32, b[1] as u32) as i32,
                    ins(a[2] as u32, b[2] as u32) as i32,
                ])),
                (Val::Vec4i(a), Val::Vec4i(b)) => Ok(Val::Vec4i([
                    ins(a[0] as u32, b[0] as u32) as i32,
                    ins(a[1] as u32, b[1] as u32) as i32,
                    ins(a[2] as u32, b[2] as u32) as i32,
                    ins(a[3] as u32, b[3] as u32) as i32,
                ])),
                _ => Err(format!("insertBits unsupported on {arg:?} and {new_bits:?}")),
            }
        }
        MathFunction::Pack4x8unorm => {
            let v = arg.as_vec4f()?;
            let p = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            Ok(Val::U32(p(v[0]) | (p(v[1]) << 8) | (p(v[2]) << 16) | (p(v[3]) << 24)))
        }
        MathFunction::Unpack4x8unorm => {
            let u = arg.as_u32()?;
            Ok(Val::Vec4f([
                (u & 0xff) as f32 / 255.0,
                ((u >> 8) & 0xff) as f32 / 255.0,
                ((u >> 16) & 0xff) as f32 / 255.0,
                ((u >> 24) & 0xff) as f32 / 255.0,
            ]))
        }
        MathFunction::Pack4x8snorm => {
            let v = arg.as_vec4f()?;
            let p = |x: f32| ((x.clamp(-1.0, 1.0) * 127.0).round_ties_even() as i8) as u8 as u32;
            Ok(Val::U32(p(v[0]) | (p(v[1]) << 8) | (p(v[2]) << 16) | (p(v[3]) << 24)))
        }
        MathFunction::Unpack4x8snorm => {
            let u = arg.as_u32()?;
            let d = |b: u32| (((b & 0xff) as u8 as i8) as f32 / 127.0).max(-1.0);
            Ok(Val::Vec4f([d(u), d(u >> 8), d(u >> 16), d(u >> 24)]))
        }
        MathFunction::Pack2x16unorm => {
            let v = arg.as_vec2f()?;
            let p = |x: f32| (x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u32;
            Ok(Val::U32(p(v[0]) | (p(v[1]) << 16)))
        }
        MathFunction::Unpack2x16unorm => {
            let u = arg.as_u32()?;
            Ok(Val::Vec2f([
                (u & 0xffff) as f32 / 65535.0,
                ((u >> 16) & 0xffff) as f32 / 65535.0,
            ]))
        }
        MathFunction::Pack2x16snorm => {
            let v = arg.as_vec2f()?;
            let p = |x: f32| ((x.clamp(-1.0, 1.0) * 32767.0).round_ties_even() as i16) as u16 as u32;
            Ok(Val::U32(p(v[0]) | (p(v[1]) << 16)))
        }
        MathFunction::Unpack2x16snorm => {
            let u = arg.as_u32()?;
            let d = |w: u32| (((w & 0xffff) as u16 as i16) as f32 / 32767.0).max(-1.0);
            Ok(Val::Vec2f([d(u), d(u >> 16)]))
        }
        MathFunction::QuantizeToF16 => apply_unary_f32(arg, |x| x),
        other => Err(format!("unsupported math function {other:?} in bake shader")),
    }
}

fn map_int_bits(val: &Val, f: impl Fn(u32) -> u32) -> crate::Result<Val> {
    Ok(match val {
        Val::U32(x) => Val::U32(f(*x)),
        Val::Vec2u(v) => Val::Vec2u([f(v[0]), f(v[1])]),
        Val::Vec3u(v) => Val::Vec3u([f(v[0]), f(v[1]), f(v[2])]),
        Val::Vec4u(v) => Val::Vec4u([f(v[0]), f(v[1]), f(v[2]), f(v[3])]),
        Val::I32(x) => Val::I32(f(*x as u32) as i32),
        Val::Vec2i(v) => Val::Vec2i([f(v[0] as u32) as i32, f(v[1] as u32) as i32]),
        Val::Vec3i(v) => Val::Vec3i([
            f(v[0] as u32) as i32,
            f(v[1] as u32) as i32,
            f(v[2] as u32) as i32,
        ]),
        Val::Vec4i(v) => Val::Vec4i([
            f(v[0] as u32) as i32,
            f(v[1] as u32) as i32,
            f(v[2] as u32) as i32,
            f(v[3] as u32) as i32,
        ]),
        other => return Err(format!("bit math op unsupported on {other:?}")),
    })
}

fn map_signed_bits(val: &Val, f: impl Fn(i32) -> i32) -> crate::Result<Val> {
    Ok(match val {
        Val::I32(x) => Val::I32(f(*x)),
        Val::Vec2i(v) => Val::Vec2i([f(v[0]), f(v[1])]),
        Val::Vec3i(v) => Val::Vec3i([f(v[0]), f(v[1]), f(v[2])]),
        Val::Vec4i(v) => Val::Vec4i([f(v[0]), f(v[1]), f(v[2]), f(v[3])]),
        other => return Err(format!("signed bit math op unsupported on {other:?}")),
    })
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materials::presets::{starter_functions, starter_materials};
    use crate::materials::{MaterialAsset, MaterialInstance};

    fn starter_project() -> crate::Project {
        let mut project = crate::fixtures::example();
        project.material_functions = starter_functions();
        project.materials = starter_materials();
        project
    }

    fn make_checker_surface(edge: u32) -> BakeInputSurface {
        let mut color = vec![0u8; (edge * edge * 4) as usize];
        let mut response = vec![0u8; (edge * edge * 4) as usize];
        for y in 0..edge {
            for x in 0..edge {
                let i = ((y * edge + x) * 4) as usize;
                let dark = ((x / 4) + (y / 4)) % 2 == 0;
                if dark {
                    color[i..i + 4].copy_from_slice(&[60, 80, 120, 255]);
                    response[i..i + 4].copy_from_slice(&[110, 145, 200, 0]);
                } else {
                    color[i..i + 4].copy_from_slice(&[220, 200, 170, 255]);
                    response[i..i + 4].copy_from_slice(&[146, 110, 120, 40]);
                }
            }
        }
        BakeInputSurface {
            width: edge,
            height: edge,
            color,
            response,
        }
    }

    fn assert_valid_baked_lengths(baked: &BakedSurface, edge: u32) {
        let px = (edge * edge) as usize;
        assert_eq!(baked.edge, edge);
        assert_eq!(baked.color.len(), px * 4);
        assert_eq!(baked.normal.len(), px * 4);
        assert_eq!(baked.roughness.len(), px * 4);
        assert_eq!(baked.metallic.len(), px * 4);
        assert_eq!(baked.alpha.len(), px * 4);
        assert_eq!(baked.ao.len(), px * 4);
        assert_eq!(baked.emission_linear.len(), px * 3);
        assert!(baked.emission_linear.iter().all(|v| v.is_finite() && *v >= 0.0));
        // Normal B/A are 255; roughness/metallic/ao A are 255.
        for i in 0..px {
            assert_eq!(baked.normal[i * 4 + 2], 255);
            assert_eq!(baked.normal[i * 4 + 3], 255);
            assert_eq!(baked.roughness[i * 4 + 3], 255);
            assert_eq!(baked.metallic[i * 4 + 3], 255);
            assert_eq!(baked.ao[i * 4 + 3], 255);
        }
    }

    #[test]
    fn bake_all_six_starter_presets_and_verify_channels() {
        let mut project = starter_project();

        // Bind a synthetic checkerboard surface to `triplanar_weathered` via a surface param.
        let mut surfaces = BTreeMap::new();
        surfaces.insert("checker_albedo".to_string(), make_checker_surface(32));
        if let Some(tri) = project.materials.get_mut("triplanar_weathered")
            && let Some(spec) = tri.params.get_mut("albedo_surface")
        {
            spec.default = ParamValue::Text("checker_albedo".to_string());
        }

        let opts = BakeOptions {
            edge: 32,
            time: 1.25,
            wetness: 0.75,
            tile_scale: 1.0,
        };

        // 1. procedural_brick at 32x32 + mortar check at 128x128 (or wider mortar at 32x32)
        let brick = bake_material(&project, "procedural_brick", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&brick, 32);
        assert!(!brick.has_emission);
        assert!(!brick.has_alpha);
        // Verify brick albedo variation, roughness variation, and non-flat bump normals (dpdx/dpdy!).
        let mut min_r = 255u8;
        let mut max_r = 0u8;
        let mut min_rough = 255u8;
        let mut max_rough = 0u8;
        let mut non_flat_normals = 0usize;
        for i in 0..(32 * 32) {
            min_r = min_r.min(brick.color[i * 4]);
            max_r = max_r.max(brick.color[i * 4]);
            min_rough = min_rough.min(brick.roughness[i * 4]);
            max_rough = max_rough.max(brick.roughness[i * 4]);
            let nx = brick.normal[i * 4];
            let ny = brick.normal[i * 4 + 1];
            if nx.abs_diff(128) >= 2 || ny.abs_diff(128) >= 2 {
                non_flat_normals += 1;
            }
        }
        assert!(
            max_r - min_r >= 20,
            "procedural_brick should vary albedo across bricks (min_r={min_r}, max_r={max_r})"
        );
        assert!(
            max_rough - min_rough >= 10,
            "procedural_brick should vary roughness (min={min_rough}, max={max_rough})"
        );
        assert!(
            non_flat_normals > 200,
            "procedural_brick should have non-flat tangent normals from oe_bump_height (got {non_flat_normals})"
        );

        // Verify mortar vs brick pixels explicitly (at 128x128 default 0.07 mortar joints are directly sampled).
        let brick_hi = bake_material(
            &project,
            "procedural_brick",
            &surfaces,
            &BakeOptions { edge: 128, ..opts },
        )
        .unwrap();
        assert_valid_baked_lengths(&brick_hi, 128);
        let mut mortar_pixels = 0usize;
        let mut clay_pixels = 0usize;
        let mut mortar_bump_pixels = 0usize;
        for i in 0..(128 * 128) {
            let r = brick_hi.color[i * 4];
            let b = brick_hi.color[i * 4 + 2];
            let rough = brick_hi.roughness[i * 4];
            let ao = brick_hi.ao[i * 4];
            // Mortar joints have greyish albedo (r ~ b), elevated roughness (~0.88-0.92), and recessed ao (~0.68-0.75).
            if rough >= 215 && ao <= 200 && r.abs_diff(b) < 35 {
                mortar_pixels += 1;
            }
            // Clay brick is reddish (r > b + 40), lower roughness, higher ao.
            if r > b.saturating_add(40) && ao >= 220 {
                clay_pixels += 1;
            }
            if brick_hi.normal[i * 4].abs_diff(128) >= 15
                || brick_hi.normal[i * 4 + 1].abs_diff(128) >= 15
            {
                mortar_bump_pixels += 1;
            }
        }
        assert!(mortar_pixels > 1000, "expected mortar pixels, got {mortar_pixels}");
        assert!(clay_pixels > 4000, "expected clay brick pixels, got {clay_pixels}");
        assert!(
            mortar_bump_pixels > 200,
            "expected strong bump normals along mortar joints, got {mortar_bump_pixels}"
        );

        // 2. mossy_rock
        let moss = bake_material(&project, "mossy_rock", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&moss, 32);
        assert!(!moss.has_emission);
        assert!(!moss.has_alpha);
        assert!(moss.normal.as_chunks::<4>().0.iter().any(|n| n[0].abs_diff(128) >= 2 || n[1].abs_diff(128) >= 2));

        // 3. triplanar_weathered (with synthetic checkerboard input surface!)
        let tri = bake_material(&project, "triplanar_weathered", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&tri, 32);
        assert!(!tri.has_emission);
        assert!(!tri.has_alpha);
        // Verify binding the checkerboard input surface actually changed the baked output vs unbound!
        let tri_unbound =
            bake_material(&project, "triplanar_weathered", &BTreeMap::new(), &opts).unwrap();
        assert_ne!(
            tri.color, tri_unbound.color,
            "triplanar_weathered with input surface must differ from unbound fallback"
        );

        // 4. animated_puddles
        let puddles = bake_material(&project, "animated_puddles", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&puddles, 32);
        assert!(!puddles.has_emission);
        assert!(!puddles.has_alpha);
        let puddles_later = bake_material(
            &project,
            "animated_puddles",
            &surfaces,
            &BakeOptions { time: 2.1, ..opts },
        )
        .unwrap();
        assert_ne!(
            puddles.normal, puddles_later.normal,
            "animated_puddles ripple normals should vary over time"
        );

        // 5. hologram_energy: has_emission == true and partial alpha
        let holo = bake_material(&project, "hologram_energy", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&holo, 32);
        assert!(holo.has_emission, "hologram_energy must report has_emission == true");
        assert!(holo.has_alpha, "hologram_energy must report has_alpha == true");
        let max_em = holo.emission_linear.iter().copied().fold(0.0_f32, f32::max);
        assert!(max_em > 0.1, "expected strong emission from hologram_energy, got {max_em}");
        let partial_alpha = holo
            .alpha
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|a| a[0] > 0 && a[0] < 255)
            .count();
        assert_eq!(
            partial_alpha,
            32 * 32,
            "hologram_energy should produce partial translucency alpha"
        );

        // 6. foliage_cutout: has_alpha == true with both 0 and 255 alpha pixels
        let foliage = bake_material(&project, "foliage_cutout", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&foliage, 32);
        assert!(foliage.has_alpha, "foliage_cutout must report has_alpha == true");
        assert!(!foliage.has_emission);
        let zero_alpha = foliage.alpha.as_chunks::<4>().0.iter().filter(|a| a[0] == 0).count();
        let full_alpha = foliage.alpha.as_chunks::<4>().0.iter().filter(|a| a[0] == 255).count();
        assert!(zero_alpha > 100, "foliage_cutout must have 0-alpha cutout pixels (got {zero_alpha})");
        assert!(full_alpha > 100, "foliage_cutout must have 255-alpha blade pixels (got {full_alpha})");
    }

    #[test]
    fn material_instance_override_changes_baked_output() {
        let mut project = starter_project();
        let mut overrides = BTreeMap::new();
        overrides.insert("brick_color".to_string(), ParamValue::Text("#1c4e80".to_string()));
        overrides.insert("mortar_width".to_string(), ParamValue::Scalar(0.24));
        project.material_instances.insert(
            "blue_brick".to_string(),
            MaterialInstance {
                parent: "procedural_brick".to_string(),
                params: overrides,
                ..Default::default()
            },
        );

        let opts = BakeOptions {
            edge: 32,
            time: 0.0,
            wetness: 0.0,
            tile_scale: 1.0,
        };
        let parent = bake_material(&project, "procedural_brick", &BTreeMap::new(), &opts).unwrap();
        let child = bake_material(&project, "blue_brick", &BTreeMap::new(), &opts).unwrap();
        assert_ne!(parent.color, child.color);

        // Child should have significantly more blue than red on average, opposite of parent.
        let avg_rb = |b: &BakedSurface| -> (f32, f32) {
            let (mut r, mut bl) = (0u64, 0u64);
            for px in b.color.as_chunks::<4>().0 {
                r += u64::from(px[0]);
                bl += u64::from(px[2]);
            }
            let n = (b.edge * b.edge) as f32;
            (r as f32 / n, bl as f32 / n)
        };
        let (pr, pb) = avg_rb(&parent);
        let (cr, cb) = avg_rb(&child);
        assert!(pr > pb + 40.0, "parent red brick expected r > b ({pr} vs {pb})");
        assert!(cb > cr + 20.0, "child blue brick expected b > r ({cb} vs {cr})");
    }

    #[test]
    fn non_programmable_material_fast_path_bakes_cleanly() {
        let mut project = crate::fixtures::example();
        project.materials.insert(
            "plain_gold".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                color: Some("#d4af37".to_string()),
                roughness: Some(0.25),
                metallic: Some(1.0),
                emission: Some(0.5),
                ..Default::default()
            },
        );
        project.materials.insert(
            "textured_panel".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                base_surface: Some("panel_tex".to_string()),
                color: Some("#ffffff".to_string()),
                roughness: Some(0.8),
                metallic: Some(0.5),
                ..Default::default()
            },
        );

        let opts = BakeOptions {
            edge: 16,
            time: 0.0,
            wetness: 0.0,
            tile_scale: 1.0,
        };

        let gold = bake_material(&project, "plain_gold", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&gold, 16);
        assert!(gold.has_emission);
        assert!(!gold.has_alpha);
        // Gamma-2 roundtrip of #d4af37 -> [0xd4, 0xaf, 0x37] = [212, 175, 55]
        assert_eq!(&gold.color[0..4], &[212, 175, 55, 255]);
        assert_eq!(&gold.normal[0..4], &[128, 128, 255, 255]);
        assert_eq!(gold.roughness[0], f32_to_u8(0.25));
        assert_eq!(gold.metallic[0], 255);
        assert_eq!(gold.ao[0], 255);
        assert!(gold.emission_linear[0] > 0.3);

        let mut surfaces = BTreeMap::new();
        surfaces.insert("panel_tex".to_string(), make_checker_surface(16));
        let panel = bake_material(&project, "textured_panel", &surfaces, &opts).unwrap();
        assert_valid_baked_lengths(&panel, 16);
        assert!(!panel.has_emission);
        assert!(!panel.has_alpha);
        // Checkerboard input should produce varying color and normal in fast path.
        let distinct_r: BTreeSet<u8> = panel.color.as_chunks::<4>().0.iter().map(|c| c[0]).collect();
        assert!(distinct_r.len() >= 2);
    }

    #[test]
    fn bake_is_bit_for_bit_deterministic_across_invocations() {
        let project = starter_project();
        let opts = BakeOptions {
            edge: 32,
            time: 3.5,
            wetness: 0.6,
            tile_scale: 1.0,
        };
        let a = bake_material(&project, "procedural_brick", &BTreeMap::new(), &opts).unwrap();
        let b = bake_material(&project, "procedural_brick", &BTreeMap::new(), &opts).unwrap();
        assert_eq!(a.color, b.color);
        assert_eq!(a.normal, b.normal);
        assert_eq!(a.roughness, b.roughness);
        assert_eq!(a.metallic, b.metallic);
        assert_eq!(a.alpha, b.alpha);
        assert_eq!(a.ao, b.ao);
        let em_a: Vec<u32> = a.emission_linear.iter().map(|v| v.to_bits()).collect();
        let em_b: Vec<u32> = b.emission_linear.iter().map(|v| v.to_bits()).collect();
        assert_eq!(em_a, em_b);
        assert_eq!(a.has_emission, b.has_emission);
        assert_eq!(a.has_alpha, b.has_alpha);
    }

    #[test]
    fn divergent_control_flow_switch_loops_and_derivatives_work() {
        let mut project = crate::fixtures::example();
        project.materials.insert(
            "control_flow_stress".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                surface: Some(
                    r#"var o = oe_surface(p);
let cell = u32(floor(p.uv.x * 4.0));
var tint = vec3f(0.1);
switch cell {
    case 0u: { tint = vec3f(0.9, 0.1, 0.1); }
    case 1u, 2u: { tint = vec3f(0.1, 0.8, 0.2); }
    default: { tint = vec3f(0.1, 0.2, 0.9); }
}
var acc = 0.0;
let limit = select(2u, 5u, p.uv.y > 0.5);
for (var i = 0u; i < 6u; i += 1u) {
    if i == 1u { continue; }
    if i >= limit { break; }
    acc += 0.15;
}
let fw = fwidth(p.uv.x);
o.base = clamp(tint * (0.4 + acc), vec3f(0.0), vec3f(1.0));
o.roughness = clamp(0.2 + fw * 8.0, 0.04, 1.0);
return o;"#
                        .to_string(),
                ),
                ..Default::default()
            },
        );

        let opts = BakeOptions {
            edge: 16,
            time: 0.0,
            wetness: 0.0,
            tile_scale: 1.0,
        };
        let baked = bake_material(&project, "control_flow_stress", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&baked, 16);

        // Top-left (cell 0, y < 0.5 -> red tint, 1 iteration after skipping i==1)
        let tl = &baked.color[0..4];
        assert!(tl[0] > tl[1] + 50 && tl[0] > tl[2] + 50, "expected red TL, got {tl:?}");

        // Bottom-right (cell 3, y > 0.5 -> blue tint, 4 iterations after skipping i==1)
        let br_idx = (15 * 16 + 15) * 4;
        let br = &baked.color[br_idx..br_idx + 4];
        assert!(br[2] > br[0] + 50 && br[2] > br[1] + 50, "expected blue BR, got {br:?}");

        // fwidth(p.uv.x) at edge=16 is 1/16 = 0.0625 -> roughness = 0.2 + 0.5 = 0.7 -> ~179
        let expected_rough = f32_to_u8(0.2 + (1.0 / 16.0) * 8.0);
        assert_eq!(baked.roughness[0], expected_rough);
    }

    #[test]
    fn validation_rejects_bad_options_missing_material_and_bad_surfaces() {
        let project = starter_project();
        let valid_opts = BakeOptions {
            edge: 16,
            time: 0.0,
            wetness: 0.0,
            tile_scale: 1.0,
        };

        assert!(bake_material(&project, "missing", &BTreeMap::new(), &valid_opts).is_err());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { edge: 7, ..valid_opts }).is_err());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { edge: 15, ..valid_opts }).is_err());
        assert!(validate_options(&BakeOptions { edge: 16384, ..valid_opts }).is_ok());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { edge: 16386, ..valid_opts }).is_err());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { time: f32::NAN, ..valid_opts }).is_err());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { wetness: 1.5, ..valid_opts }).is_err());
        assert!(bake_material(&project, "procedural_brick", &BTreeMap::new(), &BakeOptions { tile_scale: 0.0, ..valid_opts }).is_err());

        // Malformed input surface buffer length.
        let mut proj2 = starter_project();
        if let Some(tri) = proj2.materials.get_mut("triplanar_weathered")
            && let Some(spec) = tri.params.get_mut("albedo_surface")
        {
            spec.default = ParamValue::Text("broken".to_string());
        }
        let mut bad_surfaces = BTreeMap::new();
        bad_surfaces.insert(
            "broken".to_string(),
            BakeInputSurface {
                width: 4,
                height: 4,
                color: vec![0; 10],
                response: vec![0; 64],
            },
        );
        assert!(bake_material(&proj2, "triplanar_weathered", &bad_surfaces, &valid_opts).is_err());
    }

    #[test]
    fn advanced_math_matrices_voronoi_and_decomposition_work() {
        let mut project = crate::fixtures::example();
        project.materials.insert(
            "math_kitchen_sink".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                surface: Some(
                    r#"var o = oe_surface(p);
let v2 = oe_voronoi2(p.uv * 4.0);
let v3 = oe_voronoi3(vec3f(p.uv * 3.0, 0.5));
let m = mat3x3f(
    vec3f(2.0, 0.0, 0.0),
    vec3f(0.0, 3.0, 0.0),
    vec3f(0.0, 0.0, 4.0),
);
let mt = transpose(m);
let det = determinant(mt); // 24.0
let mf = modf(p.uv.x * 3.5);
let fr = frexp(det);
let ld = ldexp(fr.fract, fr.exp); // 24.0
let ang = degrees(radians(45.0)); // 45.0
let rvec = reflect(vec3f(0.0, -1.0, 0.0), vec3f(0.0, 1.0, 0.0));
let cvec = cross(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0));
let ok = all(vec3<bool>(abs(ld - 24.0) < 1e-4, abs(ang - 45.0) < 1e-3, dot(rvec, cvec) < 0.1));
let bits = bitcast<f32>(bitcast<u32>(0.5));
o.base = clamp(vec3f(v2.x, v3.x, mf.fract) * select(0.0, 1.0, ok), vec3f(0.0), vec3f(1.0));
o.roughness = clamp(bits, 0.04, 1.0);
return o;"#
                        .to_string(),
                ),
                ..Default::default()
            },
        );
        let opts = BakeOptions {
            edge: 16,
            time: 0.0,
            wetness: 0.0,
            tile_scale: 1.0,
        };
        let baked = bake_material(&project, "math_kitchen_sink", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&baked, 16);
        assert_eq!(baked.roughness[0], f32_to_u8(0.5));
        // Must have non-zero voronoi color (meaning `ok == true`!).
        assert!(baked.color.as_chunks::<4>().0.iter().any(|c| c[0] > 30 && c[1] > 30));
    }

    #[test]
    fn bake_wpo_starter_presets_and_vertex_only_fast_path() {
        let mut project = starter_project();
        let opts = BakeOptions {
            edge: 32,
            time: 1.25,
            wetness: 0.2,
            tile_scale: 1.0,
        };

        // 7. wind_flag: non-flat cloth weave + border stripes + perturbed bump normals
        let flag = bake_material(&project, "wind_flag", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&flag, 32);
        assert!(!flag.has_emission);
        assert!(!flag.has_alpha);
        let flag_distinct_r: BTreeSet<u8> = flag.color.as_chunks::<4>().0.iter().map(|c| c[0]).collect();
        assert!(flag_distinct_r.len() > 8, "wind_flag should produce non-flat cloth albedo");

        // 8. magma_wave: glowing molten fissures (`has_emission == true`)
        let magma = bake_material(&project, "magma_wave", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&magma, 32);
        assert!(magma.has_emission, "magma_wave must emit molten glow");
        assert!(!magma.has_alpha);
        let max_em = magma.emission_linear.iter().copied().fold(0.0_f32, f32::max);
        assert!(max_em > 0.2, "magma_wave expected strong emission, got {max_em}");

        // 9. breathing_membrane: translucent (`has_alpha == true`) and fleshy cellular variation
        let membrane = bake_material(&project, "breathing_membrane", &BTreeMap::new(), &opts).unwrap();
        assert_valid_baked_lengths(&membrane, 32);
        assert!(membrane.has_alpha, "breathing_membrane must report has_alpha == true");
        let partial = membrane
            .alpha
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|a| a[0] > 0 && a[0] < 255)
            .count();
        assert_eq!(partial, 32 * 32, "breathing_membrane should bake partial translucency");

        // Vertex-only WPO material must take the fast PBR bake path identically to non-programmable PBR!
        project.materials.insert(
            "plain_brass".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                color: Some("#d4af37".to_string()),
                roughness: Some(0.3),
                metallic: Some(0.95),
                ..Default::default()
            },
        );
        project.materials.insert(
            "wobble_brass".to_string(),
            MaterialAsset {
                blend: BlendMode::Opaque,
                color: Some("#d4af37".to_string()),
                roughness: Some(0.3),
                metallic: Some(0.95),
                max_displacement_m: Some(0.4),
                vertex: Some("var o = oe_vertex(v); o.offset = v.normal * (0.1 * sin(v.seconds)); return o;".to_string()),
                ..Default::default()
            },
        );
        assert!(project.materials["wobble_brass"].is_programmable());
        assert!(!project.materials["wobble_brass"].has_fragment());
        let plain_b = bake_material(&project, "plain_brass", &BTreeMap::new(), &opts).unwrap();
        let wpo_b = bake_material(&project, "wobble_brass", &BTreeMap::new(), &opts).unwrap();
        assert_eq!(wpo_b.color, plain_b.color);
        assert_eq!(wpo_b.normal, plain_b.normal);
        assert_eq!(wpo_b.roughness, plain_b.roughness);
        assert_eq!(wpo_b.metallic, plain_b.metallic);
        assert_eq!(wpo_b.alpha, plain_b.alpha);
        assert_eq!(wpo_b.ao, plain_b.ao);
    }
}
