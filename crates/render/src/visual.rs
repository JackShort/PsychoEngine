//! Arbitrary instanced visuals, driven by the same interpolated presentation as
//! simulation, picking, shadows and DDGI. Geometry never changes on a pose update.
use crate::{behind::Share, gpu::empty, rig::Sight};
use crate::refinement::{Cuts,Jobs};
use art::{
    scene::{BoxProxy, Manifest},
    visual::*,
    *,
};
use bytemuck::{Pod, Zeroable};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};
use wgpu::{Buffer, BufferUsages as B, Device, Queue};
use world::{Project, Visual, visual::{Form, placement}};
#[path = "visual_planes.rs"]
mod planes;
#[path = "visual_billboard.rs"]
mod billboard;
#[path = "visual_demand.rs"]
mod demand;
#[path = "visual_samples.rs"]
mod samples;
#[path = "visual_scenery.rs"]
mod scenery;
pub(crate) use samples::Fold;
#[path = "visual_morph.rs"]
mod morph;
#[path="visual_traced.rs"]
mod traced;
#[path = "visual_rest.rs"]
mod rest;
#[path = "visual_placed.rs"]
pub(crate) mod placed;
#[path = "visual_boxes.rs"]
pub(crate) mod boxes;
#[path = "visual_fill.rs"]
mod fill;
#[path = "visual_paint.rs"]
mod paint;
#[path = "visual_ready.rs"]
mod ready;
#[path = "visual_names.rs"]
mod names;
#[path = "visual_beat.rs"]
mod beat;
#[path = "visual_lists.rs"]
mod lists;
#[path="visual_cells.rs"]
pub(crate) mod cells;
#[path="visual_rows.rs"]
mod rows;
#[path="visual_pages.rs"]
mod pages;
#[path = "visual_ahead.rs"]
mod ahead;
#[cfg(not(target_arch = "wasm32"))]
#[path = "visual_pool.rs"]
mod pool;
use morph::{MorphRows, Shapes};
#[path = "diagnostics/visual.rs"]
mod diagnostics;
pub(crate) use diagnostics::{MeasuredBatch, PosedJoint, VertexPayload};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct Object {
    current: [Vec4; 3],
    previous: [Vec4; 3],
    tint: Vec4,
    glow: Vec4,
    response: Vec4,
    meta: [u32; 4],
    uv_xform: Vec4,
    pub(crate) custom_mat: [u32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Joint {
    current: Mat4,
    previous: Mat4,
}
const NO_LAYER: u32 = material::MAX_LAYERS as u32;
/// Base 12-bit slot value selecting an RTT layer (`RTT_SLOT_BASE + slot` for
/// `slot in 0..world::MAX_RENDER_TARGETS`). Packed with low 8 bits in
/// `Object.meta[3]` and high 4 bits in `Object.custom_mat[2]` bits `20..23`.
pub(crate) const RTT_SLOT_BASE: u32 = NO_LAYER + 1;
const _: () = assert!(RTT_SLOT_BASE as usize + world::MAX_RENDER_TARGETS <= 4096);
const _: () = assert!(material::MAX_LAYERS.is_multiple_of(4));
/// Bit shifts in `Object.custom_mat[2]` carrying the upper 4 bits of the 12-bit
/// primary material slot (`bits 16..19`) and glow/RTT slot (`bits 20..23`).
pub(crate) const PRIMARY_SLOT_HI_SHIFT: u32 = 16;
pub(crate) const GLOW_SLOT_HI_SHIFT: u32 = 20;
/// Bit of `Object.custom_mat[2]` that keeps projected decals off a piece.
/// Match `NO_DECALS` in `main.wgsl` and `custom_gbuf.wgsl`.
pub(crate) const NO_DECALS: u32 = 1 << 24;
/// Bits of `Object.custom_mat[2]` that leave only the faces that look away from
/// the eye, or only those that look toward it. Match them in `main.wgsl`.
const FAR_FACES: u32 = 1 << 25;
const NEAR_FACES: u32 = 1 << 26;
/// Bit of `Object.custom_mat[2]` that says one joint alone carries each
/// triangle of a skinned piece. Match `ONE_JOINT` in `custom_gbuf.wgsl`.
pub(crate) const ONE_JOINT: u32 = 1 << 27;
/// Bit of `Object.custom_mat[2]` for glass that shows the scene behind it straight. Match
/// `STRAIGHT_GLASS` in `main.wgsl`.
pub(crate) const STRAIGHT_GLASS: u32 = 1 << 28;
/// Packs 12-bit primary (`0..4096`) and glow/RTT (`0..4096`) material slots across
/// `meta[2]`/`meta[3]` low bytes and `custom_mat[2]` bits `16..24`, preserving all
/// shading/wind (`meta[2] >> 8`), morph/slab (`meta[3] >> 8`), and custom-material
/// flag bits (`custom_mat[2] & 0xffff`).
pub(crate) fn pack_material_slots(
    primary: u32,
    glow: u32,
    shading_and_wind: u32,
    morph_meta: u32,
    custom_flags: u32,
) -> (u32, u32, u32) {
    debug_assert!(primary < 4096 && glow < 4096);
    debug_assert!(shading_and_wind & 0xff == 0 && morph_meta & 0xff == 0);
    let meta2 = (primary & 0xff) | shading_and_wind;
    let meta3 = (glow & 0xff) | morph_meta;
    let cm2 = (custom_flags & 0xffff)
        | (((primary >> 8) & 0xf) << PRIMARY_SLOT_HI_SHIFT)
        | (((glow >> 8) & 0xf) << GLOW_SLOT_HI_SHIFT);
    (meta2, meta3, cm2)
}
#[cfg(test)]
pub(crate) fn unpack_primary_slot(meta2: u32, cm2: u32) -> u32 {
    (meta2 & 0xff) | (((cm2 >> PRIMARY_SLOT_HI_SHIFT) & 0xf) << 8)
}
#[cfg(test)]
pub(crate) fn unpack_glow_slot(meta3: u32, cm2: u32) -> u32 {
    (meta3 & 0xff) | (((cm2 >> GLOW_SLOT_HI_SHIFT) & 0xf) << 8)
}
/// Lower 24 bits of `Object.meta[0]` carry `root.tag`; the upper 8 bits store
/// inverted wetness response `round((1 - wetness) * 255)` so default `wetness = 1`
/// leaves `meta[0] == root.tag`.
pub(crate) const TAG_MASK: u32 = 0x00ff_ffff;
fn pack_tag_wetness(tag: u32, wetness: f32) -> u32 {
    #[cfg(fault = "wetness_ignore_material")]
    let wetness = {
        let _ = wetness;
        1.0_f32
    };
    let dry = ((1. - wetness.clamp(0., 1.)) * 255.).round() as u32;
    (tag & TAG_MASK) | (dry << 24)
}
/// Lower 20 bits of `Object.meta[1]` carry the 1-based joint palette base
/// (up to 1,048,575 joints = 128 MiB). Upper 12 bits pack per-instance runtime
/// material override flags and layer blend weight/offset.
pub(crate) const JOINT_MASK: u32 = 0x000f_ffff;
pub(crate) const MAT_ROUGH_OVERRIDE: u32 = 1 << 8;
pub(crate) const MAT_METAL_OVERRIDE: u32 = 1 << 9;
pub(crate) const MAT_WETNESS_DIRECT: u32 = 1 << 10;
pub(crate) const MAT_LAYER_BLEND_WEIGHT: u32 = 1 << 11;
pub(crate) fn pack_material_flags(
    roughness: Option<f32>,
    metallic: Option<f32>,
    wetness_direct: Option<bool>,
    layer_blend: Option<f32>,
    layer_blend_offset: Option<f32>,
) -> u32 {
    let mut flags = 0u32;
    if roughness.is_some() {
        flags |= MAT_ROUGH_OVERRIDE;
    }
    if metallic.is_some() {
        flags |= MAT_METAL_OVERRIDE;
    }
    if wetness_direct == Some(true) {
        flags |= MAT_WETNESS_DIRECT;
    }
    if let Some(w) = layer_blend {
        let byte = 1 + (w.clamp(0., 1.) * 254.).round() as u32;
        flags |= (byte & 0xff) | MAT_LAYER_BLEND_WEIGHT;
    } else if let Some(off) = layer_blend_offset {
        let byte = (off.clamp(-1., 1.) * 127. + 128.).round().clamp(1., 255.) as u32;
        flags |= byte & 0xff;
    }
    flags
}
pub(crate) fn pack_joints_material(joints: u32, mat_flags: u32) -> u32 {
    debug_assert!(joints <= JOINT_MASK);
    (joints & JOINT_MASK) | ((mat_flags & 0x0fff) << 20)
}
/// Added to `Object.response.y`, whose metallic share stays within 0 and 1,
/// while a glowing piece is changing. See `GlowWatch`.
pub(crate) const LIVE_GLOW: f32 = 2.;
/// Frames a glowing piece stays live after its last change: one jitter cycle
/// at native scale, enough to replace its old history.
const GLOW_SETTLE: u8 = 8;
/// Tells a light that is changing from one that only glows. The temporal
/// filter must follow a pulsing, scrolling or moving light at once. A steady
/// one needs its history like any other surface, or thin lamps and window
/// strips flicker as the sampling position shifts.
#[derive(Clone, Copy, Default)]
struct GlowWatch {
    look: [f32; 7],
    map: u32,
    ttl: u8,
}
impl GlowWatch {
    /// Records this frame's emission, its UV transform and map. `moving` marks
    /// a piece whose shape or place changed. A cut has no history to protect.
    fn live(&mut self, glow: Vec3, uv: Vec4, map: u32, moving: bool, cut: bool) -> bool {
        let look = [glow.x, glow.y, glow.z, uv.x, uv.y, uv.z, uv.w];
        let changed = moving || self.look != look || self.map != map;
        self.look = look;
        self.map = map;
        self.ttl = if cut {
            0
        } else if changed {
            GLOW_SETTLE
        } else {
            self.ttl.saturating_sub(1)
        };
        self.ttl > 0
    }
}
/// The least width a strand is drawn at, in pixels. A thinner one keeps
/// this width and covers that much less of it. The model shader holds the
/// same number.
pub const STRAND_PIXELS: f32 = 1.;
/// Where a live piece hangs: at the bone that carries it, or at its own node.
fn sim_root(sims: &crate::gpu_sim::PresentationSim, key: crate::gpu_sim::SimPieceKey, matrix: Mat4, pose: &Pose) -> Mat4 {
    sims.piece_dominant_bone(key)
        .and_then(|(skin, bone)| pose.joints.get(pose.starts.get(skin)? + bone))
        .map_or(matrix, |joint| matrix * *joint)
}
/// Frames over which strands fade in over their cards, or out.
pub const STRAND_FADE: f32 = 8.;
/// One frame's step of that fade. A cut in the view lands at once.
fn strand_fade(now: f32, wanted: bool, cut: bool) -> f32 {
    let goal = if wanted { 1. } else { 0. };
    if cut {
        goal
    } else {
        (now + (goal - now).clamp(-1. / STRAND_FADE, 1. / STRAND_FADE)).clamp(0., 1.)
    }
}
fn rows(m: Mat4) -> [Vec4; 3] {
    [m.row(0), m.row(1), m.row(2)]
}
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bounds {
    lo: Vec3,
    hi: Vec3,
}
impl Default for Bounds {
    fn default() -> Self {
        Self {
            lo: Vec3::splat(f32::MAX),
            hi: Vec3::splat(-f32::MAX),
        }
    }
}
impl Bounds {
    fn add(&mut self, p: Vec3) {
        self.lo = self.lo.min(p);
        self.hi = self.hi.max(p)
    }
    fn union(&mut self, b: Self) {
        self.add(b.lo);
        self.add(b.hi)
    }
    fn center(self) -> Vec3 {
        (self.lo + self.hi) * 0.5
    }
    /// Half its size.
    fn half(self) -> Vec3 {
        (self.hi - self.lo) * 0.5
    }
    fn radius(self) -> f32 {
        // The root of `f32` is one instruction also in WebAssembly, and that of `length` is not.
        (self.hi - self.lo).length_squared().sqrt() * 0.5
    }
    fn transform(self, m: Mat4) -> Self {
        let p = m.transform_point3(self.center());
        let r = (self.hi - self.lo) * 0.5;
        let d = (m.x_axis.abs() * r.x + m.y_axis.abs() * r.y + m.z_axis.abs() * r.z).truncate();
        Self {
            lo: p - d,
            hi: p + d,
        }
    }
}
// Probe tracing approximates each skin region with a box. Enclosing a
// rig does not imply that the box is filled (consider a scaffold). Sum
// absolute triangle projections on the three coordinate planes as a
// conservative estimate of the occupied projected area. Overlaps count
// more than once, so full walls and closed volumes stay opaque. Estimate
// once in bind space to avoid flickering as joints and cameras turn.
#[derive(Clone, Copy, Default)]
struct SkinRegion {
    bounds: Bounds,
    twice_area: f32,
    projected: f32,
}
impl SkinRegion {
    fn add(&mut self, a: Vec3, b: Vec3, c: Vec3) {
        let cross = (b - a).cross(c - a);
        self.twice_area += cross.length();
        self.projected += 0.5 * cross.abs().element_sum();
        self.bounds.add(a);
        self.bounds.add(b);
        self.bounds.add(c);
    }

    fn coverage(self) -> f32 {
        let d = self.bounds.hi - self.bounds.lo;
        let envelope = d.x * d.y + d.y * d.z + d.z * d.x;
        if envelope <= 0. || self.projected <= 0. {
            return 0.;
        }
        (self.projected / envelope).min(1.)
    }
}

/// A weighted vertex lies in the convex hull of the contributing joints'
/// transformed bind points. A union of per-joint boxes encloses the pose.
/// Per blend shape of a piece with wrinkle maps, how far it stretches or
/// compresses each wrinkle region; empty when none would.
fn wrinkles(p: &Piece, m: &Model) -> Vec<[f32; 4]> {
    if p.material.stretched_map.is_none() && p.material.compressed_map.is_none() {
        return vec![];
    }
    let targets = p.node.and_then(|n| m.rig.morphs.get(&n)).map_or(&[][..], Vec::as_slice);
    if targets.iter().all(|t| t.wrinkle == [0.; 4]) {
        return vec![];
    }
    targets.iter().map(|t| t.wrinkle).collect()
}
struct Volume {
    rest: Bounds,
    shapes: Option<Box<Shapes>>,
    bones: Vec<(usize, Bounds)>,
    occluders: Vec<(usize, Bounds, f32)>,
    compact_occluders: Vec<(usize, Bounds, f32)>,
    rigid_cells: bool,
    coverage: f32,
    /// How the surfaces of a piece with holes in its texture fill it as one box, and each of its
    /// `boxes`.
    fills: Option<(fill::Fill, Vec<fill::Fill>)>,
    /// Mean linear vertex colour over the surface of the coarse level, which
    /// tints the box proxies as it tints the traced triangles.
    paint: Vec3,
    /// True if any vertex in this piece (coarse or detail) has alpha < 2/255,
    /// which could discard in `coverage_test` (`v.albedo.a < 0.005`).
    has_low_alpha: bool,
    /// How deep a piece made of glass is. One that a scene turns into glass
    /// has none and goes by its bounds.
    glass: Option<art::visual::glass::Depth>,
    /// Set for a piece that the level draws as glass and that may be a thin
    /// pane, see `find_panes`.
    panes: Option<art::visual::pane::Panes>,
    /// Of glass, what hangs together. A piece of several draws them from back to
    /// front. `first` counts as that of a piece does.
    bodies: Vec<art::visual::bodies::Body>,
}
/// A piece's blend entry holds the depth of its glass up to one quarter. A thin
/// pane adds this, which leaves the blend flag readable on either side of one
/// half. `glass_pane` in main.wgsl reads it.
const PANE: f32 = 0.375;
/// Glass of several bodies draws as one where these are smaller in pixels.
/// Each is a draw of its own, and a village has many windows.
const BODY_PX: f32 = 24.;
/// Whether this is glass with an inside. A thin pane draws one side for both,
/// and a sheet has no other side.
fn solid_glass(object: &Object) -> bool {
    let entry = object.response.w;
    let glass = entry - if entry > 0.5 { 1. } else { 0. };
    object.custom_mat[0] == 0 && glass > 0. && glass < PANE && !both_sides()
}
#[cfg(test)]
thread_local! {
    /// Draws both sides of thin panes, and all glass in the order of its mesh,
    /// for tests that compare the two ways.
    pub(crate) static BOTH_SIDES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
fn both_sides() -> bool {
    BOTH_SIDES.get()
}
#[cfg(not(test))]
const fn both_sides() -> bool {
    false
}
/// Material, geometry and shadow data that do not depend on submission
/// order. A projected skin on a worker supplies a local palette offset.
#[allow(clippy::too_many_arguments)]
#[inline]
fn make_draw(
    model: &Model, gpu: &SourceModel, part: &Part, i: usize, tag: u32, matrix: Mat4,
    level: (bool, u8), sight: Sight<'_>, paint: &paint::Paint, shade: f32, cutoff: f32,
    strand: bool, haze: bool, meta: u32, morph: u32, has_morph: bool, epoch: Option<u32>,
    hashed: bool, frame: Option<[f64; 3]>, broken: Option<u64>, joint_base: Option<usize>,
    skin_rows: &mut Option<[Vec4; 3]>, skin_prefix: &mut Option<u64>, stamps: &mut samples::Stamps,
) -> rest::Made {
    let (high, step) = level;
    let piece = &model.pieces[i];
    let base = gpu.base.unwrap();
    let opacity = paint.opacity;
    let has_pres_sim = epoch.is_some();
    let joints = joint_base.map_or(0, |first| first as u32 + 1);
    let depth = if paint.transmission > 0. {
        let size = gpu.volume[i].rest.hi - gpu.volume[i].rest.lo;
        let scale = vec3(matrix.x_axis.length(), matrix.y_axis.length(), matrix.z_axis.length());
        let bounds = (size * scale).min_element();
        gpu.volume[i].glass.map_or(bounds, |g| g.at(scale)).clamp(0., 1.)
    } else {
        0.
    };
    // The near side of a thin pane can draw both, since they
    // get the same light. A picture on the glass differs from
    // side to side, and glass that bends is no flat pane.
    let flat = paint.transmission > 0.
        && !both_sides()
        && paint.slab.is_none()
        && !part.viewmodel
        && piece.skin.is_none()
        && morph == 0
        && !has_pres_sim
        && paint.custom[0] == 0
        && paint.texture.is_none()
        && paint.emissive.is_none()
        && !paint.screen;
    let pane = thin_pane(gpu.volume[i].panes.as_ref().filter(|_| flat), &matrix, sight);
    let glass = pane.map_or(0.25 * depth, |p| 0.25 * p.depth + PANE);
    // Without a texture nothing reads its coordinates. They
    // say where on the pane a pixel is, and the repeat along
    // which axis the pane is thin.
    let (repeat, uv_xform) = pane.map_or((paint.repeat, paint.uv), |p| (p.axis as f32, Vec4::from_array(p.frame())));
    let mut custom_mat = paint.custom;
    let (meta2, meta3, cm2) = pack_material_slots(paint.texture.unwrap_or(NO_LAYER), paint.glow_map, paint.bits, meta, custom_mat[2]);
    custom_mat[2] = cm2 | if part.decals { 0 } else { NO_DECALS } | if piece.one_joint { ONE_JOINT } else { 0 };
    let transform_rows = if piece.skin.is_some() {
        *skin_rows.get_or_insert_with(|| rows(matrix))
    } else {
        rows(matrix)
    };
    let object = Object {
        current: transform_rows,
        previous: transform_rows,
        tint: paint.color.extend(opacity),
        glow: paint.glow.extend(cutoff),
        response: vec4(
            paint.roughness,
            paint.metallic,
            repeat,
            // Glass adds its depth in metres, for
            // refraction: a quarter per metre keeps the
            // blend flag readable on either side of one half.
            // An opaque model below zero casts no shadow.
            if (!part.casts || paint.shadowless) && !paint.blend && paint.transmission <= 0. { -1. } else if paint.blend { 1. } else { 0. } + glass,
        ),
        meta: [
            pack_tag_wetness(tag, paint.wetness),
            pack_joints_material(joints, paint.flags),
            meta2,
            meta3,
        ],
        uv_xform,
        custom_mat,
    };
    let (start, count) = if high {
        let [idx, n] = model.range(step, i);
        (gpu.loaded.unwrap() + idx, n)
    } else {
        (base + piece.first, piece.count)
    };
    let shadow_master = if paint.bulges || paint.custom_masked { custom_mat[0] } else { 0 };
    let shadow_masked = paint.custom_masked
        || (paint.bulges && (cutoff != 0. || gpu.volume[i].has_low_alpha || paint.blend || opacity < 0.9999));
    let (place, stamp) = if hashed {
        // Track draw data that can affect depth, including
        // alpha testing and LOD. A previous matrix never
        // influences the current shadow.
        use std::hash::Hasher;
        let prefix = || {
            let mut hash = samples::Fold::default();
            match frame {
                None => hash.write(bytemuck::bytes_of(&object.current)),
                // Its place in the world, to 4 mm, which the frame does not change.
                Some(origin) => {
                    for (row, from) in object.current.iter().zip(origin) {
                        hash.write(bytemuck::bytes_of(&row.truncate()));
                        hash.write_i64(((f64::from(row.w) + from) * 256.).round() as i64);
                    }
                }
            }
            hash.finish()
        };
        let mut hash = samples::Fold::after(if piece.skin.is_some() {
            *skin_prefix.get_or_insert_with(prefix)
        } else {
            prefix()
        });
        // Storage offsets can change when an unrelated object
        // is hidden. Only hash the data the shadow shader reads.
        hash.write_u32(object.meta[2]);
        hash.write_u32((object.custom_mat[2] >> PRIMARY_SLOT_HI_SHIFT) & 0xf);
        if has_pres_sim {
            hash.write_u32(epoch.unwrap());
        }
        if let Some(version) = broken {
            hash.write_u64(version);
        } else if let (Some(skin), Some(first)) = (piece.skin, joint_base) {
            let a = part.pose.starts[skin];
            let n = model.rig.skins[skin].joints.len();
            hash.write_u64(stamps.skin(first, &part.pose.joints[a..a + n]));
        }
        if has_morph {
            hash.write(bytemuck::cast_slice(part.pose.weights(piece.node)));
        }
        if let Some(slab_words) = &paint.slab {
            hash.write(bytemuck::cast_slice(slab_words));
        }
        for v in [opacity * shade, cutoff, repeat, object.response.w] {
            hash.write_u32(v.to_bits());
        }
        if object.custom_mat[0] != 0 {
            for w in object.custom_mat {
                hash.write_u32(w);
            }
            if paint.bulges || paint.custom_masked {
                hash.write_u64(paint.params);
            }
        }
        // The mesh of its detail level comes last.
        let place = hash.finish();
        hash.write_u32(start);
        hash.write_u32(count);
        (place, hash.finish())
    } else {
        (0, 0)
    };
    // Baked light holds where the part stands as it stood
    // then, and as solid. Everything else reads live light.
    let baked = part.place != 0
        && !paint.bulges
        && !paint.blend
        && opacity >= 0.9999
        && paint.transmission <= 0.
        && !paint.screen
        && part.baked_at.get(i).is_some_and(|m| m.abs_diff_eq(matrix, 1e-3));
    rest::Made {
        object,
        light: if baked { part.place } else { 0 },
        start,
        count,
        program: paint.program,
        masked: cutoff != 0. || gpu.volume[i].has_low_alpha || paint.masked_blend,
        deferred: paint.deferred,
        clear: paint.blend || opacity < 0.9999 || paint.transmission > 0.,
        flat,
        foliage: cutoff != 0. || paint.family == world::shading::Family::Foliage,
        strand,
        slab: paint.slab.is_some(),
        wind: paint.wind,
        bulges: paint.bulges,
        haze,
        custom_masked: paint.custom_masked,
        shadow_masked,
        shadow_master,
        #[cfg(any(test, feature = "path-tracer"))]
        traced: part.casts && !strand && (!paint.shadowless || paint.transmission > 0.),
        #[cfg(any(test, feature = "path-tracer"))]
        blend: paint.blend,
        family: paint.family as usize,
        weight: paint.weight,
        roughness: paint.lobe,
        shade,
        glow_map: paint.glow_map,
        texture: paint.texture,
        emissive: paint.emissive.filter(|_| !paint.screen && paint.glow.max_element() > 0.),
        relief: paint.relief,
        second: paint.second,
        place,
        stamp,
    }
}
/// The pane that a mesh is where it stands, if one side may draw both.
fn thin_pane(panes: Option<&art::visual::pane::Panes>, place: &Mat4, sight: Sight<'_>) -> Option<art::visual::pane::Pane> {
    panes?.at(place).filter(|p| clear_of(p, place, sight))
}
/// One body of a piece of glass, by the instance of the whole piece.
fn body_of(whole: &Object, body: &art::visual::bodies::Body, flat: bool, sight: Sight<'_>) -> (Object, Vec3) {
    let [x, y, z] = whole.current;
    let place = Mat4::from_cols(x, y, z, Vec4::W).transpose();
    let scale = vec3(place.x_axis.length(), place.y_axis.length(), place.z_axis.length());
    let pane = thin_pane(body.panes.as_ref().filter(|_| flat), &place, sight);
    let mut object = *whole;
    let blend = if whole.response.w > 0.5 { 1. } else { 0. };
    object.response.w = blend + pane.map_or_else(|| 0.25 * body.depth.map_or(0., |d| d.at(scale)).clamp(0., 1.), |p| 0.25 * p.depth + PANE);
    if let Some(p) = pane {
        (object.response.z, object.uv_xform) = (p.axis as f32, Vec4::from_array(p.frame()));
    }
    (object, place.transform_point3(body.middle))
}
/// Whether every eye is far enough from a pane that none sees a far side whose
/// near side the camera cuts away.
fn clear_of(pane: &art::visual::pane::Pane, place: &Mat4, sight: Sight<'_>) -> bool {
    sight.views().iter().all(|view| {
        // At the eye a perspective clip matrix holds about the near distance
        // in z and nothing in w. The corners of the view are cut farther out.
        let at = view.clip * view.eye.extend(1.);
        at.w.abs() < 1e-3 && pane.distance(place, view.eye) > at.z.abs() * 3. + 0.05
    })
}
/// Vertex colour of a surface as linear reflectance, each triangle by its area.
fn mean_paint(vertices: &[ModelVertex], indices: &[u32]) -> Vec3 {
    // Most models carry no paint.
    if indices.iter().all(|&i| vertices[i as usize].color[..3] == [255; 3]) {
        return Vec3::ONE;
    }
    let mut sum = Vec3::ZERO;
    let mut total = 0.;
    for t in indices.chunks_exact(3) {
        let v = [t[0], t[1], t[2]].map(|i| &vertices[i as usize]);
        let [a, b, c] = v.map(|v| Vec3::from_array(v.pos));
        let area = (b - a).cross(c - a).length();
        if area.is_finite() {
            sum += v.iter().map(|v| traced::linear_vertex_rgb(v.color)).sum::<Vec3>() / 3. * area;
            total += area;
        }
    }
    if total > 0. { sum / total } else { Vec3::ONE }
}
impl Volume {
    /// One envelope around a tile of separate props buries probes in open
    /// air. Use the cooked cells of broad, tall tiles and the largest joints
    /// of articulated structures. Bind size and world scale keep the count
    /// independent of eye position, turn angle and animation.
    fn probe_budget(&self, world: Mat4, ordinary: usize, available: usize) -> usize {
        if ordinary == available || (!self.rigid_cells && self.compact_occluders.len() < 2) {
            return ordinary;
        }
        let d = self.rest.hi - self.rest.lo;
        let span = Vec3::new(
            world.x_axis.truncate().length_squared(),
            world.y_axis.truncate().length_squared(),
            world.z_axis.truncate().length_squared(),
        ) * d * d;
        // Small props, strips and flat ground stay cheap. Only envelopes
        // enclosing several rows of probes on both horizontal axes qualify.
        if self.rigid_cells {
            return if span.x.min(span.z) >= 48. * 48. && span.y >= 3. * 3. { available } else { ordinary };
        }
        // Require a body wide enough in every direction to surround an
        // entire street-level probe, excluding characters and thin props.
        if span.min_element() >= 6. * 6. { available } else { ordinary }
    }
    /// The volume of a piece whose geometry is still to come.
    fn bare(p: &Piece) -> Self {
        Self {
            rest: Bounds {
                lo: Vec3::from_array(p.min),
                hi: Vec3::from_array(p.max),
            },
            shapes: None,
            bones: vec![],
            occluders: vec![],
            compact_occluders: vec![],
            rigid_cells: p.skin.is_none() && p.boxes.len() > 1 && p.material.vertex_layers.is_none(),
            coverage: 1.,
            fills: None,
            paint: Vec3::ONE,
            has_low_alpha: false,
            glass: None,
            panes: None,
            bodies: vec![],
        }
    }
    fn new(p: &Piece, stream: &Stream, m: &Model) -> Self {
        let mut volume = Self {
            shapes: p.morph.as_ref().map(|span| Shapes::new(span, stream, wrinkles(p, m))),
            ..Self::bare(p)
        };
        volume.measure_paint(p, stream);
        volume.measure_fill(p, stream);
        volume.measure_glass(p, stream);
        volume.include_skin(p, stream, m, [p.first, p.count]);
        volume.include_alpha(stream, [p.first, p.count]);
        volume
    }
    /// Look at a piece that the level draws as glass. Returns its triangles in
    /// the order of its bodies if they lie in another.
    fn find_panes(&mut self, p: &Piece, shading: world::shading::Shading, stream: &Stream) -> Vec<u32> {
        if shading.transmission() <= 0. || !self.bodies.is_empty() {
            return vec![];
        }
        let indices = &stream.indices[p.first as usize..][..p.count as usize];
        if self.panes.is_none() {
            self.panes = art::visual::pane::Panes::find(&stream.vertices, indices);
        }
        let Some((bodies, order)) = art::visual::bodies::split(&stream.vertices, indices) else { return vec![] };
        self.bodies = bodies;
        if order.is_empty() {
            self.bodies.iter_mut().for_each(|b| b.first += p.first);
        }
        order
    }
    /// The same, and put such triangles behind all others.
    fn split_glass(&mut self, p: &Piece, shading: world::shading::Shading, stream: &mut Stream) {
        let order = self.find_panes(p, shading, stream);
        if !order.is_empty() {
            let first = stream.indices.len() as u32;
            self.bodies.iter_mut().for_each(|b| b.first += first);
            stream.indices.extend(order);
        }
    }
    fn measure_paint(&mut self, p: &Piece, stream: &Stream) {
        self.paint = mean_paint(&stream.vertices, &stream.indices[p.first as usize..][..p.count as usize]);
    }
    fn measure_fill(&mut self, p: &Piece, stream: &Stream) {
        if p.material.cutoff <= 0. || p.skin.is_some() || p.material.vertex_layers.is_some() {
            return;
        }
        let triangles = || {
            let corner = |&i: &u32| Vec3::from_array(stream.vertices[i as usize].pos);
            stream.indices[p.first as usize..][..p.count as usize].chunks_exact(3).map(move |t| [corner(&t[0]), corner(&t[1]), corner(&t[2])])
        };
        let boxes: Vec<_> = p.boxes.iter().map(|&[lo, hi]| Bounds { lo: Vec3::from_array(lo), hi: Vec3::from_array(hi) }).collect();
        self.fills = Some((fill::Fill::measure(&[self.rest], triangles())[0], fill::Fill::measure(&boxes, triangles())));
    }
    /// How much a piece fills of what bounds it in the world, or of what bounds one of its `boxes`,
    /// with `opaque` of its texture there.
    fn filled(&self, part: Option<usize>, b: Bounds, matrix: Mat4, opaque: f32) -> f32 {
        let Some((whole, parts)) = &self.fills else { return self.coverage * opaque };
        let fill = part.map_or(Some(whole), |i| parts.get(i)).copied().unwrap_or(fill::Fill::WALL);
        // A box that is turned has a larger one around it, and some rays that meet this miss it.
        let surface = |d: Vec3| d.x * d.y + d.y * d.z + d.z * d.x;
        let scale = Vec3::new(matrix.x_axis.truncate().length(), matrix.y_axis.truncate().length(), matrix.z_axis.truncate().length());
        let around = b.transform(matrix);
        let share = surface((b.hi - b.lo) * scale) / surface(around.hi - around.lo).max(1e-12);
        fill.at(opaque) * share.min(1.)
    }
    fn measure_glass(&mut self, p: &Piece, stream: &Stream) {
        if p.material.shading.is_some_and(|s| s.transmission() > 0.) {
            let indices = &stream.indices[p.first as usize..][..p.count as usize];
            self.glass = art::visual::glass::Depth::measure(&stream.vertices, indices);
        }
    }
    fn include_alpha(&mut self, stream: &Stream, [first, count]: [u32; 2]) {
        if self.has_low_alpha {
            return;
        }
        self.has_low_alpha = stream.indices[first as usize..][..count as usize]
            .iter()
            .any(|&index| stream.vertices[index as usize].color[3] < 2);
    }
    fn include_skin(&mut self, p: &Piece, stream: &Stream, m: &Model, [first, count]: [u32; 2]) {
        let Some(skin) = p.skin else { return };
        let mut joint = vec![Bounds::default(); m.rig.skins[skin].joints.len()];
        let mut bins = vec![SkinRegion::default(); joint.len()];
        for &(i, b) in &self.bones {
            joint[i] = b;
        }
        // Culling uses all influences across both levels. For probe tracing,
        // fit an envelope to triangles dominated by each joint, so a raised
        // arm does not occlude the whole space between the hand and feet.
        for tri in stream.indices[first as usize..][..count as usize].chunks_exact(3) {
            let mut votes = [(0usize, 0u16); 12];
            let mut count = 0;
            let [a, b, c] = [tri[0], tri[1], tri[2]].map(|index| {
                let v = &stream.vertices[index as usize];
                let position = Vec3::from_array(v.pos);
                for (i, w) in v.joints.into_iter().zip(v.weights) {
                    if w == 0 {
                        continue;
                    }
                    let bone = i as usize;
                    joint[bone].add(position);
                    if let Some(vote) = votes[..count].iter_mut().find(|v| v.0 == bone) {
                        vote.1 += u16::from(w);
                    } else {
                        votes[count] = (bone, u16::from(w));
                        count += 1;
                    }
                }
                position
            });
            if let Some(&(bone, _)) = votes[..count].iter().max_by_key(|entry| entry.1) {
                bins[bone].add(a, b, c);
            }
        }
        // The one-box path also runs when the per-frame leaf budget
        // cannot fit the joint set. Include all joints in its estimate.
        let mut whole = SkinRegion::default();
        for region in &bins {
            if region.twice_area > 0. {
                whole.bounds.union(region.bounds);
                whole.twice_area += region.twice_area;
                whole.projected += region.projected;
            }
        }
        self.coverage = whole.coverage();
        let mut prominent = bins
            .into_iter()
            .enumerate()
            .filter(|(_, v)| v.twice_area > 0.005 * whole.twice_area)
            .collect::<Vec<_>>();
        prominent.sort_by(|(_, a), (_, b)| b.twice_area.total_cmp(&a.twice_area));
        prominent.truncate(24);
        // Select a small set of spatially distinct parts in bind space.
        // There is little benefit to a second box inside the first one
        // (e.g. a turret enclosed by a hull), but feet matter. Pick at
        // import time, independently of the camera and animation.
        let selected = &mut self.compact_occluders;
        selected.clear();
        for &(bone, ref region) in &prominent {
            let center = (region.bounds.lo + region.bounds.hi) * 0.5;
            if selected.iter().any(|(_, b, _)| center.cmpge(b.lo).all() && center.cmple(b.hi).all()) {
                continue;
            }
            selected.push((bone, region.bounds, region.coverage()));
            if selected.len() == 5 {
                break;
            }
        }
        selected.sort_unstable_by_key(|v| v.0);
        prominent.sort_unstable_by_key(|v| v.0);
        self.occluders = prominent
            .into_iter()
            .map(|(bone, region)| (bone, region.bounds, region.coverage()))
            .collect();
        self.bones = joint
            .into_iter()
            .enumerate()
            .filter(|(_, b)| b.lo.x <= b.hi.x)
            .collect();
    }
    fn include_bones<'a>(&mut self, bones: impl Iterator<Item = &'a art::refinement::Bone>) {
        for &art::refinement::Bone(joint, lo, hi) in bones {
            let own = Bounds { lo: lo.into(), hi: hi.into() };
            match self.bones.binary_search_by_key(&(joint as usize), |b| b.0) {
                Ok(k) => self.bones[k].1.union(own),
                Err(k) => self.bones.insert(k, (joint as usize, own)),
            }
        }
    }
    /// `joints` are those of the piece's skin, in the world.
    fn in_world(&self, model: Mat4, joints: Option<&[Option<Mat4>]>, offset: Option<Bounds>) -> Bounds {
        let Some(joints) = joints else {
            return self.rest.displaced(offset).transform(model);
        };
        let mut bounds = Bounds::default();
        for &(bone, b) in &self.bones {
            if let Some(joint) = joints[bone] {
                bounds.union(b.displaced(offset).transform(joint));
            }
        }
        if bounds.lo.x > bounds.hi.x {
            let at = model.w_axis.truncate();
            bounds = Bounds { lo: at, hi: at };
        }
        bounds
    }
}
struct SourceModel {
    /// The roots of the fixed scene that use this model, in scene order.
    roots: Vec<usize>,
    samples:samples::Samples,
    volume: Vec<Volume>,
    /// Where the ranges of its pieces start in the index buffer. `None` until
    /// the model's own page is in, zero for a model of the foundation.
    base: Option<u32>,
    loaded: Option<u32>,
}
struct PieceMaterial {
    id: Option<String>,
    fallback_master_id: u32,
    programmable: bool,
    has_vertex: bool,
    max_displacement: f32,
    blend: Option<world::materials::BlendMode>,
    cutoff: f32,
    flags: u32,
    surface_layer: Option<(u32, [f32; 3], f32)>,
    from_slot_map: bool,
    color: Option<[f32; 3]>,
    roughness: Option<f32>,
    metallic: Option<f32>,
    opacity: Option<f32>,
    emission: Option<f32>,
    wetness: Option<f32>,
    repeat: Option<f32>,
    shading: Option<world::shading::Shading>,
}

fn surface_layer_info(surface: &material::Layer) -> (u32, [f32; 3], f32) {
    let cutoff = if surface.flags & material::ALPHA != 0 {
        if surface.flags & material::CUTOUT != 0 {
            material::cutoff(surface.flags)
        } else {
            0.4
        }
    } else {
        0.0
    };
    (surface.slot, surface.average.unwrap_or([1.; 3]), cutoff)
}

fn resolve_slot_material_id<'a>(
    map: &'a BTreeMap<String, String>,
    piece_index: usize,
    material_name: Option<&str>,
) -> Option<&'a str> {
    if map.is_empty() {
        return None;
    }
    let mut out = map.get("*").map(String::as_str);
    let mut idx_buf = [0u8; 20];
    let idx_str = {
        use std::io::Write;
        let mut cursor = std::io::Cursor::new(&mut idx_buf[..]);
        let _ = write!(cursor, "{piece_index}");
        let len = cursor.position() as usize;
        std::str::from_utf8(&idx_buf[..len]).unwrap_or("")
    };
    if let Some(by_idx) = map.get(idx_str) {
        out = Some(by_idx.as_str());
    }
    if let Some(name) = material_name
        && let Some(by_name) = map.get(name)
    {
        out = Some(by_name.as_str());
    }
    out
}

