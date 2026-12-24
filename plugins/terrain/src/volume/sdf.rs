//! Deterministic 3D volumetric terrain SDF evaluator for caves, arches,
//! cliff overhangs, CSG booleans, and 3D rock noise.
//!
//! # Sign Convention (strict)
//! - `sdf < 0.0` — solid rock / ground interior
//! - `sdf > 0.0` — open air / carved cavity
//! - `sdf == 0.0` — terrain surface, with outward gradient `normalize(grad(sdf))`
//!   pointing from solid into air (`+Y` on ground and cave floors, `-Y` on cave
//!   ceilings, arch undersides, and overhanging cliff ledges).
//!
//! Modifiers are compiled once via [`CompiledVolumeModifiers::compile`] to
//! pre-resolve material indices, rotations, local frames, and tight 3D AABBs so
//! [`CompiledVolumeModifiers::evaluate`] skips distant modifiers in O(1) while
//! remaining bit-for-bit identical to unculled evaluation everywhere in 3D space.

use crate::field::{TerrainField, fbm_3d, region_mask};
use crate::schema::{
    ArchModifier, BooleanModifier, BooleanOp, BooleanShape, CaveModifier, Noise3dModifier,
    OverhangModifier, TerrainModifier, TerrainSpec,
};
use glam::{EulerRot, Mat3, Quat, Vec2, Vec3};

const CAVE_INFLUENCE_BAND: f32 = 0.8;
const ARCH_INFLUENCE_BAND: f32 = 1.0;
const OVERHANG_INFLUENCE_BAND: f32 = 1.0;
const BOOLEAN_INFLUENCE_BAND: f32 = 0.8;

/// Result of evaluating the 3D volumetric terrain field at a world point.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VolumeSample {
    pub sdf: f32,
    pub cave_interior: f32,
    pub overhang_mask: f32,
    pub material_override: Option<(usize, f32)>,
}

/// Vertical zero-crossing along a `(x, z)` column detected by [`raycast_column`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnHit {
    pub y: f32,
    pub normal: Vec3,
    pub cave_interior: f32,
    pub overhang_mask: f32,
    pub material_override: Option<(usize, f32)>,
}