impl PieceMaterial {
    /// Drawn by a program that blends with what lies behind it. Its opacity is
    /// known only per pixel, and what its vertices carry need not be a colour,
    /// so it neither stops bounced light nor returns any.
    fn sheer(&self) -> bool {
        self.programmable && self.blend == Some(world::materials::BlendMode::Translucent)
    }
}

fn resolve_piece_materials(
    v_material: Option<&str>,
    v_materials: &BTreeMap<String, String>,
    model: &Model,
    project: &Project,
    manifest: &Manifest,
) -> Result<Vec<Option<PieceMaterial>>, String> {
    let masters = world::materials::master_indices(project);
    let mut out = Vec::with_capacity(model.pieces.len());
    for (i, piece) in model.pieces.iter().enumerate() {
        let from_slot = resolve_slot_material_id(v_materials, i, piece.material_name.as_deref());
        let (eff_id, from_slot_map, strict_surface) = if let Some(id) = from_slot {
            (Some(id), true, true)
        } else if let Some(id) = v_material {
            (Some(id), false, true)
        } else if let Some(id) = piece.material.material_ref.as_deref() {
            (Some(id), false, false)
        } else {
            (None, false, false)
        };
        let Some(id) = eff_id else {
            out.push(None);
            continue;
        };
        if let Some(resolved) = world::materials::resolve(project, id) {
            let surface_layer = resolved.base_surface.and_then(|surf_id| {
                manifest
                    .materials
                    .iter()
                    .find(|m| m.id == surf_id)
                    .map(surface_layer_info)
            });
            let programmable = resolved.is_programmable();
            let fallback_master_id = if programmable {
                masters.get(resolved.master_id).copied().unwrap_or(0)
            } else {
                0
            };
            out.push(Some(PieceMaterial {
                id: Some(resolved.id.to_owned()),
                fallback_master_id,
                programmable,
                has_vertex: resolved.has_vertex(),
                max_displacement: resolved.max_displacement_m.unwrap_or(0.0).max(0.0),
                blend: Some(resolved.blend),
                cutoff: resolved.cutoff,
                flags: crate::materials::custom::material_flags(&resolved)
                    | crate::materials::custom::scene_flags(project, resolved.master),
                surface_layer,
                from_slot_map,
                color: resolved.color.map(|hex| linear(to_rgb(hex)).to_array()),
                roughness: resolved.roughness,
                metallic: resolved.metallic,
                opacity: resolved.opacity,
                emission: resolved.emission,
                wetness: resolved.wetness,
                repeat: resolved.repeat,
                shading: resolved.shading,
            }));
        } else if let Some(surface) = manifest.materials.iter().find(|m| m.id == id) {
            if from_slot_map {
                out.push(Some(PieceMaterial {
                    id: None,
                    fallback_master_id: 0,
                    programmable: false,
                    has_vertex: false,
                    max_displacement: 0.0,
                    blend: None,
                    cutoff: 0.0,
                    flags: 0,
                    surface_layer: Some(surface_layer_info(surface)),
                    from_slot_map: true,
                    color: None,
                    roughness: None,
                    metallic: None,
                    opacity: None,
                    emission: None,
                    wetness: None,
                    repeat: None,
                    shading: None,
                }));
            } else {
                out.push(None);
            }
        } else if strict_surface {
            return Err("model surface missing".into());
        } else {
            out.push(None);
        }
    }
    Ok(out)
}

/// Up to this many metres from the eye the nodes of a model move in the
/// traced scene in every frame.
const TRACED_NODES_NEAR: f32 = 48.;

struct Part {
    slot: usize,
    part_key: u32,
    cluster_jobs:Vec<Option<usize>>,
    primary: bool,
    imported: bool,
    local: Mat4,
    /// Its place in the atlas of baked light, or 0, and where each of its
    /// pieces stood when that was made.
    place: u32,
    baked_at: Vec<Mat4>,
    casts: bool,
    shadow_only: bool,
    decals: bool,
    /// Metres to add to the distance by which its see-through pieces are sorted.
    sort_offset: f32,
    gi: bool,
    viewmodel: bool,
    section_mask: u32,
    finish: Finish,
    wetness: Option<f32>,
    emission: f32,
    explicit_roughness: bool,
    explicit_metallic: bool,
    explicit_emission: bool,
    explicit_repeat: bool,
    override_layer: Option<u32>,
    visual_material: Option<String>,
    visual_materials: BTreeMap<String, String>,
    piece_materials: Vec<Option<PieceMaterial>>,
    rtt_slot: Option<u32>,
    speed: f32,
    looping: bool,
    clip: Option<usize>,
    pose: Pose,
    clock: Option<ClipTime>,
    previous_joints: Vec<Mat4>,
    debris: Option<scenery::Slot>,
    previous_morphs: MorphWeights,
    previous: Vec<Mat4>,
    glow: Vec<GlowWatch>,
    drawn: bool,
    high: bool,
    /// The level on the detail page that is drawn while `high`.
    step: u8,
    /// How far hair that has both forms has turned from cards to strands.
    tress: f32,
    /// Pieces whose triangles the traced scene holds.
    traced: Vec<bool>,
    /// The trees of those pieces, for dynamic TLAS refit.
    trees: Vec<traced::TracedTree>,
    /// Of each piece the two shared trees and the one of its node, as numbers
    /// in `trees`. No such tree has the largest number.
    cover: Vec<[u16; 3]>,
    /// The nodes in shared trees, where these have them, and whether clips
    /// move them.
    rest_nodes: Vec<(usize, Mat4, bool)>,
    /// Whether the model has nodes, which place its trees.
    on_nodes: bool,
    /// Per-joint `(joint_index, traced_slot)` dynamic TLAS slots for `Form::Broken` parts so
    /// standing, falling, and resting building pieces cast real-time traced GI/reflections/shadows.
    broken_traced: Vec<(usize, usize)>,
    /// Last `(traced_sent, pieces_version, active)` sent for `broken_traced` (0 updates at rest).
    broken_told: Option<(u64, u64, bool)>,
    /// Rigid shadow fingerprint from the previous frame for driven parts, and
    /// frames remaining in the dynamic shadow bucket after a change.
    last_shadow_stamp: u64,
    last_non_lod_stamp: u64,
    dynamic_ttl: u8,
    dynamic_reason: crate::shadow_attribution::CasterReasons,
    /// The frame that last had a piece of it among the moving casters of the sun, or 0.
    moved: u32,
    /// Whether the two stamps were taken since the actor came to rest.
    stamped: bool,
    rest: Option<Box<rest::Rest>>,
    paints: paint::Paints,
    /// What it keeps while it is not posed for every picture.
    held: Option<Box<beat::Held>>,
    /// Whether its cloth and hair move on their own: see `drapes`.
    draped: bool,
    /// Whether its glass bends the scene.
    refracts: bool,
    /// What the traced scene was told since the actor came to rest, and the
    /// value of `Planner::traced_sent` then.
    told: Option<(u64, bool)>,
    /// The state of a breakable model that it shows, see `world::visual::Form`.
    form: Option<Form>,
    /// Since it is not shown, the value of `Planner::traced_sent` at the start.
    gone: Option<u64>,
    /// Per piece, whether lamps keep it in their shadow depth.
    stirs: Vec<Stir>,
}
impl Part {
    /// Whether it shows in this state of the model.
    fn stands(&self, state: &world::Presentation) -> bool {
        self.shows() && world::visual::Pieces::shows(state.pieces.as_ref(), self.form)
    }
    /// Whether it keeps its pose in this picture. One out of view does so as well.
    fn keeps(&self, beat: &beat::Beat) -> bool {
        beat.holds && self.held.is_some()
    }
    /// Whether a tree that the traced scene shows holds a piece.
    fn covers(&self, i: usize) -> bool {
        self.cover[i].iter().any(|&t| self.trees.get(usize::from(t)).is_some_and(|t| t.active))
    }
    /// Forget how it was drawn while it is not. All of this holds until it shows again, once the
    /// traced scene has heard of it, which is what this answers.
    fn withdraw(&mut self, controlled: bool, sent: u64, updates: &mut Vec<crate::traced::DynamicUpdate>) -> bool {
        if *self.gone.get_or_insert(sent) < sent {
            return true;
        }
        self.drawn = false;
        self.held = None;
        self.last_shadow_stamp = 0;
        self.last_non_lod_stamp = 0;
        self.dynamic_ttl = 0;
        self.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
        if controlled || self.on_nodes {
            for tree in &mut self.trees {
                tree.active = false;
                updates.push(crate::traced::DynamicUpdate { slot: tree.slot, world: Mat4::IDENTITY, tint: Vec3::ONE, emission: 0., active: false });
            }
        }
        if !self.broken_traced.is_empty() {
            self.broken_told = None;
            for &(_, slot) in &self.broken_traced {
                updates.push(crate::traced::DynamicUpdate { slot, world: Mat4::IDENTITY, tint: Vec3::ONE, emission: 0., active: false });
            }
        }
        false
    }
}
/// What the last picture showed of a part, for the motion in the next one.
struct Shown {
    pose: [Vec<Mat4>; 2],
    morphs: [MorphWeights; 2],
    pieces: Vec<Mat4>,
    clock: Option<ClipTime>,
    drawn: bool,
}
impl Shown {
    fn of(part: &Part) -> Self {
        Self {
            pose: [part.pose.joints.clone(), part.previous_joints.clone()],
            morphs: [part.pose.morphs.clone(), part.previous_morphs.clone()],
            pieces: part.previous.clone(),
            clock: part.clock.clone(),
            drawn: part.drawn,
        }
    }
    fn restore(self, part: &mut Part) {
        [part.pose.joints, part.previous_joints] = self.pose;
        [part.pose.morphs, part.previous_morphs] = self.morphs;
        part.previous = self.pieces;
        part.clock = self.clock;
        part.drawn = self.drawn;
        // Whoever is hidden in the next picture has to say so once more.
        part.gone = None;
    }
}
/// How often a piece has lately changed what a lamp sees of it.
/// Whether cloth or hair so many pixels across moves on its own. A smaller one
/// takes as long to simulate as any other and moves by a few pixels. It
/// hangs from its bones until the camera comes closer.
fn drapes(px: f32, before: bool) -> bool {
    px >= if before { 24. } else { 32. }
}
/// Whether the glass of a model so many pixels across bends and blurs what is behind it. That
/// takes a copy of the whole picture and of its blurred levels. The panes of a smaller model
/// shift it by less than a pixel.
fn refracts(px: f32, before: bool) -> bool {
    px >= if before { 48. } else { 64. }
}
/// How far limbs, loose pieces and cloth may get in one frame, in metres. Only
/// the pace at which small shadows of lamps follow them depends on it.
const STRIDE: f32 = 0.1;
/// How far a surface within `radius` of a rigid model got at most.
fn travelled(from: Mat4, to: Mat4, radius: f32) -> f32 {
    let turn = [(from.x_axis, to.x_axis), (from.y_axis, to.y_axis), (from.z_axis, to.z_axis)];
    let turn = turn.map(|(a, b)| (a - b).length() / b.length().max(1e-6)).into_iter().fold(0f32, f32::max);
    (from.w_axis - to.w_axis).length() + 2. * turn * radius
}
#[derive(Clone, Copy, Default)]
struct Stir {
    stamp: u64,
    heat: u8,
}
impl Stir {
    /// Three changes within a quarter of a second, which no change of detail
    /// or single jump makes.
    const MOVES: u8 = 32;
    /// Whether the piece moves. From then on it does, also while it rests:
    /// resting costs nothing, and taking it back into the kept depth would
    /// outdate every face it reaches at once.
    fn moves(&mut self, stamp: u64) -> bool {
        let changed = self.stamp != 0 && self.stamp != stamp;
        self.stamp = stamp;
        if self.heat < Self::MOVES {
            self.heat = if changed { self.heat + 15 } else { self.heat.saturating_sub(1) };
        }
        self.heat >= Self::MOVES
    }
}
/// Whether anything from an entity up to its root moves it. The way up has an
/// end: `placement::Anchor` refuses a loop first.
fn movable<'a>(entity: &'a world::Entity, by_id: impl Fn(&str) -> Option<&'a world::Entity>) -> bool {
    let mut current = Some(entity);
    while let Some(e) = current {
        if e.components.driver.is_some() {
            return true;
        }
        if let Some(body) = &e.components.body
            && body.kind != world::physics::BodyKind::Static
        {
            return true;
        }
        current = e.parent.as_deref().and_then(&by_id);
    }
    false
}
struct Root {
    id: String,
    pose_hint: usize,
    tag: u32,
    controller: Option<String>,
    movable: bool,
    relative: Mat4,
    fallback: Mat4,
    visible: bool,
    /// Set for a root that a streamed cell owns.
    home: Option<cells::Home>,
    parts: Vec<Part>,
    /// How it looked in the last frame, when that can be told from numbers.
    look: Option<rest::Look>,
    /// What its pieces are painted for.
    dress: Option<paint::Dress>,
    beat: beat::Beat,
    /// Whether nothing of it shows, and so none of its decals.
    hidden: bool,
    /// Whether all of its parts are withdrawn and the traced scene has heard of it.
    gone: bool,
    /// Whether it has a skeleton that `ready::Ready` poses.
    rigged: bool,
    /// Whether a part shows the pieces of a broken model, and whether it is
    /// broken now.
    breaks: bool,
    broken: bool,
    /// Last evaluated root parent matrix, used for bone-attached and local-space decals.
    last_parent: Mat4,
    /// Where a hand holds it in the editor.
    hand: Option<Box<Mat4>>,
    /// Whether a hand or a live change has moved it since the scene was made.
    placed: bool,
}
impl Root {
    fn new(p: &Project, entity: &world::Entity, tag: u32) -> Result<Self, String> {
        let placement::Anchor{controller,relative,fallback,visible}=placement::Anchor::new(p,entity)?;
        let movable = controller.is_some() && movable(entity, |id| p.by_id(id));
        Ok(Self {
            id: entity.id.clone(),
            pose_hint: usize::MAX,
            tag,
            controller,
            movable,
            relative,
            fallback,
            visible,
            home: None,
            parts: vec![],
            look: None,
            dress: None,
            beat: Default::default(),
            hidden: false,
            gone: false,
            rigged: false,
            breaks: false,
            broken: false,
            last_parent: fallback,
            hand: None,
            placed: false,
        })
    }
    /// The actor of an entity with all of its parts.
    fn of(p: &Project, entity: &world::Entity, tag: u32, manifest: &Manifest, rtt_slots: &BTreeMap<&str, u32>,
        slots: &mut dyn FnMut(&Visual) -> Option<u32>) -> Result<Self, String> {
        let mut root = Self::new(p, entity, tag)?;
        let v = entity.components.visual.as_ref().ok_or("an actor without a look")?;
        root.attach(v, p, manifest, rtt_slots, slots, Mat4::IDENTITY, 1., true, false, true, 0., true, false, false, true, None, "Visual")?;
        Ok(root)
    }
    #[allow(clippy::too_many_arguments)]
    fn attach(
        &mut self,
        v: &Visual,
        project: &Project,
        manifest: &Manifest,
        rtt_slots: &BTreeMap<&str, u32>,
        slots: &mut dyn FnMut(&Visual) -> Option<u32>,
        parent: Mat4,
        alpha: f32,
        casts: bool,
        shadow_only: bool,
        decals: bool,
        sort_offset: f32,
        gi: bool,
        viewmodel: bool,
        viewmodel_shadow: bool,
        root: bool,
        form: Option<Form>,
        path: &str,
    ) -> Result<(), String> {
        if !root && !v.visible && self.home.is_some() {
            return Ok(());
        }
        let local = placement::local(parent,v);
        let alpha = if root || v.visible {
            alpha * v.opacity
        } else {
            0.
        };
        let viewmodel = viewmodel || v.viewmodel;
        let viewmodel_shadow = viewmodel_shadow || v.viewmodel_shadow;
        let casts = casts && v.casts_shadow;
        let shadow_only = shadow_only || v.shadow_only;
        let decals = decals && v.receives_decals;
        let sort_offset = sort_offset + v.sort_offset;
        let gi = gi && v.gi && !shadow_only;
        let form = v.form.or(form);
        self.breaks |= form == Some(Form::Broken);
        if v.kind != "group" {
            let slot = slots(v).ok_or("missing visual slot")? as usize;
            let model = manifest
                .visuals
                .models
                .get(slot)
                .ok_or("invalid visual slot")?;
            if model.source != v.asset.as_deref().unwrap_or(&v.kind) {
                return Err("visual slot identity mismatch".into());
            }
            let local = placement::fit(local,v.size,model.correction.as_ref());
            if !local.is_finite() {
                return Err("nonfinite model placement".into());
            }
            let layer = match v.material.as_deref() {
                Some(id) if world::materials::resolve(project, id).is_some() => None,
                Some(id) => Some(
                    manifest
                        .materials
                        .iter()
                        .find(|m| m.id == id)
                        .ok_or("model surface missing")?,
                ),
                None => None,
            };
            let piece_materials = resolve_piece_materials(
                v.material.as_deref(),
                &v.materials,
                model,
                project,
                manifest,
            )?;
            let mut material = Finish {
                color: linear(to_rgb(&v.color)).extend(alpha).to_array(),
                roughness: v.roughness,
                metallic: v.metallic,
                shading: v.shading,
                texture: layer.map(|m| m.slot),
                repeat: v.repeat,
                wetness: v.wetness.unwrap_or(1.),
                ..Default::default()
            };
            if let Some(surface) = layer {
                material.roughness = 1.;
                material.metallic = 1.;
                material.average = surface.average.unwrap_or([1.; 3]);
                if surface.flags & material::ALPHA != 0 {
                    material.cutoff = if surface.flags & material::CUTOUT != 0 {
                        material::cutoff(surface.flags)
                    } else {
                        0.4
                    };
                }
            }
            let clip = v
                .clip
                .as_ref()
                .map(|key| {
                    model
                        .rig
                        .clips
                        .iter()
                        .position(|c| &c.name == key)
                        .ok_or("missing visual clip")
                })
                .transpose()?;
            let rtt_slot = v
                .render_target
                .as_deref()
                .map(|id| {
                    rtt_slots
                        .get(id)
                        .copied()
                        .ok_or_else(|| format!("missing renderTarget {id}"))
                })
                .transpose()?;
            self.parts.push(Part {
                slot,
                part_key: world::plugin::entity_key(path),
                cluster_jobs:vec![],
                primary: root,
                imported: v.kind == "model",
                local,
                place: 0,
                baked_at: vec![],
                casts: if viewmodel { viewmodel_shadow && casts } else { casts },
                shadow_only,
                decals,
                sort_offset,
                gi: if viewmodel { false } else { gi },
                viewmodel,
                section_mask: v.section_mask,
                finish: material,
                wetness: v.wetness,
                emission: v.emission,
                explicit_roughness: (v.roughness - 0.55).abs() >= 1e-6,
                explicit_metallic: v.metallic != 0.0,
                explicit_emission: v.emission != 0.0,
                explicit_repeat: (v.repeat - 1.0).abs() >= 1e-6,
                override_layer: layer.map(|m| m.slot),
                visual_material: v.material.clone(),
                visual_materials: v.materials.clone(),
                piece_materials,
                rtt_slot,
                form,
                gone: None,
                speed: v.speed,
                looping: v.looping,
                clip,
                pose: Pose::default(),
                clock: None,
                previous_joints: vec![],
                debris: None,
                previous_morphs: Default::default(),
                previous: vec![Mat4::IDENTITY; model.pieces.len()],
                glow: vec![GlowWatch::default(); model.pieces.len()],
                drawn: false,
                high: false,
                step: 0,
                tress: 0.,
                traced: vec![],
                trees: vec![],
                cover: vec![],
                rest_nodes: vec![],
                on_nodes: false,
                broken_traced: vec![],
                broken_told: None,
                last_shadow_stamp: 0,
                last_non_lod_stamp: 0,
                dynamic_ttl: 0,
                dynamic_reason: crate::shadow_attribution::CasterReasons::EMPTY,
                moved: 0,
                stamped: false,
                rest: None,
                paints: Default::default(),
                held: None,
                draped: false,
                refracts: false,
                told: None,
                stirs: vec![Stir::default(); model.pieces.len()],
            });
        }
        for (i, child) in v.parts.iter().enumerate() {
            self.attach(child, project, manifest, rtt_slots, slots, local, alpha, casts, shadow_only, decals, sort_offset, gi, viewmodel, viewmodel_shadow, false, form, &format!("{path}.parts.{i}"))?
        }
        Ok(())
    }
}
#[derive(Clone, Debug)]
pub(crate) struct Draw {
    pub indices: Range<u32>,
    pub instances: Range<u32>,
    pub masked: bool,
    pub custom_master: u32,
    /// Whether its custom material brings its own light.
    pub unlit: bool,
    /// Whether a transparent one shows a blurred copy of what lies behind it.
    pub frosted: bool,
    /// Whether it refracts what lies behind it, from anywhere in the picture.
    pub glass: bool,
    pub program: Program,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct CustomRange {
    pub master: u32,
    pub program: Program,
    pub masked: bool,
    pub deferred: bool,
    /// Draws of whole pieces. Empty when only clustered placements look so.
    pub start: usize,
    pub end: usize,
    /// Whether clustered placements look so too.
    pub cuts: bool,
}
/// A clustered caster of a shadow map: what draws it and where its cut goes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CutDraw {
    /// The compiled material program, or 0 for the built-in one.
    pub master: u32,
    pub masked: bool,
    job: usize,
    instance: u32,
    /// Both as in `Pending`.
    reach: Vec4,
    half: Vec3,
}
/// Runs of draws that one pipeline takes.
fn cut_runs(draws: &[CutDraw]) -> impl Iterator<Item = &[CutDraw]> {
    draws.chunk_by(|a, b| (a.master, a.masked) == (b.master, b.masked))
}
/// The same while its shadow maps are being gathered.
#[derive(Clone, Copy)]
struct CutCaster {
    master: u32,
    masked: bool,
    job: usize,
    /// Its row in the frame's instances.
    object: u32,
    matrix: Mat4,
    wind: bool,
    /// Indices of its coarsest level, the least it can draw.
    least: u32,
    /// The cascades that keep its depth and those that draw it every time.
    masks: [u8; 2],
    /// Whether lamps in reach draw it.
    lamps: bool,
    reach: Vec4,
    half: Vec3,
}
impl CustomRange {
    fn style(&self) -> crate::refinement::Style {
        crate::refinement::Style { program: self.program as u32, master: self.master, masked: self.masked, deferred: self.deferred }
    }
}

/// Returns `true` when `shading` uses a composable Substrate feature that is
/// not packed into the 256-bit thin custom G-buffer (tinted sheen/coat slabs,
/// non-default clearcoat IOR, reduced coat normal scale, or procedural layer
/// blend masks), routing the piece to the forward `solid` fallback.
pub(crate) fn has_non_deferred_slab(shading: world::shading::Shading) -> bool {
    if shading.blend_mask.is_some() {
        return true;
    }
    if shading.family == world::shading::Family::Clearcoat
        && shading.weight > 0.0
        && (shading.ior - 1.5).abs() > 1e-3
    {
        return true;
    }
    if let Some(c) = shading.coat.filter(|c| c.weight > 0.0) {
        if (c.ior - 1.5).abs() > 1e-3
            || c.tint
                .is_some_and(|t| t[0] < 0.999 || t[1] < 0.999 || t[2] < 0.999)
            || c.normal_scale.is_some_and(|s| s < 0.999)
        {
            return true;
        }
    }
    if let Some(s) = shading.sheen.filter(|s| s.weight > 0.0) {
        if s.color[0] < 0.999 || s.color[1] < 0.999 || s.color[2] < 0.999 {
            return true;
        }
    }
    false
}
/// The forward programs that draw opaque model pieces, in drawing order.
/// Each holds only the shading its pieces need: one that held all of it
/// would run slower on every surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Program {
    /// Every family but skin, hair and eyes, without a relief map or a coat.
    #[default]
    Plain = 0,
    /// Pieces with a relief map, and eyes.
    Deep = 1,
    /// Skin.
    Living = 2,
    /// Hair. What skin and hair need is large, and little of it is the same.
    Hair = 3,
    /// Any other piece under a clear coat, which reflects everything again.
    Coat = 4,
}
impl Program {
    pub const ALL: [Self; 5] = [Self::Plain, Self::Deep, Self::Living, Self::Hair, Self::Coat];
    /// The program for a family, whether its colour map has a relief map, and
    /// whether it wears a coat.
    pub fn of(family: usize, relief: bool, coat: bool) -> Self {
        match family {
            3 => Self::Living,
            4 => Self::Hair,
            7 => Self::Deep,
            _ if relief => Self::Deep,
            _ if coat => Self::Coat,
            _ => Self::Plain,
        }
    }
}
/// The number by which a see-through piece is sorted, from the square of its
/// distance and the metres to add to it. A piece may end up behind the eye.
fn sorted_at(squared: f32, offset: f32) -> f32 {
    if offset == 0. {
        return squared;
    }
    let at = squared.sqrt() + offset;
    at * at.abs()
}
/// One draw of a piece in one list. Most pieces are in several, and sorting
/// moves the rows, so the instance itself stays in one place.
#[derive(Clone, Copy, Default)]
struct Pending {
    start: u32,
    count: u32,
    distance: f32,
    /// Its row in the frame's instances.
    object: u32,
    /// Whether it shows a blurred copy of what lies behind it.
    frosted: bool,
    glass: bool,
    /// The forward program that shades the piece when it is opaque.
    program: Program,
    /// Whether the piece can discard fragments in the coverage prepass
    /// (alpha cutoff, hair strands, or low-alpha vertex colours).
    masked: bool,
    /// Whether this custom opaque draw is eligible for the Phase 3 thin G-buffer pass.
    deferred: bool,
    /// 0 for built-in pipelines, 1..=N for a compiled programmable Master Material.
    custom_master: u32,
    /// Whether that material brings its own light.
    unlit: bool,
    /// Centre and radius of what it can cover. The radius is negative for a
    /// piece that lamps draw over their kept depth because it moves.
    reach: Vec4,
    /// Half the size of the box around that centre, of a piece that casts.
    half: Vec3,
    /// Of an opaque piece in view, its place in the planner's `boxes`.
    boxed: u32,
    /// A closed piece of glass, whose far faces draw before the near ones.
    faces: bool,
}
impl Pending {
    /// Where a solid piece goes in its batch: by its program, whether it has
    /// holes, its mesh, its distance and `at`, its place in the list. One number
    /// sorts faster than one field after the other.
    fn order(&self, at: usize) -> u128 {
        debug_assert!(self.custom_master < 1 << 24);
        let kind = u32::from(self.custom_master != 0) << 29
            | u32::from(!self.deferred) << 28
            | self.custom_master << 4
            | (self.program as u32) << 1
            | u32::from(self.masked);
        // These bits have the order of `f32::total_cmp`.
        let near = self.distance.to_bits() as i32;
        let near = (near ^ ((near >> 31) as u32 >> 1) as i32) as u32 ^ 1 << 31;
        u128::from(kind) << 96 | u128::from(self.start) << 64 | u128::from(near) << 32 | at as u128
    }
}
#[derive(Default)]
struct Batch {
    pending: Vec<Pending>,
    draws: Vec<Draw>,
    /// Built-in (`custom_master == 0`) draws occupy `0..builtin_end`.
    builtin_end: usize,
    /// Where built-in opaque draws of each program begin within `0..builtin_end`.
    /// Each program's draws end where the next one's begin; the last ends at `builtin_end`.
    starts: [usize; Program::ALL.len()],
    /// Contiguous ranges within `builtin_end..draws.len()` partitioned with
    /// deferred ranges in `0..custom_gbuf_end` and forward ranges in `custom_gbuf_end..`.
    custom_ranges: Vec<CustomRange>,
    custom_gbuf_end: usize,
    /// Of a batch that lamps draw from, the centre and radius of each
    /// instance, beginning with the one `reach_start` names.
    reach: Option<Vec<Vec4>>,
    reach_start: usize,
    /// The box of each of them, unless they are transparent.
    halves: Vec<Vec3>,
    /// Of the pieces in view, `Pending::boxed` of each instance.
    boxed: Option<Vec<u32>>,
    /// While it compiles: `Pending::order` of each piece, and of each group with
    /// one mesh where it goes and which of the pieces it has.
    order: Vec<u128>,
    groups: Vec<(u128, usize, usize)>,
}
impl Batch {
    fn clear(&mut self) {
        self.pending.clear();
        self.draws.clear();
        self.builtin_end = 0;
        self.starts = Default::default();
        self.custom_ranges.clear();
        self.custom_gbuf_end = 0;
    }
    fn compile(&mut self, objects: &[Object], instances: &mut Vec<Object>, transparent: bool) {
        self.draws.clear();
        self.builtin_end = 0;
        self.starts = Default::default();
        self.custom_ranges.clear();
        self.custom_gbuf_end = 0;
        if transparent {
            // Sort strictly back-to-front by distance; merge ONLY adjacent draws
            // that share mesh range, program and custom_master so transparent custom
            // materials never violate depth compositing order.
            self.pending
                .sort_by(|a, b| b.distance.total_cmp(&a.distance));
            if let Some(reach) = &mut self.reach {
                reach.clear();
                // One for each instance below.
                reach.extend(self.pending.iter().flat_map(|item| std::iter::repeat_n(item.reach, 1 + usize::from(item.faces))));
            }
            for item in self.pending.drain(..) {
                let start = instances.len() as u32;
                let object = objects[item.object as usize];
                for side in if item.faces { &[FAR_FACES, NEAR_FACES][..] } else { &[0] } {
                    let mut object = object;
                    object.custom_mat[2] |= side;
                    instances.push(object);
                }
                let end = instances.len() as u32;
                if let Some(last) = self.draws.last_mut() {
                    if last.indices.start == item.start && last.custom_master == item.custom_master && last.unlit == item.unlit && last.program == item.program {
                        last.instances.end = end;
                        last.frosted |= item.frosted;
                        last.glass |= item.glass;
                        continue;
                    }
                }
                self.draws.push(Draw {
                    indices: item.start..item.start + item.count,
                    instances: start..end,
                    masked: item.masked,
                    custom_master: item.custom_master,
                    unlit: item.unlit,
                    frosted: item.frosted,
                    glass: item.glass,
                    program: item.program,
                });
            }
            self.builtin_end = self.draws.len();
            self.starts = [self.draws.len(); Program::ALL.len()];
            self.starts[0] = 0;
            return;
        }
        // Partition built-in (`custom_master == 0`) first, then deferred custom
        // ranges (`deferred == true`), then forward custom ranges (`deferred == false`).
        // Within each `(deferred, custom_master, program, masked)`, group identical
        // index ranges so different `MaterialInstance`s of the same Master merge
        // into 1 instanced draw, ordered front-to-back by nearest distance.
        self.reach_start = instances.len();
        if let Some(reach) = &mut self.reach {
            reach.clear();
            self.halves.clear();
        }
        if let Some(boxed) = &mut self.boxed {
            boxed.clear();
        }
        self.order.clear();
        self.order.extend(self.pending.iter().enumerate().map(|(at, p)| p.order(at)));
        world::parallel::par_sort_by(&mut self.order, 4096, u128::cmp);
        self.groups.clear();
        for (at, &order) in self.order.iter().enumerate() {
            if at == 0 || self.order[at - 1] >> 64 != order >> 64 {
                // The nearest piece of a mesh says where all of them go.
                let (kind, start, near) = (order >> 96, order >> 64 & 0xffff_ffff, order >> 32 & 0xffff_ffff);
                self.groups.push((kind << 64 | near << 32 | start, at, at));
            }
            if let Some(group) = self.groups.last_mut() {
                group.2 = at + 1;
            }
        }
        self.groups.sort_unstable_by_key(|g| g.0);
        let mut program = Program::Plain;
        let mut finished_builtin = false;
        for &(_, begin, end) in &self.groups {
            let all = self.order[begin..end].iter().map(|&order| &self.pending[order as u32 as usize]);
            let &Pending { deferred, custom_master: master, program: prog, masked, start: first_index, count, .. } = all.clone().next().unwrap();
            if master == 0 {
                if prog != program {
                    for p in program as usize + 1..=prog as usize {
                        self.starts[p] = self.draws.len();
                    }
                    program = prog;
                }
            } else if !finished_builtin {
                self.builtin_end = self.draws.len();
                for p in program as usize + 1..Program::ALL.len() {
                    self.starts[p] = self.builtin_end;
                }
                finished_builtin = true;
            }
            let inst_start = instances.len() as u32;
            instances.extend(all.clone().map(|item| objects[item.object as usize]));
            if let Some(reach) = &mut self.reach {
                reach.extend(all.clone().map(|item| item.reach));
                self.halves.extend(all.clone().map(|item| item.half));
            }
            if let Some(boxed) = &mut self.boxed {
                boxed.extend(all.map(|item| item.boxed));
            }
            let draw_idx = self.draws.len();
            self.draws.push(Draw {
                indices: first_index..first_index + count,
                instances: inst_start..instances.len() as u32,
                masked,
                custom_master: master,
                unlit: false,
                frosted: false, glass: false,
                program: prog,
            });
            if master != 0 {
                if let Some(last) = self.custom_ranges.last_mut()
                    && last.master == master
                    && last.deferred == deferred
                    && last.program == prog
                    && last.masked == masked
                    && last.end == draw_idx
                {
                    last.end = draw_idx + 1;
                } else {
                    self.custom_ranges.push(CustomRange {
                        master,
                        program: prog,
                        masked,
                        deferred,
                        start: draw_idx,
                        end: draw_idx + 1,
                        cuts: false,
                    });
                }
            }
        }
        self.custom_gbuf_end = self.custom_ranges.iter().take_while(|r| r.deferred).count();
        if !finished_builtin {
            self.builtin_end = self.draws.len();
            for p in program as usize + 1..Program::ALL.len() {
                self.starts[p] = self.builtin_end;
            }
        }
        self.pending.clear();
    }
    /// Let the clustered placements of each `(program, range)` share the
    /// passes of the whole pieces that are drawn by the same pipelines.
    fn join_cuts(&mut self, cuts: &mut Vec<CustomRange>) {
        for cut in cuts.drain(..) {
            match self.custom_ranges.iter_mut().find(|r| r.style() == cut.style()) {
                Some(range) => range.cuts = true,
                None => self.custom_ranges.push(cut),
            }
        }
        self.custom_ranges.sort_by_key(|r| (!r.deferred, r.master, r.program, r.masked));
        self.custom_gbuf_end = self.custom_ranges.iter().take_while(|r| r.deferred).count();
    }
    /// The runs of a draw's instances that touch the space of one lamp face,
    /// either those that move or those that don't.
    fn near<'a>(&'a self, draw: &Draw, volume: &'a crate::shadows::Volume, moving: bool) -> impl Iterator<Item = Range<u32>> + 'a {
        let reach = self.reach.as_deref().unwrap_or_default();
        let touches = move |i: &u32| {
            let i = *i as usize - self.reach_start;
            let Some((r, half)) = reach.get(i).zip(self.halves.get(i)) else { return !moving };
            r.w.is_sign_negative() == moving && volume.touches(r.truncate(), *half + 0.01)
        };
        let Range { start: mut at, end } = draw.instances;
        std::iter::from_fn(move || {
            let start = (at..end).find(&touches)?;
            at = (start..end).find(|i| !touches(i)).unwrap_or(end);
            Some(start..at)
        })
    }
    /// The built-in opaque draws of one program.
    fn of(&self, program: Program) -> &[Draw] {
        &self.draws[self.span_of(program)]
    }
    /// Where the draws that `of` gives lie among all.
    fn span_of(&self, program: Program) -> Range<usize> {
        let i = program as usize;
        self.starts[i]..if i + 1 < self.starts.len() { self.starts[i + 1] } else { self.builtin_end }
    }
    /// Either the built-in solid (`!masked`) or masked (`masked`) opaque draws of one program.
    fn slice(&self, program: Program, masked: bool) -> &[Draw] {
        &self.draws[self.span(program, masked)]
    }
    /// Where the draws that `slice` gives lie among all.
    fn span(&self, program: Program, masked: bool) -> Range<usize> {
        let all = self.span_of(program);
        let split = all.start + self.draws[all.clone()].partition_point(|d| !d.masked);
        if masked { split..all.end } else { all.start..split }
    }
}
#[derive(Default)]
struct Stats {
    /// Placements drawn as clusters, by the forward program each needs.
    /// Each program draws only its own placements from the shared cut.
    cut_programs: [usize; Program::ALL.len()],
    /// Clustered placements that a material program shades.
    custom_cuts: usize,
    /// Opaque pieces shaded by each program, those drawn as clusters included.
    programs: [usize; Program::ALL.len()],
    hidden: usize,
    visible: usize,
    submitted: usize,
    culled: usize,
    high: usize,
    triangles: usize,
    opaque_triangles: usize,
    transparent_triangles: usize,
    shadow_triangles: usize,
    shadow: usize,
    transparent: usize,
    surface_layers: usize,
    haze: usize,
    viewmodel_opaque: usize,
    viewmodel_transparent: usize,
    viewmodel_triangles: usize,
    /// Visible glass pieces in the transparent batch.
    refractive: usize,
    /// Visible transparent pieces that fade near the scene behind them.
    bending: usize,
    /// Glass with a rough layer, which reads blurred levels of the scene.
    frosted: usize,
    /// Widest mean scattering radius of visible skin, in pixels.
    flesh: f32,
    strand_px: f32,
    strand_parts: usize,
    strand_triangles: usize,
    families: [usize;8],
    skinned: usize,
    logical_joints: usize,
    sampled: usize,
    /// Poses kept from an earlier picture.
    held: usize,
    reused: usize,
    shared_palettes: usize,
    morph_controls: usize,
    morph_parts: usize,
    slab_rows: usize,
    missing_clips: usize,
    omitted_proxies: usize,
    fades: usize,
    layers: usize,
    look: usize,
    ik: usize,
    plants: usize,
    plant_error: f32,
    unresolved: usize,
}
impl Stats {
    /// Count what another list of pieces has as well.
    fn add(&mut self, o: &Self) {
        // Named one by one, so that a new number cannot be forgotten here.
        let Self {
            cut_programs, custom_cuts, programs, hidden, visible, submitted, culled, high,
            triangles, opaque_triangles, transparent_triangles, shadow_triangles, shadow,
            transparent, surface_layers, haze, viewmodel_opaque, viewmodel_transparent,
            viewmodel_triangles, refractive, bending, frosted, flesh, strand_px, strand_parts,
            strand_triangles, families, skinned, logical_joints, sampled, held, reused,
            shared_palettes, morph_controls, morph_parts, slab_rows, missing_clips,
            omitted_proxies, fades, layers, look, ik, plants, plant_error, unresolved,
        } = o;
        macro_rules! sum { ($($name:ident)*) => { $(self.$name += $name;)* } }
        macro_rules! most { ($($name:ident)*) => { $(self.$name = self.$name.max(*$name);)* } }
        macro_rules! each { ($($name:ident)*) => { $(self.$name.iter_mut().zip($name).for_each(|(a, b)| *a += b);)* } }
        sum!(custom_cuts hidden visible submitted culled high triangles opaque_triangles transparent_triangles shadow_triangles shadow transparent surface_layers haze viewmodel_opaque viewmodel_transparent viewmodel_triangles refractive bending frosted strand_parts strand_triangles skinned logical_joints sampled held reused shared_palettes morph_controls morph_parts slab_rows missing_clips omitted_proxies fades layers look ik plants unresolved);
        most!(flesh strand_px plant_error);
        each!(cut_programs programs families);
    }
}
#[derive(Clone, Copy, Default)]
enum ViewmodelSight {
    #[default]
    Inherit,
    Explicit([crate::rig::View; crate::lens::MAX_VIEWS], usize),
}
/// A piece as the path tracer needs it: drawn wherever it is, in view or not.
#[cfg(any(test, feature = "path-tracer"))]
#[derive(Clone, Copy)]
pub(crate) struct Gathered {
    pub object: Object,
    pub matrix: Mat4,
    pub start: u32,
    pub count: u32,
    /// Its row in the cluster hierarchy, which then replaces the range.
    pub job: Option<usize>,
    pub casts: bool,
    pub blend: bool,
    pub opacity: f32,
    pub cutoff: f32,
    pub family: u32,
    pub weight: f32,
    /// Where its baked light lies, or 0, and whether something moves it.
    pub place: u32,
    pub moves: bool,
}
struct Planner {
    /// Whether baked light holds as the frame is lit.
    lit: bool,
    /// Collects every piece of the next frame for the path tracer.
    #[cfg(any(test, feature = "path-tracer"))]
    gathered: Option<Vec<Gathered>>,
    #[cfg(any(test, feature = "path-tracer"))]
    gather_next: bool,
    demand: demand::Demand,
    jobs:Jobs,
    /// The looks of clustered placements that material programs shade.
    custom_cuts:Vec<CustomRange>,
    coverage: Vec<f32>,
    /// Which textures show leaves.
    leaves: Vec<bool>,
    cells: cells::Cells,
    pages: pages::Pages,
    /// Where the frame of a streamed world stands, in metres.
    frame: Option<[f64; 3]>,
    /// How far the origin of a streamed world has moved since the level opened.
    origin: Vec3,
    roots: Vec<Root>,
    names: names::Names,
    /// What a hand holds in the editor.
    grasp: Vec<placed::Held>,
    ready: ready::Ready,
    beats: beat::Beats,
    models: Vec<SourceModel>,
    keys: Tracks,
    opaque: Batch,
    viewmodel_opaque: Batch,
    viewmodel_transparent: Batch,
    viewmodel_sight: ViewmodelSight,
    viewmodel_preview: Option<Mat4>,
    has_viewmodels: bool,
    /// What each opaque piece in view can cover, as found and as drawn.
    boxes: Vec<crate::behind::Piece>,
    sorted_boxes: Vec<crate::behind::Piece>,
    /// Local shadow map casters (or fallback shadow list in unit tests).
    shadow: Batch,
    /// Frustum-culled per-cascade sun shadow batches, split into static and
    /// dynamic casters across all 5 sun cascades (near, far, dist0, dist1, detail).
    model_bias: f32,
    sun_frustums: Option<[crate::cascades::Frustum; crate::cascades::CASCADES]>,
    /// The frame, counted from one, to tell when a caster last moved.
    picture: u32,
    sun_static: [Batch; crate::cascades::CASCADES],
    sun_dynamic: [Batch; crate::cascades::CASCADES],
    /// Clustered casters of the sun, which draw a cut instead of a batch.
    cut_casters: Vec<CutCaster>,
    /// Those that this frame draws, by cascade, kept ones first.
    cut_draws: [[Vec<CutDraw>; 2]; crate::cascades::CASCADES],
    /// What the lamps with shadow maps reach. Unknown, they count casters near
    /// the eye.
    lamp_reach: Option<crate::nearby::Nearby>,
    /// The clustered casters of the lamp faces that this frame draws.
    lamp_cuts: Vec<CutDraw>,
    casts: Vec<crate::refinement::Cast>,
    /// See `Cuts::turn`.
    cut_detail: crate::shadows::Detail,
    sun_static_hash: [u64; crate::cascades::CASCADES],
    /// The same without what the detail level changes.
    sun_static_places: [u64; crate::cascades::CASCADES],
    sun_static_count: [u32; crate::cascades::CASCADES],
    sun_dynamic_hash: [u64; crate::cascades::CASCADES],
    sun_dynamic_count: [u32; crate::cascades::CASCADES],
    sun_wind_hash: [u64; crate::cascades::CASCADES],
    sun_non_wind_dynamic_hash: [u64; crate::cascades::CASCADES],
    sun_actions: [crate::cascades::Action; crate::cascades::CASCADES],
    /// What stands still in the wide sun maps, see sun_tiles.rs.
    stills: [Vec<crate::sun_tiles::Still>; crate::cascades::DISTANT],
    sun_drawn_parts: [usize; crate::cascades::CASCADES],
    sun_drawn_draws: [usize; crate::cascades::CASCADES],
    sun_piece_masks: Vec<(u8, u8)>,
    sun_unique_drawn: usize,
    collect_shadow_attribution: bool,
    sun_static_attr: [Vec<crate::shadow_attribution::RawCasterSubmission>; crate::cascades::CASCADES],
    sun_dynamic_attr: [Vec<crate::shadow_attribution::RawCasterSubmission>; crate::cascades::CASCADES],
    sun_committed_attr: Vec<crate::shadow_attribution::RawCasterSubmission>,
    focus: Vec3,
    /// The near and far pair also takes casters this close to the focus (for local maps).
    pair: f32,
    transparent: Batch,
    transparent_layers: Vec<crate::render::Layer>,
    /// Layers that are blended into the surfaces they lie on.
    surface_layers: Batch,
    /// Soft shadows, and where their map stands.
    haze: Batch,
    haze_frustum: Option<crate::cascades::Frustum>,
    instances: Vec<Object>,
    /// Every piece in some list this frame, once.
    objects: Vec<Object>,
    /// See visual_lists.rs. Between two frames these only keep their room.
    lists: lists::Lists,
    groups: Vec<lists::Group>,
    /// The compact traversal only applies to fixed scene slots on a single worker.
    props: lists::Props,
    joints: Vec<Joint>,
    scenery: scenery::Scenery,
    stamps: samples::Stamps,
    morphs: MorphRows,
    pres_sim: crate::gpu_sim::PresentationSim,
    descriptor_limit: usize,
    sim_dt: f32,
    sim_offline: bool,
    /// The pictures of a film don't depend on each other.
    filming: bool,
    sim_reset: bool,
    /// Particles collide with the boxes of the scene, which an advancing draw then collects.
    sim_obstacles: bool,
    /// What the last picture showed of each root that a step poses.
    shown: Vec<(usize, Vec<Shown>)>,
    stats: Stats,
    marks: Vec<Value>,
    proxies: boxes::List,
    traced_updates: Vec<crate::traced::DynamicUpdate>,
    /// How many of these lists have reached the traced scene.
    traced_sent: u64,
    shadow_keys: Option<Vec<crate::shadows::Caster>>,
    /// Those of them that move, which lamps draw apart.
    shadow_movers: Vec<crate::shadows::Caster>,
    requests: BTreeSet<u32>,
    ahead: ahead::Ahead,
    /// Whether hair that has strands may draw them.
    strands: bool,
    /// Current weather wind scalar and presentation clock for imported foliage sway.
    wind: f32,
    wind_clock: f32,
    has_wind: bool,
    /// Foliage bend volumes of this frame, and whether any differs from the last.
    bends: Vec<crate::bends::Row>,
    bends_moving: bool,
    /// Per colour map slot, the slot of its relief map.
    relief: Vec<Option<u32>>,
    /// Per colour map slot, the slot of its secondary layered material (`layerMap`).
    second_layer: Vec<Option<u32>>,
    /// Per layer slot, whether the layer carries a baked UV2 lightmap (flag bit 128).
    lightmapped: Vec<bool>,
    /// Authored `RenderTarget` entity ID -> RTT atlas slot (0..16) for dynamic per-slot overrides.
    rtt_slots: BTreeMap<String, u32>,
    /// Manifest surface asset ID -> layer slot (used when resolving dynamic `ParamKind::Surface` overrides).
    surface_slots: BTreeMap<String, u32>,
}
impl Planner {
    /// Work out every actor again in the next frame.
    fn forget(&mut self) {
        self.props.clear();
        self.roots.iter_mut().for_each(|r| (r.look, r.dress) = (None, None));
    }
    /// A newly installed mesh changes the volumes and paint of just its own
    /// model. The roots of the scene keep their slots. Streamed cells and
    /// objects in a hand come and go after them.
    fn forget_model(&mut self, slot: usize) {
        for &i in &self.models[slot].roots {
            if let Some(prop) = self.props.get_mut(i) { *prop = None; }
            let root = &mut self.roots[i];
            (root.look, root.dress) = (None, None);
        }
        for root in &mut self.roots[self.cells.shared..] {
            if root.parts.iter().any(|p| p.slot == slot) {
                (root.look, root.dress) = (None, None);
            }
        }
    }
    /// How many actors the last frame had to work out one after the other.
    #[cfg(test)]
    fn left(&self) -> usize {
        self.groups.iter().map(|g| g.left()).sum()
    }
    fn set_origin(&mut self, origin: Vec3) {
        self.pres_sim.set_origin(origin);
        let by = origin - std::mem::replace(&mut self.origin, origin);
        if by == Vec3::ZERO {
            return;
        }
        self.props.clear();
        let to = Mat4::from_translation(by);
        for (i, root) in self.roots.iter_mut().enumerate() {
            root.look = None;
            for part in &mut root.parts {
                part.last_shadow_stamp = 0;
                // `sync_cells` moves the ones in cells.
                if i < self.cells.shared {
                    part.previous.iter_mut().for_each(|m| *m = to * *m);
                }
            }
        }
    }
    #[cfg(test)]
    fn new(p: &Project, manifest: &Manifest, stream: &mut Stream) -> Result<Self, String> {
        Self::within(p, manifest, stream, usize::MAX)
    }
    /// `morph_room`: bytes that the rows of blend shapes and live cloth may take.
    fn within(p: &Project, manifest: &Manifest, stream: &mut Stream, morph_room: usize) -> Result<Self, String> {
        let catalog = &manifest.visuals;
        catalog.validate_for(stream, p.budgets().is_unlimited())?;
        art::refinement::validate_models(manifest,stream)?;
        let mut roots = vec![];
        let mut slots = catalog.slots.iter();
        let rtt_slots: BTreeMap<&str, u32> = p
            .scene
            .entities
            .iter()
            .filter(|e| e.components.render_target.is_some())
            .take(world::MAX_RENDER_TARGETS)
            .enumerate()
            .map(|(slot, e)| (e.id.as_str(), slot as u32))
            .collect();
        for (i, e) in p.scene.entities.iter().enumerate() {
            if e.components.visual.is_some() {
                roots.push(Root::of(p, e, 2000 + i as u32, manifest, &rtt_slots, &mut |_| slots.next().copied())?);
            }
        }
        if slots.next().is_some() {
            return Err("unbound visual slot".into());
        }
        if let Some(light) = &catalog.light {
            light.check(catalog.slots.len())?;
            let mut places = light.places.iter();
            for root in &mut roots {
                for part in &mut root.parts {
                    part.place = places.next().copied().unwrap_or(0);
                    if part.place != 0 {
                        let (model, world) = (&catalog.models[part.slot], root.fallback * part.local);
                        let rest = model.rig.rest();
                        part.baked_at = model.pieces.iter().map(|p| world * p.node.and_then(|n| rest.get(n).copied()).unwrap_or(Mat4::IDENTITY)).collect();
                    }
                }
            }
        }
        let has_viewmodels = roots.iter().any(|r| r.parts.iter().any(|p| p.viewmodel));
        let mut jobs=Jobs::default();
        if !catalog.hierarchy.is_empty(){
            let lookup=catalog.hierarchy.iter().enumerate().map(|(i,g)|((g.slot as usize,g.piece as usize),i)).collect::<std::collections::BTreeMap<_,_>>();
            for root in &mut roots{
                for part in &mut root.parts{
                    // Pieces take rows of the tables once their model breaks.
                    if part.viewmodel || part.form == Some(Form::Broken) {
                        continue;
                    }
                    part.cluster_jobs=(0..catalog.models[part.slot].pieces.len()).map(|piece|
                        lookup.get(&(part.slot,piece)).map(|&g|jobs.add(g,root.tag))).collect();
                }
            }
        }
        let breaks = roots.iter().flat_map(|r| &r.parts).filter(|p| p.form == Some(Form::Broken) && !p.viewmodel).map(|p| p.slot).collect();
        let cells = cells::Cells::new(catalog, roots.len(), 2000 + p.scene.entities.len() as u32, &jobs, &breaks)?;
        let mut models = vec![];
        let mut ids = BTreeSet::new();
        let copies=catalog.copies()?;
        let mut shared_units=16_384;
        for (m,&[placed,reserved]) in catalog.models.iter().zip(&copies) {
            if let Some(detail) = &m.detail {
                if detail.page < 32
                    || !ids.insert(detail.page)
                    || !manifest.pages.iter().any(|page| {
                        page.id == detail.page
                            && page.visual_vertices > 0
                            && page.visual_indices > 0
                    })
                {
                    return Err("missing or duplicate model page".into());
                }
            }
            for piece in &m.pieces {
                for layer in piece.materials().flat_map(art::visual::Finish::layers) {
                    if !manifest.materials.iter().any(|m| m.slot == layer) {
                        return Err(format!("missing material layer {layer}"));
                    }
                }
            }
            models.push(SourceModel {
                roots: vec![],
                samples:samples::Samples::new(&m.rig,(placed+reserved) as usize,&mut shared_units),
                base: m.page.is_none().then_some(0),
                loaded: None,
                volume: m
                    .pieces
                    .iter()
                    .map(|piece| if m.page.is_some() { Volume::bare(piece) } else { Volume::new(piece, stream, m) })
                    .collect(),
            });
        }
        // The mesh at hand can lack a small part that a finer level shows.
        for g in &catalog.hierarchy {
            let volume = models.get_mut(g.slot as usize).and_then(|m: &mut SourceModel| m.volume.get_mut(g.piece as usize));
            volume.ok_or("missing clustered model")?.include_bones(g.bones.iter().take(g.roots as usize).flatten());
        }
        let mut coverage = vec![1.; material::MAX_LAYERS];
        let mut leaves = vec![false; material::MAX_LAYERS];
        let mut relief = vec![None; material::MAX_LAYERS];
        let mut second_layer = vec![None; material::MAX_LAYERS];
        let mut lightmapped = vec![false; material::MAX_LAYERS];
        for layer in &manifest.materials {
            if (layer.flags & 128) != 0
                && let Some(dst) = lightmapped.get_mut(layer.slot as usize)
            {
                *dst = true;
            }
            if let Some(leaves) = leaves.get_mut(layer.slot as usize) {
                *leaves = layer.flags & material::LEAVES != 0;
            }
            if let Some(r) = layer.relief {
                if !manifest.materials.iter().any(|m| m.slot == r) {
                    return Err(format!("missing relief layer {r}"));
                }
                *relief.get_mut(layer.slot as usize).ok_or("invalid material slot")? = Some(r);
            }
            if let Some(sec) = layer.layer
                && manifest.materials.iter().any(|m| m.slot == sec)
            {
                *second_layer.get_mut(layer.slot as usize).ok_or("invalid material slot")? = Some(sec);
            }
            if let Some(mean) = layer.coverage {
                if !(0.0..=1.).contains(&mean) { return Err("invalid material coverage".into()); }
                *coverage.get_mut(layer.slot as usize).ok_or("invalid material slot")? = mean;
            }
        }
        let mut morphs = MorphRows::new(catalog);
        // Always reserve dynamic slab headroom in the delta prefix for
        // composable Substrate slab rows (2 rows max per piece: header + 128-bit
        // slab descriptor), even when morph targets exist, so runtime
        // MaterialOverride slabs on any entity are never silently dropped.
        let mut total_pieces = 0usize;
        for (index, root) in roots.iter().enumerate() {
            for part in &root.parts {
                let users = &mut models[part.slot].roots;
                if users.last() != Some(&index) {
                    users.push(index);
                }
                for (piece_idx, piece) in catalog.models[part.slot].pieces.iter().enumerate() {
                    total_pieces += 1;
                    let pm_shading = part
                        .piece_materials
                        .get(piece_idx)
                        .and_then(|m| m.as_ref())
                        .and_then(|m| m.shading);
                    let s = part.finish.shading.or(pm_shading).or(piece.material.shading).unwrap_or_default();
                    models[part.slot].volume[piece_idx].split_glass(piece, s, stream);
                }
            }
        }
        // A model with a page of its own waits for that, see `place_page`.
        for (model, gpu) in catalog.models.iter().zip(&mut models).filter(|(m, _)| m.page.is_none()) {
            for (piece, volume) in model.pieces.iter().zip(&mut gpu.volume) {
                volume.split_glass(piece, piece.material.shading.unwrap_or_default(), stream);
            }
        }
        for (model, &[_, reserved]) in catalog.models.iter().zip(&copies) {
            total_pieces += reserved as usize * model.pieces.len();
        }
        let slab_capacity = total_pieces * 2;
        morphs.capacity += slab_capacity;
        let discoveries: Vec<crate::gpu_sim::PartDiscovery> = roots
            .iter()
            .enumerate()
            .flat_map(|(root_index, root)| {
                root.parts
                    .iter()
                    .enumerate()
                    .map(move |(part_index, part)| crate::gpu_sim::PartDiscovery {
                        id: &root.id,
                        root_index,
                        part_index,
                        model_slot: part.slot,
                        viewmodel: part.viewmodel,
                        part_shading: part.finish.shading,
                        local: part.local,
                    })
            })
            .collect();
        let mut pres_sim = crate::gpu_sim::PresentationSim::discover(
            p,
            catalog,
            &manifest.pages,
            &discoveries,
            stream,
        );
        morphs.capacity += pres_sim.header_rows();
        let descriptor_limit = morphs.capacity;
        pres_sim.reserve_banks(&mut morphs.capacity, morph_room)?;
        let mut ready = ready::Ready::default();
        ready.find(&mut roots, catalog);
        Ok(Self {
            jobs,
            custom_cuts: vec![],
            coverage,
            leaves,
            cells,
            pages: pages::Pages::new(catalog)?,
            frame: None,
            origin: Vec3::ZERO,
            roots,
            names: Default::default(),
            grasp: vec![],
            ready,
            beats: Default::default(),
            models,
            keys: stream.take_tracks(),
            opaque: Batch { boxed: Some(vec![]), ..Default::default() },
            transparent_layers: vec![],
            viewmodel_opaque: Batch::default(),
            viewmodel_transparent: Batch::default(),
            viewmodel_sight: ViewmodelSight::Inherit,
            viewmodel_preview: None,
            has_viewmodels,
            shadow: Batch { reach: Some(vec![]), ..Default::default() },
            boxes: vec![],
            sorted_boxes: vec![],
            model_bias: 1.,
            sun_frustums: None,
            picture: 1,
            sun_static: Default::default(),
            sun_dynamic: Default::default(),
            cut_casters: vec![],
            cut_draws: Default::default(),
            lamp_reach: None,
            lamp_cuts: vec![],
            casts: vec![],
            cut_detail: Default::default(),
            sun_static_hash: [0; crate::cascades::CASCADES],
            sun_static_places: [0; crate::cascades::CASCADES],
            sun_static_count: [0; crate::cascades::CASCADES],
            sun_dynamic_hash: [0; crate::cascades::CASCADES],
            sun_dynamic_count: [0; crate::cascades::CASCADES],
            sun_wind_hash: [0; crate::cascades::CASCADES],
            sun_non_wind_dynamic_hash: [0; crate::cascades::CASCADES],
            sun_actions: [crate::cascades::Action::Skip; crate::cascades::CASCADES],
            stills: Default::default(),
            sun_drawn_parts: [0; crate::cascades::CASCADES],
            sun_drawn_draws: [0; crate::cascades::CASCADES],
            sun_piece_masks: vec![],
            sun_unique_drawn: 0,
            collect_shadow_attribution: false,
            sun_static_attr: std::array::from_fn(|_| vec![]),
            sun_dynamic_attr: std::array::from_fn(|_| vec![]),
            sun_committed_attr: vec![],
            focus: Vec3::ZERO,
            pair: 0.,
            strands: true,
            transparent: Batch { reach: Some(vec![]), ..Default::default() },
            surface_layers: Batch::default(),
            haze: Batch::default(),
            haze_frustum: None,
            instances: vec![],
            objects: vec![],
            lists: Default::default(),
            props: lists::Props::default(),
            groups: vec![],
            joints: vec![],
            scenery: scenery::Scenery::default(),
            stamps: Default::default(),
            morphs,
            pres_sim,
            descriptor_limit,
            sim_dt: 0.,
            sim_offline: false,
            filming: false,
            sim_reset: true,
            sim_obstacles: false,
            shown: vec![],
            stats: Stats::default(),
            marks: vec![],
            proxies: Default::default(),
            traced_updates: vec![],
            traced_sent: 0,
            shadow_keys: has_local_shadow_maps(p).then(Vec::new),
            shadow_movers: vec![],
            requests: BTreeSet::new(),
            lit: false,
            #[cfg(any(test, feature = "path-tracer"))]
            gathered: None,
            #[cfg(any(test, feature = "path-tracer"))]
            gather_next: false,
            ahead: ahead::Ahead::new(catalog, &breaks),
            demand: demand::Demand::default(),
            wind: 0.,
            wind_clock: 0.,
            has_wind: false,
            bends: vec![],
            bends_moving: false,
            relief,
            second_layer,
            lightmapped,
            rtt_slots: rtt_slots.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            surface_slots: manifest.materials.iter().map(|m| (m.id.clone(), m.slot)).collect(),
        })
    }