/// Polynomial smooth minimum (`a.min(b)` when `k <= 1e-5` or `|a - b| >= k`).
#[inline]
pub fn smin(a: f32, b: f32, k: f32) -> f32 {
    if k <= 1e-5 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Polynomial smooth maximum (`-smin(-a, -b, k)`).
#[inline]
pub fn smax(a: f32, b: f32, k: f32) -> f32 {
    -smin(-a, -b, k)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Aabb3 {
    min: Vec3,
    max: Vec3,
}

impl Aabb3 {
    #[inline]
    fn empty() -> Self {
        Self {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
        }
    }

    #[inline]
    fn from_min_max(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    #[inline]
    fn expand_point(&mut self, p: Vec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }

    #[inline]
    fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    #[inline]
    fn expand(self, margin: f32) -> Self {
        let m = Vec3::splat(margin.max(0.0));
        Self {
            min: self.min - m,
            max: self.max + m,
        }
    }

    #[inline]
    fn distance_to_point(self, p: Vec3) -> f32 {
        let d = (self.min - p).max(Vec3::ZERO).max(p - self.max);
        d.length()
    }

    #[inline]
    fn contains_with_margin(self, p: Vec3, margin: f32) -> bool {
        let m = margin.max(0.0);
        p.x >= self.min.x - m
            && p.x <= self.max.x + m
            && p.y >= self.min.y - m
            && p.y <= self.max.y + m
            && p.z >= self.min.z - m
            && p.z <= self.max.z + m
    }

    #[inline]
    fn overlaps_xz(self, min_xz: [f32; 2], max_xz: [f32; 2], pad: f32) -> bool {
        let m = pad.max(0.0);
        self.max.x + m >= min_xz[0]
            && self.min.x - m <= max_xz[0]
            && self.max.z + m >= min_xz[1]
            && self.min.z - m <= max_xz[1]
    }
}

#[derive(Clone, Debug)]
struct CompiledCave {
    mod_idx: usize,
    core_aabb: Aabb3,
    active_aabb: Aabb3,
    max_sub_k: f32,
    roughness_amp: f32,
    wall_mat: Option<usize>,
    floor_mat: Option<usize>,
    seed: u32,
}

#[derive(Clone, Debug)]
struct CompiledArch {
    mod_idx: usize,
    core_aabb: Aabb3,
    active_aabb: Aabb3,
    start: Vec3,
    delta: Vec3,
    rise: f32,
    rx: f32,
    ry: f32,
    r_cap: f32,
    lip_scale: f32,
    union_k: f32,
    roughness_amp: f32,
    side: Vec3,
    material: Option<usize>,
    seed: u32,
}

#[derive(Clone, Debug)]
struct CompiledOverhang {
    mod_idx: usize,
    combined_aabb: Aabb3,
    active_aabb: Aabb3,
    dir: Vec2,
    lip_min_y: f32,
    lip_out: f32,
    lip_back: f32,
    cut_out: f32,
    lip_k: f32,
    cut_k: f32,
    roughness_amp: f32,
    material: Option<usize>,
    seed: u32,
}

#[derive(Clone, Debug)]
struct CompiledBoolean {
    mod_idx: usize,
    world_aabb: Aabb3,
    active_aabb: Aabb3,
    center: Vec3,
    inv_rot: Quat,
    half: Vec3,
    lip_scale: f32,
    eff_k: f32,
    is_sub: bool,
    material: Option<usize>,
}

#[derive(Clone, Debug)]
struct CompiledNoise3d {
    mod_idx: usize,
    region_idx: Option<usize>,
    region_xz_aabb: Option<([f32; 2], [f32; 2])>,
    amplitude: f32,
    seed: u32,
}

#[derive(Clone, Debug)]
enum CompiledVolumeOp {
    Cave(CompiledCave),
    Arch(CompiledArch),
    Overhang(CompiledOverhang),
    Boolean(CompiledBoolean),
    Noise3d(CompiledNoise3d),
}

/// Pre-compiled stack of volumetric 3D terrain modifiers with resolved material
/// indices, local transforms, and tight 3D AABBs for O(1) spatial culling.
#[derive(Clone, Debug, Default)]
pub struct CompiledVolumeModifiers {
    ops: Vec<CompiledVolumeOp>,
}

impl CompiledVolumeModifiers {
    /// Compile all volumetric 3D modifiers from `spec` in exact stack order.
    pub fn compile(spec: &TerrainSpec) -> Self {
        let mut ops = Vec::new();
        for (mod_idx, modifier) in spec.modifiers.iter().enumerate() {
            match modifier {
                TerrainModifier::Cave(cave) => {
                    if let Some(compiled) = compile_cave(spec, mod_idx, cave) {
                        ops.push(CompiledVolumeOp::Cave(compiled));
                    }
                }
                TerrainModifier::Arch(arch) => {
                    if let Some(compiled) = compile_arch(spec, mod_idx, arch) {
                        ops.push(CompiledVolumeOp::Arch(compiled));
                    }
                }
                TerrainModifier::Overhang(ov) => {
                    if let Some(compiled) = compile_overhang(spec, mod_idx, ov) {
                        ops.push(CompiledVolumeOp::Overhang(compiled));
                    }
                }
                TerrainModifier::Boolean(b) => {
                    if let Some(compiled) = compile_boolean(spec, mod_idx, b) {
                        ops.push(CompiledVolumeOp::Boolean(compiled));
                    }
                }
                TerrainModifier::Noise3d(n) => {
                    if let Some(compiled) = compile_noise3d(spec, mod_idx, n) {
                        ops.push(CompiledVolumeOp::Noise3d(compiled));
                    }
                }
                _ => {}
            }
        }
        Self { ops }
    }

    /// Returns `true` if no active 3D volumetric modifiers were compiled.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }

    /// Number of compiled 3D volumetric modifiers.
    #[inline]
    pub fn len(&self) -> usize {
        self.ops.len()
    }

    /// Evaluate the full 3D volumetric terrain SDF and auxiliary masks at world point `p`.
    pub fn evaluate(&self, spec: &TerrainSpec, field: &TerrainField, p: Vec3) -> VolumeSample {
        self.evaluate_internal(spec, field, p, true)
    }

    /// Compute the unit outward surface normal at world point `p` via isotropic
    /// 4-sample tetrahedral finite differences (`normalize(grad(sdf))`).
    pub fn normal(&self, spec: &TerrainSpec, field: &TerrainField, p: Vec3, eps: f32) -> Vec3 {
        let e = eps.max(1e-4);
        let k0 = Vec3::new(1.0, -1.0, -1.0);
        let k1 = Vec3::new(-1.0, -1.0, 1.0);
        let k2 = Vec3::new(-1.0, 1.0, -1.0);
        let k3 = Vec3::new(1.0, 1.0, 1.0);
        let g = k0 * self.evaluate(spec, field, p + k0 * e).sdf
            + k1 * self.evaluate(spec, field, p + k1 * e).sdf
            + k2 * self.evaluate(spec, field, p + k2 * e).sdf
            + k3 * self.evaluate(spec, field, p + k3 * e).sdf;
        g.normalize_or(Vec3::Y)
    }

    /// Compute tight vertical `[min_y, max_y]` bounds covering both the base
    /// heightfield and all overlapping 3D volumetric modifiers over `[min_xz, max_xz]`.
    pub fn partition_y_range(
        &self,
        field: &TerrainField,
        min_xz: [f32; 2],
        max_xz: [f32; 2],
        pad: f32,
    ) -> (f32, f32) {
        let pad = pad.max(0.0);
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        if !field.is_empty() {
            let max_col = (field.cols - 1) as f32;
            let max_row = (field.rows - 1) as f32;
            let ix0 = (((min_xz[0] - field.bounds.min[0]) / field.step_x)
                .floor()
                .clamp(0.0, max_col)) as usize;
            let ix1 = (((max_xz[0] - field.bounds.min[0]) / field.step_x)
                .ceil()
                .clamp(0.0, max_col)) as usize;
            let iz0 = (((min_xz[1] - field.bounds.min[1]) / field.step_z)
                .floor()
                .clamp(0.0, max_row)) as usize;
            let iz1 = (((max_xz[1] - field.bounds.min[1]) / field.step_z)
                .ceil()
                .clamp(0.0, max_row)) as usize;

            for iz in iz0..=iz1 {
                let row = iz * field.cols;
                for ix in ix0..=ix1 {
                    let h = field.heights[row + ix];
                    min_y = min_y.min(h);
                    max_y = max_y.max(h);
                }
            }
        }

        if !min_y.is_finite() || !max_y.is_finite() {
            min_y = field.bounds.min_y;
            max_y = field.bounds.max_y;
        }

        let mut noise_pad = 0.0f32;
        for op in &self.ops {
            match op {
                CompiledVolumeOp::Cave(c) => {
                    if c.active_aabb.overlaps_xz(min_xz, max_xz, pad) {
                        min_y = min_y.min(c.active_aabb.min.y);
                        max_y = max_y.max(c.active_aabb.max.y);
                    }
                }
                CompiledVolumeOp::Arch(a) => {
                    if a.active_aabb.overlaps_xz(min_xz, max_xz, pad) {
                        min_y = min_y.min(a.active_aabb.min.y);
                        max_y = max_y.max(a.active_aabb.max.y);
                    }
                }
                CompiledVolumeOp::Overhang(o) => {
                    if o.active_aabb.overlaps_xz(min_xz, max_xz, pad) {
                        min_y = min_y.min(o.active_aabb.min.y);
                        max_y = max_y.max(o.active_aabb.max.y);
                    }
                }
                CompiledVolumeOp::Boolean(b) => {
                    if b.active_aabb.overlaps_xz(min_xz, max_xz, pad) {
                        min_y = min_y.min(b.active_aabb.min.y);
                        max_y = max_y.max(b.active_aabb.max.y);
                    }
                }
                CompiledVolumeOp::Noise3d(n) => {
                    let overlaps = match n.region_xz_aabb {
                        Some((lo, hi)) => {
                            hi[0] + pad >= min_xz[0]
                                && lo[0] - pad <= max_xz[0]
                                && hi[1] + pad >= min_xz[1]
                                && lo[1] - pad <= max_xz[1]
                        }
                        None => true,
                    };
                    if overlaps {
                        noise_pad += n.amplitude.abs();
                    }
                }
            }
        }

        let total_pad = pad + noise_pad;
        let lo = (min_y - total_pad).max(field.bounds.min_y - pad);
        let hi = (max_y + total_pad).min(field.bounds.max_y + pad);
        if hi > lo { (lo, hi) } else { (lo, lo + 1.0) }
    }

    /// Returns `true` if any compiled 3D modifier overlaps `(x, z)` within `pad` metres.
    pub fn affects_xz(&self, x: f32, z: f32, pad: f32) -> bool {
        let lo = [x, z];
        let hi = [x, z];
        let p = pad.max(0.0);
        for op in &self.ops {
            let overlaps = match op {
                CompiledVolumeOp::Cave(c) => c.active_aabb.overlaps_xz(lo, hi, p),
                CompiledVolumeOp::Arch(a) => a.active_aabb.overlaps_xz(lo, hi, p),
                CompiledVolumeOp::Overhang(o) => o.active_aabb.overlaps_xz(lo, hi, p),
                CompiledVolumeOp::Boolean(b) => b.active_aabb.overlaps_xz(lo, hi, p),
                CompiledVolumeOp::Noise3d(n) => match n.region_xz_aabb {
                    Some((rlo, rhi)) => {
                        x >= rlo[0] - p && x <= rhi[0] + p && z >= rlo[1] - p && z <= rhi[1] + p
                    }
                    None => true,
                },
            };
            if overlaps {
                return true;
            }
        }
        false
    }

    /// Returns `true` if any compiled 3D modifier's active bounds (expanded by `margin`)
    /// contain world point `p`.
    pub fn is_3d_active_at(&self, p: Vec3, margin: f32) -> bool {
        let m = margin.max(0.0);
        for op in &self.ops {
            let active = match op {
                CompiledVolumeOp::Cave(c) => c.active_aabb.contains_with_margin(p, m),
                CompiledVolumeOp::Arch(a) => a.active_aabb.contains_with_margin(p, m),
                CompiledVolumeOp::Overhang(o) => o.active_aabb.contains_with_margin(p, m),
                CompiledVolumeOp::Boolean(b) => b.active_aabb.contains_with_margin(p, m),
                CompiledVolumeOp::Noise3d(n) => match n.region_xz_aabb {
                    Some((lo, hi)) => {
                        p.x >= lo[0] - m
                            && p.x <= hi[0] + m
                            && p.z >= lo[1] - m
                            && p.z <= hi[1] + m
                    }
                    None => true,
                },
            };
            if active {
                return true;
            }
        }
        false
    }

    fn evaluate_internal(
        &self,
        spec: &TerrainSpec,
        field: &TerrainField,
        p: Vec3,
        use_culling: bool,
    ) -> VolumeSample {
        let base_h = field.sample_height(p.x, p.z);
        let mut sample = VolumeSample {
            sdf: p.y - base_h,
            cave_interior: 0.0,
            overhang_mask: 0.0,
            material_override: None,
        };

        if self.ops.is_empty() {
            return sample;
        }

        let mut cached_slope_deg: Option<f32> = None;

        for op in &self.ops {
            match op {
                CompiledVolumeOp::Cave(c) => {
                    if use_culling {
                        let d_lb = c.core_aabb.distance_to_point(p) - c.roughness_amp;
                        if d_lb >= (c.max_sub_k - sample.sdf).max(CAVE_INFLUENCE_BAND) {
                            continue;
                        }
                    }
                    if let Some(TerrainModifier::Cave(cave)) = spec.modifiers.get(c.mod_idx) {
                        eval_cave(c, cave, p, &mut sample);
                    }
                }
                CompiledVolumeOp::Arch(a) => {
                    if use_culling {
                        let d_lb =
                            a.lip_scale * a.core_aabb.distance_to_point(p) - a.roughness_amp;
                        if d_lb >= (sample.sdf + a.union_k).max(ARCH_INFLUENCE_BAND) {
                            continue;
                        }
                    }
                    if let Some(TerrainModifier::Arch(arch)) = spec.modifiers.get(a.mod_idx) {
                        eval_arch(a, arch, p, &mut sample);
                    }
                }
                CompiledVolumeOp::Overhang(o) => {
                    if use_culling {
                        let d_lb = o.combined_aabb.distance_to_point(p) - o.roughness_amp;
                        let threshold = (sample.sdf + o.lip_k)
                            .max(o.cut_k - sample.sdf)
                            .max(OVERHANG_INFLUENCE_BAND);
                        if d_lb >= threshold {
                            continue;
                        }
                    }
                    if let Some(TerrainModifier::Overhang(ov)) = spec.modifiers.get(o.mod_idx) {
                        eval_overhang(o, ov, p, &mut sample);
                    }
                }
                CompiledVolumeOp::Boolean(b) => {
                    if use_culling {
                        let d_lb = b.lip_scale * b.world_aabb.distance_to_point(p);
                        let threshold = if b.is_sub {
                            (b.eff_k - sample.sdf).max(BOOLEAN_INFLUENCE_BAND)
                        } else {
                            (sample.sdf + b.eff_k).max(BOOLEAN_INFLUENCE_BAND)
                        };
                        if d_lb >= threshold {
                            continue;
                        }
                    }
                    if let Some(TerrainModifier::Boolean(bm)) = spec.modifiers.get(b.mod_idx) {
                        eval_boolean(b, bm, p, base_h, &mut sample);
                    }
                }
                CompiledVolumeOp::Noise3d(n) => {
                    if use_culling
                        && let Some((lo, hi)) = n.region_xz_aabb
                        && (p.x < lo[0] || p.x > hi[0] || p.z < lo[1] || p.z > hi[1])
                    {
                        continue;
                    }
                    if let Some(TerrainModifier::Noise3d(nm)) = spec.modifiers.get(n.mod_idx) {
                        eval_noise3d(n, nm, spec, field, p, &mut cached_slope_deg, &mut sample);
                    }
                }
            }
        }

        sample
    }
}

/// Convenience free function delegating to [`CompiledVolumeModifiers::evaluate`].
#[inline]
pub fn evaluate_volume(
    compiled: &CompiledVolumeModifiers,
    spec: &TerrainSpec,
    field: &TerrainField,
    p: Vec3,
) -> VolumeSample {
    compiled.evaluate(spec, field, p)
}

/// March vertically from `y_min` to `y_max` along column `(x, z)` in increments of
/// `step`, returning every air-to-solid and solid-to-air transition in ascending `y`
/// order with bisection-refined elevations and outward surface normals.
#[allow(clippy::too_many_arguments)]
pub fn raycast_column(
    compiled: &CompiledVolumeModifiers,
    spec: &TerrainSpec,
    field: &TerrainField,
    x: f32,
    z: f32,
    y_min: f32,
    y_max: f32,
    step: f32,
) -> Vec<ColumnHit> {
    if !x.is_finite()
        || !z.is_finite()
        || !y_min.is_finite()
        || !y_max.is_finite()
        || !step.is_finite()
        || y_max <= y_min
        || step <= 1e-4
    {
        return Vec::new();
    }

    let steps = ((y_max - y_min) / step).ceil().max(1.0) as usize;
    let normal_eps = (step * 0.25).clamp(0.02, 0.15);
    let mut hits = Vec::new();

    let mut y0 = y_min;
    let mut s0 = compiled.evaluate(spec, field, Vec3::new(x, y0, z)).sdf;

    for i in 1..=steps {
        let y1 = if i == steps {
            y_max
        } else {
            (y_min + i as f32 * step).min(y_max)
        };
        let s1 = compiled.evaluate(spec, field, Vec3::new(x, y1, z)).sdf;

        if (s0 <= 0.0) != (s1 <= 0.0) {
            let mut a = y0;
            let mut sa = s0;
            let mut b = y1;
            let mut sb = s1;
            for _ in 0..8 {
                let mid = 0.5 * (a + b);
                let sm = compiled.evaluate(spec, field, Vec3::new(x, mid, z)).sdf;
                if (sa <= 0.0) != (sm <= 0.0) {
                    b = mid;
                    sb = sm;
                } else {
                    a = mid;
                    sa = sm;
                }
            }
            let denom = sa - sb;
            let t = if denom.abs() > 1e-8 {
                (sa / denom).clamp(0.0, 1.0)
            } else {
                0.5
            };
            let y_hit = a + (b - a) * t;
            let p_hit = Vec3::new(x, y_hit, z);
            let sample = compiled.evaluate(spec, field, p_hit);
            let normal = compiled.normal(spec, field, p_hit, normal_eps);
            hits.push(ColumnHit {
                y: y_hit,
                normal,
                cave_interior: sample.cave_interior,
                overhang_mask: sample.overhang_mask,
                material_override: sample.material_override,
            });
        }

        y0 = y1;
        s0 = s1;
    }

    hits
}

// ---------------------------------------------------------------------------
// Compilation helpers
// ---------------------------------------------------------------------------

fn compile_cave(spec: &TerrainSpec, mod_idx: usize, cave: &CaveModifier) -> Option<CompiledCave> {
    if cave.points.len() < 2 || !cave.radius.is_finite() || cave.radius <= 0.0 {
        return None;
    }
    let mut core_aabb = Aabb3::empty();
    let mut max_r = 0.0f32;
    for (i, pt) in cave.points.iter().enumerate() {
        let p = Vec3::from_array(*pt);
        let r = cave.radii.get(i).copied().unwrap_or(cave.radius).max(0.05);
        max_r = max_r.max(r);
        let rv = Vec3::splat(r);
        core_aabb.expand_point(p - rv);
        core_aabb.expand_point(p + rv);
    }
    let max_sub_k = 0.35 * max_r.min(2.0);
    let roughness_amp = cave.roughness_amplitude.max(0.0);
    let active_aabb = core_aabb.expand(roughness_amp + max_sub_k.max(CAVE_INFLUENCE_BAND));
    let wall_mat = cave
        .wall_material
        .as_deref()
        .and_then(|id| spec.material_index(id));
    let floor_mat = cave
        .floor_material
        .as_deref()
        .and_then(|id| spec.material_index(id));
    let seed = modifier_seed(spec.seed, &cave.id, mod_idx);

    Some(CompiledCave {
        mod_idx,
        core_aabb,
        active_aabb,
        max_sub_k,
        roughness_amp,
        wall_mat,
        floor_mat,
        seed,
    })
}

fn compile_arch(spec: &TerrainSpec, mod_idx: usize, arch: &ArchModifier) -> Option<CompiledArch> {
    if arch.thickness <= 0.0 || arch.width <= 0.0 || !arch.rise.is_finite() {
        return None;
    }
    let start = Vec3::from_array(arch.start);
    let end = Vec3::from_array(arch.end);
    let delta = end - start;
    let rise = arch.rise;
    let rx = 0.5 * arch.width;
    let ry = 0.5 * arch.thickness;
    let r_cap = rx.min(ry);
    let r_max = rx.max(ry);
    let lip_scale = (r_cap / r_max).clamp(1e-4, 1.0);

    let mut curve_aabb = Aabb3::empty();
    curve_aabb.expand_point(start);
    curve_aabb.expand_point(end);
    if rise.abs() > 1e-6 {
        let t_peak = (0.5 + delta.y / (8.0 * rise)).clamp(0.0, 1.0);
        let peak = start + delta * t_peak + Vec3::Y * (4.0 * t_peak * (1.0 - t_peak) * rise);
        curve_aabb.expand_point(peak);
    }

    let core_aabb = curve_aabb.expand(r_max);
    let union_k = 0.5 * arch.thickness.min(2.5);
    let roughness_amp = arch.roughness_amplitude.max(0.0);
    let active_aabb = core_aabb.expand(roughness_amp + union_k.max(ARCH_INFLUENCE_BAND));

    let horiz = Vec3::new(delta.x, 0.0, delta.z).normalize_or(Vec3::X);
    let side = Vec3::Y.cross(horiz).normalize_or(Vec3::Z);
    let material = arch
        .material
        .as_deref()
        .and_then(|id| spec.material_index(id));
    let seed = modifier_seed(spec.seed, &arch.id, mod_idx);

    Some(CompiledArch {
        mod_idx,
        core_aabb,
        active_aabb,
        start,
        delta,
        rise,
        rx,
        ry,
        r_cap,
        lip_scale,
        union_k,
        roughness_amp,
        side,
        material,
        seed,
    })
}

fn compile_overhang(
    spec: &TerrainSpec,
    mod_idx: usize,
    ov: &OverhangModifier,
) -> Option<CompiledOverhang> {
    if ov.points.len() < 2 || ov.crest_y <= ov.base_y || ov.depth <= 0.0 || ov.lip_thickness <= 0.0
    {
        return None;
    }
    let raw_dir = Vec2::from_array(ov.direction);
    let dir_len = raw_dir.length();
    if dir_len <= 1e-6 {
        return None;
    }
    let dir = raw_dir / dir_len;

    let total_h = ov.crest_y - ov.base_y;
    let effective_lip = ov.lip_thickness.min(total_h * 0.45).max(0.05);
    let lip_min_y = (ov.crest_y - effective_lip).max(ov.base_y);
    let undercut_h = (lip_min_y - ov.base_y).max(0.05);

    let lip_out = ov.depth * 0.45;
    let lip_back = (ov.depth * 0.6).max(effective_lip);
    let cut_out = ov.depth;

    let lip_k = 0.25 * effective_lip.min(2.0);
    let cut_k = 0.25 * undercut_h.min(ov.depth).min(2.0);
    let roughness_amp = ov.roughness_amplitude.max(0.0);

    let mut poly_min = [f32::INFINITY; 2];
    let mut poly_max = [f32::NEG_INFINITY; 2];
    for p in &ov.points {
        poly_min[0] = poly_min[0].min(p[0]);
        poly_min[1] = poly_min[1].min(p[1]);
        poly_max[0] = poly_max[0].max(p[0]);
        poly_max[1] = poly_max[1].max(p[1]);
    }

    let lip_aabb = overhang_box_aabb(
        poly_min,
        poly_max,
        dir,
        -lip_back,
        lip_out,
        lip_min_y,
        ov.crest_y,
    );
    let cut_aabb = overhang_box_aabb(
        poly_min,
        poly_max,
        dir,
        -ov.depth,
        cut_out,
        ov.base_y,
        lip_min_y,
    );
    let combined_aabb = lip_aabb.union(cut_aabb);
    let active_aabb =
        combined_aabb.expand(roughness_amp + lip_k.max(cut_k).max(OVERHANG_INFLUENCE_BAND));

    let material = ov
        .material
        .as_deref()
        .and_then(|id| spec.material_index(id));
    let seed = modifier_seed(spec.seed, &ov.id, mod_idx);

    Some(CompiledOverhang {
        mod_idx,
        combined_aabb,
        active_aabb,
        dir,
        lip_min_y,
        lip_out,
        lip_back,
        cut_out,
        lip_k,
        cut_k,
        roughness_amp,
        material,
        seed,
    })
}

fn overhang_box_aabb(
    poly_min: [f32; 2],
    poly_max: [f32; 2],
    dir: Vec2,
    u_min: f32,
    u_max: f32,
    y_min: f32,
    y_max: f32,
) -> Aabb3 {
    let u_half = 0.5 * (u_max - u_min);
    let y_half = 0.5 * (y_max - y_min);
    let max_in = u_half.min(y_half).max(0.0);

    let dx_lo = (u_min * dir.x).min(u_max * dir.x);
    let dx_hi = (u_min * dir.x).max(u_max * dir.x);
    let dz_lo = (u_min * dir.y).min(u_max * dir.y);
    let dz_hi = (u_min * dir.y).max(u_max * dir.y);

    Aabb3::from_min_max(
        Vec3::new(
            poly_min[0] + dx_lo - max_in,
            y_min,
            poly_min[1] + dz_lo - max_in,
        ),
        Vec3::new(
            poly_max[0] + dx_hi + max_in,
            y_max,
            poly_max[1] + dz_hi + max_in,
        ),
    )
}

fn compile_boolean(
    spec: &TerrainSpec,
    mod_idx: usize,
    b: &BooleanModifier,
) -> Option<CompiledBoolean> {
    if b.size.iter().any(|&v| !v.is_finite() || v <= 0.0) {
        return None;
    }
    let center = Vec3::from_array(b.center);
    let half = Vec3::from_array(b.size) * 0.5;
    let rot = Quat::from_euler(
        EulerRot::XYZ,
        b.rotation_deg[0].to_radians(),
        b.rotation_deg[1].to_radians(),
        b.rotation_deg[2].to_radians(),
    );
    let inv_rot = rot.conjugate();

    let (world_aabb, lip_scale) = match b.shape {
        BooleanShape::Sphere => {
            let r = half.min_element();
            let rv = Vec3::splat(r);
            (Aabb3::from_min_max(center - rv, center + rv), 1.0)
        }
        BooleanShape::Ellipsoid => {
            let m = Mat3::from_quat(rot);
            let wh = rotated_box_half_extents(m, half);
            let scale = (half.min_element() / half.max_element()).clamp(1e-4, 1.0);
            (Aabb3::from_min_max(center - wh, center + wh), scale)
        }
        BooleanShape::Box | BooleanShape::Capsule | BooleanShape::Cylinder => {
            let m = Mat3::from_quat(rot);
            let wh = rotated_box_half_extents(m, half);
            (Aabb3::from_min_max(center - wh, center + wh), 1.0)
        }
    };

    let (is_sub, eff_k) = match b.op {
        BooleanOp::Add => (false, 0.0),
        BooleanOp::Subtract => (true, 0.0),
        BooleanOp::SmoothAdd => (false, b.smooth_k.max(0.0)),
        BooleanOp::SmoothSubtract => (true, b.smooth_k.max(0.0)),
    };

    let active_aabb = world_aabb.expand(eff_k.max(BOOLEAN_INFLUENCE_BAND));
    let material = b
        .material
        .as_deref()
        .and_then(|id| spec.material_index(id));

    Some(CompiledBoolean {
        mod_idx,
        world_aabb,
        active_aabb,
        center,
        inv_rot,
        half,
        lip_scale,
        eff_k,
        is_sub,
        material,
    })
}

fn compile_noise3d(
    spec: &TerrainSpec,
    mod_idx: usize,
    n: &Noise3dModifier,
) -> Option<CompiledNoise3d> {
    if n.octaves == 0 || n.amplitude.abs() <= 1e-6 || !n.wavelength.is_finite() || n.wavelength <= 0.0
    {
        return None;
    }
    let (region_idx, region_xz_aabb) = match n.region.as_deref() {
        Some(id) => {
            let idx = spec.regions.iter().position(|r| r.id == id)?;
            let r = &spec.regions[idx];
            let (lo, hi) = r.shape.aabb_xz();
            let f = r.falloff.max(0.0);
            (
                Some(idx),
                Some(([lo[0] - f, lo[1] - f], [hi[0] + f, hi[1] + f])),
            )
        }
        None => (None, None),
    };
    let seed = spec.seed.wrapping_add(n.seed_offset);

    Some(CompiledNoise3d {
        mod_idx,
        region_idx,
        region_xz_aabb,
        amplitude: n.amplitude,
        seed,
    })
}

// ---------------------------------------------------------------------------
// Modifier evaluators
// ---------------------------------------------------------------------------

fn eval_cave(c: &CompiledCave, cave: &CaveModifier, p: Vec3, sample: &mut VolumeSample) {
    let ff = cave.floor_flatness.clamp(0.0, 1.0);
    let flat_blend = smoothstep(0.0, 0.15, ff);

    let mut best_shaped = f32::INFINITY;
    let mut best_seg_r = cave.radius;
    let mut best_floor_y = p.y;

    for i in 0..cave.points.len() - 1 {
        let a = Vec3::from_array(cave.points[i]);
        let b = Vec3::from_array(cave.points[i + 1]);
        let r_a = cave.radii.get(i).copied().unwrap_or(cave.radius);
        let r_b = cave.radii.get(i + 1).copied().unwrap_or(cave.radius);

        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let closest = a + ab * t;
        let seg_r = (r_a + (r_b - r_a) * t).max(0.05);
        let tube_dist = (p - closest).length() - seg_r;

        let (shaped, floor_y) = if ff > 1e-5 {
            let floor_y = closest.y - seg_r * (1.0 - 0.32 * ff);
            let floor_k = 0.25 * seg_r * (1.0 - 0.7 * ff);
            let flat_sdf = smax(tube_dist, floor_y - p.y, floor_k);
            let shaped = tube_dist + (flat_sdf - tube_dist) * flat_blend;
            (shaped, floor_y)
        } else {
            (tube_dist, closest.y - seg_r)
        };

        if shaped < best_shaped {
            best_shaped = shaped;
            best_seg_r = seg_r;
            best_floor_y = floor_y;
        }
    }

    let floor_suppress = if ff > 1e-5 {
        let ramp = smoothstep(best_floor_y, best_floor_y + 0.35 * best_seg_r, p.y);
        1.0 - flat_blend * (1.0 - ramp)
    } else {
        1.0
    };

    let noise = if c.roughness_amp > 1e-5 && floor_suppress > 1e-5 {
        let wl = cave.roughness_wavelength.max(0.25);
        fbm_3d(p.x, p.y, p.z, wl, 3, 2.0, 0.5, c.seed) * c.roughness_amp * floor_suppress
    } else {
        0.0
    };

    let sdf_tube = best_shaped + noise;
    let sub_k = 0.35 * best_seg_r.min(2.0);
    let sdf_before = sample.sdf;
    sample.sdf = smax(sample.sdf, -sdf_tube, sub_k);

    if sdf_tube < CAVE_INFLUENCE_BAND {
        let cavity_prox = 1.0 - smoothstep(0.0, CAVE_INFLUENCE_BAND, sdf_tube);
        let underground = 1.0 - smoothstep(-0.2, 0.8, sdf_before);
        let weight = cavity_prox * underground;
        if weight > 0.0 {
            sample.cave_interior = sample.cave_interior.max(weight);
            let is_floor = p.y <= best_floor_y + 0.35 * best_seg_r;
            let mat = if is_floor && c.floor_mat.is_some() {
                c.floor_mat
            } else {
                c.wall_mat
            };
            if let Some(mat_idx) = mat {
                apply_material_override(&mut sample.material_override, mat_idx, weight);
            }
        }
    }
}

fn eval_arch(a: &CompiledArch, arch: &ArchModifier, p: Vec3, sample: &mut VolumeSample) {
    let curve = |t: f32| -> Vec3 {
        a.start + a.delta * t + Vec3::Y * (4.0 * t * (1.0 - t) * a.rise)
    };
    let curve_d1 = |t: f32| -> Vec3 { a.delta + Vec3::Y * (4.0 * (1.0 - 2.0 * t) * a.rise) };
    let curve_d2 = Vec3::new(0.0, -8.0 * a.rise, 0.0);

    // Coarse scan across 17 evenly spaced samples on [0, 1].
    const COARSE_SEGMENTS: usize = 16;
    let mut best_k = 0usize;
    let mut best_d2 = f32::INFINITY;
    for k in 0..=COARSE_SEGMENTS {
        let t = k as f32 / COARSE_SEGMENTS as f32;
        let d2 = (curve(t) - p).length_squared();
        if d2 < best_d2 {
            best_d2 = d2;
            best_k = k;
        }
    }

    let inv_n = 1.0 / COARSE_SEGMENTS as f32;
    let mut lo = if best_k == 0 {
        0.0
    } else {
        (best_k - 1) as f32 * inv_n
    };
    let mut hi = if best_k == COARSE_SEGMENTS {
        1.0
    } else {
        (best_k + 1) as f32 * inv_n
    };

    // 6 golden-section refinement steps shrink the bracket to ~0.007.
    const INV_PHI: f32 = 0.618_034;
    let mut x1 = hi - INV_PHI * (hi - lo);
    let mut x2 = lo + INV_PHI * (hi - lo);
    let mut f1 = (curve(x1) - p).length_squared();
    let mut f2 = (curve(x2) - p).length_squared();
    for _ in 0..6 {
        if f1 < f2 {
            hi = x2;
            x2 = x1;
            f2 = f1;
            x1 = hi - INV_PHI * (hi - lo);
            f1 = (curve(x1) - p).length_squared();
        } else {
            lo = x1;
            x1 = x2;
            f1 = f2;
            x2 = lo + INV_PHI * (hi - lo);
            f2 = (curve(x2) - p).length_squared();
        }
    }

    let mut t = if f1 < f2 { x1 } else { x2 };
    let mut best_f = f1.min(f2);
    if best_d2 < best_f {
        t = best_k as f32 * inv_n;
        best_f = best_d2;
    }

    // 2 safeguarded Newton polish iterations for machine-precision closest t.
    for _ in 0..2 {
        let d = curve(t) - p;
        let c1 = curve_d1(t);
        let g = d.dot(c1);
        let h = c1.dot(c1) + d.dot(curve_d2);
        if h > 1e-6 {
            let cand = (t - g / h).clamp(0.0, 1.0);
            let f_cand = (curve(cand) - p).length_squared();
            if f_cand < best_f {
                t = cand;
                best_f = f_cand;
            }
        }
    }

    let center = curve(t);
    let tangent = curve_d1(t).normalize_or(Vec3::X);
    let up_n = tangent.cross(a.side).normalize_or(Vec3::Y);

    let rel = p - center;
    let d_side = rel.dot(a.side);
    let d_up = rel.dot(up_n);
    let d_tan = rel.dot(tangent);

    let base_sdf = sd_ellipsoid(Vec3::new(d_side, d_up, d_tan), Vec3::new(a.rx, a.ry, a.r_cap));
    let noise = if a.roughness_amp > 1e-5 {
        let wl = (arch.thickness * 1.2).max(2.0);
        fbm_3d(p.x, p.y, p.z, wl, 3, 2.0, 0.5, a.seed) * a.roughness_amp
    } else {
        0.0
    };
    let sdf_arch = base_sdf + noise;

    sample.sdf = smin(sample.sdf, sdf_arch, a.union_k);

    if sdf_arch < ARCH_INFLUENCE_BAND {
        let prox = 1.0 - smoothstep(0.0, ARCH_INFLUENCE_BAND, sdf_arch);
        if prox > 0.0 {
            sample.overhang_mask = sample.overhang_mask.max(prox);
            if let Some(mat_idx) = a.material {
                apply_material_override(&mut sample.material_override, mat_idx, prox);
            }
        }
    }
}

fn eval_overhang(o: &CompiledOverhang, ov: &OverhangModifier, p: Vec3, sample: &mut VolumeSample) {
    let p_xz = Vec2::new(p.x, p.z);
    let c_xz = closest_point_on_polyline_2d(p_xz, &ov.points);
    let delta_xz = p_xz - c_xz;
    let u = delta_xz.dot(o.dir);
    let perp = (delta_xz - o.dir * u).length();

    let lip_u_center = 0.5 * (o.lip_out - o.lip_back);
    let lip_u_half = 0.5 * (o.lip_out + o.lip_back);
    let lip_y_center = 0.5 * (ov.crest_y + o.lip_min_y);
    let lip_y_half = 0.5 * (ov.crest_y - o.lip_min_y);
    let lip_round = (0.25 * lip_y_half.min(lip_u_half)).min(0.6);

    let d_lip_2d = sd_box_2d_rounded(
        (u - lip_u_center).abs() - lip_u_half,
        (p.y - lip_y_center).abs() - lip_y_half,
        lip_round,
    );
    let d_lip_base = Vec2::new(d_lip_2d.max(0.0), perp).length() + d_lip_2d.min(0.0);

    let cut_u_center = 0.5 * (o.cut_out - ov.depth);
    let cut_u_half = 0.5 * (o.cut_out + ov.depth);
    let cut_y_center = 0.5 * (o.lip_min_y + ov.base_y);
    let cut_y_half = 0.5 * (o.lip_min_y - ov.base_y);
    let cut_round = (0.35 * cut_y_half.min(cut_u_half)).min(1.5);

    let d_cut_2d = sd_box_2d_rounded(
        (u - cut_u_center).abs() - cut_u_half,
        (p.y - cut_y_center).abs() - cut_y_half,
        cut_round,
    );
    let d_cut_base = Vec2::new(d_cut_2d.max(0.0), perp).length() + d_cut_2d.min(0.0);

    let strata = if o.roughness_amp > 1e-5 {
        let wl = (ov.lip_thickness * 1.4).max(2.0);
        fbm_3d(p.x * 0.6, p.y * 1.6, p.z * 0.6, wl, 3, 2.0, 0.5, o.seed) * o.roughness_amp
    } else {
        0.0
    };

    let d_cut = d_cut_base - strata;
    let d_lip = d_lip_base + strata;

    let sdf_before = sample.sdf;
    // Carve the lower undercut first, then union the upper protruding lip so the
    // lip retains full rock thickness and cleanly overhangs the recession.
    sample.sdf = smax(sample.sdf, -d_cut, o.cut_k);
    sample.sdf = smin(sample.sdf, d_lip, o.lip_k);

    let lip_prox = if d_lip < OVERHANG_INFLUENCE_BAND {
        1.0 - smoothstep(0.0, OVERHANG_INFLUENCE_BAND, d_lip)
    } else {
        0.0
    };
    let cut_prox = if d_cut < OVERHANG_INFLUENCE_BAND {
        (1.0 - smoothstep(0.0, OVERHANG_INFLUENCE_BAND, d_cut))
            * (1.0 - smoothstep(-0.2, 0.8, sdf_before))
    } else {
        0.0
    };
    let mask = lip_prox.max(cut_prox);
    if mask > 0.0 {
        sample.overhang_mask = sample.overhang_mask.max(mask);
        if let Some(mat_idx) = o.material {
            apply_material_override(&mut sample.material_override, mat_idx, mask);
        }
    }
}

fn eval_boolean(
    b: &CompiledBoolean,
    bm: &BooleanModifier,
    p: Vec3,
    base_h: f32,
    sample: &mut VolumeSample,
) {
    let local = b.inv_rot * (p - b.center);
    let d = match bm.shape {
        BooleanShape::Sphere => local.length() - b.half.min_element(),
        BooleanShape::Box => {
            let q = local.abs() - b.half;
            q.max(Vec3::ZERO).length() + q.x.max(q.y).max(q.z).min(0.0)
        }
        BooleanShape::Capsule => {
            let r = b.half.x.min(b.half.z).min(b.half.y);
            let h = (b.half.y - r).max(0.0);
            let cy = local.y.clamp(-h, h);
            (local - Vec3::new(0.0, cy, 0.0)).length() - r
        }
        BooleanShape::Cylinder => {
            let r = b.half.x.min(b.half.z);
            let dx = Vec2::new(local.x, local.z).length() - r;
            let dy = local.y.abs() - b.half.y;
            Vec2::new(dx.max(0.0), dy.max(0.0)).length() + dx.max(dy).min(0.0)
        }
        BooleanShape::Ellipsoid => sd_ellipsoid(local, b.half),
    };

    let sdf_before = sample.sdf;
    match bm.op {
        BooleanOp::Add => sample.sdf = sample.sdf.min(d),
        BooleanOp::Subtract => sample.sdf = sample.sdf.max(-d),
        BooleanOp::SmoothAdd => sample.sdf = smin(sample.sdf, d, b.eff_k),
        BooleanOp::SmoothSubtract => sample.sdf = smax(sample.sdf, -d, b.eff_k),
    }

    if d < BOOLEAN_INFLUENCE_BAND {
        let prox = 1.0 - smoothstep(0.0, BOOLEAN_INFLUENCE_BAND, d);
        if prox > 0.0 {
            if b.is_sub {
                if p.y < base_h - 0.5 {
                    sample.cave_interior = sample.cave_interior.max(prox);
                }
                if let Some(mat_idx) = b.material {
                    let underground = 1.0 - smoothstep(-0.2, 0.8, sdf_before);
                    apply_material_override(&mut sample.material_override, mat_idx, prox * underground);
                }
            } else if let Some(mat_idx) = b.material {
                apply_material_override(&mut sample.material_override, mat_idx, prox);
            }
        }
    }
}

fn eval_noise3d(
    n: &CompiledNoise3d,
    nm: &Noise3dModifier,
    spec: &TerrainSpec,
    field: &TerrainField,
    p: Vec3,
    cached_slope_deg: &mut Option<f32>,
    sample: &mut VolumeSample,
) {
    let mut weight = 1.0f32;
    if let Some(reg_idx) = n.region_idx {
        let r = &spec.regions[reg_idx];
        weight *= region_mask(r, p.x, p.z);
        if weight <= 1e-6 {
            return;
        }
    }
    if nm.min_slope_deg > 0.0 {
        let slope = *cached_slope_deg.get_or_insert_with(|| field.sample_slope_deg(p.x, p.z));
        weight *= smoothstep(nm.min_slope_deg - 5.0, nm.min_slope_deg + 5.0, slope);
        if weight <= 1e-6 {
            return;
        }
    }
    let disp = fbm_3d(p.x, p.y, p.z, nm.wavelength, nm.octaves, 2.0, 0.5, n.seed)
        * nm.amplitude
        * weight;
    sample.sdf += disp;
}

// ---------------------------------------------------------------------------
// Scalar / geometry primitives
// ---------------------------------------------------------------------------

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if edge1 <= edge0 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn sd_ellipsoid(p: Vec3, r: Vec3) -> f32 {
    let r = r.max(Vec3::splat(1e-4));
    let k0 = (p / r).length();
    if k0 < 1e-6 {
        return -r.min_element();
    }
    let k1 = (p / (r * r)).length();
    k0 * (k0 - 1.0) / k1
}

#[inline]
fn sd_box_2d_rounded(u_dist: f32, y_dist: f32, r: f32) -> f32 {
    let qu = u_dist + r;
    let qy = y_dist + r;
    Vec2::new(qu.max(0.0), qy.max(0.0)).length() + qu.max(qy).min(0.0) - r
}

#[inline]
fn rotated_box_half_extents(m: Mat3, half: Vec3) -> Vec3 {
    Vec3::new(
        m.x_axis.x.abs() * half.x + m.y_axis.x.abs() * half.y + m.z_axis.x.abs() * half.z,
        m.x_axis.y.abs() * half.x + m.y_axis.y.abs() * half.y + m.z_axis.y.abs() * half.z,
        m.x_axis.z.abs() * half.x + m.y_axis.z.abs() * half.y + m.z_axis.z.abs() * half.z,
    )
}

fn closest_point_on_polyline_2d(p: Vec2, points: &[[f32; 2]]) -> Vec2 {
    let mut best = Vec2::from_array(points[0]);
    let mut best_d2 = (p - best).length_squared();
    for seg in points.windows(2) {
        let a = Vec2::from_array(seg[0]);
        let b = Vec2::from_array(seg[1]);
        let ab = b - a;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-12 {
            ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = a + ab * t;
        let d2 = (p - q).length_squared();
        if d2 < best_d2 {
            best_d2 = d2;
            best = q;
        }
    }
    best
}

#[inline]
fn apply_material_override(slot: &mut Option<(usize, f32)>, mat_idx: usize, weight: f32) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 1e-4 {
        return;
    }
    match *slot {
        None => *slot = Some((mat_idx, w)),
        Some((cur_idx, cur_w)) => {
            if cur_idx == mat_idx {
                *slot = Some((mat_idx, cur_w.max(w)));
            } else if w >= cur_w {
                *slot = Some((mat_idx, w));
            }
        }
    }
}

fn modifier_seed(base_seed: u32, id: &str, mod_idx: usize) -> u32 {
    let mut h = base_seed
        .wrapping_mul(0x9e37_79b9)
        .wrapping_add((mod_idx as u32).wrapping_mul(0x85eb_ca6b));
    for &b in id.as_bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_spec(modifiers: serde_json::Value) -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "vol_test",
            "seed": 42,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 128 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "noise_zone",
                    "shape": { "type": "circle", "center": [10, 10], "radius": 12 },
                    "falloff": 6
                }
            ],
            "modifiers": modifiers
        }))
        .expect("valid test spec")
    }

    #[test]
    fn smooth_csg_smin_and_smax_properties() {
        assert_eq!(smin(2.0, 5.0, 0.0), 2.0);
        assert_eq!(smax(2.0, 5.0, 0.0), 5.0);
        assert_eq!(smin(2.0, 5.0, 1e-6), 2.0);
        assert_eq!(smax(2.0, 5.0, 1e-6), 5.0);

        // Outside blend band |a - b| >= k: exact min / max.
        assert_eq!(smin(1.0, 4.0, 2.0), 1.0);
        assert_eq!(smax(1.0, 4.0, 2.0), 4.0);

        // Inside blend band: smooth fillet strictly below min / above max.
        let sm = smin(3.0, 3.0, 2.0);
        assert!((sm - 2.5).abs() < 1e-6, "expected 2.5, got {sm}");
        let sx = smax(3.0, 3.0, 2.0);
        assert!((sx - 3.5).abs() < 1e-6, "expected 3.5, got {sx}");
    }

    #[test]
    fn cave_creates_hollow_interior_flat_walkable_floor_and_inverted_ceiling() {
        let spec = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 24.0 },
            {
                "kind": "cave",
                "id": "grotto",
                "points": [[-20, 10, 0], [0, 10, 0], [20, 10, 0]],
                "radius": 4.0,
                "floorFlatness": 0.85,
                "roughnessAmplitude": 0.35,
                "roughnessWavelength": 4.0,
                "wallMaterial": "rock",
                "floorMaterial": "soil"
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        // Center of cave tunnel must be hollow open air with cave_interior > 0.5.
        let center = compiled.evaluate(&spec, &field, Vec3::new(0.0, 10.0, 0.0));
        assert!(center.sdf > 2.0, "cave center must be hollow air, got {}", center.sdf);
        assert!(
            center.cave_interior > 0.5,
            "cave center must have cave_interior > 0.5, got {}",
            center.cave_interior
        );

        // Raycast vertically through the cave: expect 3 transitions
        // (1: cave floor, 2: cave ceiling, 3: ground surface at y=24).
        let hits = raycast_column(&compiled, &spec, &field, 0.0, 0.0, 0.0, 30.0, 0.25);
        assert_eq!(hits.len(), 3, "expected floor, ceiling, surface hits; got {hits:?}");

        let floor_hit = hits[0];
        let ceiling_hit = hits[1];
        let surface_hit = hits[2];

        assert!(
            floor_hit.normal.y > 0.85,
            "cave floor must be flat and upward-facing, got normal {:?}",
            floor_hit.normal
        );
        assert!(
            floor_hit.cave_interior > 0.5,
            "cave floor must be tagged cave_interior > 0.5, got {}",
            floor_hit.cave_interior
        );
        assert_eq!(
            floor_hit.material_override.map(|(idx, _)| idx),
            spec.material_index("soil"),
            "cave floor should emit floor_material override"
        );

        assert!(
            ceiling_hit.normal.y < -0.65,
            "cave ceiling must face downward, got normal {:?}",
            ceiling_hit.normal
        );
        assert!(
            ceiling_hit.cave_interior > 0.5,
            "cave ceiling must be tagged cave_interior > 0.5, got {}",
            ceiling_hit.cave_interior
        );
        assert_eq!(
            ceiling_hit.material_override.map(|(idx, _)| idx),
            spec.material_index("rock"),
            "cave ceiling should emit wall_material override"
        );

        assert!(
            (surface_hit.y - 24.0).abs() < 0.05 && surface_hit.normal.y > 0.99,
            "top ground surface should stay undisturbed at y=24, got {surface_hit:?}"
        );

        // Verify wide flat walkable floor across lateral offset z = +-1.5m.
        for z in [-1.5f32, 0.0, 1.5] {
            let col = raycast_column(&compiled, &spec, &field, 2.0, z, 2.0, 18.0, 0.2);
            assert!(col.len() >= 2, "expected floor & ceiling at z={z}, got {col:?}");
            assert!(
                col[0].normal.y > 0.85,
                "cave floor at z={z} should be flat walkable, got {:?}",
                col[0].normal
            );
            assert!(
                (col[0].y - floor_hit.y).abs() < 0.15,
                "flat floor height at z={z} ({}) should match centerline ({})",
                col[0].y,
                floor_hit.y
            );
        }
    }

    #[test]
    fn arch_creates_solid_bridge_with_open_air_underneath_and_multiple_column_hits() {
        let spec = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 0.0 },
            {
                "kind": "arch",
                "id": "sea_arch",
                "start": [-16, 0, 0],
                "end": [16, 0, 0],
                "rise": 12.0,
                "thickness": 3.0,
                "width": 5.0,
                "roughnessAmplitude": 0.25,
                "material": "rock"
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        // Apex at (0, 12, 0) must be solid rock with overhang_mask > 0.5 and rock override.
        let apex = compiled.evaluate(&spec, &field, Vec3::new(0.0, 12.0, 0.0));
        assert!(apex.sdf < -0.5, "arch apex must be solid rock, got {}", apex.sdf);
        assert!(
            apex.overhang_mask > 0.5,
            "arch apex must have overhang_mask > 0.5, got {}",
            apex.overhang_mask
        );
        assert_eq!(
            apex.material_override.map(|(idx, _)| idx),
            spec.material_index("rock")
        );

        // Air underneath arch apex at (0, 5, 0) must be open air.
        let under = compiled.evaluate(&spec, &field, Vec3::new(0.0, 5.0, 0.0));
        assert!(under.sdf > 2.0, "space underneath arch must be open air, got {}", under.sdf);

        // Raycast column at (0, z=0) must find 3 crossings: ground, arch underside, arch top.
        let hits = raycast_column(&compiled, &spec, &field, 0.0, 0.0, -4.0, 20.0, 0.25);
        assert_eq!(hits.len(), 3, "expected ground, arch underside, arch deck; got {hits:?}");
        assert!(hits[0].y.abs() < 0.05 && hits[0].normal.y > 0.95);
        assert!(
            hits[1].y > 9.5 && hits[1].y < 11.5 && hits[1].normal.y < -0.7,
            "arch underside should face down around y=10.5, got {:?}",
            hits[1]
        );
        assert!(
            hits[2].y > 12.5 && hits[2].y < 14.5 && hits[2].normal.y > 0.7,
            "arch top should face up around y=13.5, got {:?}",
            hits[2]
        );
    }

    #[test]
    fn overhang_creates_multi_valued_column_with_solid_lip_over_air_undercut_over_ground() {
        // Construct a step cliff: high plateau (y=20) on x <= -2, low ground (y=2) on x >= 1.
        let cols = 65u32;
        let rows = 5u32;
        let mut values = Vec::with_capacity((cols * rows) as usize);
        for _z in 0..rows {
            for ix in 0..cols {
                let u = ix as f32 / (cols - 1) as f32; // x = -64 + 128*u
                let x = -64.0 + 128.0 * u;
                let t = 1.0 - smoothstep(-4.0, 0.0, x);
                values.push(t);
            }
        }

        let spec = make_spec(json!([
            {
                "kind": "landform",
                "primitive": "heightmap",
                "blend": "replace",
                "heightmap": {
                    "columns": cols,
                    "rows": rows,
                    "low": 2.0,
                    "high": 20.0,
                    "values": values
                }
            },
            {
                "kind": "overhang",
                "id": "sea_cliff",
                "points": [[0, -24], [0, 24]],
                "baseY": 5.0,
                "crestY": 20.0,
                "depth": 6.0,
                "lipThickness": 3.0,
                "direction": [1, 0],
                "roughnessAmplitude": 0.25,
                "material": "rock"
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        // Test BOTH recessed column (x = -2, behind crest) AND protruding lip column (x = +1.5).
        for x in [-2.0f32, 1.5] {
            let ground = compiled.evaluate(&spec, &field, Vec3::new(x, 1.0, 0.0));
            let undercut = compiled.evaluate(&spec, &field, Vec3::new(x, 11.0, 0.0));
            let lip = compiled.evaluate(&spec, &field, Vec3::new(x, 18.5, 0.0));
            let sky = compiled.evaluate(&spec, &field, Vec3::new(x, 24.0, 0.0));

            assert!(ground.sdf < -0.5, "x={x}: expected solid ground, got {}", ground.sdf);
            assert!(undercut.sdf > 0.5, "x={x}: expected air undercut, got {}", undercut.sdf);
            assert!(lip.sdf < -0.5, "x={x}: expected solid overhanging lip, got {}", lip.sdf);
            assert!(
                lip.overhang_mask > 0.5,
                "x={x}: lip should have overhang_mask > 0.5, got {}",
                lip.overhang_mask
            );
            assert_eq!(
                lip.material_override.map(|(idx, _)| idx),
                spec.material_index("rock")
            );
            assert!(sky.sdf > 1.0, "x={x}: expected open sky above lip, got {}", sky.sdf);

            let hits = raycast_column(&compiled, &spec, &field, x, 0.0, 0.0, 26.0, 0.25);
            assert_eq!(
                hits.len(),
                3,
                "x={x}: expected 3 vertical crossings (ground, lip underside, lip top); got {hits:?}"
            );
            assert!(hits[0].normal.y > 0.7, "x={x}: lower ground normal {:?}", hits[0].normal);
            assert!(hits[1].normal.y < -0.6, "x={x}: lip underside normal {:?}", hits[1].normal);
            assert!(hits[2].normal.y > 0.6, "x={x}: lip top normal {:?}", hits[2].normal);
        }
    }

    #[test]
    fn cave_variants_diagonal_arch_and_raycast_edge_cases() {
        // Tapered circular cave (floorFlatness = 0.0) + sloped diagonal arch + global noise3d.
        let spec = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 20.0 },
            {
                "kind": "cave",
                "id": "tapered_tube",
                "points": [[-20, 10, 0], [0, 10, 0], [20, 26, 0]],
                "radii": [3.0, 5.0, 3.0],
                "floorFlatness": 0.0,
                "roughnessAmplitude": 0.0
            },
            {
                "kind": "arch",
                "id": "diag_arch",
                "start": [-12, 20, -12],
                "end": [12, 24, 12],
                "rise": 10.0,
                "thickness": 2.5,
                "width": 4.5,
                "roughnessAmplitude": 0.0
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        // At midpoint (0, 10, 0), radius is 5.0 -> exact circular cave radius ~5m.
        let s_mid = compiled.evaluate(&spec, &field, Vec3::new(0.0, 10.0, 0.0));
        assert!(s_mid.sdf > 4.5 && s_mid.cave_interior > 0.9);
        // At cave mouth sticking into open sky (20, 26, 0, base_h = 20): cave_interior must be 0.
        let s_air = compiled.evaluate(&spec, &field, Vec3::new(20.0, 26.0, 0.0));
        assert!(s_air.sdf > 5.0);
        assert_eq!(s_air.cave_interior, 0.0, "cave mouth in open sky should not set cave_interior");

        // Diagonal sloped arch apex at t=0.5 is (0, 22 + 10 = 32, 0).
        let apex = compiled.evaluate(&spec, &field, Vec3::new(0.0, 32.0, 0.0));
        assert!(apex.sdf < -1.0, "diagonal arch apex should be solid, got {}", apex.sdf);
        let under = compiled.evaluate(&spec, &field, Vec3::new(0.0, 26.0, 0.0));
        assert!(under.sdf > 2.0, "space under diagonal arch should be open air, got {}", under.sdf);

        // Column at (0, 0) crosses cave floor (~5), cave ceiling (~15.5, sloping up at ~39 deg into seg 1),
        // ground (20), arch bottom (~30.75), arch top (~33.25) = 5 hits!
        let hits = raycast_column(&compiled, &spec, &field, 0.0, 0.0, 0.0, 40.0, 0.25);
        assert_eq!(hits.len(), 5, "expected 5 crossings through cave + ground + arch, got {hits:?}");
        assert!(hits[0].normal.y > 0.9, "cave floor normal {:?}", hits[0].normal);
        assert!(hits[1].normal.y < -0.65, "sloped cave ceiling normal {:?}", hits[1].normal);
        assert!(hits[2].normal.y > 0.9, "ground normal {:?}", hits[2].normal);
        assert!(hits[3].normal.y < -0.9, "arch underside normal {:?}", hits[3].normal);
        assert!(hits[4].normal.y > 0.9, "arch deck normal {:?}", hits[4].normal);

        // Guard checks on invalid raycast inputs and pure heightfield (zero volumetric ops).
        assert!(raycast_column(&compiled, &spec, &field, 0.0, 0.0, 10.0, 10.0, 0.5).is_empty());
        assert!(raycast_column(&compiled, &spec, &field, 0.0, 0.0, 0.0, 10.0, 0.0).is_empty());

        let flat_spec = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 7.5 }
        ]));
        let flat_field = TerrainField::evaluate_base(&flat_spec).unwrap();
        let flat_compiled = CompiledVolumeModifiers::compile(&flat_spec);
        assert!(flat_compiled.is_empty());
        assert!(!flat_compiled.is_3d_active_at(Vec3::ZERO, 10.0));
        let flat_hits = raycast_column(&flat_compiled, &flat_spec, &flat_field, 0.0, 0.0, 0.0, 20.0, 0.5);
        assert_eq!(flat_hits.len(), 1);
        assert!((flat_hits[0].y - 7.5).abs() < 1e-3);
        assert!((flat_hits[0].normal - Vec3::Y).length() < 1e-4);
    }

    #[test]
    fn global_noise3d_without_slope_gate_displaces_flat_terrain_and_reports_active() {
        let spec = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 10.0 },
            {
                "kind": "noise3d",
                "amplitude": 2.0,
                "wavelength": 8.0,
                "octaves": 3,
                "minSlopeDeg": 0.0,
                "seedOffset": 11
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        assert!(compiled.is_3d_active_at(Vec3::new(-50.0, 10.0, 50.0), 0.0));
        let (y_lo, y_hi) = compiled.partition_y_range(&field, [-64.0, -64.0], [0.0, 0.0], 1.0);
        assert!(y_lo <= 7.01 && y_hi >= 12.99, "expected noise amplitude padding, got ({y_lo}, {y_hi})");

        let mut max_delta = 0.0f32;
        for i in 0..10 {
            let p = Vec3::new(-20.0 + i as f32 * 3.7, 10.0, -15.0 + i as f32 * 2.9);
            let s = compiled.evaluate(&spec, &field, p);
            max_delta = max_delta.max(s.sdf.abs());
        }
        assert!(max_delta > 0.25, "global unfiltered noise3d should displace flat terrain");
    }

    #[test]
    fn all_boolean_shapes_and_ops_work_with_rotation_and_cave_interior() {
        let shapes = [
            ("sphere", BooleanShape::Sphere, [6.0, 6.0, 6.0]),
            ("box", BooleanShape::Box, [8.0, 4.0, 4.0]),
            ("capsule", BooleanShape::Capsule, [4.0, 10.0, 4.0]),
            ("cylinder", BooleanShape::Cylinder, [6.0, 8.0, 6.0]),
            ("ellipsoid", BooleanShape::Ellipsoid, [10.0, 4.0, 6.0]),
        ];
        let ops = [
            ("add", BooleanOp::Add),
            ("subtract", BooleanOp::Subtract),
            ("smoothAdd", BooleanOp::SmoothAdd),
            ("smoothSubtract", BooleanOp::SmoothSubtract),
        ];

        for (shape_name, shape, size) in shapes {
            for (op_name, op) in ops {
                let is_sub = matches!(op, BooleanOp::Subtract | BooleanOp::SmoothSubtract);
                let ground_y = if is_sub { 20.0 } else { 0.0 };
                let center_y = if is_sub { 10.0 } else { 6.0 };

                let spec = make_spec(json!([
                    { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": ground_y },
                    {
                        "kind": "boolean",
                        "id": format!("{shape_name}_{op_name}"),
                        "op": op_name,
                        "smoothK": 1.5,
                        "shape": shape_name,
                        "center": [0.0, center_y, 0.0],
                        "rotationDeg": [0.0, 90.0, 0.0],
                        "size": size,
                        "material": "scree"
                    }
                ]));
                assert_eq!(
                    match &spec.modifiers[1] {
                        TerrainModifier::Boolean(b) => (b.shape, b.op),
                        _ => unreachable!(),
                    },
                    (shape, op)
                );

                let field = TerrainField::evaluate_base(&spec).unwrap();
                let compiled = CompiledVolumeModifiers::compile(&spec);

                let s_center = compiled.evaluate(&spec, &field, Vec3::new(0.0, center_y, 0.0));
                if is_sub {
                    assert!(
                        s_center.sdf > 0.5,
                        "{shape_name}/{op_name}: center must be carved air, got {}",
                        s_center.sdf
                    );
                    assert!(
                        s_center.cave_interior > 0.5,
                        "{shape_name}/{op_name}: subterranean subtraction must set cave_interior"
                    );
                } else {
                    assert!(
                        s_center.sdf < -0.5,
                        "{shape_name}/{op_name}: center must be added solid, got {}",
                        s_center.sdf
                    );
                    assert_eq!(s_center.cave_interior, 0.0);
                    assert_eq!(
                        s_center.material_override.map(|(idx, _)| idx),
                        spec.material_index("scree")
                    );
                }

                // Verify 90-degree Y rotation swapped X and Z extents on elongated shapes.
                if matches!(shape, BooleanShape::Box | BooleanShape::Ellipsoid) {
                    // Original size.x is 8..10 (half 4..5), size.z is 4..6 (half 2..3).
                    // Rotated 90 deg around Y: long axis now lies along Z!
                    let along_z = compiled.evaluate(&spec, &field, Vec3::new(0.0, center_y, 3.5));
                    let along_x = compiled.evaluate(&spec, &field, Vec3::new(3.5, center_y, 0.0));
                    if is_sub {
                        assert!(
                            along_z.sdf > 0.0 && along_x.sdf < 0.0,
                            "{shape_name}/{op_name}: 90deg Y rotation failed: z={}, x={}",
                            along_z.sdf,
                            along_x.sdf
                        );
                    } else {
                        assert!(
                            along_z.sdf < 0.0 && along_x.sdf > 0.0,
                            "{shape_name}/{op_name}: 90deg Y rotation failed: z={}, x={}",
                            along_z.sdf,
                            along_x.sdf
                        );
                    }
                }
            }
        }

        // Verify SmoothAdd / SmoothSubtract actually fillet compared to sharp Add / Subtract.
        let sharp = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 0.0 },
            { "kind": "boolean", "id": "b", "op": "add", "shape": "sphere", "center": [0, 3, 0], "size": [6, 6, 6] }
        ]));
        let smooth = make_spec(json!([
            { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 0.0 },
            { "kind": "boolean", "id": "b", "op": "smoothAdd", "smoothK": 2.0, "shape": "sphere", "center": [0, 3, 0], "size": [6, 6, 6] }
        ]));
        let f = TerrainField::evaluate_base(&sharp).unwrap();
        let cs = CompiledVolumeModifiers::compile(&sharp);
        let cm = CompiledVolumeModifiers::compile(&smooth);
        // At (2.0, 0.5, 0.0), ground sdf = 0.5 and sphere sdf = sqrt(4 + 6.25) - 3 = 0.201.
        // SmoothAdd should pull SDF strictly lower (more solid fillet).
        let p = Vec3::new(2.0, 0.5, 0.0);
        assert!(
            cm.evaluate(&smooth, &f, p).sdf < cs.evaluate(&sharp, &f, p).sdf - 0.1,
            "smoothAdd must create a smooth fillet where sphere meets ground"
        );
    }

    #[test]
    fn noise3d_respects_slope_gate_and_region_mask() {
        // Steep ramp along X on [-64, 64] where left half is flat (0 deg) and right half is steep (~55 deg).
        let cols = 65u32;
        let rows = 5u32;
        let mut values = Vec::with_capacity((cols * rows) as usize);
        for _z in 0..rows {
            for ix in 0..cols {
                let x = -64.0 + 128.0 * (ix as f32 / (cols - 1) as f32);
                let h = if x <= 0.0 { 0.0 } else { (x / 64.0).clamp(0.0, 1.0) };
                values.push(h);
            }
        }

        let spec = make_spec(json!([
            {
                "kind": "landform",
                "primitive": "heightmap",
                "blend": "replace",
                "heightmap": {
                    "columns": cols,
                    "rows": rows,
                    "low": 0.0,
                    "high": 96.0,
                    "values": values
                }
            },
            {
                "kind": "noise3d",
                "amplitude": 3.0,
                "wavelength": 6.0,
                "octaves": 3,
                "minSlopeDeg": 30.0,
                "seedOffset": 7,
                "region": "noise_zone"
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);

        // Outside noise_zone (at x = 40, z = 40, steep slope > 50 deg): zero displacement.
        let p_outside = Vec3::new(40.0, field.sample_height(40.0, 40.0), 40.0);
        assert!(
            compiled.evaluate(&spec, &field, p_outside).sdf.abs() < 1e-5,
            "noise3d must not affect points outside its region"
        );

        // Inside noise_zone on flat side (x = -2, z = 10 -> slope ~0 deg < 25 deg): zero displacement.
        let p_flat = Vec3::new(-4.0, field.sample_height(-4.0, 10.0), 10.0);
        assert!(
            field.sample_slope_deg(-4.0, 10.0) < 10.0,
            "expected flat slope at x=-4"
        );
        assert!(
            compiled.evaluate(&spec, &field, p_flat).sdf.abs() < 1e-5,
            "noise3d must be gated off below minSlopeDeg - 5"
        );

        // Inside noise_zone on steep slope (x in 8..18, z in 4..16): nonzero 3D displacement.
        let mut max_delta = 0.0f32;
        for ix in 0..6 {
            for iy in 0..4 {
                let x = 8.0 + ix as f32 * 1.7;
                let z = 6.0 + ix as f32 * 1.1;
                let base_h = field.sample_height(x, z);
                let y = base_h + (iy as f32 - 1.5) * 2.3;
                let eval = compiled.evaluate(&spec, &field, Vec3::new(x, y, z));
                max_delta = max_delta.max((eval.sdf - (y - base_h)).abs());
            }
        }
        assert!(
            max_delta > 0.3,
            "noise3d should produce significant displacement inside steep region, max_delta={max_delta}"
        );
    }

    #[test]
    fn aabb_culling_matches_unculled_evaluation_bit_for_bit_and_helpers_work() {
        let spec = make_spec(json!([
            { "kind": "landform", "primitive": "fbm", "amplitude": 12.0, "wavelength": 48.0, "offsetY": 16.0 },
            {
                "kind": "cave",
                "id": "c1",
                "points": [[-30, 8, -20], [-12, 9, -10], [-4, 7, -18]],
                "radii": [3.5, 4.5, 3.0],
                "floorFlatness": 0.8,
                "roughnessAmplitude": 0.4,
                "wallMaterial": "rock",
                "floorMaterial": "soil"
            },
            {
                "kind": "arch",
                "id": "a1",
                "start": [10, 12, -25],
                "end": [34, 14, -15],
                "rise": 11.0,
                "thickness": 2.8,
                "width": 6.5,
                "roughnessAmplitude": 0.35,
                "material": "rock"
            },
            {
                "kind": "overhang",
                "id": "o1",
                "points": [[-10, 16], [12, 22]],
                "baseY": 4.0,
                "crestY": 18.0,
                "depth": 5.0,
                "lipThickness": 2.6,
                "direction": [0.2, 0.98],
                "roughnessAmplitude": 0.3,
                "material": "rock"
            },
            {
                "kind": "boolean",
                "id": "b1",
                "op": "smoothSubtract",
                "smoothK": 1.8,
                "shape": "ellipsoid",
                "center": [-24, 10, 24],
                "rotationDeg": [25, 40, -15],
                "size": [14.0, 3.5, 8.0],
                "material": "scree"
            },
            {
                "kind": "boolean",
                "id": "b2",
                "op": "smoothAdd",
                "smoothK": 1.5,
                "shape": "capsule",
                "center": [26, 18, 22],
                "rotationDeg": [15, -30, 20],
                "size": [4.0, 12.0, 4.0],
                "material": "rock"
            },
            {
                "kind": "noise3d",
                "amplitude": 1.2,
                "wavelength": 5.0,
                "octaves": 3,
                "minSlopeDeg": 10.0,
                "region": "noise_zone"
            }
        ]));
        let field = TerrainField::evaluate_base(&spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&spec);
        assert_eq!(compiled.len(), 6);
        assert!(!compiled.is_empty());

        // Dense 3D grid spanning near, on, and far from every modifier.
        let mut checked = 0usize;
        for ix in 0..17 {
            let x = -56.0 + ix as f32 * 7.0;
            for iz in 0..17 {
                let z = -56.0 + iz as f32 * 7.0;
                for iy in 0..11 {
                    let y = -4.0 + iy as f32 * 4.5;
                    let p = Vec3::new(x, y, z);
                    let culled = compiled.evaluate(&spec, &field, p);
                    let unculled = compiled.evaluate_internal(&spec, &field, p, false);
                    assert_eq!(
                        culled, unculled,
                        "culling mismatch at {p:?}: culled={culled:?}, unculled={unculled:?}"
                    );
                    assert_eq!(evaluate_volume(&compiled, &spec, &field, p), culled);
                    checked += 1;
                }
            }
        }
        assert!(checked > 3000);

        // Check `is_3d_active_at` returns true inside modifiers and false far away.
        assert!(compiled.is_3d_active_at(Vec3::new(-20.0, 8.5, -15.0), 0.0));
        assert!(compiled.is_3d_active_at(Vec3::new(22.0, 24.0, -20.0), 0.0));
        assert!(!compiled.is_3d_active_at(Vec3::new(-58.0, 60.0, -58.0), 0.0));

        // Check `partition_y_range` expands to include arch apex in the arch partition.
        let (y_lo, y_hi) = compiled.partition_y_range(&field, [0.0, -64.0], [64.0, 0.0], 2.0);
        assert!(
            y_hi >= 26.0,
            "partition_y_range should include arch apex (~24+m) + pad, got ({y_lo}, {y_hi})"
        );
        assert!(y_lo < y_hi);
    }
}