    fn refresh_materials(&mut self, project: &Project, manifest: &Manifest) -> Result<(), String> {
        self.lightmapped.fill(false);
        for layer in &manifest.materials {
            if (layer.flags & 128) != 0
                && let Some(dst) = self.lightmapped.get_mut(layer.slot as usize)
            {
                *dst = true;
            }
        }
        self.surface_slots = manifest
            .materials
            .iter()
            .map(|m| (m.id.clone(), m.slot))
            .collect();
        self.forget();
        for root in &mut self.roots {
            for part in &mut root.parts {
                let model = &manifest.visuals.models[part.slot];
                part.piece_materials = resolve_piece_materials(
                    part.visual_material.as_deref(),
                    &part.visual_materials,
                    model,
                    project,
                    manifest,
                )?;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn extract<'a>(
        &mut self,
        catalog: &Catalog,
        sight: impl Into<Sight<'a>>,
        seconds: f32,
        reset: bool,
        audit: bool,
        proxy_limit: usize,
        joints: Option<(&world::visual::joints::History, f32)>,
        lookup: impl FnMut(&str) -> Option<world::Presentation> + Send,
    ) {
        let lookup = std::sync::Mutex::new(lookup);
        self.extract_with_custom(catalog, sight, seconds, reset, audit, proxy_limit, joints, None, |id| lookup.lock().unwrap()(id));
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn extract_with_custom<'a>(
        &mut self,
        catalog: &Catalog,
        sight: impl Into<Sight<'a>>,
        seconds: f32,
        reset: bool,
        audit: bool,
        proxy_limit: usize,
        joints: Option<(&world::visual::joints::History, f32)>,
        custom: Option<&mut crate::materials::CustomMaterials>,
        lookup: impl Fn(&str) -> Option<world::Presentation> + Sync,
    ) {
        self.extract_actors(catalog, sight, seconds, reset, audit, proxy_limit, joints, custom, None, lookup);
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_actors<'a>(
        &mut self,
        catalog: &Catalog,
        sight: impl Into<Sight<'a>>,
        seconds: f32,
        reset: bool,
        audit: bool,
        proxy_limit: usize,
        joints: Option<(&world::visual::joints::History, f32)>,
        mut custom: Option<&mut crate::materials::CustomMaterials>,
        dormant: Option<&world::arcade::Shown>,
        lookup: impl Fn(&str) -> Option<world::Presentation> + Sync,
    ) {
        let sight = sight.into();
        let facing = billboard::Facing::from_view(sight.first());
        let place = |mut pose: world::Presentation| {
            if pose.visible && let Some(b) = pose.billboard {
                facing.place(&mut pose, b);
            }
            pose
        };
        // Each root knows where its controller was last frame. Parallel
        // groups can use that index without competing for the shared hint.
        let lookup = |root: &mut Root| {
            let pose = root.controller.as_deref().and_then(|id| match dormant {
                Some(shown) => shown.get_at(id, &mut root.pose_hint),
                None => lookup(id),
            });
            root.placed_stand(seconds, pose.map(place))
        };
        #[cfg(any(test, feature = "path-tracer"))]
        {
            self.gathered = std::mem::take(&mut self.gather_next).then(Vec::new);
        }
        // Beyond this a piece is one box, so that all who come later find room for theirs.
        // Compact scenery retains splits only for large articulated bodies
        // and tiles of props which enclose large regions of empty space.
        let available = proxy_limit.min(crate::lighting::SPLIT_PROXIES);
        let split_limit = if self.model_bias >= 2. { 0 } else { available };
        self.jobs.reset();
        self.instances.clear();
        self.objects.clear();
        self.boxes.clear();
        self.joints.clear();
        self.scenery.clear();
        self.stamps.clear();
        for model in &mut self.models{model.samples.reset();}
        self.morphs.rows.clear();
        self.pres_sim.begin_frame();
        self.proxies.begin();
        self.traced_updates.clear();
        if let Some(keys)=&mut self.shadow_keys{keys.clear()}
        self.shadow_movers.clear();
        self.marks.clear();
        self.requests.clear();
        self.pages.finer.clear();
        self.ahead.pages.clear();
        self.has_wind = false;
        self.demand.begin();
        self.stats = Stats::default();
        self.custom_cuts.clear();
        self.viewmodel_opaque.clear();
        self.viewmodel_transparent.clear();
        let vm_sight_owned = self.viewmodel_sight;
        let vm_sight: Option<Sight<'_>> = match &vm_sight_owned {
            ViewmodelSight::Inherit => Some(sight),
            ViewmodelSight::Explicit(views, n) if *n > 0 => Some(Sight::new(&views[..*n])),
            ViewmodelSight::Explicit(_, _) => None,
        };
        self.cut_casters.clear();
        self.sun_static_hash = [0; crate::cascades::CASCADES];
        self.sun_static_places = [0; crate::cascades::CASCADES];
        self.sun_static_count = [0; crate::cascades::CASCADES];
        self.sun_dynamic_hash = [0; crate::cascades::CASCADES];
        self.sun_dynamic_count = [0; crate::cascades::CASCADES];
        self.sun_wind_hash = [0; crate::cascades::CASCADES];
        self.sun_non_wind_dynamic_hash = [0; crate::cascades::CASCADES];
        self.stills.iter_mut().for_each(Vec::clear);
        self.sun_piece_masks.clear();
        self.sun_unique_drawn = 0;
        self.sun_committed_attr.clear();
        // Those of an image that was never finished name other objects.
        self.shadow.pending.clear();
        for k in 0..crate::cascades::CASCADES {
            self.sun_static[k].clear();
            self.sun_dynamic[k].clear();
            self.sun_static_attr[k].clear();
            self.sun_dynamic_attr[k].clear();
        }
        let mut current = vec![];
        let mut placed = vec![];
        let mut fresh = vec![];
        let has_any_pres_sim = !self.pres_sim.is_empty();
        let has_keys = self.shadow_keys.is_some();
        // Between the pictures of a film only the simulation runs. It needs
        // the actors that wear cloth and hair, and whatever sparks can hit.
        let advancing = self.pres_sim.advancing();
        // The path tracer wants the pieces that nothing sees, too.
        #[cfg(any(test, feature = "path-tracer"))]
        let gathers = self.gathered.is_some();
        #[cfg(not(any(test, feature = "path-tracer")))]
        let gathers = false;
        let skipped = {
            let (sim, all) = (&self.pres_sim, !advancing || self.sim_obstacles);
            move |root: usize| !all && !sim.needs_pose(root)
        };
        // The picture after the steps compares with the one before them. A film's has none.
        let kept = |(i, root): (usize, &Root)| (!skipped(i)).then(|| (i, root.parts.iter().map(Shown::of).collect::<Vec<_>>()));
        self.shown = if advancing && !self.filming { self.roots.iter().enumerate().filter_map(kept).collect() } else { vec![] };
        let paced = self.ready.paced(self.roots.len());
        if advancing {
            for i in paced { self.roots[i].beat.holds = false; }
        } else {
            self.beats.plan(&mut self.roots, paced, seconds, reset || audit || self.filming || gathers);
        }
        self.ready.pose(catalog, &mut self.roots, &mut self.models, &self.keys, joints, self.viewmodel_preview, skipped, &lookup);
        let (simulated, fitting, tying) = if has_any_pres_sim {
            let sim = &self.pres_sim;
            (sim.moving_roots(self.roots.len()), (0..self.models.len()).map(|i| sim.is_fitting(i)).collect(), (0..self.models.len()).map(|i| sim.is_tying(i)).collect())
        } else {
            (vec![], vec![], vec![])
        };
        let (mut out, mut groups) = (std::mem::take(&mut self.lists), std::mem::take(&mut self.groups));
        out.open(self, split_limit);
        let mut still_maps = 0;
        if let Some(maps) = &self.sun_frustums {
            for (k, f) in maps.iter().enumerate() {
                if f.active && (f.gather == crate::cascades::Gather::All || f.misses(0)) {
                    still_maps |= 1 << k;
                }
            }
        }
        let env = lists::Env {
            catalog,
            sight,
            vm_sight,
            has_viewmodels: self.has_viewmodels,
            model_bias: self.model_bias,
            aim: demand::Aim::new(sight.first().clip),
            boxes: (sight.views().len() == 1).then(|| crate::rig::BoxTest::new(sight.first())),
            sun: self.sun_frustums,
            still_casters: has_keys || self.sun_frustums.is_none() || still_maps != 0,
            still_maps,
            haze: self.haze_frustum,
            picture: self.picture,
            lamps: self.lamp_reach.as_ref(),
            focus: self.focus,
            pair: self.pair,
            wind: self.wind,
            wind_clock: self.wind_clock,
            bends: &self.bends,
            bends_moving: self.bends_moving,
            seconds,
            reset,
            lit: self.lit,
            filming: self.filming,
            advancing,
            strands: self.strands,
            gathers,
            audit,
            attributes: self.collect_shadow_attribution,
            turn: self.cut_detail.turn,
            traced_sent: self.traced_sent,
            split_limit,
            available,
            frame: self.frame,
            previous: self.proxies.previous(),
            dormant,
            simulated: &simulated,
            fitting: &fitting,
            tying: &tying,
        };
        // Reports, the path tracer and what the player holds need more than the groups know.
        let alone = advancing || audit || gathers || env.attributes || env.has_viewmodels || self.viewmodel_preview.is_some();
        let direct_lists = !alone && !crate::prepare::parallel();
        // Only the ordered, inline evaluator may borrow earlier poses. If
        // Ready preplanned a sample, all cache rows still belong to it.
        let serial = (alone || direct_lists) && self.ready.inline();
        self.props.fit(if direct_lists || (!alone && split_limit == 0) { &self.roots[..self.cells.shared] } else { &[] }, catalog);
        let mut saved = lists::Reuse::default();
        let mut turns = if alone || direct_lists {
            lists::Turns::alone(self.roots.len())
        } else {
            lists::gather(&mut groups, &mut self.roots, &mut self.props, &self.ready, has_keys, &env, &self.models, &self.ahead, custom.as_deref().map(|m| &m.parameters), &lookup);
            lists::Turns::of(&mut groups)
        };
        let tables = paint::Tables {
            surfaces: &self.surface_slots,
            screens: &self.rtt_slots,
            coverage: &self.coverage,
            leaves: &self.leaves,
            relief: &self.relief,
            second: &self.second_layer,
            lightmapped: &self.lightmapped,
        };
        let mut poses = self.ready.walk();
        loop {
            let (root_index, known, skinned, skin_view, sections) = if direct_lists {
                let Some(index) = turns.simple(&mut out, &mut self.roots, &mut self.props, &env, &self.models, custom.as_deref().map(|m| &m.parameters)) else { break };
                (index, None, &[][..], None, &mut [][..])
            } else {
                let Some(next) = turns.next(&mut out, &self.roots, split_limit) else { break };
                next
            };
            let (earlier_roots, rest_roots) = self.roots.split_at_mut(root_index);
            let root = &mut rest_roots[0];
            if advancing && !self.sim_obstacles && !self.pres_sim.needs_pose(root_index) {
                continue;
            }
            let local;
            let stand = match known.or_else(|| poses.stand(root_index)) {
                Some(stand) => stand,
                None => {
                    local = lookup(root);
                    &local
                }
            };
            if root.absent(stand) {
                root.withdraw(stand.parent, self.traced_sent, &mut out);
                if audit {
                    self.marks
                        .push(json!({"id":root.id,"tag":root.tag,"status":"hidden"}))
                }
                continue;
            }
            if direct_lists && !root.rigged && saved.draw(&mut out, root_index, root, stand, &env, &self.models, &self.ahead, custom.as_deref().map(|m| &m.parameters), None) {
                continue;
            }
            if !alone && !root.rigged && root.parts.len() == 1 && root.parts[0].paints.moving.is_some()
                && let Some(materials) = custom.as_deref_mut()
                && out.moving(root_index, root, stand, &env, &self.models, None, Some((&mut materials.parameters, tables)))
            {
                continue;
            }
            out.flush(&env);
            root.last_parent = stand.parent;
            (root.hidden, root.gone) = (false, false);
            let ready::Stand { state, parent, driven } = stand;
            let (parent, driven) = (*parent, *driven);
            let direct = root.direct();
            let beyond = root.home.as_ref().is_some_and(|h| h.far);
            // What rested in the last frame as well is drawn as it was then.
            let vm_pivoted = self.viewmodel_preview.is_some() && root.parts.iter().any(|p| p.viewmodel);
            let look = if advancing || vm_pivoted { None } else { rest::Look::new(root, state, parent, driven) };
            let worn = !advancing && paint::Dress::worn(&mut root.dress, state);
            let rests = worn && look.is_some() && root.look == look;
            root.look = look;
            let simulated = has_any_pres_sim && simulated[root_index];
            let before = out.stats.submitted;
            let mut clips = vec![];
            let mut shape_weights = vec![];
            let mut shape_count = 0;
            let mut targets = vec![];
            let mut contacts = vec![];
            let mut pelvis_drop = 0f32;
            let beat = root.beat;
            if !advancing {
                (root.beat.load, root.beat.px) = (0, 0.);
            }
            let mut who = lists::Who {
                root: root_index,
                part: 0,
                id: &root.id,
                tag: root.tag,
                driven: root.wanders(),
                breaks: root.breaks,
                animated: false,
                sort_offset: state.sort_offset,
            };
            let mobile = !alone && driven && !simulated && root.look.is_some()
                && (root.parts.len() == 1 || root.parts.iter().all(|p| !p.casts && !p.gi));
            for part_index in 0..root.parts.len() {
                let (earlier_parts, rest_parts) = root.parts.split_at_mut(part_index);
                let part = &mut rest_parts[0];
                // Only a completed, ordinary draw may replace a moving template.
                let mut prior = part.paints.moving.take();
                if !part.stands(state) {
                    if part.form == Some(Form::Broken) && !advancing {
                        self.ahead.ask(part.slot, parent * part.local, sight, &mut out.ahead);
                    }
                    part.withdraw(who.driven || who.breaks, self.traced_sent, &mut out.traced);
                    continue;
                }
                part.gone = None;
                // The simulation places the pieces of a broken model.
                let broken = state.pieces.as_ref().filter(|_| part.form == Some(Form::Broken));
                let model = &catalog.models[part.slot];
                let gpu = &mut self.models[part.slot];
                let Some(base) = gpu.base else { continue };
                let planned = poses.planned(root_index, part_index);
                let (selected,animation,looping,missing) = planned.map_or_else(
                    || placement::select(&model.rig,state,direct,driven,part.primary,part.clip,part.looping),
                    |w| w.selected(state),
                );
                (who.part, who.animated) = (part_index, root.movable || selected.is_some());
                out.stats.missing_clips += usize::from(missing);
                if audit && let Some(i) = selected {
                    let time = model.rig.clock(selected, state.seconds, part.speed, looping);
                    clips.push(json!({"name":model.rig.clips[i].name,"time":time,"looping":looping}));
                }
                let cut = reset;
                let reset = reset || !part.drawn;
                let world = planned.map_or_else(|| {
                    let world = parent * part.local;
                    if part.viewmodel { self.viewmodel_preview.map_or(world, |m| m * world) } else { world }
                }, |w| w.model);
                part.stamped &= rests;
                let mut kept = part.rest.take().filter(|_| rests && !simulated);
                let made = planned.map(|w| w.made);
                // The pieces of a broken model lie still most of the time. Then their boxes,
                // hundreds in a large one, are those of the last picture.
                let lies = broken.is_some() && rests && !advancing;
                // Once both GPU poses have settled, the same look (which includes
                // the fracture version) keeps the boxes, surfaces and draw rows.
                // Do not keep a frozen palette of a newly revealed version.
                let settled = lies && !part.on_nodes
                    && part.debris.as_ref().is_some_and(|slot| slot.still == broken.map(|p| p.version));
                if broken.is_some() && !settled {
                    kept = None;
                }
                let keeps = part.keeps(&beat) || lies && part.held.is_some();
                // Since the pose, its bounds and boxes have only moved.
                let moved = part.held.as_ref().filter(|_| keeps && !settled).and_then(|h| h.moved(world));
                if made.is_none() && !keeps {
                    part.turn_pose();
                }
                let mut clock=None;
                if broken.is_some() && keeps {
                } else if let Some(pieces) = broken {
                    part.pose.starts.clear();
                    part.pose.joints.clear();
                    for skin in &model.rig.skins {
                        part.pose.starts.push(part.pose.joints.len());
                        part.pose.joints.extend(skin.joints.iter().map(|&i| pieces.joints.get(i).copied().unwrap_or(Mat4::ZERO)));
                    }
                    if part.previous_joints.len() != part.pose.joints.len() {
                        part.previous_joints.clone_from(&part.pose.joints);
                    }
                } else if keeps {
                    clock = part.clock;
                    out.stats.held += 1;
                } else if !model.rig.is_empty() {
                    let ready::Made { stats, clock: key, reused } = made.unwrap_or_else(|| {
                        let controls = Playback {
                            model: world,
                            animation,
                            clip: selected,
                            seconds: state.seconds,
                            speed: part.speed,
                            looping,
                        };
                        let layers = ready::Names::new(joints, &root.id, part, model).blend(joints, state);
                        let source = gpu.samples.clips.plan(&model.rig, &controls, layers);
                        let stats = if source.evaluates() {
                            model.rig.controlled_staged(&self.keys, controls, &mut part.pose, layers)
                        } else {
                            Default::default()
                        };
                        let (clock, reused) = if serial {
                            gpu.samples.settle_serial(source, &mut part.pose, earlier_roots, earlier_parts)
                        } else {
                            gpu.samples.clips.settle(source, &mut part.pose)
                        };
                        if !reused {
                            *poses.weight += ready::weight(&model.rig, animation);
                        }
                        ready::Made { stats, clock, reused }
                    });
                    clock=key;
                    out.stats.reused+=usize::from(reused);
                    out.stats.sampled+=usize::from(!reused);
                    out.stats.layers += stats.layers;
                    out.stats.fades += stats.fades;
                    out.stats.look += stats.look;
                    out.stats.ik += stats.ik;
                    out.stats.plants += stats.plants;
                    pelvis_drop = pelvis_drop.max(stats.pelvis_drop);
                    for foot in &part.pose.footprints {
                        if foot.contact && foot.weight >= 0.999 {
                            out.stats.plant_error = out.stats.plant_error.max(foot.error);
                        }
                        if audit { contacts.push(json!(foot)); }
                    }
                    out.stats.morph_controls += stats.morphs;
                    if audit {
                        for (&node, row) in &part.pose.morphs {
                            shape_count += row.len();
                            for (index, &weight) in
                                row.iter().enumerate().take(64 - shape_weights.len())
                            {
                                shape_weights.push(json!({"asset":model.source,"node":node,"name":model.rig.nodes[node].name,
                                    "target":model.rig.morphs[&node][index].name,"index":index,"weight":weight}));
                            }
                        }
                    }
                    out.stats.unresolved += stats.unresolved;
                    out.stats.missing_clips += stats.missing_clips;
                    if let Some(a) = animation.filter(|_| audit) {
                        for node in a
                            .look
                            .iter()
                            .map(|l| &l.node)
                            .chain(a.ik.iter().map(|k| &k.end))
                        {
                            if let Some(index) = model.rig.node_index(node) {
                                let matrix = world * part.pose.world[index];
                                targets.push(json!({"node":node,"asset":model.source,"world":matrix.to_cols_array()}));
                            }
                        }
                    }
                } else if part.primary && direct {
                    if let Some(a) = &state.animation {
                        out.stats.unresolved += a.look.len() + a.ik.len() + a.morphs.len();
                        out.stats.missing_clips += a.layers.len() + state.clip.is_some() as usize;
                    }
                }
                let clocks = [clock, if reset || keeps { clock } else { part.clock }];
                part.clock = clock;
                out.stats.logical_joints += part.pose.joints.len();
                // The joints go to the graphics card with the first piece that something sees.
                let mut joint_base = None;
                // All skinned pieces use the part's transform. Per-piece
                // material, joint, morph, LOD, and history still vary.
                let mut skin_rows = None;
                let mut skin_prefix = None;
                // Where each joint moves things in the world. One of no size hides them.
                placed.clear();
                if moved.is_none() && (skinned.is_empty() || cfg!(test)) {
                    placed.extend(part.pose.joints.iter().map(|&joint| (joint != Mat4::ZERO).then(|| world * joint)));
                }
                let mut bounds = Bounds::default();
                let mut seen = Bounds::default();
                current.clear();
                if let Some(view) = skin_view {
                    debug_assert!(kept.is_none() && !advancing && !simulated);
                    debug_assert_eq!(skinned.len(), model.pieces.len());
                    (bounds, seen) = (view.bounds, view.bounds);
                    #[cfg(test)]
                    {
                        let mut check = Bounds::default();
                        for (i, piece) in model.pieces.iter().enumerate() {
                            let b = if let Some(m) = &moved {
                                m.around(part.held.as_ref().unwrap().rows[i].bounds)
                            } else {
                                let start = part.pose.starts[piece.skin.unwrap()];
                                gpu.volume[i].in_world(world, Some(&placed[start..]), None)
                            };
                            assert_eq!(b, skinned[i]);
                            check.union(b);
                        }
                        assert_eq!(check, view.bounds);
                    }
                } else if let Some(k) = &mut kept {
                    (bounds, seen) = k.blow(self.wind, &self.bends);
                }
                if skin_view.is_none() && let (Some(moved), Some(held)) = (&moved, &part.held) {
                    for (row, piece) in held.rows.iter().zip(&model.pieces) {
                        let matrix = piece.node.filter(|_| piece.skin.is_none()).map_or(world, |i| world * part.pose.world[i]);
                        let b = moved.around(row.bounds);
                        current.push((matrix, b, row.offset, b, moved.along(row.solid)));
                        bounds.union(b);
                        seen.union(b);
                    }
                }
                for (i, piece) in model.pieces.iter().enumerate().filter(|_| skin_view.is_none() && kept.is_none() && moved.is_none()) {
                    let matrix = match (piece.skin, piece.node) {
                        (None, Some(index)) => world * part.pose.world[index],
                        _ => world,
                    };
                    let offset = gpu.volume[i]
                        .shapes
                        .as_ref()
                        .map(|s| s.offset(part.pose.weights(piece.node)));
                    let mut aabb = if let Some(&prepared) = skinned.get(i) {
                        #[cfg(test)]
                        assert_eq!(prepared, gpu.volume[i].in_world(matrix, piece.skin.map(|skin| &placed[part.pose.starts[skin]..]), offset));
                        prepared
                    } else {
                        gpu.volume[i].in_world(matrix, piece.skin.map(|skin| &placed[part.pose.starts[skin]..]), offset)
                    };
                    // What a surface may do next widens the box for culling.
                    // In bounce light that room would count as filled.
                    let mut solid = aabb;
                    if let Some(w) = piece.material.wind {
                        solid = rest::swept(aabb, w, self.wind);
                        aabb = rest::blown(aabb, w, self.wind);
                    }
                    let piece_shading = part.finish.shading.or(piece.material.shading).unwrap_or_default();
                    if let Some(disp) = piece_shading.displacement_scale.filter(|&d| d > 0.) {
                        aabb.lo -= Vec3::splat(disp);
                        aabb.hi += Vec3::splat(disp);
                    }
                    if let Some(pm) = part.piece_materials.get(i).and_then(Option::as_ref)
                        && pm.has_vertex
                        && pm.max_displacement > 0.
                    {
                        aabb.lo -= Vec3::splat(pm.max_displacement);
                        aabb.hi += Vec3::splat(pm.max_displacement);
                    }
                    if simulated {
                        let sim_travel = self
                            .pres_sim
                            .piece_travel(crate::gpu_sim::SimPieceKey {
                                root_index,
                                part_index,
                                piece_index: i,
                                high_lod: false,
                            })
                            .max(self.pres_sim.piece_travel(crate::gpu_sim::SimPieceKey {
                                root_index,
                                part_index,
                                piece_index: i,
                                high_lod: true,
                            }));
                        if sim_travel > 0. {
                            aabb.lo -= Vec3::splat(sim_travel);
                            aabb.hi += Vec3::splat(sim_travel);
                        }
                    }
                    // Leaves a bend volume presses can leave the box they
                    // sway in. Culling uses the grown box; detail and sorting
                    // keep the one at rest.
                    let reach = if piece.material.wind.is_some() && !self.bends.is_empty() {
                        let (lo, hi) = crate::bends::pad(&self.bends, aabb.lo, aabb.hi);
                        Bounds { lo, hi }
                    } else {
                        aabb
                    };
                    current.push((matrix, aabb, offset, reach, solid));
                    bounds.union(aabb);
                    seen.union(reach);
                }
                // Keep them if the next pictures may go by them. The wind goes on in between.
                let saves = moved.is_none() && (beat.every > 1 && broken.is_none() || lies && !settled) && !advancing && !simulated && !part.viewmodel
                    && !model.rig.is_empty() && model.pieces.iter().all(|p| p.material.wind.is_none());
                if saves {
                    let held = part.held.get_or_insert_default();
                    held.world = world;
                    held.rows.clear();
                    if skin_view.is_some() {
                        held.rows.extend(skinned.iter().map(|&bounds| beat::Row { bounds, solid: bounds, offset: None, leaves: None }));
                    } else {
                        held.rows.extend(current.iter().map(|&(_, bounds, offset, _, solid)| beat::Row { bounds, solid, offset, leaves: None }));
                    }
                } else if moved.is_none() && !advancing {
                    part.held = None;
                }
                if skin_view.is_none() && kept.is_none() && rests && !simulated {
                    kept = rest::Rest::new(model, &gpu.volume, world, &current, self.wind, settled).map(Box::new);
                }
                if advancing {
                    for (i, &(matrix, ..)) in current.iter().enumerate() {
                        for high_lod in [false, true] {
                            let key = crate::gpu_sim::SimPieceKey { root_index, part_index, piece_index: i, high_lod };
                            if self.pres_sim.has_piece(key) {
                                let root = sim_root(&self.pres_sim, key, matrix, &part.pose);
                                self.pres_sim.submit_piece(key, root, false, false, true);
                            }
                        }
                    }
                    if !self.sim_obstacles {
                        continue;
                    }
                }
                let drawn = (part.high, part.step, part.tress);
                let now = out.choose(&env, &who, part, model, gpu.loaded, state, world, [bounds, seen], &current, rests, driven, skin_view);
                let (view, visible, section_mask) = (now.view, now.visible, now.section_mask);
                let mut across = 0.;
                let simulated = simulated && {
                    // The cloth decides, not the pole that it hangs from.
                    let wide = (0..current.len())
                        .filter(|&piece_index| self.pres_sim.has_piece(crate::gpu_sim::SimPieceKey { root_index, part_index, piece_index, high_lod: part.high }))
                        .map(|i| current[i].1.radius())
                        .fold(0., f32::max);
                    across = now.px * wide / bounds.radius().max(1e-6);
                    part.draped = self.filming || advancing || drapes(across, part.draped);
                    part.draped
                };
                if !advancing && !model.rig.is_empty() {
                    let blends = state.animation.as_ref().is_some_and(ready::blends);
                    root.beat.load += beat::load(&model.rig, blends);
                    root.beat.px = root.beat.px.max(now.px);
                }
                let tint = Vec3::from_slice(&part.finish.color[..3]) * Vec3::from_array(state.tint);
                if !sections.is_empty() {
                    // Every section was prepared from the current projection
                    // and a stable paint. Global palette and light budgets,
                    // history and shadow submission stay in their exact order.
                    debug_assert!(skin_view.is_some() && worn && kept.is_none());
                    for (i, section) in sections.iter_mut().enumerate() {
                        let old = if reset { world } else { part.previous[i] };
                        part.previous[i] = world;
                        if saves {
                            part.held.as_mut().unwrap().rows[i].leaves = section.light.take();
                        }
                        let held = (saves || section.held)
                            .then(|| part.held.as_ref().unwrap().rows[i].leaves.as_ref()).flatten();
                        out.leaves(held, section.light.as_ref(), None, moved.as_ref(), section.limit);
                        let Some((mut made, hits)) = section.made else {
                            out.stats.culled += usize::from(section.culled);
                            continue;
                        };
                        let palette = *joint_base.get_or_insert_with(|| {
                            gpu.samples.upload(clocks, &part.pose.joints, &part.previous_joints, reset || keeps, &mut self.joints, &mut out.stats)
                        });
                        let slot = &mut made.object.meta[1];
                        let joints = palette as u32 + (*slot & JOINT_MASK);
                        *slot = pack_joints_material(joints, *slot >> 20);
                        let b = skinned[i];
                        let sent = rest::Sent { made, hits, matrix: world, old, bounds: b, reach: b, joints, morph: 0, sim: false };
                        out.piece(&env, &who, &now, custom.as_deref().map(|m| &m.parameters), part, model, gpu, i, sent);
                    }
                    part.drawn = visible;
                    continue;
                }
                // First work out the pieces that are not known from the last frame.
                fresh.clear();
                // With no retained rows, pieces already arrive in submission
                // order. Avoid staging a large Sent and its leaves for each
                // mesh and walking them again. A single programmable piece
                // has already prepared its entire table when it is submitted.
                let immediate = kept.is_none() && !advancing && !simulated && !audit && !gathers
                    && (model.pieces.len() == 1 || !part.piece_materials.iter().flatten().any(|m| m.programmable));
                if let Some(k) = &mut kept {
                    k.fit(base, if part.high { gpu.loaded.map(|page| (page, part.step)) } else { None }, now.traced_active);
                }
                // Those of an actor that rests know all that a paint says.
                let mut paints = if advancing { Default::default() } else { std::mem::take(&mut part.paints) };
                paints.fit((worn && kept.is_none()).then_some((part.high, part.step)), model.pieces.len());
                for (i, piece) in model.pieces.iter().enumerate() {
                    if kept.as_mut().is_some_and(|k| k.rows[i].holds(custom.as_deref().map(|m| &m.parameters), part.program(i).flatten())) {
                        continue;
                    }
                    let (matrix, b, offset, reach, solid) = match &kept {
                        Some(k) => (world, k.rows[i].bounds, None, k.rows[i].reach, k.rows[i].solid),
                        None if skin_view.is_some() => {
                            let solid = moved.map_or(skinned[i], |m| m.along(part.held.as_ref().unwrap().rows[i].solid));
                            (world, skinned[i], None, skinned[i], solid)
                        }
                        None => current[i],
                    };
                    let old = if reset { matrix } else { part.previous[i] };
                    part.previous[i] = matrix;
                    let program = part.program(i);
                    #[cfg(not(fault = "section_mask_ignore_hide"))]
                    if i < 32 && (section_mask & (1u32 << i)) == 0 {
                        continue;
                    }
                    // Strands draw once they have begun to fade in, over
                    // their cards. The cards stay as the body of the hair
                    // and go on casting its shadow, so neither changes
                    // with the form.
                    let (show, casts) = match piece.tress {
                        Some(Tress::Strands) if part.tress <= 0. => continue,
                        Some(Tress::Strands) => (true, false),
                        Some(Tress::Cards) | None => (true, true),
                    };
                    let made;
                    let paint = match paints.get(i, custom.as_deref().map(|m| &m.parameters), program) {
                        Some(paint) => paint,
                        None => {
                            made = paint::Paint::of(part, i, piece, &gpu.volume[i], state, tint, tables, custom.as_deref_mut());
                            paints.keep(i, &made, || rest::Stamp::of(custom.as_deref().map(|m| &m.parameters), program, made.custom[1]));
                            &made
                        }
                    };
                    // Traced light crosses glass and takes its colour, so a
                    // traced picture keeps the shadow that a map cannot hold.
                    // A vertex program moves on the GPU. Its parameters are
                    // checked by Stamp, and its depth clocks run at submission.
                    // Slabs take rows in a table that is filled every frame.
                    let own = paint.slab.is_some();
                    let mut row = kept.as_mut().map(|k| &mut k.rows[i]).filter(|_| !own);
                    if let Some(row) = &mut row {
                        row.program = rest::Stamp::of(custom.as_deref().map(|m| &m.parameters), program, paint.custom[1]);
                    }
                    if paint.unseen {
                        if let Some(row) = row {
                            (row.ready, row.prepared) = (true, None);
                        }
                        continue;
                    }
                    // A strand has no test of its own. The slot tells the
                    // shader what it is and how far it has faded in.
                    let strand = piece.tress == Some(Tress::Strands);
                    let cutoff = if strand { -part.tress.clamp(1. / 64., 1.) } else { paint.cutoff };
                    let &paint::Paint { opacity, coverage, .. } = paint;
                    // The one comparison of the compact profile would show the
                    // dots of a part shadow, so glass casts a full one or none.
                    let shade = if view.compact { paint.shade.round() } else { paint.shade };
                    let casts = casts && shade > 0.;
                    let mut leaves = None;
                    let stands = part.gi && !beyond && coverage > 0. && opacity > 0.45 && solid.radius() > 0.015;
                    let piece_budget = gpu.volume[i].probe_budget(world, split_limit, available);
                    let mut held = stands && moved.is_some() && piece.skin.is_some();
                    if stands && !held {
                        let &paint::Paint { power, albedo, sheer, leafy, .. } = paint;
                        let volume = &gpu.volume[i];
                        let bones = if split_limit == 0 { &volume.compact_occluders } else { &volume.occluders };
                        let proxies = if piece.skin.is_some() {
                            bones.len()
                        } else {
                            piece.boxes.len()
                        };
                        // Traced probe rays skip these boxes while the traced instance is active. See traced.rs.
                        let covered = part.traced.get(i).copied().unwrap_or(false) && (now.broken_traced || part.covers(i));
                        // Only rays that read boxes need those that follow the ground.
                        let traced_ground = covered && piece.material.vertex_layers.is_some();
                        // The rest size is stable over a clip. Switching the
                        // number of leaves per frame would invalidate probes.
                        let divides = proxies > piece.skin.is_some() as usize
                            && !sheer
                            && !traced_ground
                            && volume.rest.transform(matrix).radius() > 0.4;
                        let sim_key = crate::gpu_sim::SimPieceKey {
                            root_index,
                            part_index,
                            piece_index: i,
                            high_lod: part.high,
                        };
                        let piece_has_sim = simulated
                            && self.pres_sim.has_piece(sim_key);
                        let rigid = opacity>=1. && coverage>=1. && !paint.blend && piece.skin.is_none()
                            && offset.is_none() && piece.material.wind.is_none() && !piece_has_sim && !paint.bulges;
                        let sheet = piece_has_sim
                            .then(|| self.pres_sim.piece_box(sim_key, sim_root(&self.pres_sim, sim_key, matrix, &part.pose)))
                            .flatten();
                        let flat = sheet.is_some() && opacity >= 1. && !paint.blend;
                        let stand = rigid.then(|| planes::Stand::new(matrix));
                        // `local` has its own axes. A box that is `loose` around a
                        // sheet too small or too round for them is open inside.
                        let leaf = |b: Bounds, coverage: f32, local: Option<(Bounds, &planes::Stand)>, loose: Option<f32>, ground: bool| {
                            if coverage <= 0. {
                                return None;
                            }
                            let (lo, hi) = rest::thick(b);
                            let mut proxy = BoxProxy::bounds(
                                lo,
                                hi,
                                albedo.clamp(Vec3::ZERO, Vec3::ONE),
                                root.tag,
                                power,
                            );
                            // Negative values flag fractional coverage before
                            // flattening. max.w retains the original radiance.
                            if coverage < 1. {
                                proxy.albedo[3] = -coverage;
                            } else if ground {
                                proxy = proxy.ground();
                            }
                            if covered {
                                proxy.max[3] = -1. - proxy.max[3];
                            }
                            if leafy {
                                proxy = proxy.leaves();
                            }
                            if piece.skin.is_some() {
                                proxy = proxy.envelope(root.tag);
                            }
                            let planes = local.filter(|_| (rigid || flat) && coverage>=1.)
                                .and_then(|(local, stand)| stand.planes(local, b.center(), &mut proxy));
                            if let Some(fill) = loose.filter(|_| planes.is_none()) {
                                if fill * coverage < 1. {
                                    proxy.albedo[3] = -fill * coverage;
                                }
                                proxy = proxy.envelope(root.tag);
                            }
                            Some((proxy, planes))
                        };
                        let divides = divides && sheet.is_none();
                        // Without room for them now there is none later in this frame either.
                        let full = out.proxies.len().saturating_add(proxies) > piece_budget;
                        let split = if !divides || full && row.is_none() && !saves {
                            vec![]
                        } else if let Some(skin) = piece.skin {
                            let start = part.pose.starts[skin];
                            let mut all = Vec::with_capacity(proxies);
                            all.extend(bones.iter().filter_map(|&(bone, bounds, fill)| {
                                // Only a split proxy still needs a world-space
                                // joint after the workers have fitted its piece.
                                let matrix = if skinned.is_empty() {
                                    placed[start + bone]?
                                } else {
                                    let joint = part.pose.joints[start + bone];
                                    (joint != Mat4::ZERO).then(|| world * joint)?
                                };
                                leaf(bounds.displaced(offset).transform(matrix), fill * coverage, None, None, false)
                            }));
                            all
                        } else {
                            piece.boxes.iter().zip(piece.solids()).enumerate().filter_map(|(k, (&[lo, hi], solid))| {
                                let all=Bounds {lo:Vec3::from_array(lo),hi:Vec3::from_array(hi)};
                                let [a,b]=solid.bounds;
                                let own=solid.slant.filter(|_|rigid).map(|s|planes::Stand::leaning(matrix*s));
                                let stand=own.as_ref().or(stand.as_ref()).map(|s|(Bounds {lo:a,hi:b},s));
                                leaf(all.displaced(offset).transform(matrix),volume.filled(Some(k),all,matrix,coverage),stand,None,solid.ground)
                            }).collect()
                        };
                        let whole = if let Some(sheet) = sheet {
                            let axes = Mat4::from_mat3(sheet.turn);
                            let local = Bounds { lo: sheet.lo, hi: sheet.hi };
                            let world = local.transform(axes);
                            let d = (world.hi - world.lo).max(Vec3::splat(0.03));
                            let fill = sheet.area * sheet.turn.z_axis.abs().element_sum() / (d.x * d.y + d.y * d.z + d.z * d.x);
                            leaf(world, coverage, Some((local, &planes::Stand::new(axes))), Some(fill.min(1.)), false)
                        } else {
                            leaf(solid, volume.filled(None, volume.rest, matrix, coverage), stand.as_ref().map(|s| (volume.rest, s)), None, false)
                        };
                        if !sheer {
                            let mut light = rest::Leaves::new(whole, split, if divides { proxies } else { usize::MAX });
                            light.large_tile = divides && volume.rigid_cells && volume.probe_budget(world, 0, 1) == 1;
                            leaves = Some(light);
                        }
                        if saves && piece.skin.is_some() && let Some(kept) = &mut part.held {
                            kept.rows[i].leaves = leaves.take();
                            held = true;
                        }
                    }
                    if advancing {
                        fresh.push(rest::Fresh { index: i, leaves, held, made: None });
                        continue;
                    }
                    if immediate {
                        let retained = part.held.as_ref().filter(|_| held).and_then(|h| h.rows[i].leaves.as_ref());
                        out.leaves(retained, leaves.as_ref(), None, moved.as_ref(), piece_budget);
                    }
                    let haze = now.is_haze(&env, paint.blend, paint.custom[0]);
                    let hits = {
                        let shadows = if casts { now.casts(&env, b, reach, false, haze) } else { Default::default() };
                        rest::Hits { visible: show && now.in_view(&env, reach), ..shadows }
                    };
                    // Warm a simple moving draw even if it enters off camera. Otherwise
                    // it must repeat the entire ordered walk on each turn until it
                    // crosses the frustum. These templates can't reserve a palette,
                    // a slab or morph rows and never participate in GI. A haze-only
                    // caster still uses its own shadow frustum, even off camera.
                    let moving = mobile && immediate && !part.gi
                        && ((!part.casts && !part.shadow_only) || (haze && paint.shade == 1.))
                        && lists::Moving::accepts(part, model, paint);
                    if row.is_none() && !hits.any() && !gathers && !moving {
                        out.stats.culled += 1;
                        if !immediate {
                            fresh.push(rest::Fresh { index: i, leaves, held, made: None });
                        }
                        continue;
                    }
                    let joint_base = piece.skin.map(|k| part.pose.starts[k] + *joint_base.get_or_insert_with(|| {
                        if let (Some(pieces), Some(slot)) = (broken, part.debris.as_mut()) {
                            // A repeated fracture version has identical matrices even on
                            // the first resting frame, before the bounds cache is warm.
                            self.scenery.changed(slot, pieces.version, &part.pose.joints, &part.previous_joints, reset || keeps || lies)
                        } else {
                            gpu.samples.upload(clocks, &part.pose.joints, &part.previous_joints, reset || keeps, &mut self.joints, &mut out.stats)
                        }
                    }));
                    let joints = joint_base.map_or(0, |first| first as u32 + 1);
                    let mut morph = if let Some(shapes) = &gpu.volume[i].shapes {
                        let now = part.pose.weights(piece.node);
                        let previous = if reset || keeps {
                            now
                        } else {
                            part.previous_morphs[&piece.node.unwrap()].as_slice()
                        };
                        self.morphs.append(shapes.span(part.high), now, previous, shapes.wrinkle(now))
                    } else {
                        0
                    };
                    let has_morph = morph != 0;
                    out.stats.morph_parts += usize::from(has_morph);
                    let desc_cap = if has_any_pres_sim {
                        self.descriptor_limit
                    } else {
                        self.morphs.capacity
                    };
                    if let Some(slab_words) = paint.slab {
                        if has_morph {
                            if self.morphs.rows.len() < desc_cap {
                                let head = ((morph >> 8) - 1) as usize;
                                let slab_row = self.morphs.rows.len();
                                self.morphs.rows.push(slab_words);
                                self.morphs.rows[head][2] = 0x8000_0000 | (slab_row as u32 + 1);
                                out.stats.slab_rows += 1;
                            }
                        } else if self.morphs.rows.len() + 2 <= desc_cap {
                            let head = self.morphs.rows.len();
                            let slab_row = head + 1;
                            self.morphs.rows.push([0, 0, 0x8000_0000 | (slab_row as u32 + 1), 0]);
                            self.morphs.rows.push(slab_words);
                            morph = ((head as u32) + 1) << 8;
                            out.stats.slab_rows += 2;
                        }
                    }
                    let mut has_pres_sim = false;
                    let mut meta = morph;
                    if simulated {
                        let sim_key = crate::gpu_sim::SimPieceKey {
                            root_index,
                            part_index,
                            piece_index: i,
                            high_lod: part.high,
                        };
                        if self.pres_sim.has_piece(sim_key)
                            && self.morphs.rows.len() + 2 <= self.descriptor_limit
                        {
                            let sim_root = sim_root(&self.pres_sim, sim_key, matrix, &part.pose);
                            if !self.filming {
                                self.pres_sim.appear(sim_key, across);
                            }
                            if let Some(desc) = self.pres_sim.submit_piece(
                                sim_key,
                                sim_root,
                                self.sim_reset || !part.drawn,
                                cut,
                                self.strands,
                            ) {
                                let at = self.morphs.rows.len();
                                self.morphs.rows.push([
                                    desc.base_vertex,
                                    desc.now_word,
                                    desc.old_word,
                                    morph,
                                ]);
                                self.morphs.rows.push([
                                    1u32,
                                    1.0f32.to_bits(),
                                    1.0f32.to_bits(),
                                    desc.travel.to_bits(),
                                ]);
                                meta = 0x8000_0000 | (((at + 1) as u32) << 8);
                                has_pres_sim = true;
                            }
                        }
                    }
                    let made = make_draw(
                        model, gpu, part, i, root.tag, matrix, (part.high, part.step), sight, paint, shade,
                        cutoff, strand, haze, meta, morph, has_morph, has_pres_sim.then(|| self.pres_sim.epoch()),
                        row.is_some() || hits.near || hits.sun(), self.frame, broken.map(|p| p.version), joint_base,
                        &mut skin_rows, &mut skin_prefix, &mut self.stamps,
                    );
                    if let Some(row) = &mut row {
                        (row.ready, row.prepared) = (true, Some(std::sync::Arc::new(rest::Prepared { made, leaves })));
                    } else {
                        if moving {
                            let stamp = rest::Stamp::of(custom.as_deref().map(|m| &m.parameters), part.program(i), made.object.custom_mat[1]);
                            let cached = lists::Moving { made, base, stamp };
                            if let Some(mut slot) = prior.take() {
                                *slot = cached;
                                paints.moving = Some(slot);
                            } else {
                                paints.moving = Some(Box::new(cached));
                            }
                            if !hits.any() {
                                out.stats.culled += 1;
                                continue;
                            }
                        }
                        let sent = rest::Sent { made, hits, matrix, old, bounds: b, reach, joints, morph, sim: has_pres_sim };
                        if immediate {
                            out.piece(&env, &who, &now, custom.as_deref().map(|m| &m.parameters), part, model, gpu, i, sent);
                        } else {
                            fresh.push(rest::Fresh { index: i, leaves, held, made: Some(sent) });
                        }
                    }
                }
                if !advancing {
                    part.paints = paints;
                }
                if immediate {
                    debug_assert!(fresh.is_empty() && part.rest.is_none());
                    part.drawn = visible;
                    continue;
                }
                // Merge the retained and newly prepared pieces in model order.
                let mut fresh = fresh.drain(..).peekable();
                for i in 0..model.pieces.len() {
                    // Most pieces are kept, so this looks before it takes.
                    let new = if fresh.peek().is_some_and(|f| f.index == i) { fresh.next() } else { None };
                    let row = kept.as_ref().map(|k| &k.rows[i]).filter(|r| r.ready);
                    let held = part.held.as_ref().filter(|_| new.as_ref().is_some_and(|n| n.held)).and_then(|h| h.rows[i].leaves.as_ref());
                    let leaves = new.as_ref().map_or_else(|| row.and_then(rest::Row::leaves), |n| n.leaves.as_ref());
                    let piece_budget = gpu.volume[i].probe_budget(world, split_limit, available);
                    out.leaves(held, leaves, row, moved.as_ref(), piece_budget);
                    let sent = match (new, row) {
                        (Some(new), _) => new.made,
                        (None, Some(rest::Row { prepared: Some(piece), bounds, reach, .. })) => {
                            let sent = now.sent(&env, &piece.made, *bounds, *reach, &world);
                            out.stats.culled += usize::from(sent.is_none());
                            sent
                        }
                        _ => None,
                    };
                    let Some(sent) = sent else { continue };
                    out.piece(&env, &who, &now, custom.as_deref().map(|m| &m.parameters), part, model, gpu, i, sent);
                }
                part.rest = kept;
                part.drawn = visible;
                if advancing {
                    (part.high,part.step,part.tress)=drawn;
                }
            }
            if out.stats.submitted != before {
                out.stats.visible += 1;
            }
            if audit {
                let mut mark = json!({"id":root.id,"tag":root.tag,"driven":driven,"controller":root.controller,
                "world":parent.to_cols_array(),"parts":root.parts.len(),"clips":clips,"targets":targets,"drawn":out.stats.submitted-before,
                "status":if out.stats.submitted>before{"submitted"}else{"culled"}});
                if shape_count > 0 {
                    mark["morphCount"] = json!(shape_count);
                    mark["morphs"] = Value::Array(shape_weights);
                }
                if let Some(gait) = state.animation.as_ref().and_then(|a|a.locomotion.as_ref()).filter(|_|direct) {
                    mark["locomotion"] = json!({"decision":gait.decision,"tick":gait.tick,"velocity":gait.velocity,
                        "jumped":gait.jumped,"pelvisDrop":pelvis_drop,"contacts":contacts});
                }
                self.marks.push(mark);
            }
        }
        drop(turns);
        self.ready.finish();
        out.flush(&env);
        out.close(self);
        (self.lists, self.groups) = (out, groups);
        // The light picks from all of them: see `Chosen` in lighting.rs. Cut short
        // here, the list would differ with every step of the camera, and light
        // probes would start over for boxes that never moved.
        self.stats.omitted_proxies = self.proxies.len().saturating_sub(proxy_limit);
        self.opaque.compile(&self.objects, &mut self.instances, false);
        self.opaque.join_cuts(&mut self.custom_cuts);
        self.sorted_boxes.clear();
        self.sorted_boxes.extend(self.opaque.boxed.iter().flatten().map(|&i| self.boxes[i as usize]));
        self.transparent.compile(&self.objects, &mut self.instances, true);
        let bends = |master| custom.as_ref().is_some_and(|c| c.bends_scene(master));
        let reach = self.transparent.reach.as_deref().unwrap_or_default();
        self.transparent_layers = if self.stats.bending > 0 {
            crate::render::layers(&self.transparent.draws, reach, &sight.views().iter().map(|v| v.clip).collect::<Vec<_>>(), bends)
        } else {
            crate::render::in_turn(&self.transparent.draws, bends)
        };
        self.surface_layers.compile(&self.objects, &mut self.instances, true);
        self.haze.pending.sort_unstable_by_key(|p| (p.custom_master, p.start));
        self.haze.compile(&self.objects, &mut self.instances, true);
        self.viewmodel_opaque.compile(&self.objects, &mut self.instances, false);
        self.viewmodel_transparent.compile(&self.objects, &mut self.instances, true);
        // Those of lamps wait until it is known which of them draw.
        if self.sun_frustums.is_none() {
            self.shadow.compile(&self.objects, &mut self.instances, false);
        }
    }
    /// After a step between two pictures, once cloth has met the limbs in their new pose.
    fn restore_shown(&mut self) {
        for (root, parts) in std::mem::take(&mut self.shown) {
            self.roots[root].gone = false;
            for (part, shown) in self.roots[root].parts.iter_mut().zip(parts) {
                shown.restore(part);
            }
        }
    }
    /// Compile only the per-cascade sun shadow batches that will actually draw
    /// this frame, leaving skipped or cached static batches out of `instances`.
    fn commit_shadow_batches(&mut self, actions: [crate::cascades::Action; crate::cascades::CASCADES], lamps: [&[crate::shadows::Draw]; 2], tiles: &crate::sun_tiles::Due) {
        // Of a map that draws some tiles, only what reaches into them.
        let frustums = self.sun_frustums.unwrap_or_default();
        let due = |k: usize, center: Vec3, half: Vec3| k.checked_sub(2).and_then(|k| tiles.get(k)?.as_ref()).is_none_or(|t| t.touches(frustums[k].rect(center, half + 0.02)));
        // `lamps` are the faces that draw what holds still, and those that
        // draw what moves over it.
        let wanted = |reach: Vec4, half: Vec3| lamps[usize::from(reach.w.is_sign_negative())].iter().any(|l| l.volume.touches(reach.truncate(), half + 0.01));
        self.sun_actions = actions;
        self.sun_drawn_parts = [0; crate::cascades::CASCADES];
        self.sun_drawn_draws = [0; crate::cascades::CASCADES];
        self.sun_committed_attr.clear();
        let mut static_drawn_mask = 0u8;
        let mut dynamic_drawn_mask = 0u8;
        let mut drawn_triangles = 0usize;
        for (k, action) in actions.into_iter().enumerate() {
            if action.draws_static() {
                self.sun_static[k].pending.retain(|p| due(k, p.reach.truncate(), p.half));
                self.sun_static_attr[k].retain(|a| {
                    let [lo, hi] = [a.bounds.min, a.bounds.max].map(Vec3::from_array);
                    due(k, (lo + hi) * 0.5, (hi - lo) * 0.5)
                });
                let n = self.sun_static[k].pending.len();
                self.sun_static[k].compile(&self.objects, &mut self.instances, false);
                self.sun_drawn_parts[k] += n;
                self.sun_drawn_draws[k] += self.sun_static[k].draws.len();
                drawn_triangles += self.sun_static[k]
                    .draws
                    .iter()
                    .map(|d| (d.indices.len() / 3) * d.instances.len())
                    .sum::<usize>();
                if self.collect_shadow_attribution {
                    self.sun_committed_attr.append(&mut self.sun_static_attr[k]);
                } else {
                    self.sun_static_attr[k].clear();
                }
                static_drawn_mask |= 1u8 << k;
            } else {
                self.sun_static[k].clear();
                self.sun_static_attr[k].clear();
            }
            if action.draws_dynamic() {
                let n = self.sun_dynamic[k].pending.len();
                self.sun_dynamic[k].compile(&self.objects, &mut self.instances, false);
                self.sun_drawn_parts[k] += n;
                self.sun_drawn_draws[k] += self.sun_dynamic[k].draws.len();
                drawn_triangles += self.sun_dynamic[k]
                    .draws
                    .iter()
                    .map(|d| (d.indices.len() / 3) * d.instances.len())
                    .sum::<usize>();
                if self.collect_shadow_attribution {
                    self.sun_committed_attr.append(&mut self.sun_dynamic_attr[k]);
                } else {
                    self.sun_dynamic_attr[k].clear();
                }
                dynamic_drawn_mask |= 1u8 << k;
            } else {
                self.sun_dynamic[k].clear();
                self.sun_dynamic_attr[k].clear();
            }
        }
        if self.sun_frustums.is_some() {
            self.shadow.pending.retain(|p| wanted(p.reach, p.half));
            self.shadow.compile(&self.objects, &mut self.instances, false);
        }
        // One row and one cut serve every shadow map that a caster is in.
        self.casts.clear();
        self.lamp_cuts.clear();
        self.cut_draws.iter_mut().flatten().for_each(Vec::clear);
        self.cut_casters.sort_by_key(|c| (c.master, c.masked));
        for c in &self.cut_casters {
            let mut drawn = [c.masks[0] & static_drawn_mask, c.masks[1] & dynamic_drawn_mask];
            for k in 2..2 + crate::cascades::DISTANT {
                if drawn[0] >> k & 1 != 0 && !due(k, c.reach.truncate(), c.half) {
                    drawn[0] &= !(1 << k);
                }
            }
            let near = c.lamps && wanted(c.reach, c.half);
            let due = near || drawn != [0; 2];
            self.casts.push(crate::refinement::Cast { job: c.job, drawn: due, matrix: c.matrix, wind: c.wind });
            if !due {
                continue;
            }
            let instance = self.instances.len() as u32;
            self.instances.push(self.objects[c.object as usize]);
            let draw = CutDraw { master: c.master, masked: c.masked, job: c.job, instance, reach: c.reach, half: c.half };
            if near {
                self.lamp_cuts.push(draw);
            }
            for (k, lists) in self.cut_draws.iter_mut().enumerate() {
                for (list, mask) in lists.iter_mut().zip(drawn) {
                    if mask >> k & 1 != 0 {
                        list.push(draw);
                        self.sun_drawn_parts[k] += 1;
                        self.sun_drawn_draws[k] += 1;
                        drawn_triangles += c.least as usize / 3;
                    }
                }
            }
        }
        self.sun_unique_drawn = self
            .sun_piece_masks
            .iter()
            .filter(|&&(sm, dm)| (sm & static_drawn_mask) != 0 || (dm & dynamic_drawn_mask) != 0)
            .count();
        self.stats.shadow = self.sun_unique_drawn;
        self.stats.shadow_triangles = drawn_triangles;
    }
}
/// Bytes of a block of packed vertices.
pub(crate) const BLOCK: usize = pack::BLOCK * 4;

/// Scratch space to slide resident cluster pages together. WebGPU forbids a
/// copy within one buffer, so each range goes through scratch.
struct Relocation {
    vertices: Buffer,
    indices: Buffer,
    /// For models of streamed cells, whose indices name the blocks themselves.
    shift: Option<wgpu::ComputePipeline>,
}
impl Relocation {
    /// `plain` if the pool has pages with plain indices. They need a shader.
    fn new(d: &Device, [blocks, words]: [u32; 2], plain: bool) -> Self {
        let scratch = |name, bytes: usize| empty(d, name, B::COPY_SRC | B::COPY_DST, bytes.max(4));
        Self {
            vertices: scratch("relocated cluster vertices", blocks as usize * BLOCK),
            indices: scratch("relocated cluster triangles", words as usize * 4),
            shift: plain.then(|| {
                let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
                    label: Some("shift indices"),
                    source: wgpu::ShaderSource::Wgsl(world::wgsl!("shaders/relocate.wgsl").into()),
                });
                d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some("shift indices"), layout: None, module: &module, entry_point: Some("rebase"), compilation_options: Default::default(), cache: None,
                })
            }),
        }
    }
    /// Submit the moves before any later write to the pools. The caller then
    /// publishes the new addresses with `moved`. Earlier frames finished
    /// with the old ranges, and the next frame's cut reads only the new ones.
    fn apply(&self, d: &Device, q: &Queue, vertices: &Buffer, indices: &Buffer, fixed: [usize; 2], moves: &[crate::residency::Move], starts: &Starts) {
        let mut e = d.create_command_encoder(&Default::default());
        let blocks = moves.iter().map(|m| (m.vertex, m.vertices)).collect::<Vec<_>>();
        let words = moves.iter().map(|m| (m.index, m.indices)).collect::<Vec<_>>();
        for (mut order, buffer, scratch, fixed, unit) in [(blocks, vertices, &self.vertices, fixed[0], BLOCK), (words, indices, &self.indices, fixed[1], 4)] {
            order.retain(|(at, n)| at[0] != at[1] && *n > 0);
            order.sort_unstable_by_key(|(at, _)| at[1]);
            for (at, n) in order {
                let [from, to] = at.map(|at| ((fixed + at as usize) * unit) as u64);
                let bytes = n as u64 * unit as u64;
                e.copy_buffer_to_buffer(buffer, from, scratch, 0, bytes);
                e.copy_buffer_to_buffer(scratch, 0, buffer, to, bytes);
            }
        }
        for m in moves.iter().filter(|m| m.vertex[0] != m.vertex[1] && m.indices > 0 && !starts.contains_key(&m.page)) {
            let Some(shift) = &self.shift else { continue };
            let job = [fixed[1] as u32 + m.index[1], m.indices, m.vertex[1].wrapping_sub(m.vertex[0]) << pack::LOCAL_BITS, 0];
            let job = crate::gpu::upload(d, "shifted indices", B::UNIFORM, &job);
            let group = crate::gpu::group(d, shift, &[crate::gpu::buf(0, indices), crate::gpu::buf(1, &job)]);
            let mut pass = e.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("shift indices"), timestamp_writes: None });
            pass.set_pipeline(shift);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(m.indices.div_ceil(256), 1, 1);
        }
        q.submit([e.finish()]);
        // A page names the blocks of its vertices in the words before its triangles.
        for m in moves.iter().filter(|m| m.vertex[0] != m.vertex[1]) {
            if let Some(starts) = starts.get(&m.page) {
                let heads = pack::run_heads(starts, fixed[0] as u32 + m.vertex[1]);
                q.write_buffer(indices, ((fixed[1] + m.index[1] as usize) * 4) as u64, bytemuck::cast_slice(&heads));
            }
        }
    }
}
/// The first block of each vertex group of a hierarchy page, from the page's own.
type Starts = BTreeMap<u32, Vec<u32>>;

pub struct Visuals {
    pub(crate) baked: Option<crate::baked::Baked>,
    pub(crate) cuts:Option<Cuts>,
    /// Model trees of the parts that the traced scene holds.
    pub traced: crate::traced::Library,
    /// Bounded pool for hierarchy pages behind the fixed region.
    pub residency:Option<crate::residency::Residency>,
    /// Pages evicted, or refused for lack of room, since the last drain.
    /// The streaming client may request them again.
    pub released:Vec<u32>,
    /// Vertex blocks and indices reserved at the front of the model buffers
    /// for the foundation and conventional detail pages, which never move.
    fixed: [usize; 2],
    starts: Starts,
    /// Created when the first pages of the pool slide.
    relocation: Option<Relocation>,
    /// The pool's next buffers in the making.
    #[cfg(not(target_arch = "wasm32"))]
    making: Option<pool::Making>,
    /// Blocks and words of the largest hierarchy page.
    largest_page: [u32; 2],
    /// Advice on each model's clusters, for the report.
    advice: Value,
    /// The nodes of each page of the hierarchy, and its model.
    page_nodes: art::refinement::Contents,
    page_models: BTreeMap<u32, u32>,
    device: Device,
    planner: Box<Planner>,
    presentation_preview: crate::presentation_preview::PresentationPreview,
    /// Blocks of packed vertices, which the vertex shaders read as storage.
    pub(crate) vertices: Buffer,
    pub(crate) indices: Buffer,
    pub(crate) instances: Buffer,
    /// Identity `[0, 1, 2, ...]` u32 stream bound at vertex slot 0 for `visual`
    /// so indirect cluster draws stay portable without INDIRECT_FIRST_INSTANCE.
    pub(crate) instance_ids: Buffer,
    /// Where the triangles of each object start, for the notes of notes.rs. Made on first use.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) note_starts: Option<Buffer>,
    /// Finds the opaque pieces that stand behind others.
    pub(crate) behind: crate::behind::Behind,
    /// Whether the scene has clusters that compute can rasterize.
    pub(crate) vis_supported: bool,
    pub joints: Buffer,
    pub deltas: Buffer,
    delta_count: usize,
    #[cfg(not(target_arch = "wasm32"))]
    detail_delta_budget: usize,
    /// Vertices, their blocks and indices of the fixed pages so far.
    vertex_count: usize,
    block_count: usize,
    index_count: usize,
    /// Why `vis_supported` is false.
    pub(crate) vis_missing: Option<String>,
    /// Whether this scene may pass the limits for browsers, see `is_unlimited` of its budgets.
    native: bool,
    pub bytes: usize,
}
fn has_local_shadow_maps(p: &Project) -> bool {
    p.scene.entities.iter().any(|entity| {
        entity.components.light.as_ref().and_then(|light| light.shadow)
            == Some(world::illumination::Shadow::Map)
    })
}

/// Reserve a draw per view, per sun cascade (static or dynamic), and for
/// local shadows when present. Account for the entire bound storage range,
/// including all repeated pieces, before allocating CPU or GPU buffers.
fn instance_capacity(pieces: usize, local_shadows: bool, limit: u64) -> Result<usize, String> {
    let passes = 1 + crate::cascades::CASCADES + usize::from(local_shadows);
    let count = pieces.saturating_mul(passes).max(1);
    let bytes = (count as u64).saturating_mul(size_of::<Object>() as u64);
    let limit = limit.min(isize::MAX as u64);
    if count > u32::MAX as usize || bytes > limit {
        return Err(format!(
            "visual instances need {bytes} bytes for {pieces} placed pieces across {passes} passes, usable buffer limit {limit} bytes"
        ));
    }
    Ok(count)
}

/// Fit the clustered residency pool budget to the largest binding that the
/// shaders may read, for the vertex blocks and for the triangles.
pub(crate) fn fit_residency_budget(requested: usize, fixed: [usize; 2], clustered: &[(u32, u32)], limit: [usize; 2]) -> usize {
    let pages = clustered.iter().map(|p| [u64::from(p.0), u64::from(p.1)]);
    let total = pages.clone().fold([0; 2], |a, p| [a[0] + p[0], a[1] + p[1]]);
    let largest = pages.fold([0; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
    // Vertices are addressed by block, which reaches less far than some cards.
    let most = [(limit[0] / BLOCK).min(pack::MOST_BLOCKS).saturating_sub(fixed[0]), (limit[1] / 4).saturating_sub(fixed[1])];
    requested.min(crate::residency::Residency::room(BLOCK, total, largest, most.map(|n| n as u64)))
}

/// For the path tracer.
#[cfg(any(test, feature = "path-tracer"))]
impl Visuals {
    /// Collect every piece of the next `update`.
    pub(crate) fn gather(&mut self) {
        self.planner.gather_next = true;
    }
    pub(crate) fn is_gathered(&self) -> bool {
        self.planner.gathered.is_some()
    }
    pub(crate) fn gathered(&self) -> &[Gathered] {
        self.planner.gathered.as_deref().unwrap_or_default()
    }
}
/// Validates the resident model geometry floor (geometry that stays plus the
/// largest page of a cluster or of a cell's model) against the project's
/// geometry budget, allowing scenes whose sum of non-resident streamed pages
/// exceeds the resident ceiling.
fn check_visual_geometry_budget(
    fixed_vertices: usize,
    fixed_indices: usize,
    largest_clustered_page: (u32, u32),
    limit_vertices: usize,
    limit_indices: usize,
) -> Result<(), String> {
    let resident_min_v = fixed_vertices
        .checked_add(largest_clustered_page.0 as usize)
        .ok_or("model vertex overflow")?;
    let resident_min_i = fixed_indices
        .checked_add(largest_clustered_page.1 as usize)
        .ok_or("model index overflow")?;
    if resident_min_v > limit_vertices || resident_min_i > limit_indices {
        return Err(format!(
            "scene exceeds model capacity: resident floor {resident_min_v} vertices (limit {limit_vertices}) and {resident_min_i} indices (limit {limit_indices})"
        ));
    }
    Ok(())
}

impl Visuals {
    pub fn new(
        d: &Device,
        q: &Queue,
        p: &Project,
        manifest: &Manifest,
        mut stream: Stream,
        trace_rows: usize,
        budgets: &crate::tier::RenderBudgets,
        sims: Option<&dyn crate::gpu_sim::SimPrograms>,
    ) -> Result<Option<Self>, String> {
        if manifest.visuals.is_empty() {
            if !stream.vertices.is_empty()
                || p.scene
                    .entities
                    .iter()
                    .any(|e| e.components.visual.is_some())
            {
                return Err("Visual foundation missing".into());
            }
            return Ok(None);
        }
        let native = p.budgets().is_unlimited();
        let (pieces, bones) = manifest.visuals.placement_counts_for(native)?;
        let limits = d.limits();
        let storage_limit = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size as u64);
        // Cells come and go, so the buffer starts at the size of the scene
        // itself and grows when a live set needs more.
        let local_maps = has_local_shadow_maps(p) || world::levels::stream::enabled(p);
        let reserved: usize = manifest.visuals.copies()?.iter().zip(&manifest.visuals.models).map(|(c, m)| c[1] as usize * m.pieces.len()).sum();
        let shared_pieces = pieces - reserved;
        let instance_cap = instance_capacity(shared_pieces, local_maps, storage_limit)?;
        let delta_bytes = (stream.deltas.len() + manifest.visuals.detail_deltas()) * size_of::<MorphDelta>();
        let morph_room = (limits.max_storage_buffer_binding_size as usize).saturating_sub(delta_bytes);
        let mut planner = Box::new(Planner::within(p, manifest, &mut stream, morph_room)?);
        planner.scenery.reserve(&mut planner.roots[..planner.cells.shared], &manifest.visuals, bones)?;
        // Each body of a piece of glass can draw its far and its near faces.
        let bodies = planner.roots.iter().flat_map(|r| &r.parts).flat_map(|part| &planner.models[part.slot].volume).map(|v| v.bodies.len()).sum::<usize>();
        let instance_cap = (instance_cap + bodies * 2).min(storage_limit as usize / size_of::<Object>());
        // Checked as it was made. Packing can round what was not cooked for it.
        stream.pack();
        let most = storage_limit as usize / size_of::<Object>() / (1 + crate::cascades::CASCADES + usize::from(local_maps));
        // The buffer grows in powers of two, so the next one down must hold it.
        planner.cells.limit_pieces((most / 2).saturating_sub(shared_pieces));
        let traced = planner.trace(&manifest.visuals, &manifest.traced, &stream, trace_rows);
        if !planner.pres_sim.is_empty() {
            for (root_index, root) in planner.roots.iter_mut().enumerate() {
                for (part_index, part) in root.parts.iter_mut().enumerate() {
                    for (piece_index, flag) in part.traced.iter_mut().enumerate() {
                        if planner.pres_sim.has_piece(crate::gpu_sim::SimPieceKey {
                            root_index,
                            part_index,
                            piece_index,
                            high_lod: false,
                        }) {
                            *flag = false;
                        }
                    }
                    if part.traced.iter().all(|&f| !f) {
                        part.trees.clear();
                    }
                }
            }
        }
        let mut cuts=Cuts::new(d,&manifest.visuals.hierarchy,&planner.jobs,&planner.cells.rows.reserved,false,budgets.cut_indices,native)?;
        if let Some(c)=&mut cuts{c.found_clumps(d,q,&stream.vertices,&stream.indices);}
        let vertex_count = stream.vertices.len();
        let index_count = stream.indices.len();
        // Hierarchy pages and the models that only cells place come and go in
        // a pool sized by the profile budget. Every other model page keeps its
        // permanent place in the fixed region.
        let in_pool = |p: &art::scene::Page| cuts.as_ref().is_some_and(|c| c.pages.contains(&p.id)) || planner.pages.owns(p.id);
        let pooled = manifest.pages.iter().filter(|p| in_pool(p)).collect::<Vec<_>>();
        let stay = |size: fn(&art::scene::Page) -> u32| manifest.pages.iter().filter(|p| !in_pool(p)).try_fold(0usize, |sum, p| sum.checked_add(size(p) as usize));
        let geom = p.budgets().geometry;
        check_visual_geometry_budget(
            stay(|p| p.visual_vertices).ok_or("model vertex overflow")?,
            stay(|p| p.visual_indices).ok_or("model index overflow")?,
            pooled.iter().fold((0u32, 0u32), |a, p| (a.0.max(p.visual_vertices), a.1.max(p.visual_indices))),
            geom.vertices,
            geom.indices,
        )?;
        let clustered = pooled.iter().map(|p| p.room(!planner.pages.owns(p.id)).into()).collect::<Vec<(u32, u32)>>();
        let largest_page = clustered.iter().fold([0u32; 2], |a, p| [a[0].max(p.0), a[1].max(p.1)]);
        // The foundation is here, so its own size counts.
        let fixed = manifest.pages.iter().filter(|p| p.id != 0 && !in_pool(p)).map(|p| p.room(false))
            .fold([stream.blocks(), stream.indices.len()], |a, r| [a[0] + r[0] as usize, a[1] + r[1] as usize]);
        // Both buffers are read as storage.
        let limit = storage_limit as usize;
        // What cells place has no limit of its own, so the project's covers the pool.
        let most = if planner.pages.is_empty() { [limit; 2] } else {
            [geom.vertices.saturating_mul(std::mem::size_of::<ModelVertex>()), geom.indices.saturating_mul(4)].map(|n| n.min(limit))
        };
        let residency = (!pooled.is_empty()).then(|| {
            let budget = fit_residency_budget(budgets.geometry_budget, fixed, &clustered, most);
            let mut r = crate::residency::Residency::new(budget, BLOCK, &clustered);
            r.coarse = manifest.visuals.hierarchy.iter().flat_map(|g| g.coarse_pages()).collect();
            r.sizes = pooled.iter().zip(&clustered).map(|(p, r)| (p.id, [r.0, r.1])).collect();
            r
        });
        let (pool_v, pool_i) = residency.as_ref().map_or((0, 0), |r| r.pool());
        let max_v = fixed[0] + pool_v as usize;
        let max_i = fixed[1] + pool_i as usize;
        for (what, bytes) in [("vertices", max_v.saturating_mul(BLOCK)), ("indices", max_i.saturating_mul(4))] {
            if bytes > limit || max_v > pack::MOST_BLOCKS {
                return Err(format!(
                    "the model {what} that stay in graphics memory take {:.1} MiB and this graphics card reads at most {:.1} MiB in one binding. Turn on clusters for dense models, which then stream",
                    bytes as f64 / 1_048_576.,
                    limit.min(pack::MOST_BLOCKS * BLOCK) as f64 / 1_048_576.
                ));
            }
        }
        let relocation = (!planner.pages.is_empty()).then(|| Relocation::new(d, largest_page, true));
        let vis_missing = cuts.is_none().then(|| "no model of the scene has clusters".to_owned());
        let vis_supported = vis_missing.is_none();
        let vertices = empty(d, "model vertices", B::STORAGE | B::COPY_DST | B::COPY_SRC, max_v.max(1) * BLOCK);
        let indices = empty(
            d,
            "model indices",
            B::INDEX | B::COPY_DST | B::COPY_SRC | B::STORAGE,
            (max_i * 4).max(4),
        );
        let instances = empty(
            d,
            "visual instances",
            B::STORAGE | B::COPY_DST,
            // A piece can be drawn once to the view, once per sun cascade
            // (either static or dynamic), and once to local shadow maps.
            instance_cap * std::mem::size_of::<Object>(),
        );
        let instance_ids = Self::build_instance_ids(d, instance_cap);
        let joints = empty(
            d,
            "visual poses",
            B::STORAGE | B::COPY_DST,
            bones.max(1) * std::mem::size_of::<Joint>(),
        );
        let delta_count = stream.deltas.len();
        let detail_delta_budget = manifest.visuals.detail_deltas();
        let delta_bytes = planner
            .morphs
            .size(delta_count + detail_delta_budget)
            .max(16);
        if delta_bytes > d.limits().max_storage_buffer_binding_size as usize {
            return Err("model blend shapes exceed adapter buffer limit".into());
        }
        let deltas = empty(
            d,
            "blend shapes",
            B::STORAGE | B::COPY_DST | B::COPY_SRC,
            delta_bytes,
        );
        if delta_count > 0 {
            q.write_buffer(
                &deltas,
                planner.morphs.size(0) as u64,
                bytemuck::cast_slice(&stream.deltas),
            );
        }
        if let Some(sims) = sims {
            planner.pres_sim.share_programs(sims);
        }
        planner.pres_sim.attach_gpu(d, &deltas);
        let starts = pack::starts(&stream.groups);
        #[allow(unused_mut)]
        let mut baked = manifest.visuals.light.as_ref().map(|l| crate::baked::Baked::new(d, l)).transpose()?;
        #[cfg(any(test, feature = "path-tracer"))]
        baked.iter_mut().for_each(|b| b.starts.clone_from(&starts));
        let bytes = [&vertices, &indices, &instances, &instance_ids, &joints, &deltas]
            .into_iter()
            .map(|b| b.size() as usize)
            .sum::<usize>()
            + cuts.as_ref().map_or(0, |c| c.bytes)
            + planner.pres_sim.gpu_bytes()
            + baked.as_ref().map_or(0, |b| b.bytes());
        q.write_buffer(&vertices, 0, bytemuck::cast_slice(&stream.groups));
        q.write_buffer(&indices, 0, bytemuck::cast_slice(&pack::card_indices(&starts, &stream.indices, 0)));
        Ok(Some(Self {
            baked,
            advice: crate::refinement::advice(&manifest.visuals),
            page_nodes: art::refinement::Contents::new(&manifest.visuals.hierarchy),
            page_models: manifest.visuals.hierarchy.iter().flat_map(|g| g.spans().map(|s| (s[0], g.slot))).filter(|p| p.0 != 0).collect(),
            cuts,
            traced,
            residency,
            released: vec![],
            fixed,
            starts: BTreeMap::new(),
            relocation,
            #[cfg(not(target_arch = "wasm32"))]
            making: None,
            largest_page,
            device: d.clone(),
            planner,
            presentation_preview: Default::default(),
            vertices,
            indices,
            instances,
            instance_ids,
            #[cfg(not(target_arch = "wasm32"))]
            note_starts: None,
            behind: Default::default(),
            vis_supported,
            vis_missing,
            joints,
            deltas,
            delta_count,
            #[cfg(not(target_arch = "wasm32"))]
            detail_delta_budget,
            vertex_count,
            block_count: stream.blocks(),
            index_count,
            native,
            bytes,
        }))
    }
    pub fn install(
        &mut self,
        q: &Queue,
        id: u32,
        catalog: &Catalog,
        mut stream: Stream,
    ) -> Result<bool, String> {
        let clusters=self.cuts.as_ref().is_some_and(|c|c.pages.contains(&id));
        if clusters||self.planner.pages.owns(id){
            if clusters{
                if self.cuts.as_ref().is_some_and(|c|c.offsets[id as usize][1]!=0){return Err("duplicate cluster page".into())}
                self.page_nodes.verify(&catalog.hierarchy,id,&stream.vertices,&stream.indices)?;
                stream.pack_page();
            }else{
                self.check_page(catalog,id,&stream)?;
                stream.pack();
            }
            let words=if clusters{pack::page_words(stream.triangles.len())}else{stream.indices.len()};
            // The clock that `need` reads, where the page is as good as wanted.
            let frame=self.cuts.as_ref().map_or(self.planner.pages.clock,|c|c.frame);
            let handy=self.spare(id);
            let staging=handy&&self.planner.ahead.pages.contains(&id);
            let spare=handy&&!staging;
            let residency=self.residency.as_ref().ok_or("cluster pool missing")?;
            let (pool_v,pool_i)=residency.pool();
            if !stream.deltas.is_empty()||!stream.keys.is_empty()||!stream.packed.is_empty()||
                stream.blocks()>pool_v as usize||words>pool_i as usize{
                return Err("invalid cluster page payload or capacity".into())
            }
            let size=[stream.blocks()as u32,words as u32];
            // Avoid rematerializing every page's last-use clock on every
            // upload. These are precisely the two checks for a free admission.
            // The eviction planner reads demand only if one of them fails.
            let free = spare || (residency.free().holds(size) && residency.open(size));
            let demand = (!free).then(|| {
                let mut d = self.need();
                if staging { d.hold(&self.planner.ahead.pages); }
                d
            });
            let residency = self.residency.as_mut().unwrap();
            let room = match demand {
                Some(d) => residency.admit(id, size[0], size[1], frame, &d),
                None => residency.admit_spare(id, size[0], size[1], frame),
            };
            let Some(room)=room else{
                // Every resident page is still in use. Keep the parent and
                // let the client ask again once the cut lets one go.
                self.released.push(id);
                return Ok(false)
            };
            self.let_go(q,&room.evicted);
            if !room.moves.is_empty(){
                let relocation=self.relocation.get_or_insert_with(||Relocation::new(&self.device,self.largest_page,false));
                relocation.apply(&self.device,q,&self.vertices,&self.indices,self.fixed,&room.moves,&self.starts);
                self.moved(q,&room.moves);
            }
            let block=self.fixed[0]+room.vertex as usize;
            let first=self.fixed[1]+room.index as usize;
            let starts=pack::starts(&stream.groups);
            q.write_buffer(&self.vertices,(block*BLOCK) as u64,bytemuck::cast_slice(&stream.groups));
            let list=if clusters{
                let mut list=pack::run_heads(&starts,block as u32);
                list.extend_from_slice(&stream.triangles);
                list
            }else{
                pack::card_indices(&starts,&stream.indices,block as u32)
            };
            q.write_buffer(&self.indices,first as u64*4,bytemuck::cast_slice(&list));
            // The page table becomes visible only after both payload writes.
            if let Some(cuts)=self.cuts.as_mut().filter(|_|clusters){
                cuts.tell_clumps(&self.device,q,id,&stream.vertices,&stream.indices);
                cuts.install(q,id,(first+starts.len()) as u32,stream.triangles.len()as u32);
                self.starts.insert(id,starts);
            }else{
                self.planner.place_page(catalog,id,&stream,first as u32);
            }
            return Ok(true)
        }
        let (slot, m) = catalog
            .models
            .iter()
            .enumerate()
            .find(|(_, m)| m.detail.as_ref().is_some_and(|d| d.page == id))
            .ok_or("unbound model detail page")?;
        m.validate_detail_for(&stream, self.native)?;
        if self.planner.models[slot].loaded.is_some() {
            return Err("duplicate visual detail page".into());
        }
        stream.pack();
        if self.block_count + stream.blocks() > self.fixed[0]
            || self.index_count + stream.indices.len() > self.fixed[1]
            || self
                .planner
                .morphs
                .size(self.delta_count + stream.deltas.len())
                > self.deltas.size() as usize
        {
            return Err("model page exceeds allocation".into());
        }
        // Coarse simplification may remove a small island attached to one
        // joint. Include both LODs so skinned culling cannot lose that island.
        let ranges = &m.detail.as_ref().unwrap().ranges;
        for ((part, volume), &range) in m
            .pieces
            .iter()
            .zip(&mut self.planner.models[slot].volume)
            .zip(ranges)
        {
            volume.include_skin(part, &stream, m, range);
            volume.include_alpha(&stream, range);
            // The recognition looked at the coarse mesh alone.
            volume.panes = None;
            if let (Some(shapes), Some(span)) = (&mut volume.shapes, &part.detail_morph) {
                shapes.install(
                    span,
                    &stream,
                    self.vertex_count as u32,
                    self.delta_count as u32,
                );
            }
        }
        if !stream.deltas.is_empty() {
            q.write_buffer(
                &self.deltas,
                self.planner.morphs.size(self.delta_count) as u64,
                bytemuck::cast_slice(&stream.deltas),
            );
            self.delta_count += stream.deltas.len();
        }
        // Hair may take the vertices along.
        let vertices = stream.vertices.len();
        let added_sim_bytes = self.planner.pres_sim.on_detail_installed(
            slot,
            catalog,
            &mut stream,
            self.vertex_count as u32,
            &self.device,
            &self.deltas,
        );
        self.bytes += added_sim_bytes;
        let starts = pack::starts(&stream.groups);
        // Blend shapes count vertices through the whole scene.
        for &at in &starts {
            stream.groups[at as usize * pack::BLOCK] += self.vertex_count as u32;
        }
        q.write_buffer(&self.vertices, (self.block_count * BLOCK) as u64, bytemuck::cast_slice(&stream.groups));
        q.write_buffer(
            &self.indices,
            (self.index_count * 4) as u64,
            bytemuck::cast_slice(&pack::card_indices(&starts, &stream.indices, self.block_count as u32)),
        );
        self.planner.models[slot].loaded = Some(self.index_count as u32);
        self.planner.forget_model(slot);
        self.vertex_count += vertices;
        self.block_count += stream.blocks();
        self.index_count += stream.indices.len();
        Ok(true)
    }
    pub fn refresh_materials(&mut self, project: &Project, manifest: &Manifest) -> Result<(), String> {
        self.planner.refresh_materials(project, manifest)
    }

    /// Update visual instances and presentation simulation without custom material overrides.
    #[allow(clippy::too_many_arguments)]
    pub fn update_scene(
        &mut self,
        q: &dyn crate::post::Mail,
        catalog: &Catalog,
        state: &world::State,
        sight: Sight<'_>,
        alpha: f32,
        reset: bool,
        audit: bool,
        limit: usize,
    ) {
        self.update(q, catalog, state, None, sight, alpha, reset, audit, limit, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn update(
        &mut self,
        q: &dyn crate::post::Mail,
        catalog: &Catalog,
        state: &world::State,
        terrain: Option<&world::Terrain>,
        sight: Sight<'_>,
        alpha: f32,
        reset: bool,
        audit: bool,
        limit: usize,
        custom: Option<&mut crate::materials::CustomMaterials>,
    ) {
        let frame = &mut self.planner;
        let preview = &self.presentation_preview;
        frame.viewmodel_preview = preview.viewmodel_mat;
        self.bytes += frame.pres_sim.fit_fine(&self.device, &self.deltas, frame.sim_offline);
        let seconds = (state.tick as f32 - (1. - alpha)).max(0.) / world::HZ as f32;
        let joints = state.play.as_ref()
            .filter(|game| !game.joint_layers.is_empty())
            .map(|game| (&game.joint_layers,alpha));
        let shown = state.shown(alpha);
        let dormant = preview.actors.is_empty().then_some(&shown);
        frame.extract_actors(catalog, sight, seconds, reset, audit, limit, joints, custom, dormant, |id| {
            let pose = shown.get(id)?;
            Some(if dormant.is_some() { pose } else { preview.over(id, pose) })
        });
        if frame.sun_frustums.is_none() && !frame.instances.is_empty() {
            q.write(&self.instances, 0, bytemuck::cast_slice(&frame.instances));
        }
        if !frame.joints.is_empty() {
            q.write(&self.joints, 0, bytemuck::cast_slice(&frame.joints));
        }
        frame.scenery.send(frame.joints.len(), |at, rows| {
            q.write(&self.joints, (at * std::mem::size_of::<Joint>()) as u64, bytemuck::cast_slice(rows));
        });
        if !frame.morphs.rows.is_empty() {
            q.write_buffer(&self.deltas, 0, bytemuck::cast_slice(&frame.morphs.rows));
        }
        if frame.pres_sim.active_draws() > 0 {
            let dt = if frame.sim_reset { 0.0 } else { frame.sim_dt };
            let roots = &frame.roots;
            let owners = |i: usize| roots.get(i).map_or([None; 2], |r| [Some(&*r.id), r.controller.as_deref()]);
            let bones = |root: usize, part: usize, skin: usize, joint: usize| {
                let root = roots.get(root).filter(|r| !r.hidden)?;
                let part = root.parts.get(part)?;
                let skinned = part.pose.joints.get(part.pose.starts.get(skin)? + joint)?;
                Some(root.last_parent * part.local * *skinned)
            };
            frame.pres_sim.prepare_and_upload(
                q,
                &self.deltas,
                frame.wind,
                dt,
                frame.sim_offline,
                &crate::gpu_sim::Surroundings { state, alpha, terrain, owners: &owners, bones: &bones },
            );
        }
        frame.restore_shown();
    }
    /// Temporarily aliases visual instances whose entity tag appears in
    /// `hide_tags[2..]` onto `hide_tags[0]` (already bound in `f.rtt.z`) for a
    /// single RTT camera pass, enabling unlimited hidden actors with zero extra
    /// GPU bindings or shader changes.
    pub(crate) fn apply_rtt_hide_tags(&mut self, q: &dyn crate::post::Mail, hide_tags: &[u32]) -> Vec<(usize, u32)> {
        if hide_tags.len() <= 2 {
            return Vec::new();
        }
        let alias = hide_tags[0] & TAG_MASK;
        if alias == 0 {
            return Vec::new();
        }
        let extra = &hide_tags[2..];
        let stride = std::mem::size_of::<Object>() as u64;
        let meta_off = std::mem::offset_of!(Object, meta) as u64;
        let buf_len = self.instances.size();
        let mut saved = Vec::new();
        for (idx, obj) in self.planner.instances.iter_mut().enumerate() {
            let tag = obj.meta[0] & TAG_MASK;
            if tag != 0 && extra.contains(&tag) {
                let orig = obj.meta[0];
                let patched = (orig & !TAG_MASK) | alias;
                let offset = idx as u64 * stride + meta_off;
                if offset + 4 <= buf_len {
                    obj.meta[0] = patched;
                    q.write(&self.instances, offset, bytemuck::bytes_of(&patched));
                    saved.push((idx, orig));
                }
            }
        }
        saved
    }
    /// Restores `Object.meta[0]` words patched by [`Self::apply_rtt_hide_tags`].
    pub(crate) fn restore_rtt_hide_tags(&mut self, q: &dyn crate::post::Mail, saved: Vec<(usize, u32)>) {
        if saved.is_empty() {
            return;
        }
        let stride = std::mem::size_of::<Object>() as u64;
        let meta_off = std::mem::offset_of!(Object, meta) as u64;
        for (idx, orig) in saved {
            if let Some(obj) = self.planner.instances.get_mut(idx) {
                obj.meta[0] = orig;
                let offset = idx as u64 * stride + meta_off;
                q.write(&self.instances, offset, bytemuck::bytes_of(&orig));
            }
        }
    }
    /// Match the placements to the live cells of a streamed world.
    pub fn sync_cells(&mut self, project: &Project, manifest: &Manifest, region: &world::levels::stream::Region, live: &world::levels::stream::Live, beyond: &[cells::Beyond], pictures: &[u32], tick: u32, whole: bool) -> Result<bool, String> {
        let frame = Some(world::levels::stream::offset(live.origin, [0; 3], region.world.size()));
        if std::mem::replace(&mut self.planner.frame, frame) != frame {
            self.planner.forget();
        }
        self.planner.sync_cells(project, manifest, region, live, beyond, pictures, tick, whole)
    }
    /// The tick from which on the models of a cell that turned live at `since`
    /// stand in for its distant form. `None` while it waits for them.
    pub(crate) fn cell_since(&self, cell: world::levels::cells::Cell, since: u32) -> Option<u32> {
        self.planner.cells.since(cell, since)
    }
    /// Whether the planner draws this entry of a cell package.
    pub fn draws_cell(&self, entity: &str, kind: &str, asset: Option<&str>) -> bool {
        self.planner.cells.draws(entity, kind, asset)
    }
    /// Whether a tree of a cell that is not live has its models, by the first
    /// entity of the tree.
    pub(crate) fn stands_beyond(&self, cell: world::levels::cells::Cell, tree: usize) -> bool {
        self.planner.cells.beyond(cell, tree)
    }
    pub(crate) fn view_pieces(&self, project: &Project, manifest: &Manifest, tree: &cells::Beyond) -> Option<Vec<cells::ViewPiece>> {
        self.planner.view_pieces(project, manifest, tree)
    }
    /// The entity behind a tag that a streamed cell's placement holds.
    pub fn cell_label(&self, tag: u32) -> Option<&str> {
        self.planner.roots[self.planner.cells.shared..].iter().find(|r| r.tag == tag).map(|r| r.id.as_str())
    }
    /// Tags of the actors that wear a decal in their own space. Such a decal
    /// asks where in its model a surface lies. The compute rasterizer of small
    /// triangles only keeps where it stands in the world, so the clusters of
    /// these actors are drawn by the ordinary pipelines.
    pub fn local_decals(&self, catalog: &Catalog, decals: &world::RuntimeDecals) -> Vec<u32> {
        let mut tags: Vec<u32> = (decals.items.values())
            .filter(|d| d.local_space)
            .filter_map(|d| Some(self.decal_attachment(catalog, d.attach.as_deref()?, None)?.tag))
            .collect();
        tags.sort_unstable();
        tags.dedup();
        tags
    }
    /// Resolve a visual actor's render tag, world model matrix, optional animated
    /// bone world matrix (plus rest-to-current bone delta for local-space culling),
    /// and current visibility for attached runtime decals.
    pub fn decal_attachment(
        &self,
        catalog: &Catalog,
        actor_id: &str,
        bone: Option<&str>,
    ) -> Option<crate::decals::Attachment> {
        let root = self.planner.names.find(&self.planner.roots, actor_id)?;
        let visible = !root.hidden;
        let primary = root.parts.iter().find(|p| p.primary).or_else(|| root.parts.first());
        let mesh_world = primary.map_or(root.last_parent, |p| root.last_parent * p.local);
        let Some(bone_name) = bone else {
            return Some(crate::decals::Attachment {
                tag: root.tag,
                mesh_world,
                bone_world: None,
                bone_delta: None,
                visible,
            });
        };
        for part in &root.parts {
            let Some(model) = catalog.models.get(part.slot) else { continue };
            let Some(idx) = model.rig.node_index(bone_name) else { continue };
            let Some(&cur_node) = part.pose.world.get(idx) else { continue };
            let world = root.last_parent * part.local;
            let bone_world = world * cur_node;
            // Compute rest model-space matrix of `idx` so local-space decals attached
            // to a bone can place their world culling box accurately on the moved limb.
            let mut chain = Vec::new();
            let mut cur = Some(idx);
            while let Some(i) = cur {
                chain.push(i);
                cur = model.rig.nodes.get(i).and_then(|n| n.parent);
            }
            let mut rest = Mat4::IDENTITY;
            for &i in chain.iter().rev() {
                if let Some(n) = model.rig.nodes.get(i) {
                    let t = Vec3::from_array(n.rest.translation);
                    let r = Quat::from_array(n.rest.rotation);
                    let r = if r.is_finite() && r.length_squared() > 1e-8 { r.normalize() } else { Quat::IDENTITY };
                    let s = Vec3::from_array(n.rest.scale);
                    rest *= Mat4::from_scale_rotation_translation(s, r, t);
                }
            }
            let rest_inv = rest.inverse();
            let bone_delta = rest_inv.is_finite().then_some(bone_world * rest_inv);
            return Some(crate::decals::Attachment {
                tag: root.tag,
                mesh_world,
                bone_world: Some(bone_world),
                bone_delta,
                visible,
            });
        }
        Some(crate::decals::Attachment {
            tag: root.tag,
            mesh_world,
            bone_world: None,
            bone_delta: None,
            visible,
        })
    }
    fn build_instance_ids(d: &Device, count: usize) -> Buffer {
        let ids: Vec<u32> = (0..count.max(1) as u32).collect();
        crate::gpu::upload(d, "visual instance ids", B::VERTEX, &ids)
    }
    /// Compile only active sun shadow batches and upload `instances` once.
    /// Returns true if the storage instance buffer was reallocated and steady
    /// bind groups must be refreshed.
    pub fn commit_shadows(&mut self, q: &dyn crate::post::Mail, actions: [crate::cascades::Action; crate::cascades::CASCADES], lamps: [&[crate::shadows::Draw]; 2], tiles: &crate::sun_tiles::Due) -> bool {
        self.planner.commit_shadow_batches(actions, lamps, tiles);
        if let Some(c) = &mut self.cuts {
            c.cast(&self.device, q, &self.planner.casts);
        }
        let instances = &self.planner.instances;
        let mut reallocated = false;
        if !instances.is_empty() {
            let bytes = std::mem::size_of_val(instances.as_slice());
            if bytes as u64 > self.instances.size() {
                let next_bytes = bytes.next_power_of_two();
                let next_cap = next_bytes / std::mem::size_of::<Object>();
                self.bytes -= self.instances.size() as usize + self.instance_ids.size() as usize;
                self.instances = empty(&self.device, "visual instances", B::STORAGE | B::COPY_DST, next_bytes);
                self.instance_ids = Self::build_instance_ids(&self.device, next_cap.max(instances.len()));
                self.bytes += self.instances.size() as usize + self.instance_ids.size() as usize;
                reallocated = true;
            }
            q.write(&self.instances, 0, bytemuck::cast_slice(instances));
        }
        reallocated
    }
    /// Whether the geometry of a range may draw once, with a note per pixel.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn may_note(range: &CustomRange) -> bool {
        range.deferred && !range.masked
    }
    /// Write down for each object of a range that takes notes where its triangles start: in the
    /// indices for a whole piece, or in the draws of the cut for a clustered placement. Call it
    /// once a frame, after `commit_shadows` and the placements of the cut. Returns whether notes
    /// can tell all of these objects apart.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn tell_starts(&mut self, q: &dyn crate::post::Mail) -> bool {
        let ranges = self.planner.opaque.custom_ranges[..self.planner.opaque.custom_gbuf_end].iter().filter(|r| Self::may_note(r));
        let count = self.planner.instances.len();
        if !crate::notes::fits(count, ranges.clone().map(|r| r.master)) {
            return false;
        }
        let mut starts = vec![0u32; count];
        for draw in ranges.flat_map(|r| &self.planner.opaque.draws[r.start..r.end]) {
            starts[draw.instances.start as usize..draw.instances.end as usize].fill(draw.indices.start);
        }
        for (i, item) in self.cuts.iter().flat_map(|c| &c.elements).enumerate() {
            if let Some(row) = item.instance.filter(|_| item.style.deferred && !item.style.masked) {
                starts[row as usize] = crate::notes::CUT | i as u32;
            }
        }
        // As long as the rows themselves, so that both grow together.
        let bytes = self.instance_ids.size();
        if self.note_starts.as_ref().is_none_or(|b| b.size() < bytes) {
            self.note_starts = Some(empty(&self.device, "where the triangles of objects start", B::STORAGE | B::COPY_DST, bytes as usize));
        }
        if let Some(b) = self.note_starts.as_ref().filter(|_| count > 0) {
            q.write(b, 0, bytemuck::cast_slice(&starts));
        }
        true
    }
    /// Decide whether this frame looks for pieces behind others. Call it once
    /// a frame, after `commit_shadows`.
    pub(crate) fn find_behind(&mut self, q: &Queue, allowed: bool) {
        self.behind.prepare(&self.device, q, &self.planner.opaque.draws, &self.planner.sorted_boxes, allowed);
    }
    pub fn set_sun_cascades(&mut self, frustums: [crate::cascades::Frustum; crate::cascades::CASCADES], focus: Vec3, pair: f32, local_shadows: bool, frame: u32) {
        // The mapped lamps can all be in the cells of a streamed world.
        if local_shadows != self.planner.shadow_keys.is_some() {
            self.planner.shadow_keys = local_shadows.then(Vec::new);
        }
        self.planner.sun_frustums = Some(frustums);
        self.planner.picture = frame;
        self.planner.focus = focus;
        self.planner.pair = pair;
    }
    /// What the lamps with shadow maps reach, for the next `update`.
    pub(crate) fn set_lamps(&mut self, reach: impl Iterator<Item = (Vec3, f32)>) {
        self.planner.lamp_reach.get_or_insert_default().fill(reach);
    }
    /// Choose the cut that the casters of the next `update` draw from.
    /// `look` is the camera without its jitter.
    pub(crate) fn turn_cut(&mut self, look: Mat4) -> crate::shadows::Detail {
        self.planner.cut_detail = self.cuts.as_mut().map(|c| c.turn(look)).unwrap_or_default();
        self.planner.cut_detail
    }
    /// Cut the clustered casters, before the passes that draw them.
    pub(crate) fn encode_casters(&self, e: &mut wgpu::CommandEncoder, uniform: &Buffer, time: Option<wgpu::ComputePassTimestampWrites<'_>>) {
        if let Some(c) = &self.cuts {
            c.encode_casters(&self.device, e, uniform, &self.indices, Some(&self.joints), time);
        }
    }
    /// Whether a shadow map of this frame draws clustered casters.
    pub(crate) fn casts_cuts(&self) -> bool {
        self.cuts.as_ref().is_some_and(crate::refinement::Cuts::casts)
    }
    /// The clustered casters of one cascade, in runs that one pipeline draws.
    pub(crate) fn cascade_cuts(&self, cascade: usize, dynamic: bool) -> impl Iterator<Item = &[CutDraw]> {
        cut_runs(&self.planner.cut_draws[cascade][usize::from(dynamic)])
    }
    /// The same of all lamp faces that this frame draws.
    pub(crate) fn lamp_cuts(&self) -> impl Iterator<Item = &[CutDraw]> {
        cut_runs(&self.planner.lamp_cuts)
    }
    /// One such run, or what of it is near one lamp face and moves or doesn't.
    /// The caller has set the pipeline.
    pub(crate) fn draw_shadow_cuts(&self, p: &mut wgpu::RenderPass<'_>, run: &[CutDraw], near: Option<(&crate::shadows::Volume, bool)>) {
        if let Some(c) = &self.cuts {
            let drawn = |d: &&CutDraw| near.is_none_or(|(v, moving)| d.reach.w.is_sign_negative() == moving && v.touches(d.reach.truncate(), d.half + 0.01));
            c.draw_casters(p, &self.instance_ids, run.iter().filter(drawn).map(|d| (d.job, d.instance)));
        }
    }
    pub fn set_wind(&mut self, wind: f32, seconds: f32) {
        self.planner.wind = wind;
        self.planner.wind_clock = seconds;
    }
    /// Configure presentation-only live cloth & hair-strand simulation step for the next `update`.
    /// `reset` starts every piece from rest. A reset of the picture alone does not.
    pub fn set_presentation_sim(&mut self, dt: f32, offline: bool, reset: bool) {
        self.planner.sim_reset = reset;
        self.planner.sim_dt = dt.clamp(0.0, crate::gpu_sim::MAX_SIM_DT);
        self.planner.sim_offline = offline;
    }
    /// Do all that is left to do before fine cloth and hair can draw, for a picture that
    /// cannot wait. A game does it over some frames.
    pub fn finish_fitting(&mut self) {
        self.bytes += self.planner.pres_sim.fit_fine(&self.device, &self.deltas, true);
    }
    /// How the next `update` of a film moves cloth and hair. `obstacles` also collects the boxes
    /// of the scene when it only advances them.
    /// Without anything to move, `filming` alone says that this is a film.
    pub fn set_film_motion(&mut self, film: Option<crate::gpu_sim::FilmMotion>, obstacles: bool, filming: bool) {
        self.planner.filming = filming;
        self.planner.pres_sim.set_film(film);
        self.planner.sim_obstacles = obstacles;
    }
    pub(crate) fn sim_programs(&self) -> Option<std::sync::Arc<dyn crate::gpu_sim::SimPrograms>> {
        self.planner.pres_sim.programs()
    }
    /// Before the next `update`, how far the origin of a streamed world has moved since the level
    /// opened. What the models keep of the last frame moves along: this is no motion.
    pub fn set_origin(&mut self, origin: Vec3) {
        self.planner.set_origin(origin);
    }
    pub fn hold_presentation_sim(&self) -> crate::gpu_sim::Held {
        self.planner.pres_sim.hold()
    }
    pub fn uses_presentation_sim(&self) -> bool {
        !self.planner.pres_sim.is_empty()
    }
    pub fn has_gpu_presentation_sim(&self) -> bool {
        self.planner.pres_sim.has_pending_gpu()
    }
    pub fn encode_presentation_sim(&self, enc: &mut wgpu::CommandEncoder) {
        self.planner.pres_sim.encode(enc);
    }
    pub fn presentation_sim_report(&self) -> Value {
        self.planner.pres_sim.report()
    }
    pub fn presentation_sim_bank_range(
        &self,
        key: crate::gpu_sim::SimPieceKey,
    ) -> Option<(u32, u32)> {
        self.planner.pres_sim.entry_now_bank_range(key)
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn repack_deltas_for_dynamic_sim(&mut self, q: &Queue) -> Result<bool, String> {
        let old_cap = self.planner.morphs.capacity;
        let old_sim_gpu = self.planner.pres_sim.gpu_bytes();
        self.planner.descriptor_limit += 2;
        let mut new_cap = self.planner.descriptor_limit;
        self.planner
            .pres_sim
            .repack_banks(self.planner.descriptor_limit, &mut new_cap)?;
        let new_bytes = (new_cap * 16
            + (self.delta_count + self.detail_delta_budget) * std::mem::size_of::<MorphDelta>())
            .max(16);
        if new_bytes > self.device.limits().max_storage_buffer_binding_size as usize {
            return Err("presentation-sim delta buffer exceeds adapter limit".into());
        }
        let new_deltas = empty(
            &self.device,
            "blend shapes",
            B::STORAGE | B::COPY_DST | B::COPY_SRC,
            new_bytes,
        );
        if self.delta_count > 0 {
            let copy_bytes = (self.delta_count * std::mem::size_of::<MorphDelta>()) as u64;
            let mut enc = self.device.create_command_encoder(&Default::default());
            enc.copy_buffer_to_buffer(
                &self.deltas,
                (old_cap * 16) as u64,
                &new_deltas,
                (new_cap * 16) as u64,
                copy_bytes,
            );
            q.submit([enc.finish()]);
        }
        self.bytes = self.bytes - self.deltas.size() as usize + new_deltas.size() as usize;
        self.deltas = new_deltas;
        self.planner.morphs.capacity = new_cap;
        self.planner.pres_sim.rebind_deltas(&self.device, &self.deltas);
        self.planner.pres_sim.attach_gpu(&self.device, &self.deltas);
        self.bytes += self.planner.pres_sim.gpu_bytes().saturating_sub(old_sim_gpu);
        Ok(true)
    }
    /// Mutate the active `PresentationSim` handle (if registered by a compiled
    /// plugin such as `pe-cloth`) and repack `Visuals::deltas` when new banks
    /// were added. Returns `Ok((result, reallocated))`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn update_presentation_sim<R>(
        &mut self,
        q: &Queue,
        f: impl FnOnce(&mut crate::gpu_sim::PresentationSim) -> Result<R, String>,
    ) -> Result<(R, bool), String> {
        let out = f(&mut self.planner.pres_sim)?;
        let reallocated = self.repack_deltas_for_dynamic_sim(q)?;
        Ok((out, reallocated))
    }
    /// Set presentation-only pose previews (viewmodel look pivot and XR hand
    /// late-latching) for the next `update`. Never touches `world::State`.
    pub(crate) fn set_presentation_preview(&mut self, preview: crate::presentation_preview::PresentationPreview) {
        self.presentation_preview = preview;
    }
    /// Configure the active first-person viewmodel frustums for the next `update`.
    /// Passing an empty slice hides viewmodels across all views.
    pub fn set_viewmodel_views(&mut self, views: &[crate::rig::View]) {
        let mut storage = [crate::rig::View {
            eye: Vec3::ZERO,
            clip: Mat4::IDENTITY,
            px: 1.,
            compact: false,
        }; crate::lens::MAX_VIEWS];
        let n = views.len().min(crate::lens::MAX_VIEWS);
        storage[..n].copy_from_slice(&views[..n]);
        self.planner.viewmodel_sight = ViewmodelSight::Explicit(storage, n);
    }
    /// Whether the scene contains any `viewmodel: true` parts at all.
    pub fn has_any_viewmodel(&self) -> bool {
        self.planner.has_viewmodels
    }
    /// Whether the last `update` submitted any opaque or transparent viewmodel draws.
    pub fn has_viewmodel_draws(&self) -> bool {
        !self.planner.viewmodel_opaque.draws.is_empty()
            || !self.planner.viewmodel_transparent.draws.is_empty()
    }
    pub fn has_viewmodel_opaque(&self, program: Program, masked: bool) -> bool {
        !self.planner.viewmodel_opaque.slice(program, masked).is_empty()
    }
    pub fn uses_viewmodel(&self, program: Program) -> bool {
        !self.planner.viewmodel_opaque.of(program).is_empty()
    }
    pub fn draw_viewmodel_direct(&self, p: &mut wgpu::RenderPass<'_>, program: Program, masked: bool) {
        let draws = self.planner.viewmodel_opaque.slice(program, masked);
        if draws.is_empty() {
            return;
        }
        p.set_vertex_buffer(0, self.instance_ids.slice(..));
        p.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for item in draws {
            p.draw_indexed(item.indices.clone(), 0, item.instances.clone())
        }
    }
    pub fn draw_viewmodel_opaque(&self, p: &mut wgpu::RenderPass<'_>, program: Program) {
        let draws = self.planner.viewmodel_opaque.of(program);
        if draws.is_empty() {
            return;
        }
        p.set_vertex_buffer(0, self.instance_ids.slice(..));
        p.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        for item in draws {
            p.draw_indexed(item.indices.clone(), 0, item.instances.clone())
        }
    }
    /// Take the frame's bend volumes, after `bends::load` and `bends::carry`.
    /// Baked light holds for one sun. Under any other, and in programs that
    /// cannot read it, its parts take the live light.
    pub fn set_sun(&mut self, q: &wgpu::Queue, f: &crate::lighting::Frame, known: bool) {
        self.planner.lit = known && self.baked.as_ref().is_some_and(|b| b.fits(crate::baked::sun(f)));
        if let Some(b) = &mut self.baked {
            b.hold(q, self.planner.lit);
        }
    }
    pub fn baked_reflections(&self, volumes: &[world::reflections::ReflectionProbe]) -> Option<wgpu::TextureView> {
        self.baked.as_ref().filter(|_| self.planner.lit)?.reflections(volumes)
    }
    pub fn set_bends(&mut self, f: &crate::lighting::Frame) {
        self.planner.bends.clear();
        self.planner.bends.extend_from_slice(crate::bends::now(f));
        self.planner.bends_moving = crate::bends::now(f) != crate::bends::before(f);
    }
    pub fn has_wind(&self) -> bool {
        self.planner.has_wind
    }
    pub fn sun_shadow_hashes(&self) -> ([u64; crate::cascades::CASCADES], [u32; crate::cascades::CASCADES], [u64; crate::cascades::CASCADES], [u32; crate::cascades::CASCADES]) {
        (
            self.planner.sun_static_hash,
            self.planner.sun_static_count,
            self.planner.sun_dynamic_hash,
            self.planner.sun_dynamic_count,
        )
    }
    /// What a wide sun map has to draw.
    pub(crate) fn sun_casters(&self, layer: usize) -> crate::sun_tiles::Casters<'_> {
        let p = &self.planner;
        let k = 2 + layer;
        let Some(frustums) = p.sun_frustums.filter(|f| f[k].active) else { return Default::default() };
        // A little more than the caster itself, for what an edge rounds.
        let at = |reach: Vec4, half: Vec3| frustums[k].rect(reach.truncate(), half + 0.1);
        let cuts = p.cut_casters.iter().filter(|c| c.masks[1] >> k & 1 != 0).map(|c| at(c.reach, c.half));
        crate::sun_tiles::Casters { stills: &p.stills[layer], movers: p.sun_dynamic[k].pending.iter().map(|m| at(m.reach, m.half)).chain(cuts).collect() }
    }
    pub fn sun_static_places(&self) -> [u64; crate::cascades::CASCADES] {
        self.planner.sun_static_places
    }
    pub fn sun_dynamic_split_hashes(&self) -> ([u64; crate::cascades::CASCADES], [u64; crate::cascades::CASCADES]) {
        (self.planner.sun_wind_hash, self.planner.sun_non_wind_dynamic_hash)
    }
    pub fn set_shadow_attribution(&mut self, enabled: bool) {
        self.planner.collect_shadow_attribution = enabled;
    }
    pub fn shadow_triangles(&self) -> usize {
        self.planner.stats.shadow_triangles
    }
    pub(crate) fn shadow_attribution(&self) -> &[crate::shadow_attribution::RawCasterSubmission] {
        &self.planner.sun_committed_attr
    }
    pub(crate) fn material_demand(&self) -> &[f32] {
        &self.planner.demand.scores
    }
    /// Screen-coverage demand from visible transparent / alpha-blended pieces,
    /// used to drive virtual tile streaming for translucent 1K..8K materials.
    #[allow(dead_code)]
    pub(crate) fn translucent_material_demand(&self) -> &[f32] {
        &self.planner.demand.translucent_scores
    }
    pub fn requests(&self) -> impl Iterator<Item = u32> + '_ {
        self.planner.requests.iter().copied().chain(self.baked.as_ref().and_then(|b| b.wants()))
    }
    /// Pages that would only be handy to have. See `ahead::Ahead`.
    pub fn handy(&self) -> impl Iterator<Item = u32> + '_ {
        self.planner.ahead.pages.iter().copied()
    }
    pub fn prepare_cut(&mut self,q:&Queue,pixels:f32,vis_enabled:bool,local:&[u32],error_scale:f32){
        let need=self.cuts.as_ref().map(Cuts::need);
        self.planner.pages.count(need.as_ref());
        // A lowered ceiling takes effect before the page table snapshot.
        let need=self.need();
        if let Some(gone)=self.residency.as_mut().map(|r|r.trim(&need)){self.let_go(q,&gone);}
        if self.cuts.is_some()&&!local.is_empty(){
            let instances=&self.planner.instances;
            for row in &mut self.planner.jobs.rows{
                if row.instance.is_some_and(|i|local.contains(&(instances[i as usize].meta[0]&0x00ff_ffff))){row.vis_eligible=false;}
            }
        }
        if let Some(c)=&mut self.cuts{
            if let Some(r)=&self.residency{
                let pages=&self.planner.pages;
                let models=||pages.now.iter().copied().filter(|&p|!pages.loaded(p));
                let asked=c.demand().into_iter().filter(|a|a.0>crate::refinement::SPARE).collect::<Vec<_>>();
                let share=|need:&_,casters:bool|r.crowd(need,asked.iter().filter(|a|casters||crate::refinement::for_camera(a.0)).map(|a|a.1).chain(models()));
                let all=share(&need,true);
                c.crowd=[if c.has_casters(){share(&pages.demand(Some(c.seen())),false)}else{all},all];
            }
            c.prepare(q,&self.planner.jobs,pixels,vis_enabled && self.vis_supported,error_scale)
        }
    }
    /// The pool, and the room that missing hierarchy pages may take in it now:
    /// all for draws, idle for visible breakables, free for speculation.
    pub fn vacancy(&self)->Option<(&crate::residency::Residency,[crate::residency::Room;3])>{
        let r=self.residency.as_ref()?;
        let need=self.need();
        let all=r.vacancy(&need);
        let staged=r.staging(all,&need,&self.planner.ahead.pages);
        Some((r,[all,staged,r.free()]))
    }
    /// Whether a page is known to be only handy, and nothing that a view waits for.
    fn spare(&self,page:u32)->bool{
        self.cuts.as_ref().is_some_and(|c|c.handy(page,self.planner.ahead.pages.contains(&page)))
    }
    /// The models whose detail is on its way, and how many pages of each.
    fn waiting(&self,cuts:&Cuts)->Value{
        let mut waiting=BTreeMap::<u32,usize>::new();
        for (key,page) in cuts.demand(){
            if key>=0x80000000&&let Some(&slot)=self.page_models.get(&page){*waiting.entry(slot).or_default()+=1;}
        }
        waiting.iter()
            .map(|(&slot,pages)|json!({"slot":slot,"source":self.advice["models"].as_array().and_then(|m|m.iter().find(|m|m["slot"]==slot)).map(|m|m["source"].clone()),"pages":pages})).collect()
    }
    /// Of the report, what tells that a picture lacks something.
    pub fn lacks(&self)->Value{
        let refinement=self.cuts.as_ref().map(|cuts|{
            let mut report=cuts.report();
            report["waiting"]=self.waiting(cuts);
            report
        });
        let refused=self.advice["models"].as_array().into_iter().flatten().filter(|m|m["asked"]==true&&m["clustered"]==false).collect::<Vec<_>>();
        json!({"refinement":refinement,"clusterAdvice":{"models":refused},"presentationSim":self.presentation_sim_report()})
    }
    /// The host polls these totals while playing. Detailed refinement,
    /// demand and residency tables belong to explicit inspection reports.
    pub fn frame_totals(&self) -> Value {
        let p = &self.planner;
        let s = &p.stats;
        json!({"entities":p.roots.len(),"models":p.models.len(),"visible":s.visible,"hidden":s.hidden,
            "surfaceFamilies":world::shading::FAMILIES.into_iter().zip(s.families).collect::<std::collections::BTreeMap<_,_>>(),
            "partsSubmitted":s.submitted,"partsCulled":s.culled,"partsFine":s.high,"partsShadow":s.shadow,"partsTransparent":s.transparent,
            "opaqueTriangles":self.opaque_triangles(),"transparentTriangles":s.transparent_triangles,"shadowTriangles":s.shadow_triangles})
    }
    pub fn residency_report(&self)->Value{
        let Some(r)=&self.residency else{return Value::Null};
        let mut report=r.report(&self.need());
        if !self.planner.pages.is_empty(){report["models"]=self.planner.pages.report();}
        report
    }
    pub(crate) fn submitted_with_masters(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>, u32)> + '_ {
        self.planner
            .opaque
            .draws
            .iter()
            .chain(&self.planner.transparent.draws)
            .chain(&self.planner.surface_layers.draws)
            .flat_map(|entry| self.planner.own(entry.instances.clone()).into_iter().map(|run| (entry.indices.clone(), run, entry.custom_master)))
    }
    pub(crate) fn bind_model_buffers(&self, p: &mut wgpu::RenderPass<'_>) {
        p.set_vertex_buffer(0, self.instance_ids.slice(..));
        p.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
    }
    pub(crate) fn draw_slice(&self, p: &mut wgpu::RenderPass<'_>, draws: &[Draw]) {
        if draws.is_empty() {
            return;
        }
        self.bind_model_buffers(p);
        for item in draws {
            p.draw_indexed(item.indices.clone(), 0, item.instances.clone());
        }
    }
    /// Draw the shadow casters that touch the space of one lamp face, either
    /// those that move or the others.
    pub(crate) fn draw_near(&self, p: &mut wgpu::RenderPass<'_>, draws: &[Draw], volume: &crate::shadows::Volume, moving: bool) {
        if draws.is_empty() {
            return;
        }
        self.bind_model_buffers(p);
        for item in draws {
            for run in self.planner.shadow.near(item, volume, moving) {
                p.draw_indexed(item.indices.clone(), 0, run);
            }
        }
    }
    pub(crate) fn builtin_opaque_draws(&self) -> &[Draw] {
        &self.planner.opaque.draws[..self.planner.opaque.builtin_end]
    }
    pub(crate) fn opaque_draws_slice(&self) -> &[Draw] {
        &self.planner.opaque.draws
    }
    pub(crate) fn custom_opaque_ranges(&self) -> &[CustomRange] {
        &self.planner.opaque.custom_ranges
    }
    pub(crate) fn custom_gbuf_ranges(&self) -> &[CustomRange] {
        &self.planner.opaque.custom_ranges[..self.planner.opaque.custom_gbuf_end]
    }
    pub(crate) fn custom_forward_opaque_ranges(&self) -> &[CustomRange] {
        &self.planner.opaque.custom_ranges[self.planner.opaque.custom_gbuf_end..]
    }
    pub(crate) fn has_custom_gbuf_draws(&self) -> bool {
        self.planner.opaque.custom_gbuf_end > 0
    }
    /// The layers that lie on surfaces, the farthest first.
    pub(crate) fn haze_draws(&self) -> &[Draw] {
        &self.planner.haze.draws
    }
    /// Live whole-model detail multiplier. Reset to one for offline frames.
    pub(crate) fn set_model_bias(&mut self, bias: f32) { self.planner.model_bias = bias; }
    /// Where the map of soft shadows stands, for the next `update`. Without one, see-through
    /// pieces that only cast shadows leave grain in the others.
    pub(crate) fn set_haze(&mut self, frustum: Option<crate::cascades::Frustum>) {
        self.planner.haze_frustum = frustum;
    }
    pub(crate) fn surface_layer_draws(&self) -> &[Draw] {
        &self.planner.surface_layers.draws
    }
    /// The same draws in the layers that the views of the frame show them in.
    pub(crate) fn transparent_layers(&self) -> &[crate::render::Layer] {
        &self.planner.transparent_layers
    }
    pub(crate) fn transparent_draws_slice(&self) -> &[Draw] {
        &self.planner.transparent.draws
    }
    pub(crate) fn builtin_viewmodel_opaque_draws(&self) -> &[Draw] {
        &self.planner.viewmodel_opaque.draws[..self.planner.viewmodel_opaque.builtin_end]
    }
    pub(crate) fn viewmodel_opaque_draws_slice(&self) -> &[Draw] {
        &self.planner.viewmodel_opaque.draws
    }
    pub(crate) fn custom_viewmodel_opaque_ranges(&self) -> &[CustomRange] {
        &self.planner.viewmodel_opaque.custom_ranges
    }
    pub(crate) fn custom_viewmodel_gbuf_ranges(&self) -> &[CustomRange] {
        &self.planner.viewmodel_opaque.custom_ranges[..self.planner.viewmodel_opaque.custom_gbuf_end]
    }
    pub(crate) fn custom_viewmodel_forward_opaque_ranges(&self) -> &[CustomRange] {
        &self.planner.viewmodel_opaque.custom_ranges[self.planner.viewmodel_opaque.custom_gbuf_end..]
    }
    pub fn has_viewmodel_custom_gbuf_draws(&self) -> bool {
        self.planner.viewmodel_opaque.custom_gbuf_end > 0
    }
    pub(crate) fn viewmodel_transparent_draws_slice(&self) -> &[Draw] {
        &self.planner.viewmodel_transparent.draws
    }
    pub(crate) fn builtin_shadow_draws(&self) -> &[Draw] {
        &self.planner.shadow.draws[..self.planner.shadow.builtin_end]
    }
    pub(crate) fn shadow_draws_slice(&self) -> &[Draw] {
        &self.planner.shadow.draws
    }
    pub(crate) fn custom_shadow_ranges(&self) -> &[CustomRange] {
        &self.planner.shadow.custom_ranges
    }
    pub(crate) fn builtin_cascade_draws(&self, cascade: usize, dynamic: bool) -> &[Draw] {
        let batch = if dynamic {
            &self.planner.sun_dynamic[cascade]
        } else {
            &self.planner.sun_static[cascade]
        };
        &batch.draws[..batch.builtin_end]
    }
    pub(crate) fn cascade_draws_slice(&self, cascade: usize, dynamic: bool) -> &[Draw] {
        let batch = if dynamic {
            &self.planner.sun_dynamic[cascade]
        } else {
            &self.planner.sun_static[cascade]
        };
        &batch.draws
    }
    pub(crate) fn custom_cascade_ranges(&self, cascade: usize, dynamic: bool) -> &[CustomRange] {
        let batch = if dynamic {
            &self.planner.sun_dynamic[cascade]
        } else {
            &self.planner.sun_static[cascade]
        };
        &batch.custom_ranges
    }
    /// Where the pages of the hierarchy start in the index buffer.
    pub(crate) fn fixed_indices(&self) -> u32 {
        self.fixed[1] as u32
    }
    pub fn shadow_keys(&self)->&[crate::shadows::Caster]{self.planner.shadow_keys.as_deref().unwrap_or_default()}
    pub fn shadow_movers(&self)->&[crate::shadows::Caster]{&self.planner.shadow_movers}
    pub fn planes(&self) -> &[(usize,BoxProxy)] { self.planner.proxies.planes() }
    pub fn news(&self) -> boxes::News { self.planner.proxies.news() }
    pub fn proxies(&self) -> &[BoxProxy] {
        &self.planner.proxies
    }
    pub fn take_traced_updates(&mut self) -> &[crate::traced::DynamicUpdate] {
        self.planner.traced_sent += 1;
        &self.planner.traced_updates
    }
    /// Whether the last update put glass or a surface that bends the scene
    /// in view, which is when the transparent pass needs a copy of the
    /// opaque scene to refract.
    pub fn refractive(&self) -> bool {
        self.planner.stats.refractive > 0 || self.planner.stats.bending > 0
    }
    /// Whether any of that glass is rough.
    pub fn frosted(&self) -> bool {
        self.planner.stats.frosted > 0
    }
    /// Widest mean scattering radius of the skin in view, in pixels. Zero
    /// without skin.
    pub fn flesh(&self) -> f32 {
        self.planner.stats.flesh
    }
    /// Width on screen of the widest hair that holds strands, then the
    /// strand pieces and triangles the last update drew.
    pub fn strands(&self) -> (f32, usize, usize) {
        let s = &self.planner.stats;
        (s.strand_px, s.strand_parts, s.strand_triangles)
    }
    /// Whether hair that has strands may draw them. Applies from the next
    /// `update`. Cards draw otherwise, at every range.
    pub fn allow_strands(&mut self, allowed: bool) {
        self.planner.strands = allowed;
    }
    /// Whether a forward program has any piece in view outside the viewmodel.
    pub fn draws(&self, program: Program) -> bool {
        self.has_cuts(program) || !self.planner.opaque.of(program).is_empty()
    }
    pub fn has_transparent(&self) -> bool {
        !self.planner.transparent.draws.is_empty()
    }
    pub fn has_viewmodel_transparent(&self) -> bool {
        !self.planner.viewmodel_transparent.draws.is_empty()
    }
    /// What one material program draws in one way, whole pieces and clustered
    /// placements alike. The caller has set a pipeline of the `visual` entry.
    pub(crate) fn draw_custom(&self, p: &mut wgpu::RenderPass<'_>, range: &CustomRange, share: Share) {
        self.draw_custom_direct(p, range, share);
        self.draw_custom_cuts(p, range);
    }
    /// The whole pieces of a range.
    pub(crate) fn draw_custom_direct(&self, p: &mut wgpu::RenderPass<'_>, range: &CustomRange, share: Share) {
        self.draw_pieces(p, range.start..range.end, share);
    }
    /// The clustered placements of a range.
    pub(crate) fn draw_custom_cuts(&self, p: &mut wgpu::RenderPass<'_>, range: &CustomRange) {
        if range.cuts
            && let Some(c) = &self.cuts
        {
            c.draw(p, &self.instance_ids, 4, Some(range.style()));
        }
    }
    /// What the second run of the cut found in sight after all.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn draw_custom_cuts_late(&self, p: &mut wgpu::RenderPass<'_>, range: &CustomRange) {
        if range.cuts
            && let Some(c) = &self.cuts
        {
            c.draw_late(p, &self.instance_ids, 4, range.style());
        }
    }
    /// Whether a forward program has clustered placements in view.
    pub fn has_cuts(&self, program: Program) -> bool {
        self.cuts.is_some() && self.planner.stats.cut_programs[program as usize] > 0
    }
    /// The clustered placements of one forward program.
    pub fn draw_cuts(&self, p: &mut wgpu::RenderPass<'_>, program: Program) {
        if let Some(c) = self.cuts.as_ref().filter(|_| self.planner.stats.cut_programs[program as usize] > 0) {
            c.draw(p, &self.instance_ids, 4, Some(crate::refinement::Style { program: program as u32, ..Default::default() }));
        }
    }
    /// Whether a forward program has non-clustered opaque draws in the solid or masked slice.
    pub fn has_opaque(&self, program: Program, masked: bool) -> bool {
        !self.planner.opaque.slice(program, masked).is_empty()
    }
    /// The non-clustered solid or masked opaque draws of one forward program.
    pub(crate) fn draw_direct(&self, p: &mut wgpu::RenderPass<'_>, program: Program, masked: bool, share: Share) {
        self.draw_pieces(p, self.planner.opaque.span(program, masked), share);
    }
    /// The opaque pieces of one forward program, clustered placements
    /// included. The cut is shared; each program draws its own commands.
    pub(crate) fn draw_opaque(&self, p: &mut wgpu::RenderPass<'_>, program: Program, share: Share) {
        self.draw_cuts(p, program);
        self.draw_pieces(p, self.planner.opaque.span_of(program), share);
    }
    /// A share of some draws of whole opaque pieces.
    fn draw_pieces(&self, p: &mut wgpu::RenderPass<'_>, draws: Range<usize>, share: Share) {
        if share == Share::All {
            self.draw_slice(p, &self.planner.opaque.draws[draws]);
        } else if !draws.is_empty() {
            p.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
            self.behind.draw(p, draws, share);
        }
    }
    pub fn opaque_triangles(&self) -> usize {
        self.planner.stats.opaque_triangles + self.cuts.as_ref().map_or(0, Cuts::triangles)
    }
    pub fn transparent_triangles(&self) -> usize {
        self.planner.stats.transparent_triangles
    }
    pub fn opaque_draws(&self) -> usize {
        self.planner.opaque.draws.len()
            + self.planner.viewmodel_opaque.draws.len()
            + self.planner.jobs.rows.iter().filter(|v| v.instance.is_some()).count()
    }
    pub fn transparent_draws(&self) -> usize {
        self.planner.transparent.draws.len() + self.planner.viewmodel_transparent.draws.len() + self.planner.surface_layers.draws.len()
    }
    pub fn report(&self) -> Value {
        let p = &self.planner;
        let s = &p.stats;
        let opaque_triangles = self.opaque_triangles();
        let opaque_draws = self.opaque_draws();
        let transparent_draws = self.transparent_draws();
        let mut report=json!({"entities":p.roots.len(),"models":p.models.len(),"visible":s.visible,"hidden":s.hidden,
            "materialDemand":p.demand.report(),
            "surfaceFamilies":world::shading::FAMILIES.into_iter().zip(s.families).collect::<std::collections::BTreeMap<_,_>>(),
                        "skinReachPx":s.flesh,
            "hairStrands":{"allowed":p.strands,"widestPx":s.strand_px,"parts":s.strand_parts,"triangles":s.strand_triangles},
            "partsSubmitted":s.submitted,"partsCulled":s.culled,"partsFine":s.high,"partsShadow":s.shadow,"partsTransparent":s.transparent,
            "skinnedParts":s.skinned,"joints":s.logical_joints,"missingClips":s.missing_clips,
            "morphControls":s.morph_controls,"morphParts":s.morph_parts,
            "morphTargets":p.morphs.rows.len().saturating_sub(s.morph_parts+s.slab_rows+p.pres_sim.active_draws()*2),
            "deformation":Value::Null,
            "morphBytes":self.deltas.size(),"morphUpload":p.morphs.rows.len()*16,
            "fades":s.fades,"layers":s.layers,"lookTargets":s.look,"ikChains":s.ik,"unresolvedTargets":s.unresolved,
            "footPlants":s.plants,"maxPlantError":s.plant_error,
            "draws":opaque_draws+transparent_draws,
            "shadowDraws":if p.sun_frustums.is_some(){p.sun_drawn_draws.iter().sum::<usize>()}else{p.shadow.draws.len()},
            "refinement":self.cuts.as_ref().map(Cuts::report),
            "triangles":s.triangles+self.cuts.as_ref().map_or(0,Cuts::triangles),"directTriangles":s.triangles,
            "vertices":self.vertex_count,"indices":self.index_count,"proxies":p.proxies.len(),"orientedCandidates":p.proxies.planes().len(),"omittedProxies":s.omitted_proxies,
            "bytes":self.bytes,"audit":p.marks});
        report["presentationSim"]=self.presentation_sim_report();
        report["partsOnSurfaces"]=json!(s.surface_layers);
        report["partsSoftShadow"]=json!(s.haze);
        if let Some(b)=self.baked.as_ref().filter(|b|b.light.layers>0) {
            report["bakedLight"]=json!({"shown":p.lit,"arrived":b.ready,"bytes":b.bytes(),"size":b.light.size,"pages":b.light.pages,"layers":b.light.layers,"probes":b.light.air.map_or(0,|a|a.count()),"sun":b.light.sun});
        }
        report["cells"]=p.cells.report(p.roots.len());
        report["opaqueTriangles"]=json!(opaque_triangles);
        report["transparentTriangles"]=json!(s.transparent_triangles);
        report["shadowTriangles"]=json!(s.shadow_triangles);
        report["opaqueDraws"]=json!(opaque_draws);
        report["transparentDraws"]=json!(transparent_draws);
        report["viewmodel"]=json!({
            "present":p.has_viewmodels,
            "opaqueParts":s.viewmodel_opaque,
            "transparentParts":s.viewmodel_transparent,
            "opaqueDraws":p.viewmodel_opaque.draws.len(),
            "transparentDraws":p.viewmodel_transparent.draws.len(),
            "triangles":s.viewmodel_triangles,
        });
        report["behind"]=self.behind.report();
        report["residency"]=self.residency_report();
        report["clusterAdvice"]=self.advice.clone();
        if let Some(cuts)=&self.cuts{
            report["refinement"]["waiting"]=self.waiting(cuts);
        }
        // Opaque pieces by forward program, and those that draw clusters.
        let names = ["plain", "deep", "living", "hair"];
        report["forwardPrograms"]=json!({"plain":s.programs[0],"deep":s.programs[1],"living":s.programs[2],"hair":s.programs[3],"coat":s.programs[4],
            "customClusters":s.custom_cuts,
            "clusters":names.iter().zip(s.cut_programs).filter(|(_,n)|*n>0).map(|(k,_)|*k).collect::<Vec<_>>()});
        report["poseSamples"]=json!(s.sampled);
        report["sharedPoses"]=json!(s.reused);
        report["heldPoses"]=json!(s.held);
        report["sharedPalettes"]=json!(s.shared_palettes);
        let sent = p.joints.len() + p.scenery.count();
        report["paletteJoints"]=json!(sent);
        report["paletteUpload"]=json!(sent * std::mem::size_of::<Joint>());
        if p.sun_frustums.is_some() {
            let names = ["near", "far", "distant0", "distant1", "detail"];
            report["shadowCascades"] = json!((0..crate::cascades::CASCADES).map(|k| {
                json!({
                    "name": names[k],
                    "action": p.sun_actions[k].name(),
                    "parts": p.sun_static_count[k] + p.sun_dynamic_count[k],
                    "staticParts": p.sun_static_count[k],
                    "dynamicParts": p.sun_dynamic_count[k],
                    "drawnParts": p.sun_drawn_parts[k],
                    "draws": p.sun_drawn_draws[k],
                })
            }).collect::<Vec<_>>());
        }
        report
    }
}

/// Resolve per-piece `MaterialOverride` in priority order:
/// `"*"` (actor-wide) -> `piece_index` (`"0"`, `"1"`, ...) -> `material_name` (exact glTF/model slot name).
/// The usual single match can be read in place, even when the override
/// carries an entire table of per-frame shader parameters.
pub(crate) fn resolve_material_override<'a>(
    map: &'a BTreeMap<String, world::MaterialOverride>,
    piece_index: usize,
    material_name: Option<&str>,
) -> Option<std::borrow::Cow<'a, world::MaterialOverride>> {
    use std::borrow::Cow;
    if map.is_empty() {
        return None;
    }
    let mut out = map.get("*").map(Cow::Borrowed);
    if map.len() == 1 && out.is_some() && material_name != Some("*") {
        return out;
    }
    let mut apply = |slot: &'a world::MaterialOverride| match &mut out {
        Some(acc) => acc.to_mut().merge(slot),
        None => out = Some(Cow::Borrowed(slot)),
    };
    let mut idx_buf = [0u8; 20];
    let idx_str = if piece_index < 10 {
        const SINGLE: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
        SINGLE[piece_index]
    } else {
        use std::io::Write;
        let mut cursor = std::io::Cursor::new(&mut idx_buf[..]);
        let _ = write!(cursor, "{piece_index}");
        let len = cursor.position() as usize;
        std::str::from_utf8(&idx_buf[..len]).unwrap_or("")
    };
    if let Some(by_idx) = map.get(idx_str) {
        apply(by_idx);
    }
    if let Some(name) = material_name
        && let Some(by_name) = map.get(name)
    {
        apply(by_name);
    }
    out
}

#[cfg(test)]
#[path = "visual_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "packed_tests.rs"]
mod packed_tests;

#[cfg(test)]
#[path = "viewmodel_tests.rs"]
mod viewmodel_tests;

#[cfg(test)]
#[path = "material_override_tests.rs"]
mod material_override_tests;

#[cfg(test)]
#[path = "substrate_tests.rs"]
mod substrate_tests;

#[cfg(test)]
#[path = "custom_material_tests.rs"]
mod custom_material_tests;

#[cfg(test)]
mod strand_tests {
    use super::*;

    #[test]
    fn skin_and_hair_draw_after_everything_else_and_never_share_a_draw() {
        let piece = |start, living: bool| Pending {
            start,
            count: 3,
            distance: 0.,
            object: 0,
            frosted: false, glass: false,
            program: if living { Program::Living } else { Program::Plain },
            masked: false,
            deferred: false,
            custom_master: 0,
            unlit: false,
            reach: Vec4::ZERO,
            half: Vec3::ZERO,
            boxed: 0,
            faces: false,
        };
        let mut batch = Batch::default();
        // Two copies of one piece wear different materials: one plain, one skin.
        batch.pending.extend([piece(30, true), piece(10, false), piece(30, false), piece(30, false), piece(20, true), piece(20, true)]);
        let mut instances = vec![];
        batch.compile(&[Object::zeroed()], &mut instances, false);
        let starts: Vec<_> = batch.draws.iter().map(|d| (d.indices.start, d.instances.len())).collect();
        assert_eq!(starts, [(10, 1), (30, 2), (20, 2), (30, 1)]);
        assert_eq!(batch.starts, [0, 2, 2, 4, 4]);
        // With no skin or hair, every draw is plain.
        batch.pending.extend([piece(30, false), piece(10, false)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts[2], batch.of(Program::Plain).len()), (batch.draws.len(), 2));
        // The last plain piece and the first of skin can be the same piece.
        batch.pending.extend([piece(30, true), piece(30, false)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts[2], batch.draws.len()), (1, 2));
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts, batch.draws.len()), ([0; 5], 0));
    }
    #[test]
    fn relief_and_eyes_draw_between_plain_pieces_and_skin_in_a_program_of_their_own() {
        let piece = |start, program| Pending { start, count: 3, program, ..Default::default() };
        let mut batch = Batch::default();
        batch.pending.extend([
            piece(30, Program::Living),
            piece(20, Program::Deep),
            piece(10, Program::Plain),
            piece(20, Program::Plain),
            piece(20, Program::Deep),
        ]);
        let mut instances = vec![];
        batch.compile(&[Object::zeroed()], &mut instances, false);
        let starts = |d: &[Draw]| d.iter().map(|d| (d.indices.start, d.instances.len())).collect::<Vec<_>>();
        assert_eq!(starts(batch.of(Program::Plain)), [(10, 1), (20, 1)]);
        assert_eq!(starts(batch.of(Program::Deep)), [(20, 2)]);
        assert_eq!(starts(batch.of(Program::Living)), [(30, 1)]);
        // Without deep pieces, skin starts where plain ends.
        batch.pending.extend([piece(30, Program::Living), piece(10, Program::Plain)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts, batch.of(Program::Deep).len()), ([0, 1, 1, 2, 2], 0));
        // Hair comes after a program that draws nothing.
        batch.pending.extend([piece(40, Program::Hair), piece(20, Program::Deep), piece(40, Program::Hair)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!(batch.starts, [0, 0, 1, 1, 2]);
        assert_eq!((starts(batch.of(Program::Hair)), batch.of(Program::Living).len()), (vec![(40, 2)], 0));
        // Coats come last. The largest program with the largest master and every flag stay apart in one number.
        batch.pending.extend([piece(50, Program::Coat), piece(60, Program::Plain)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts, starts(batch.of(Program::Coat))), ([0, 1, 1, 1, 1], vec![(50, 1)]));
        let last = Pending { custom_master: (1 << 24) - 1, masked: true, ..piece(0, Program::Coat) };
        let next = Pending { deferred: false, masked: false, program: Program::Plain, ..last };
        assert!(next.order(0) < last.order(0) && Pending { deferred: true, ..last }.order(0) < next.order(0));
        // Families: skin and hair have their own, eyes are deep with or without relief.
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(|f| Program::of(f, false, false)), [
            Program::Plain, Program::Plain, Program::Plain, Program::Living,
            Program::Hair, Program::Plain, Program::Plain, Program::Deep]);
        assert_eq!([0, 3, 4].map(|f| Program::of(f, true, true)), [Program::Deep, Program::Living, Program::Hair]);
        assert_eq!([0, 1, 3, 4, 7].map(|f| Program::of(f, false, true)), [Program::Coat, Program::Coat, Program::Living, Program::Hair, Program::Deep]);
    }

    #[test]
    fn strands_fade_in_over_a_few_frames_and_land_at_once_on_a_cut() {
        let mut fade = 0.;
        let mut frames = 0;
        while fade < 1. {
            let next = strand_fade(fade, true, false);
            assert!(next > fade && next - fade <= 1. / STRAND_FADE + 1e-6);
            fade = next;
            frames += 1;
        }
        assert_eq!(frames as f32, STRAND_FADE);
        assert_eq!(strand_fade(fade, true, false), 1.);
        // Out again at the same pace, and no further than gone.
        for _ in 0..frames {
            fade = strand_fade(fade, false, false);
        }
        assert_eq!((fade, strand_fade(fade, false, false)), (0., 0.));
        assert_eq!((strand_fade(0.3, true, true), strand_fade(0.3, false, true)), (1., 0.));
    }

    #[test]
    fn the_pool_fills_what_the_shaders_may_read() {
        // About 1.8 GiB of pages, two thirds of it vertices.
        let clustered = vec![(3_000u32, 100_000u32); 1_700];
        let ultra = 1024usize << 20;
        let fixed = [10_000, 150_000];
        let fits = |budget: usize, limit: usize| {
            let (blocks, words) = crate::residency::Residency::new(budget, BLOCK, &clustered).pool();
            (fixed[0] + blocks as usize) * BLOCK <= limit && (fixed[1] + words as usize) * 4 <= limit
        };
        let roomy = 1024usize << 20;
        assert_eq!(fit_residency_budget(ultra, fixed, &clustered, [roomy; 2]), ultra);
        assert!(fits(ultra, roomy));
        // Smaller cards keep as much as one binding takes of the vertices.
        let tight = 256usize << 20;
        let fitted = fit_residency_budget(ultra, fixed, &clustered, [tight; 2]);
        assert!(fits(fitted, tight) && fitted > 330 << 20, "{fitted}");
        // A card that reads more in one binding still has no more vertices than
        // their addresses reach.
        let (large, all) = ([(pack::MOST_BLOCKS as u32 / 2) as usize, 0], vec![(3_000u32, 100_000u32); 3_000]);
        let huge = fit_residency_budget(4 * ultra, large, &all, [16 * ultra; 2]);
        let blocks = crate::residency::Residency::new(huge, BLOCK, &all).pool().0 as usize;
        assert!(large[0] + blocks <= pack::MOST_BLOCKS && blocks > pack::MOST_BLOCKS / 2 - 6_000, "{blocks}");
    }
}
