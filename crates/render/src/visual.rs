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
#[path = "visual_demand.rs"]
mod demand;
#[path = "visual_samples.rs"]
mod samples;
#[path = "visual_morph.rs"]
mod morph;
#[path="visual_traced.rs"]
mod traced;
#[path = "visual_rest.rs"]
mod rest;
#[path = "visual_ready.rs"]
mod ready;
#[path = "visual_beat.rs"]
mod beat;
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
    coverage: f32,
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
}
/// A piece's blend entry holds the depth of its glass up to one quarter. A thin
/// pane adds this, which leaves the blend flag readable on either side of one
/// half. `glass_pane` in main.wgsl reads it.
const PANE: f32 = 0.375;
#[cfg(test)]
thread_local! {
    /// Draws both sides of thin panes, for tests that compare the two ways.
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
            coverage: 1.,
            paint: Vec3::ONE,
            has_low_alpha: false,
            glass: None,
            panes: None,
        }
    }
    fn new(p: &Piece, stream: &Stream, m: &Model) -> Self {
        let mut volume = Self {
            shapes: p.morph.as_ref().map(|span| Shapes::new(span, stream, wrinkles(p, m))),
            ..Self::bare(p)
        };
        volume.measure_paint(p, stream);
        volume.measure_glass(p, stream);
        volume.include_skin(p, stream, m, [p.first, p.count]);
        volume.include_alpha(stream, [p.first, p.count]);
        volume
    }
    fn find_panes(&mut self, p: &Piece, shading: world::shading::Shading, stream: &Stream) {
        if self.panes.is_none() && shading.transmission() > 0. {
            let indices = &stream.indices[p.first as usize..][..p.count as usize];
            self.panes = art::visual::pane::Panes::find(&stream.vertices, indices);
        }
    }
    fn measure_paint(&mut self, p: &Piece, stream: &Stream) {
        self.paint = mean_paint(&stream.vertices, &stream.indices[p.first as usize..][..p.count as usize]);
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
    /// Slot index in `Visuals::traced.instances` for dynamic TLAS refit.
    traced_slot: Option<usize>,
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
    /// Whether the two stamps were taken since the actor came to rest.
    stamped: bool,
    rest: Option<Box<rest::Rest>>,
    /// What it keeps while it is not posed for every picture.
    held: Option<Box<beat::Held>>,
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
    /// Forget how it was drawn while it is not. All of this holds until it shows again, once the
    /// traced scene has heard of it.
    fn withdraw(&mut self, controlled: bool, sent: u64, updates: &mut Vec<crate::traced::DynamicUpdate>) {
        if *self.gone.get_or_insert(sent) < sent {
            return;
        }
        self.drawn = false;
        self.held = None;
        self.last_shadow_stamp = 0;
        self.last_non_lod_stamp = 0;
        self.dynamic_ttl = 0;
        self.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
        if let Some(slot) = self.traced_slot
            && controlled
        {
            updates.push(crate::traced::DynamicUpdate { slot, world: Mat4::IDENTITY, tint: Vec3::ONE, emission: 0., active: false });
        }
        if !self.broken_traced.is_empty() {
            self.broken_told = None;
            for &(_, slot) in &self.broken_traced {
                updates.push(crate::traced::DynamicUpdate { slot, world: Mat4::IDENTITY, tint: Vec3::ONE, emission: 0., active: false });
            }
        }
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
    beat: beat::Beat,
    /// Whether nothing of it shows, and so none of its decals.
    hidden: bool,
    /// Whether a part shows the pieces of a broken model, and whether it is
    /// broken now.
    breaks: bool,
    broken: bool,
    /// Last evaluated root parent matrix, used for bone-attached and local-space decals.
    last_parent: Mat4,
}
impl Root {
    fn new(p: &Project, index: usize) -> Result<Self, String> {
        let entity = &p.scene.entities[index];
        let placement::Anchor{controller,relative,fallback,visible}=placement::Anchor::new(p,entity)?;
        let movable = controller.is_some() && movable(entity, |id| p.by_id(id));
        Ok(Self {
            id: entity.id.clone(),
            tag: 2000 + index as u32,
            controller,
            movable,
            relative,
            fallback,
            visible,
            home: None,
            parts: vec![],
            look: None,
            beat: Default::default(),
            hidden: false,
            breaks: false,
            broken: false,
            last_parent: fallback,
        })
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
                previous_morphs: Default::default(),
                previous: vec![Mat4::IDENTITY; model.pieces.len()],
                glow: vec![GlowWatch::default(); model.pieces.len()],
                drawn: false,
                high: false,
                step: 0,
                tress: 0.,
                traced: vec![],
                traced_slot: None,
                broken_traced: vec![],
                broken_told: None,
                last_shadow_stamp: 0,
                last_non_lod_stamp: 0,
                dynamic_ttl: 0,
                dynamic_reason: crate::shadow_attribution::CasterReasons::EMPTY,
                stamped: false,
                rest: None,
                held: None,
                told: None,
                stirs: vec![Stir::default(); model.pieces.len()],
            });
        }
        for (i, child) in v.parts.iter().enumerate() {
            self.attach(child, project, manifest, rtt_slots, slots, local, alpha, casts, shadow_only, decals, gi, viewmodel, viewmodel_shadow, false, form, &format!("{path}.parts.{i}"))?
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
    /// Centre and radius, as in `Pending`.
    reach: Vec4,
}
/// Runs of draws that one pipeline takes.
fn cut_runs(draws: &[CutDraw]) -> impl Iterator<Item = &[CutDraw]> {
    draws.chunk_by(|a, b| (a.master, a.masked) == (b.master, b.masked))
}
/// The same while its shadow maps are being gathered.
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
    /// Every family but skin, hair and eyes, without a relief map.
    #[default]
    Plain = 0,
    /// Pieces with a relief map, and eyes.
    Deep = 1,
    /// Skin and hair.
    Living = 2,
}
impl Program {
    /// The program for a family and whether its colour map has a relief map.
    pub fn of(family: usize, relief: bool) -> Self {
        match family {
            3 | 4 => Self::Living,
            7 => Self::Deep,
            _ if relief => Self::Deep,
            _ => Self::Plain,
        }
    }
}
/// One draw of a piece in one list. Most pieces are in several, and sorting
/// moves the rows, so the instance itself stays in one place.
#[derive(Clone, Copy)]
struct Pending {
    start: u32,
    count: u32,
    distance: f32,
    /// Its row in the frame's instances.
    object: u32,
    /// The forward program that shades the piece when it is opaque.
    program: Program,
    /// Whether the piece can discard fragments in the coverage prepass
    /// (alpha cutoff, hair strands, or low-alpha vertex colours).
    masked: bool,
    /// Whether this custom opaque draw is eligible for the Phase 3 thin G-buffer pass.
    deferred: bool,
    /// 0 for built-in pipelines, 1..=N for a compiled programmable Master Material.
    custom_master: u32,
    /// Centre and radius of what it can cover. The radius is negative for a
    /// piece that lamps draw over their kept depth because it moves.
    reach: Vec4,
    /// Of an opaque piece in view, its place in the planner's `boxes`.
    boxed: u32,
}
#[derive(Default)]
struct Batch {
    pending: Vec<Pending>,
    draws: Vec<Draw>,
    /// Built-in (`custom_master == 0`) draws occupy `0..builtin_end`.
    builtin_end: usize,
    /// Where built-in opaque draws of each program begin within `0..builtin_end`.
    /// Each program's draws end where the next one's begin; the last ends at `builtin_end`.
    starts: [usize; 3],
    /// Contiguous ranges within `builtin_end..draws.len()` partitioned with
    /// deferred ranges in `0..custom_gbuf_end` and forward ranges in `custom_gbuf_end..`.
    custom_ranges: Vec<CustomRange>,
    custom_gbuf_end: usize,
    /// Of a batch that lamps draw from, the centre and radius of each
    /// instance, beginning with the one `reach_start` names.
    reach: Option<Vec<Vec4>>,
    reach_start: usize,
    /// Of the pieces in view, `Pending::boxed` of each instance.
    boxed: Option<Vec<u32>>,
}
impl Batch {
    fn clear(&mut self) {
        self.pending.clear();
        self.draws.clear();
        self.builtin_end = 0;
        self.starts = [0; 3];
        self.custom_ranges.clear();
        self.custom_gbuf_end = 0;
    }
    fn compile(&mut self, objects: &[Object], instances: &mut Vec<Object>, transparent: bool) {
        self.draws.clear();
        self.builtin_end = 0;
        self.starts = [0; 3];
        self.custom_ranges.clear();
        self.custom_gbuf_end = 0;
        if transparent {
            // Sort strictly back-to-front by distance; merge ONLY adjacent draws
            // that share both mesh range and custom_master so transparent custom
            // materials never violate depth compositing order.
            self.pending
                .sort_by(|a, b| b.distance.total_cmp(&a.distance));
            for item in self.pending.drain(..) {
                let start = instances.len() as u32;
                instances.push(objects[item.object as usize]);
                if let Some(last) = self.draws.last_mut() {
                    if last.indices.start == item.start && last.custom_master == item.custom_master {
                        last.instances.end += 1;
                        continue;
                    }
                }
                self.draws.push(Draw {
                    indices: item.start..item.start + item.count,
                    instances: start..start + 1,
                    masked: item.masked,
                    custom_master: item.custom_master,
                });
            }
            self.builtin_end = self.draws.len();
            self.starts = [0, self.draws.len(), self.draws.len()];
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
        }
        if let Some(boxed) = &mut self.boxed {
            boxed.clear();
        }
        self.pending.sort_unstable_by(|a, b| {
            (a.custom_master != 0, !a.deferred, a.custom_master, a.program, a.masked, a.start)
                .cmp(&(b.custom_master != 0, !b.deferred, b.custom_master, b.program, b.masked, b.start))
                .then_with(|| a.distance.total_cmp(&b.distance))
                .then_with(|| a.object.cmp(&b.object))
        });
        let mut groups: Vec<(bool, u32, Program, bool, f32, u32, u32, usize, usize)> = Vec::new();
        let mut i = 0;
        while i < self.pending.len() {
            let p = &self.pending[i];
            let mut end = i + 1;
            while end < self.pending.len()
                && self.pending[end].custom_master == p.custom_master
                && self.pending[end].deferred == p.deferred
                && self.pending[end].program == p.program
                && self.pending[end].masked == p.masked
                && self.pending[end].start == p.start
            {
                end += 1;
            }
            groups.push((p.deferred, p.custom_master, p.program, p.masked, p.distance, p.start, p.count, i, end));
            i = end;
        }
        groups.sort_unstable_by(|a, b| {
            (a.1 != 0, !a.0, a.1, a.2, a.3)
                .cmp(&(b.1 != 0, !b.0, b.1, b.2, b.3))
                .then_with(|| a.4.total_cmp(&b.4))
                .then_with(|| a.5.cmp(&b.5))
        });
        let mut program = Program::Plain;
        let mut finished_builtin = false;
        for (deferred, master, prog, masked, _, first_index, count, begin, end) in groups {
            if master == 0 {
                if prog != program {
                    for p in program as usize + 1..=prog as usize {
                        self.starts[p] = self.draws.len();
                    }
                    program = prog;
                }
            } else if !finished_builtin {
                self.builtin_end = self.draws.len();
                for p in program as usize + 1..3 {
                    self.starts[p] = self.builtin_end;
                }
                finished_builtin = true;
            }
            let inst_start = instances.len() as u32;
            instances.extend(self.pending[begin..end].iter().map(|item| objects[item.object as usize]));
            if let Some(reach) = &mut self.reach {
                reach.extend(self.pending[begin..end].iter().map(|item| item.reach));
            }
            if let Some(boxed) = &mut self.boxed {
                boxed.extend(self.pending[begin..end].iter().map(|item| item.boxed));
            }
            let draw_idx = self.draws.len();
            self.draws.push(Draw {
                indices: first_index..first_index + count,
                instances: inst_start..instances.len() as u32,
                masked,
                custom_master: master,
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
            for p in program as usize + 1..3 {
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
            let Some(r) = reach.get(*i as usize - self.reach_start) else { return !moving };
            r.w.is_sign_negative() == moving && volume.touches(r.truncate(), r.w.abs() + 0.01)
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
        self.starts[i]..if i + 1 < 3 { self.starts[i + 1] } else { self.builtin_end }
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
    cut_programs: [usize; 3],
    /// Clustered placements that a material program shades.
    custom_cuts: usize,
    /// Opaque pieces shaded by each program, those drawn as clusters included.
    programs: [usize; 3],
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
    cells: cells::Cells,
    pages: pages::Pages,
    /// Where the frame of a streamed world stands, in metres.
    frame: Option<[f64; 3]>,
    /// How far the origin of a streamed world has moved since the level opened.
    origin: Vec3,
    roots: Vec<Root>,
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
    sun_frustums: Option<[crate::cascades::Frustum; crate::cascades::CASCADES]>,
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
    instances: Vec<Object>,
    /// Every piece in some list this frame, once.
    objects: Vec<Object>,
    joints: Vec<Joint>,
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
    proxies: Vec<BoxProxy>,
    traced_updates: Vec<crate::traced::DynamicUpdate>,
    /// How many of these lists have reached the traced scene.
    traced_sent: u64,
    planes: planes::Rigid,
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
        self.roots.iter_mut().for_each(|r| r.look = None);
    }
    fn set_origin(&mut self, origin: Vec3) {
        self.pres_sim.set_origin(origin);
        let by = origin - std::mem::replace(&mut self.origin, origin);
        if by == Vec3::ZERO {
            return;
        }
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
        catalog.validate_for(stream, p.budgets().is_native())?;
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
            if let Some(v) = &e.components.visual {
                let mut root = Root::new(p, i)?;
                root.attach(
                    v,
                    p,
                    manifest,
                    &rtt_slots,
                    &mut |_| slots.next().copied(),
                    Mat4::IDENTITY,
                    1.,
                    true,
                    false,
                    true,
                    true,
                    false,
                    false,
                    true,
                    None,
                    "Visual",
                )?;
                roots.push(root);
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
        let mut relief = vec![None; material::MAX_LAYERS];
        let mut second_layer = vec![None; material::MAX_LAYERS];
        let mut lightmapped = vec![false; material::MAX_LAYERS];
        for layer in &manifest.materials {
            if (layer.flags & 128) != 0
                && let Some(dst) = lightmapped.get_mut(layer.slot as usize)
            {
                *dst = true;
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
        for root in &roots {
            for part in &root.parts {
                for (piece_idx, piece) in catalog.models[part.slot].pieces.iter().enumerate() {
                    total_pieces += 1;
                    let pm_shading = part
                        .piece_materials
                        .get(piece_idx)
                        .and_then(|m| m.as_ref())
                        .and_then(|m| m.shading);
                    let s = part.finish.shading.or(pm_shading).or(piece.material.shading).unwrap_or_default();
                    models[part.slot].volume[piece_idx].find_panes(piece, s, stream);
                }
            }
        }
        // A model with a page of its own waits for that, see `place_page`.
        for (model, gpu) in catalog.models.iter().zip(&mut models).filter(|(m, _)| m.page.is_none()) {
            for (piece, volume) in model.pieces.iter().zip(&mut gpu.volume) {
                volume.find_panes(piece, piece.material.shading.unwrap_or_default(), stream);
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
        ready.find(&roots, catalog);
        Ok(Self {
            jobs,
            custom_cuts: vec![],
            coverage,
            cells,
            pages: pages::Pages::new(catalog)?,
            frame: None,
            origin: Vec3::ZERO,
            roots,
            ready,
            beats: Default::default(),
            models,
            keys: stream.take_tracks(),
            opaque: Batch { boxed: Some(vec![]), ..Default::default() },
            viewmodel_opaque: Batch::default(),
            viewmodel_transparent: Batch::default(),
            viewmodel_sight: ViewmodelSight::Inherit,
            viewmodel_preview: None,
            has_viewmodels,
            shadow: Batch { reach: Some(vec![]), ..Default::default() },
            boxes: vec![],
            sorted_boxes: vec![],
            sun_frustums: None,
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
            transparent: Batch::default(),
            instances: vec![],
            objects: vec![],
            joints: vec![],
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
            proxies: vec![],
            traced_updates: vec![],
            traced_sent: 0,
            planes: planes::Rigid::default(),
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
        for root in &mut self.roots {
            root.look = None;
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
        lookup: impl FnMut(&str) -> Option<world::Presentation>,
    ) {
        self.extract_with_custom(catalog, sight, seconds, reset, audit, proxy_limit, joints, None, lookup);
    }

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
        mut custom: Option<&mut crate::materials::CustomMaterials>,
        mut lookup: impl FnMut(&str) -> Option<world::Presentation>,
    ) {
        let sight = sight.into();
        #[cfg(any(test, feature = "path-tracer"))]
        {
            self.gathered = std::mem::take(&mut self.gather_next).then(Vec::new);
        }
        // Beyond this a piece is one box, so that all who come later find room for theirs.
        let split_limit = proxy_limit.min(crate::lighting::SPLIT_PROXIES);
        self.jobs.reset();
        self.instances.clear();
        self.objects.clear();
        self.boxes.clear();
        self.joints.clear();
        self.stamps.clear();
        for model in &mut self.models{model.samples.reset();}
        self.morphs.rows.clear();
        self.pres_sim.begin_frame();
        self.proxies.clear();
        self.traced_updates.clear();
        self.planes.0.clear();
        if let Some(keys)=&mut self.shadow_keys{keys.clear()}
        self.shadow_movers.clear();
        self.marks.clear();
        self.requests.clear();
        self.pages.finer.clear();
        self.ahead.pages.clear();
        self.has_wind = false;
        self.demand.begin(sight.first().clip);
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
        let sun_frustums = self.sun_frustums;
        let lamps = self.lamp_reach.as_ref();
        let mut current = vec![];
        let mut placed = vec![];
        let mut fresh = vec![];
        let has_any_pres_sim = !self.pres_sim.is_empty();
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
        if advancing {
            self.roots.iter_mut().for_each(|r| r.beat.holds = false);
        } else {
            self.beats.plan(&mut self.roots, seconds, reset || audit || self.filming || gathers);
        }
        self.ready.pose(catalog, &mut self.roots, &mut self.models, &self.keys, seconds, joints, self.viewmodel_preview, skipped, &mut lookup);
        for (root_index, root) in self.roots.iter_mut().enumerate() {
            if advancing && !self.sim_obstacles && !self.pres_sim.needs_pose(root_index) {
                continue;
            }
            let stand = self.ready.stand(root_index).unwrap_or_else(|| root.stand(seconds, &mut lookup));
            root.last_parent = stand.parent;
            let absent = root.absent(&stand);
            root.hidden = absent;
            let ready::Stand { state, parent, driven } = stand;
            let direct = root.direct();
            let beyond = root.home.as_ref().is_some_and(|h| h.far);
            if absent {
                self.stats.hidden += 1;
                root.look = None;
                for part in &mut root.parts {
                    part.withdraw(root.controller.is_some(), self.traced_sent, &mut self.traced_updates);
                }
                if audit {
                    self.marks
                        .push(json!({"id":root.id,"tag":root.tag,"status":"hidden"}))
                }
                continue;
            }
            // What rested in the last frame as well is drawn as it was then.
            let vm_pivoted = self.viewmodel_preview.is_some() && root.parts.iter().any(|p| p.viewmodel);
            let look = if advancing || vm_pivoted { None } else { rest::Look::new(root, &state, parent, driven) };
            let rests = look.is_some() && root.look == look;
            root.look = look;
            let simulated = has_any_pres_sim && self.pres_sim.moves_root(root_index);
            let before = self.stats.submitted;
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
            for (part_index, part) in root.parts.iter_mut().enumerate() {
                if !part.stands(&state) {
                    if part.form == Some(Form::Broken) && !advancing {
                        self.ahead.ask(part.slot, parent * part.local, sight);
                    }
                    part.withdraw(root.controller.is_some() || root.breaks, self.traced_sent, &mut self.traced_updates);
                    continue;
                }
                part.gone = None;
                // The simulation places the pieces of a broken model.
                let broken = state.pieces.as_ref().filter(|_| part.form == Some(Form::Broken));
                let model = &catalog.models[part.slot];
                let gpu = &mut self.models[part.slot];
                let Some(base) = gpu.base else { continue };
                let (selected,animation,looping,missing) = placement::select(
                    &model.rig,&state,direct,driven,part.primary,part.clip,part.looping
                );
                self.stats.missing_clips += usize::from(missing);
                let time = model
                    .rig
                    .clock(selected, state.seconds, part.speed, looping);
                if let Some(i) = selected {
                    if audit {
                        clips.push(json!({"name":model.rig.clips[i].name,"time":time,"looping":looping}));
                    }
                }
                let cut = reset;
                let reset = reset || !part.drawn;
                let world = if part.viewmodel {
                    self.viewmodel_preview.map_or(parent * part.local, |m| m * (parent * part.local))
                } else {
                    parent * part.local
                };
                part.stamped &= rests;
                let mut kept = part.rest.take().filter(|_| rests && !simulated);
                let made = self.ready.made(root_index, part_index);
                let keeps = part.keeps(&beat);
                // Since the pose, its bounds and boxes have only moved.
                let moved = part.held.as_ref().filter(|_| keeps).and_then(|h| h.moved(world));
                if made.is_none() && !keeps {
                    part.turn_pose();
                }
                let mut clock=None;
                if let Some(pieces) = broken {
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
                    self.stats.held += 1;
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
                        let layers = ready::Names::new(joints, &root.id, part.part_key, model).blend(joints);
                        let (stats, clock, reused) = gpu.samples.clips.sample(&model.rig, &self.keys, controls, &mut part.pose, layers);
                        if !reused {
                            self.ready.weight += ready::weight(&model.rig, animation);
                        }
                        ready::Made { stats, clock, reused }
                    });
                    clock=key;
                    self.stats.reused+=usize::from(reused);
                    self.stats.sampled+=usize::from(!reused);
                    self.stats.layers += stats.layers;
                    self.stats.fades += stats.fades;
                    self.stats.look += stats.look;
                    self.stats.ik += stats.ik;
                    self.stats.plants += stats.plants;
                    pelvis_drop = pelvis_drop.max(stats.pelvis_drop);
                    for foot in &part.pose.footprints {
                        if foot.contact && foot.weight >= 0.999 {
                            self.stats.plant_error = self.stats.plant_error.max(foot.error);
                        }
                        if audit { contacts.push(json!(foot)); }
                    }
                    self.stats.morph_controls += stats.morphs;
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
                    self.stats.unresolved += stats.unresolved;
                    self.stats.missing_clips += stats.missing_clips;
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
                        self.stats.unresolved += a.look.len() + a.ik.len() + a.morphs.len();
                        self.stats.missing_clips += a.layers.len() + state.clip.is_some() as usize;
                    }
                }
                let clocks = [clock, if reset || keeps { clock } else { part.clock }];
                part.clock = clock;
                self.stats.logical_joints += part.pose.joints.len();
                // The joints go to the graphics card with the first piece that something sees.
                let mut joint_base = None;
                // Where each joint moves things in the world. One of no size hides them.
                placed.clear();
                if moved.is_none() {
                    placed.extend(part.pose.joints.iter().map(|&joint| (joint != Mat4::ZERO).then(|| world * joint)));
                }
                let mut bounds = Bounds::default();
                let mut seen = Bounds::default();
                current.clear();
                if let Some(k) = &mut kept {
                    (bounds, seen) = k.blow(self.wind, &self.bends);
                }
                if let (Some(moved), Some(held)) = (&moved, &part.held) {
                    for (row, piece) in held.rows.iter().zip(&model.pieces) {
                        let matrix = piece.node.filter(|_| piece.skin.is_none()).map_or(world, |i| world * part.pose.world[i]);
                        let b = moved.around(row.bounds);
                        current.push((matrix, b, row.offset, b, moved.along(row.solid)));
                        bounds.union(b);
                        seen.union(b);
                    }
                }
                for (i, piece) in model.pieces.iter().enumerate().filter(|_| kept.is_none() && moved.is_none()) {
                    let matrix = match (piece.skin, piece.node) {
                        (None, Some(index)) => world * part.pose.world[index],
                        _ => world,
                    };
                    let offset = gpu.volume[i]
                        .shapes
                        .as_ref()
                        .map(|s| s.offset(part.pose.weights(piece.node)));
                    let mut aabb = gpu.volume[i].in_world(matrix, piece.skin.map(|skin| &placed[part.pose.starts[skin]..]), offset);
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
                let saves = moved.is_none() && beat.every > 1 && !advancing && !simulated && !part.viewmodel && broken.is_none()
                    && !model.rig.is_empty() && model.pieces.iter().all(|p| p.material.wind.is_none());
                if saves {
                    let held = part.held.get_or_insert_default();
                    held.world = world;
                    held.rows.clear();
                    held.rows.extend(current.iter().map(|&(_, bounds, offset, _, solid)| beat::Row { bounds, solid, offset, leaves: None }));
                } else if moved.is_none() && !advancing {
                    part.held = None;
                }
                if kept.is_none() && rests && !simulated {
                    kept = rest::Rest::new(model, &gpu.volume, world, &current, self.wind).map(Box::new);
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
                let center = bounds.center();
                let r = bounds.radius();
                // Refine, sort and estimate texel demand for the view that
                // sees this part largest. Viewmodel parts cull and LOD against
                // the dedicated viewmodel frustum (independent FOV and tight near clip).
                let active_sight = if part.viewmodel { vm_sight } else { Some(sight) };
                let (view, visible, px) = if let Some(s) = active_sight {
                    let view = s.nearest(center, r + 0.05);
                    if self.has_viewmodels || s.views().len() > 1 {
                        self.demand.aim(view.clip);
                    }
                    let distance = center.distance(view.eye);
                    let visible = s.visible_box(seen.lo, seen.hi, 0.05);
                    let min_dist = if part.viewmodel { 0.01 } else { 0.05 };
                    let px = 2. * r * view.px / (distance - 0.3 * r).max(min_dist);
                    (view, visible, px)
                } else {
                    (sight.first(), false, 0.)
                };
                if !advancing && !model.rig.is_empty() {
                    let blends = state.animation.as_ref().is_some_and(ready::blends);
                    root.beat.load += beat::load(&model.rig, blends);
                    root.beat.px = root.beat.px.max(px);
                }
                let last_high=(part.high,part.step);
                // Neither a film's picture nor the boxes that sparks hit on the way to it may
                // follow the form that the picture before it chose.
                let drawn=(part.high,part.step,part.tress);
                if advancing || reset && self.filming {
                    (part.high,part.step,part.tress)=(false,0,0.);
                }
                let away = center.distance(self.focus);
                let pad = 0.02;
                let mut part_cascades = [false; crate::cascades::CASCADES];
                if let Some(frustums) = sun_frustums
                    && part.casts
                {
                    for (k, frustum) in frustums.iter().enumerate() {
                        part_cascades[k] = frustum.intersects_aabb(seen.lo, seen.hi, pad);
                    }
                }
                let any_sun = part_cascades.iter().any(|&v| v);
                let shadow = (sun_frustums.is_none() || self.shadow_keys.is_some())
                    && part.casts
                    && match lamps {
                        Some(lamps) => lamps.touching(center, r).next().is_some(),
                        None => sight.distance(center) <= 140. + r || self.pair > 0. && away <= self.pair + r,
                    };
                if let Some(detail) = &model.detail {
                    let compact = if view.compact { 1.23 } else { 1. };
                    let limit = detail.threshold * compact;
                    if visible && px >= limit * 0.65 && gpu.loaded.is_none() {
                        self.requests.insert(detail.page);
                    }
                    if model.page.is_some() && (visible && px >= limit * 0.65 || part.high) {
                        self.pages.finer.insert(detail.page);
                    }
                    let wanted=px >= limit * if part.high { 0.82 } else { 1. };
                    let loaded=gpu.loaded.is_some()&&!self.pres_sim.is_fitting(part.slot);
                    if !advancing {
                        part.step=model.step(px/compact,if part.high {part.step} else {u8::MAX});
                        part.high=loaded&&wanted;
                    }
                }
                let section_mask = if driven { state.section_mask } else { part.section_mask };
                // Classify rigid driven parts dynamically while they move, fade or
                // switch LOD so they do not thrash cached static village depth.
                // One whose pieces lie still keeps its place in the static depth.
                let part_rigged = !model.rig.is_empty() && broken.is_none();
                let part_dynamic = if part_rigged {
                    true
                } else if root.controller.is_some() && any_sun {
                    use std::hash::Hasher;
                    let (non_lod_stamp, stamp) = if part.stamped && (part.high,part.step) == last_high {
                        (part.last_non_lod_stamp, part.last_shadow_stamp)
                    } else {
                        let mut h = samples::Fold::default();
                        h.write(bytemuck::bytes_of(&world));
                        h.write_u32(state.opacity.to_bits());
                        h.write_u32(section_mask);
                        h.write_u64(broken.map_or(0, |p| p.version));
                        let non_lod_stamp = h.finish().max(1);
                        h.write_u8(if part.high {1+part.step} else {0});
                        (non_lod_stamp, h.finish().max(1))
                    };
                    part.stamped = true;
                    // A mover out of view still casts and still moves.
                    if cut {
                        part.last_shadow_stamp = stamp;
                        part.last_non_lod_stamp = non_lod_stamp;
                        part.dynamic_ttl = 0;
                        part.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
                    } else if part.last_shadow_stamp != 0 && part.last_shadow_stamp != stamp {
                        let mut reason = crate::shadow_attribution::CasterReasons::EMPTY;
                        if part.last_non_lod_stamp != 0 && part.last_non_lod_stamp != non_lod_stamp {
                            reason.insert(crate::shadow_attribution::CasterReasons::MOVED);
                        }
                        if (part.high,part.step) != last_high {
                            reason.insert(crate::shadow_attribution::CasterReasons::LOD_CHANGED);
                        }
                        if reason.is_empty() {
                            reason.insert(crate::shadow_attribution::CasterReasons::UNKNOWN);
                        }
                        part.last_shadow_stamp = stamp;
                        part.last_non_lod_stamp = non_lod_stamp;
                        part.dynamic_ttl = 16;
                        part.dynamic_reason = reason;
                    } else {
                        part.last_shadow_stamp = stamp;
                        part.last_non_lod_stamp = non_lod_stamp;
                        part.dynamic_ttl = part.dynamic_ttl.saturating_sub(1);
                        if part.dynamic_ttl == 0 {
                            part.dynamic_reason = crate::shadow_attribution::CasterReasons::EMPTY;
                        }
                    }
                    part.dynamic_ttl > 0
                } else {
                    false
                };
                // Hair with both forms shows strands once it is wide enough
                // on screen and cards below that. The limit to leave is
                // lower than the one to enter, and the change takes a few
                // frames: strands thin out over cards that are still there.
                if model.strand_pixels > 0. && !advancing {
                    let mut wide = 0f32;
                    for (i, piece) in model.pieces.iter().enumerate() {
                        if piece.tress == Some(Tress::Strands) {
                            let b = current[i].1;
                            wide = wide.max(2. * b.radius() * view.px / (b.center().distance(view.eye) - 0.3 * b.radius()).max(0.05));
                        }
                    }
                    let limit = model.strand_pixels * if part.tress > 0. { 0.82 } else { 1. };
                    let wanted = self.strands && part.high && wide >= limit;
                    part.tress = strand_fade(part.tress, wanted, reset);
                    self.stats.strand_px = self.stats.strand_px.max(wide);
                } else {
                    part.tress = 0.;
                }
                let tint = Vec3::from_slice(&part.finish.color[..3]) * Vec3::from_array(state.tint);
                let has_traced = part.traced_slot.is_some() || (!part.broken_traced.is_empty() && broken.is_some());
                let part_traced_active = has_traced
                    && state.opacity >= 0.9999
                    && world.is_finite()
                    && world.determinant().abs() >= 1e-12
                    && (0..part.traced.len().min(32)).all(|i| !part.traced[i] || (section_mask & (1u32 << i)) != 0);
                part.told = part.told.filter(|t| rests && t.1 == part_traced_active);
                if let Some(slot) = part.traced_slot
                    && (root.controller.is_some() || root.breaks)
                    && part.told.get_or_insert((self.traced_sent, part_traced_active)).0 >= self.traced_sent
                {
                    self.traced_updates.push(crate::traced::DynamicUpdate {
                        slot,
                        world,
                        tint: traced::instance_tint(part, Vec3::from_array(state.tint)),
                        emission: part.emission * state.emission,
                        active: part_traced_active,
                    });
                }
                if let Some(pieces) = broken
                    && !part.broken_traced.is_empty()
                {
                    let unchanged = rests
                        && part.broken_told.is_some_and(|(sent, ver, act)| {
                            sent < self.traced_sent && ver == pieces.version && act == part_traced_active
                        });
                    if !unchanged {
                        part.broken_told = Some((self.traced_sent, pieces.version, part_traced_active));
                        let itint = traced::instance_tint(part, Vec3::from_array(state.tint));
                        let em = part.emission * state.emission;
                        for &(joint, slot) in &part.broken_traced {
                            let jm = pieces.joints.get(joint).copied().unwrap_or(Mat4::ZERO);
                            let pw = world * jm;
                            let active = part_traced_active
                                && jm != Mat4::ZERO
                                && pw.is_finite()
                                && pw.determinant().abs() >= 1e-12;
                            self.traced_updates.push(crate::traced::DynamicUpdate {
                                slot,
                                world: if active { pw } else { Mat4::IDENTITY },
                                tint: itint,
                                emission: em,
                                active,
                            });
                        }
                    }
                }
                // First work out the pieces that are not known from the last frame.
                fresh.clear();
                if let Some(k) = &mut kept {
                    k.fit(base, if part.high { gpu.loaded.map(|page| (page, part.step)) } else { None }, part_traced_active);
                }
                let in_view = |b: Bounds| visible && !part.shadow_only && active_sight.is_some_and(|s| s.visible_box(b.lo, b.hi, 0.04));
                let in_shadow = |b: Bounds, reach: Bounds| {
                    let (center, radius) = (b.center(), b.radius());
                    let near = shadow
                        && match lamps {
                            Some(lamps) => lamps.touching(center, radius).next().is_some(),
                            None => sight.distance(center) <= 140. + radius || self.pair > 0. && center.distance(self.focus) <= self.pair + radius,
                        };
                    let mut hits = [false; crate::cascades::CASCADES];
                    if let Some(frustums) = sun_frustums
                        && any_sun
                    {
                        for (k, frustum) in frustums.iter().enumerate() {
                            hits[k] = part_cascades[k] && frustum.intersects_aabb(reach.lo, reach.hi, pad);
                        }
                    }
                    (near, hits)
                };
                for (i, piece) in model.pieces.iter().enumerate() {
                    let program = part.piece_materials.get(i).and_then(Option::as_ref).filter(|m| m.programmable).map(|m| m.id.as_deref());
                    if kept.as_mut().is_some_and(|k| k.rows[i].holds(custom.as_deref(), program.flatten())) {
                        continue;
                    }
                    let (matrix, b, offset, reach, solid) = match &kept {
                        Some(k) => (world, k.rows[i].bounds, None, k.rows[i].reach, k.rows[i].solid),
                        None => current[i],
                    };
                    let old = if reset { matrix } else { part.previous[i] };
                    part.previous[i] = matrix;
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
                    let mut response = if part.imported {
                        // Read together with the range that is drawn below.
                        if part.high { piece.material_at(part.step.into()) } else { piece.coarse_material() }.clone()
                    } else {
                        part.finish.clone()
                    };
                    if let Some(layer) = part.override_layer {
                        response.texture = Some(layer);
                        response.average = part.finish.average;
                        response.roughness = 1.;
                        response.metallic = 1.;
                        response.cutoff = part.finish.cutoff;
                    }
                    let mut mat_color = Vec3::ONE;
                    let mut mat_opacity = 1.0_f32;
                    let mut mat_emission: Option<f32> = None;
                    let mut mat_repeat: Option<f32> = None;
                    let mut mat_shading: Option<world::shading::Shading> = None;
                    let mut custom_mat = [0u32; 4];
                    let mut custom_masked = false;
                    let piece_mat = part.piece_materials.get(i).and_then(Option::as_ref);
                    if let Some(pm) = piece_mat {
                        if let Some((slot, avg, surf_cutoff)) = pm.surface_layer {
                            response.texture = Some(slot);
                            response.average = avg;
                            response.roughness = 1.;
                            response.metallic = 1.;
                            if surf_cutoff > 0. {
                                response.cutoff = surf_cutoff;
                            }
                        } else if pm.from_slot_map && part.override_layer.is_some() {
                            response.texture = None;
                            response.cutoff = 0.;
                        }
                        if let Some(c) = pm.color {
                            if part.imported {
                                response.color[0] = c[0];
                                response.color[1] = c[1];
                                response.color[2] = c[2];
                            } else {
                                mat_color = Vec3::from_array(c);
                            }
                        }
                        if let Some(r) = pm.roughness
                            && (part.imported || !part.explicit_roughness)
                        {
                            response.roughness = r.clamp(0., 1.);
                        }
                        if let Some(m) = pm.metallic
                            && (part.imported || !part.explicit_metallic)
                        {
                            response.metallic = m.clamp(0., 1.);
                        }
                        if let Some(w) = pm.wetness
                            && part.wetness.is_none()
                        {
                            response.wetness = w.clamp(0., 1.);
                        }
                        if let Some(o) = pm.opacity {
                            mat_opacity = o.clamp(0., 1.);
                        }
                        if let Some(em) = pm.emission
                            && !part.explicit_emission
                        {
                            mat_emission = Some(em);
                        }
                        if let Some(rep) = pm.repeat
                            && !part.explicit_repeat
                        {
                            mat_repeat = Some(rep);
                        }
                        mat_shading = pm.shading;
                        if let Some(blend) = pm.blend {
                            match blend {
                                world::materials::BlendMode::Opaque => {
                                    response.blend = false;
                                }
                                world::materials::BlendMode::Masked => {
                                    response.blend = false;
                                    response.cutoff = pm.cutoff.max(0.001);
                                    custom_masked = true;
                                }
                                world::materials::BlendMode::Translucent => {
                                    response.blend = true;
                                    response.cutoff = 0.;
                                }
                            }
                        }
                    }
                    if let Some(wetness) = part.wetness {
                        response.wetness = wetness;
                    }
                    let piece_override = resolve_material_override(
                        &state.materials,
                        i,
                        piece.material_name.as_deref(),
                    );
                    let mut custom_param_hash = 0u64;
                    if let Some(pm) = piece_mat
                        && pm.programmable
                    {
                        let ov_params = piece_override.as_ref().map(|o| &o.params);
                        if let Some(cm) = custom.as_deref_mut()
                            && let Some(mat_id) = pm.id.as_deref()
                            && let Some(slot) = cm.resolve_slot(mat_id, ov_params, |surf_id| {
                                self.surface_slots
                                    .get(surf_id)
                                    .copied()
                                    .unwrap_or(crate::materials::custom::UNBOUND_SURFACE_SLOT)
                            })
                        {
                            custom_mat = slot;
                            custom_param_hash = cm.slot_hash(slot[0], slot[1]);
                        } else if pm.fallback_master_id != 0 {
                            custom_mat = [
                                pm.fallback_master_id,
                                crate::materials::custom::FALLBACK_ZERO_SLOT,
                                pm.flags,
                                pm.max_displacement.to_bits(),
                            ];
                        }
                    }
                    let has_wpo = custom_mat[0] != 0 && (custom_mat[2] & 16) != 0;
                    let custom_masked_prog = custom_mat[0] != 0 && (custom_mat[2] & 2) != 0;
                    let eff_roughness = piece_override
                        .as_ref()
                        .and_then(|o| o.roughness)
                        .or(state.roughness);
                    let eff_metallic = piece_override
                        .as_ref()
                        .and_then(|o| o.metallic)
                        .or(state.metallic);
                    let eff_wetness = piece_override
                        .as_ref()
                        .and_then(|o| o.wetness)
                        .or(state.wetness);
                    let eff_wetness_direct = piece_override
                        .as_ref()
                        .and_then(|o| o.wetness_direct)
                        .or(state.wetness_direct)
                        .or_else(|| {
                            piece_override
                                .as_ref()
                                .and_then(|o| o.wetness)
                                .map(|_| true)
                        });
                    let (eff_layer_blend, eff_layer_blend_offset) =
                        if let Some(w) = piece_override.as_ref().and_then(|o| o.layer_blend) {
                            (Some(w), None)
                        } else if let Some(off) =
                            piece_override.as_ref().and_then(|o| o.layer_blend_offset)
                        {
                            (None, Some(off))
                        } else {
                            (state.layer_blend, state.layer_blend_offset)
                        };
                    let eff_rtt_slot = piece_override
                        .as_ref()
                        .and_then(|o| o.render_target.as_deref())
                        .and_then(|id| self.rtt_slots.get(id).copied())
                        .or(part.rtt_slot);
                    if let Some(r) = eff_roughness {
                        response.roughness = r.clamp(0., 1.);
                    }
                    if let Some(m) = eff_metallic {
                        response.metallic = m.clamp(0., 1.);
                    }
                    if let Some(w) = eff_wetness {
                        response.wetness = w.clamp(0., 1.);
                    }
                    let mat_flags = pack_material_flags(
                        eff_roughness,
                        eff_metallic,
                        eff_wetness_direct,
                        eff_layer_blend,
                        eff_layer_blend_offset,
                    );
                    let mut shading = part.finish.shading.or(mat_shading).or(response.shading).unwrap_or_default();
                    if let Some(ov) = &piece_override {
                        if ov.coat_weight.is_some() || ov.coat_roughness.is_some() {
                            if let Some(coat) = &mut shading.coat {
                                if let Some(w) = ov.coat_weight {
                                    coat.weight = w.clamp(0., 1.);
                                }
                                if let Some(r) = ov.coat_roughness {
                                    coat.roughness = r.clamp(0., 1.);
                                }
                            } else if shading.family == world::shading::Family::Clearcoat {
                                if let Some(w) = ov.coat_weight {
                                    shading.weight = w.clamp(0., 1.);
                                }
                                if let Some(r) = ov.coat_roughness {
                                    shading.roughness = r.clamp(0., 1.);
                                }
                            } else if let Some(w) = ov.coat_weight.filter(|&w| w > 0.) {
                                shading.coat = Some(world::shading::CoatSlab {
                                    weight: w.clamp(0., 1.),
                                    roughness: ov.coat_roughness.unwrap_or(0.12).clamp(0., 1.),
                                    ..Default::default()
                                });
                            }
                        }
                        if ov.sheen_weight.is_some() || ov.sheen_roughness.is_some() {
                            if let Some(sheen) = &mut shading.sheen {
                                if let Some(w) = ov.sheen_weight {
                                    sheen.weight = w.clamp(0., 1.);
                                }
                                if let Some(r) = ov.sheen_roughness {
                                    sheen.roughness = r.clamp(0., 1.);
                                }
                            } else if let Some(w) = ov.sheen_weight.filter(|&w| w > 0.) {
                                shading.sheen = Some(world::shading::SheenSlab {
                                    weight: w.clamp(0., 1.),
                                    roughness: ov.sheen_roughness.unwrap_or(0.5).clamp(0., 1.),
                                    ..Default::default()
                                });
                            }
                        }
                    }
                    // Traced light crosses glass and takes its colour, so a
                    // traced picture keeps the shadow that a map cannot hold.
                    #[cfg(any(test, feature = "path-tracer"))]
                    let traced_casts = casts && (shading.casts_shadow != Some(false) || shading.transmission() > 0.);
                    let shadowless = shading.casts_shadow == Some(false);
                    let transmission=shading.transmission();
                    let piece_tint = piece_override
                        .as_ref()
                        .and_then(|o| o.tint)
                        .map_or(Vec3::ONE, Vec3::from_array);
                    let color = (if part.imported {
                        tint * Vec3::from_slice(&response.color[..3])
                    } else {
                        tint * mat_color
                    }) * piece_tint;
                    // MASK multiplies material, vertex and texture alpha before
                    // thresholding. Keep the separate actor fade continuous.
                    let mask = part.imported && response.cutoff > 0. && !response.blend;
                    let cutoff = if custom_masked {
                        response.cutoff
                    } else if mask {
                        response.cutoff / response.color[3].max(1e-8)
                    } else {
                        response.cutoff
                    };
                    let override_opacity = piece_override
                        .as_ref()
                        .and_then(|o| o.opacity)
                        .unwrap_or(1.);
                    let opacity = state.opacity
                        * part.finish.color[3]
                        * mat_opacity
                        * if part.imported && !mask {
                            response.color[3]
                        } else {
                            1.
                        }
                        * override_opacity;
                    // A program that moves vertices goes on doing so, and slabs
                    // take rows of a table that is filled in every frame.
                    let own = has_wpo || shading.has_slab();
                    let mut row = kept.as_mut().map(|k| &mut k.rows[i]).filter(|_| !own);
                    if let Some(row) = &mut row {
                        row.program = program.map(|id| custom.as_deref().map_or((0, None), |c| (c.epoch(), id.and_then(|id| c.stamp(id)))));
                    }
                    if opacity <= 0. || cutoff > 1. {
                        if let Some(row) = row {
                            (row.ready, row.leaves, row.made) = (true, None, None);
                        }
                        continue;
                    }
                    // A strand has no test of its own. The slot tells the
                    // shader what it is and how far it has faded in.
                    let strand = piece.tress == Some(Tress::Strands);
                    let cutoff = if strand { -part.tress.clamp(1. / 64., 1.) } else { cutoff };
                    let eff_part_emission = mat_emission.unwrap_or(part.emission);
                    let override_emission = piece_override
                        .as_ref()
                        .and_then(|o| o.emission)
                        .unwrap_or(1.);
                    let glow = if let Some(ec) = piece_override.as_ref().and_then(|o| o.emission_color) {
                        Vec3::from_array(ec) * override_emission * state.emission
                    } else if eff_rtt_slot.is_some() {
                        tint * piece_tint
                            * (if eff_part_emission > 0. { eff_part_emission } else { 1. })
                            * state.emission
                            * override_emission
                    } else {
                        (tint * piece_tint * Vec3::from_array(response.glow) + color * eff_part_emission)
                            * state.emission
                            * override_emission
                    };
                    let uv_scale = piece_override
                        .as_ref()
                        .and_then(|o| o.uv_scale)
                        .unwrap_or([1., 1.]);
                    let uv_offset = piece_override
                        .as_ref()
                        .and_then(|o| o.uv_offset)
                        .unwrap_or([0., 0.]);
                    let uv_xform = vec4(uv_scale[0], uv_scale[1], uv_offset[0], uv_offset[1]);
                    let coverage = if cutoff > 0. || response.blend {
                        response.texture.and_then(|i| self.coverage.get(i as usize)).copied().unwrap_or(1.)
                    } else { 1. };
                    let average = (color * gpu.volume[i].paint * Vec3::from_array(response.average)).to_array();
                    let coverage = coverage * shading.blocked(average);
                    // The one comparison of the compact profile would show the
                    // dots of a part shadow, so glass casts a full one or none.
                    let shade = if shadowless { 0. } else { shading.shade(average) };
                    let shade = if view.compact { shade.round() } else { shade };
                    let casts = casts && shade > 0.;
                    let mut leaves = None;
                    let stands = part.gi && !beyond && coverage > 0. && opacity > 0.45 && solid.radius() > 0.015;
                    let mut held = stands && moved.is_some() && piece.skin.is_some();
                    if stands && !held {
                        let emitted = if eff_rtt_slot.is_some() {
                            color * part.emission * state.emission * override_emission
                        } else {
                            glow * Vec3::from_array(response.emissive_average.unwrap_or([1.; 3]))
                        };
                        let power = emitted.max_element();
                        let volume = &gpu.volume[i];
                        let albedo = if power > 0.02 {
                            emitted / power
                        } else {
                            color
                                * volume.paint
                                * Vec3::from_array(response.average)
                                * (1. - response.metallic * 0.25)
                        };
                        let sheer = piece_mat.is_some_and(PieceMaterial::sheer) && power <= 0.02;
                        let proxies = if piece.skin.is_some() {
                            volume.occluders.len()
                        } else {
                            piece.boxes.len()
                        };
                        // Traced probe rays skip these boxes while the traced instance is active. See traced.rs.
                        let covered = part_traced_active && part.traced.get(i).copied().unwrap_or(false);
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
                        let rigid = opacity>=1. && coverage>=1. && !response.blend && piece.skin.is_none()
                            && offset.is_none() && piece.material.wind.is_none() && !piece_has_sim && !has_wpo;
                        let sheet = piece_has_sim
                            .then(|| self.pres_sim.piece_box(sim_key, sim_root(&self.pres_sim, sim_key, matrix, &part.pose)))
                            .flatten();
                        let flat = sheet.is_some() && opacity >= 1. && !response.blend;
                        let stand = rigid.then(|| planes::Stand::new(matrix));
                        // `local` has its own axes. A box that is `loose` around a
                        // sheet too small or too round for them is open inside.
                        let leaf = |b: Bounds, fill: f32, local: Option<(Bounds, &planes::Stand)>, loose: Option<f32>, ground: bool| {
                            let coverage = fill * coverage;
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
                        let full = self.proxies.len().saturating_add(proxies) > split_limit;
                        let split = if !divides || full && row.is_none() && !saves {
                            vec![]
                        } else if let Some(skin) = piece.skin {
                            let joints = &placed[part.pose.starts[skin]..];
                            let mut all = Vec::with_capacity(proxies);
                            all.extend(volume.occluders.iter().filter_map(|&(bone, bounds, fill)| {
                                leaf(bounds.displaced(offset).transform(joints[bone]?), fill, None, None, false)
                            }));
                            all
                        } else {
                            piece.boxes.iter().zip(piece.solids()).filter_map(|(&[lo, hi], solid)| {
                                let all=Bounds {lo:Vec3::from_array(lo),hi:Vec3::from_array(hi)};
                                let [a,b]=solid.bounds;
                                let own=solid.slant.filter(|_|rigid).map(|s|planes::Stand::leaning(matrix*s));
                                let stand=own.as_ref().or(stand.as_ref()).map(|s|(Bounds {lo:a,hi:b},s));
                                leaf(all.displaced(offset).transform(matrix),1.,stand,None,solid.ground)
                            }).collect()
                        };
                        let whole = if let Some(sheet) = sheet {
                            let axes = Mat4::from_mat3(sheet.turn);
                            let local = Bounds { lo: sheet.lo, hi: sheet.hi };
                            let world = local.transform(axes);
                            let d = (world.hi - world.lo).max(Vec3::splat(0.03));
                            let fill = sheet.area * sheet.turn.z_axis.abs().element_sum() / (d.x * d.y + d.y * d.z + d.z * d.x);
                            leaf(world, 1., Some((local, &planes::Stand::new(axes))), Some(fill.min(1.)), false)
                        } else {
                            leaf(solid, volume.coverage, stand.as_ref().map(|s| (volume.rest, s)), None, false)
                        };
                        if !sheer {
                            leaves = Some(rest::Leaves { whole, split, count: if divides { proxies } else { usize::MAX } });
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
                    let hits = {
                        let (near, cascades) = if casts { in_shadow(b, reach) } else { Default::default() };
                        rest::Hits { visible: show && in_view(reach), near, cascades }
                    };
                    if row.is_none() && !hits.any() && !gathers {
                        self.stats.culled += 1;
                        fresh.push(rest::Fresh { index: i, leaves, held, made: None });
                        continue;
                    }
                    let relief = response.texture.and_then(|t| self.relief.get(t as usize).copied().flatten());
                    let second = response.texture.and_then(|t| self.second_layer.get(t as usize).copied().flatten());
                    let joint_base = piece.skin.map(|k| part.pose.starts[k] + *joint_base.get_or_insert_with(|| {
                        gpu.samples.upload(clocks, &part.pose.joints, &part.previous_joints, reset || keeps, &mut self.joints, &mut self.stats)
                    }));
                    let joints = joint_base.map_or(0, |first| first as u32 + 1);
                    let repeat = mat_repeat.unwrap_or_else(|| {
                        part.finish.repeat * if part.imported { response.repeat } else { 1. }
                    });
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
                    self.stats.morph_parts += usize::from(has_morph);
                    let slab_words = shading.pack_slab();
                    let has_slab = shading.has_slab();
                    let desc_cap = if has_any_pres_sim {
                        self.descriptor_limit
                    } else {
                        self.morphs.capacity
                    };
                    if has_slab {
                        if has_morph {
                            if self.morphs.rows.len() < desc_cap {
                                let head = ((morph >> 8) - 1) as usize;
                                let slab_row = self.morphs.rows.len();
                                self.morphs.rows.push(slab_words);
                                self.morphs.rows[head][2] = 0x8000_0000 | (slab_row as u32 + 1);
                                self.stats.slab_rows += 1;
                            }
                        } else if self.morphs.rows.len() + 2 <= desc_cap {
                            let head = self.morphs.rows.len();
                            let slab_row = head + 1;
                            self.morphs.rows.push([0, 0, 0x8000_0000 | (slab_row as u32 + 1), 0]);
                            self.morphs.rows.push(slab_words);
                            morph = ((head as u32) + 1) << 8;
                            self.stats.slab_rows += 2;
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
                    let depth = if transmission > 0. {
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
                    let pane = (transmission > 0.
                        && !both_sides()
                        && !shading.has_slab()
                        && !part.viewmodel
                        && piece.skin.is_none()
                        && morph == 0
                        && !has_pres_sim
                        && custom_mat[0] == 0
                        && response.texture.is_none()
                        && response.emissive_map.is_none()
                        && eff_rtt_slot.is_none())
                    .then(|| gpu.volume[i].panes.as_ref()?.at(&matrix))
                    .flatten()
                    .filter(|p| clear_of(p, &matrix, sight));
                    let glass = pane.map_or(0.25 * depth, |p| 0.25 * p.depth + PANE);
                    // Without a texture nothing reads its coordinates. They
                    // say where on the pane a pixel is, and the repeat along
                    // which axis the pane is thin.
                    let (repeat, uv_xform) = pane.map_or((repeat, uv_xform), |p| (p.axis as f32, Vec4::from_array(p.frame())));
                    let wind_cfg = response.wind.filter(|_| {
                        matches!(
                            shading.family,
                            world::shading::Family::Standard | world::shading::Family::Foliage
                        )
                    });
                    let mut shading_bits = shading.packed() << 8;
                    if shading.family == world::shading::Family::Foliage {
                        // Foliage does not read roughness/IOR bits (18..32); reserve them for wind.
                        shading_bits &= 0x0003_ffff;
                    }
                    #[cfg(fault = "foliage_wind_skip_pack")]
                    let wind_bits = 0u32;
                    #[cfg(not(fault = "foliage_wind_skip_pack"))]
                    let wind_bits = wind_cfg.map_or(0, |w| w.pack());
                    let glow_map = eff_rtt_slot.map_or_else(
                        || response.emissive_map.unwrap_or(NO_LAYER),
                        |r| RTT_SLOT_BASE + r,
                    );
                    let (meta2, meta3, cm2) = pack_material_slots(
                        response.texture.unwrap_or(NO_LAYER),
                        glow_map,
                        shading_bits | wind_bits,
                        meta,
                        custom_mat[2],
                    );
                    custom_mat[2] = cm2 | if part.decals { 0 } else { NO_DECALS };
                    let object = Object {
                        current: rows(matrix),
                        previous: rows(matrix),
                        tint: color.extend(opacity),
                        glow: glow.extend(cutoff),
                        response: vec4(
                            response.roughness,
                            response.metallic,
                            repeat,
                            // Glass adds its depth in metres, for
                            // refraction: a quarter per metre keeps the
                            // blend flag readable on either side of one half.
                            // An opaque model below zero casts no shadow.
                            if (!part.casts || shadowless) && !response.blend && transmission <= 0. { -1. } else if response.blend { 1. } else { 0. } + glass,
                        ),
                        meta: [
                            pack_tag_wetness(root.tag, response.wetness),
                            pack_joints_material(joints, mat_flags),
                            meta2,
                            meta3,
                        ],
                        uv_xform,
                        custom_mat,
                    };
                    let (start, count) = if part.high {
                        let [idx, n] = model.range(part.step, i);
                        (gpu.loaded.unwrap() + idx, n)
                    } else {
                        (base + piece.first, piece.count)
                    };
                    let program = Program::of(shading.family as usize, relief.is_some());
                    let has_lightmap = response
                        .emissive_map
                        .is_some_and(|slot| self.lightmapped.get(slot as usize).copied().unwrap_or(false));
                    let has_second_layer = response
                        .texture
                        .and_then(|slot| self.second_layer.get(slot as usize).copied().flatten())
                        .is_some();
                    let deferred_eligible = custom_mat[0] != 0
                        && program == Program::Plain
                        && !has_non_deferred_slab(shading)
                        && !has_lightmap
                        && eff_rtt_slot.is_none()
                        && !has_second_layer
                        && !(shading.family == world::shading::Family::Glass && shading.weight > 0.0);
                    let shadow_master = if has_wpo || custom_masked_prog { custom_mat[0] } else { 0 };
                    let shadow_masked = custom_masked_prog
                        || (has_wpo && (cutoff != 0. || gpu.volume[i].has_low_alpha || response.blend || opacity < 0.9999));
                    let (place, stamp) = if row.is_some() || hits.near || hits.sun() {
                        // Track draw data that can affect depth, including
                        // alpha testing and LOD. A previous matrix never
                        // influences the current shadow.
                        use std::hash::Hasher;
                        let mut hash = samples::Fold::default();
                        match self.frame {
                            None => hash.write(bytemuck::bytes_of(&object.current)),
                            // Its place in the world, to 4 mm, which the frame does not change.
                            Some(origin) => {
                                for (row, from) in object.current.iter().zip(origin) {
                                    hash.write(bytemuck::bytes_of(&row.truncate()));
                                    hash.write_i64(((f64::from(row.w) + from) * 256.).round() as i64);
                                }
                            }
                        }
                        // Storage offsets can change when an unrelated object
                        // is hidden. Only hash the data the shadow shader reads.
                        hash.write_u32(object.meta[2]);
                        hash.write_u32((object.custom_mat[2] >> PRIMARY_SLOT_HI_SHIFT) & 0xf);
                        if has_pres_sim {
                            hash.write_u32(self.pres_sim.epoch());
                        }
                        if let Some(pieces) = broken {
                            hash.write_u64(pieces.version);
                        } else if let (Some(skin), Some(first)) = (piece.skin, joint_base) {
                            let a = part.pose.starts[skin];
                            let n = model.rig.skins[skin].joints.len();
                            hash.write_u64(self.stamps.skin(first, &part.pose.joints[a..a + n]));
                        }
                        if has_morph {
                            hash.write(bytemuck::cast_slice(part.pose.weights(piece.node)));
                        }
                        if has_slab {
                            hash.write(bytemuck::cast_slice(&slab_words));
                        }
                        for v in [opacity * shade, cutoff, repeat, object.response.w] {
                            hash.write_u32(v.to_bits());
                        }
                        if object.custom_mat[0] != 0 {
                            for w in object.custom_mat {
                                hash.write_u32(w);
                            }
                            if has_wpo {
                                hash.write_u32(seconds.to_bits());
                                hash.write_u32(self.wind_clock.to_bits());
                            }
                            if has_wpo || custom_masked_prog {
                                hash.write_u64(custom_param_hash);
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
                        && !has_wpo
                        && !response.blend
                        && opacity >= 0.9999
                        && transmission <= 0.
                        && eff_rtt_slot.is_none()
                        && part.baked_at.get(i).is_some_and(|m| m.abs_diff_eq(matrix, 1e-3));
                    let made = rest::Made {
                        object,
                        light: if baked { part.place } else { 0 },
                        start,
                        count,
                        program,
                        masked: cutoff != 0. || gpu.volume[i].has_low_alpha || custom_masked,
                        deferred: deferred_eligible,
                        clear: response.blend || opacity < 0.9999 || transmission > 0.,
                        foliage: cutoff != 0. || shading.family == world::shading::Family::Foliage,
                        strand,
                        slab: has_slab,
                        wind: wind_cfg.is_some(),
                        bulges: has_wpo,
                        custom_masked: custom_masked_prog,
                        shadow_masked,
                        shadow_master,
                        #[cfg(any(test, feature = "path-tracer"))]
                        traced: part.casts && traced_casts,
                        #[cfg(any(test, feature = "path-tracer"))]
                        blend: response.blend,
                        family: shading.family as usize,
                        weight: shading.weight,
                        roughness: shading.roughness,
                        shade,
                        glow_map,
                        texture: response.texture,
                        emissive: if eff_rtt_slot.is_some() {
                            None
                        } else {
                            response.emissive_map.filter(|_| glow.max_element() > 0.)
                        },
                        relief,
                        second,
                        place,
                        stamp,
                    };
                    if let Some(row) = &mut row {
                        (row.ready, row.leaves, row.made) = (true, leaves, Some(made));
                    } else {
                        let made = Some(rest::Sent { made, hits, matrix, old, bounds: b, reach, joints, morph, sim: has_pres_sim });
                        fresh.push(rest::Fresh { index: i, leaves, held, made });
                    }
                }
                // Then draw all of them, in the order of the model.
                let mut fresh = fresh.drain(..).peekable();
                for (i, piece) in model.pieces.iter().enumerate() {
                    // Most pieces are kept, so this looks before it takes.
                    let new = if fresh.peek().is_some_and(|f| f.index == i) { fresh.next() } else { None };
                    let row = kept.as_ref().map(|k| &k.rows[i]).filter(|r| r.ready);
                    let held = part.held.as_ref().filter(|_| new.as_ref().is_some_and(|n| n.held)).and_then(|h| h.rows[i].leaves.as_ref());
                    if let Some(leaves) = held {
                        let split = leaves.count.checked_add(self.proxies.len()).is_some_and(|n| n <= split_limit);
                        let of = if split { leaves.split.as_slice() } else { leaves.whole.as_slice() };
                        self.proxies.extend(of.iter().map(|&(proxy, _)| moved.map_or(proxy, |m| m.leaf(proxy))));
                    } else if let Some(leaves) = new.as_ref().map_or_else(|| row.and_then(|r| r.leaves.as_ref()), |n| n.leaves.as_ref()) {
                        let split = leaves.count.checked_add(self.proxies.len()).is_some_and(|n| n <= split_limit);
                        let first = self.proxies.len();
                        let of = if split { leaves.split.as_slice() } else { leaves.whole.as_slice() };
                        self.proxies.extend(of.iter().map(|&(proxy, _)| row.filter(|_| !split).map_or(proxy, |r| r.whole(proxy))));
                        self.planes.0.extend(of.iter().zip(first..).filter_map(|((_, planes), at)| planes.map(|p| (at, p))));
                    }
                    let sent = match (new, row) {
                        (Some(new), _) => new.made,
                        (None, Some(&rest::Row { made: Some(made), bounds, reach, .. })) => {
                            let (near, cascades) = if made.shade > 0. { in_shadow(bounds, reach) } else { Default::default() };
                            let hits = rest::Hits { visible: in_view(reach), near, cascades };
                            if !hits.any() && !gathers {
                                self.stats.culled += 1;
                                continue;
                            }
                            Some(rest::Sent { made, hits, matrix: world, old: world, bounds, reach, joints: 0, morph: 0, sim: false })
                        }
                        _ => None,
                    };
                    let Some(rest::Sent { made, hits, matrix, old, bounds: b, reach, joints, morph, sim: has_pres_sim }) = sent else { continue };
                    let rest::Made { mut object, start, count, program, shadow_master, shadow_masked, .. } = made;
                    let (has_wpo, custom_masked_prog) = (made.bulges, made.custom_masked);
                    let (piece_shadow, piece_cascades, piece_any_sun) = (hits.near, hits.cascades, hits.sun());
                    let bc = b.center();
                    self.has_wind |= made.wind;
                    let wind_moving = made.wind && self.wind != 0.;
                    let bent = made.wind && crate::bends::over(&self.bends, reach.lo, reach.hi).next().is_some();
                    if hits.visible {
                        let opacity = object.tint.w;
                        self.demand.include(b, 0., opacity, made.texture, made.emissive, made.clear);
                        // Relief and secondary layered maps are read where their colour map is.
                        self.demand.include(b, 0., opacity, made.relief, None, made.clear);
                        self.demand.include(b, 0., opacity, made.second, None, made.clear);
                        // A custom surface samples the layers its parameters name.
                        if object.custom_mat[0] != 0
                            && let Some(cm) = custom.as_deref()
                        {
                            for layer in cm.surfaces(object.custom_mat[0], object.custom_mat[1]) {
                                if made.texture != Some(layer) {
                                    self.demand.include(b, 0., opacity, Some(layer), None, made.clear);
                                }
                            }
                        }
                    }
                    let bends = piece.skin.is_some() && part_rigged;
                    let moving = matrix != old
                        || bends
                        || part_dynamic && broken.is_some()
                        || morph != 0
                        || has_pres_sim
                        || wind_moving
                        || has_wpo;
                    let glow = object.glow.truncate();
                    if part.glow[i].live(glow, object.uv_xform, made.glow_map, moving, cut) && glow.max_element() > 0. {
                        object.response.y += LIVE_GLOW;
                    }
                    object.previous = rows(old);
                    let lit = self.lit && made.light != 0;
                    if lit {
                        object.custom_mat[3] = made.light;
                    }
                    #[cfg(any(test, feature = "path-tracer"))]
                    if let Some(all) = &mut self.gathered
                        && !part.viewmodel
                    {
                        all.push(Gathered {
                            object,
                            matrix,
                            start,
                            count,
                            job: part.cluster_jobs.get(i).copied().flatten().filter(|_| !made.clear),
                            casts: made.traced,
                            blend: made.blend,
                            opacity: object.tint.w,
                            cutoff: object.glow.w,
                            family: made.family as u32,
                            weight: made.weight,
                            place: made.light,
                            moves: root.movable || selected.is_some() || piece.skin.is_some() || morph != 0,
                        });
                    }
                    let object_row = self.objects.len() as u32;
                    self.objects.push(object);
                    // Tinted glass covers a share of the texels of a shadow map.
                    let mut caster_row = object_row;
                    if made.shade < 1. && (piece_shadow || piece_any_sun) {
                        caster_row += 1;
                        self.objects.push(Object { tint: object.tint.truncate().extend(object.tint.w * made.shade), ..object });
                    }
                    if hits.visible {
                        let item = Pending {
                            start,
                            count,
                            distance: bc.distance_squared(view.eye),
                            object: object_row,
                            program,
                            masked: made.masked,
                            deferred: made.deferred && !lit,
                            custom_master: object.custom_mat[0],
                            reach: Vec4::ZERO,
                            boxed: 0,
                        };
                        self.stats.families[made.family] += 1;
                        if made.strand {
                            self.stats.strand_parts += 1;
                            self.stats.strand_triangles += count as usize / 3;
                        }
                        if !part.viewmodel && made.family == 3 {
                            // The nearest the piece can be to the eye bounds
                            // how far its light spreads on screen.
                            let nearest = b.center().distance(view.eye) - b.radius();
                            self.stats.flesh = self.stats.flesh.max(crate::skin::reach(made.weight, view.px, nearest.max(0.05)));
                        }
                        let mut used_cluster = false;
                        if part.viewmodel {
                            if made.clear {
                                self.viewmodel_transparent.pending.push(item);
                                self.stats.viewmodel_transparent += 1;
                                self.stats.transparent += 1;
                                self.stats.transparent_triangles += count as usize / 3;
                                self.stats.viewmodel_triangles += count as usize / 3;
                            } else {
                                self.stats.programs[program as usize] += 1;
                                self.stats.viewmodel_opaque += 1;
                                self.stats.opaque_triangles += count as usize / 3;
                                self.stats.viewmodel_triangles += count as usize / 3;
                                self.viewmodel_opaque.pending.push(item);
                            }
                        } else if made.clear {
                            self.transparent.pending.push(item);
                            self.stats.transparent += 1;
                            self.stats.transparent_triangles += count as usize / 3;
                            self.stats.refractive += usize::from(made.family == 2);
                            let scene = if object.custom_mat[0] != 0 { object.custom_mat[2] } else { 0 };
                            self.stats.bending += usize::from(scene & crate::materials::custom::BENDS_SCENE != 0);
                            self.stats.frosted += usize::from(made.family == 2 && made.roughness > 0.);
                        } else if !has_wpo && let Some(&Some(job))=part.cluster_jobs.get(i) {
                            used_cluster = true;
                            let master = object.custom_mat[0];
                            let vis_eligible = master == 0 && program == Program::Plain && !item.masked && morph == 0 && !has_pres_sim && !made.wind && !made.slab;
                            let style = if master == 0 {
                                self.stats.cut_programs[program as usize] += 1;
                                crate::refinement::Style { program: program as u32, ..Default::default() }
                            } else {
                                let range = CustomRange { master, program, masked: made.masked, deferred: made.deferred, start: 0, end: 0, cuts: true };
                                self.stats.custom_cuts += 1;
                                if !self.custom_cuts.iter().any(|r| r.style() == range.style()) {
                                    self.custom_cuts.push(range);
                                }
                                range.style()
                            };
                            // A skinned cluster poses its node bounds on the GPU from
                            // the same `model_joints` slice the vertex shader reads.
                            if let Some(skin)=piece.skin {
                                let a=part.pose.starts[skin];
                                let n=model.rig.skins[skin].joints.len();
                                self.jobs.submit_skinned(job,self.instances.len(),matrix,style,joints,vis_eligible,made.foliage,&part.pose.joints[a..a+n]);
                            } else {
                                self.jobs.submit_cluster(job,self.instances.len(),matrix,style,0,vis_eligible,made.foliage);
                            }
                            self.jobs.set_wind(job, made.wind);
                            self.instances.push(object);
                            self.stats.programs[program as usize] += 1;
                        } else {
                            self.stats.programs[program as usize] += 1;
                            self.stats.opaque_triangles += count as usize / 3;
                            self.opaque.pending.push(Pending { boxed: self.boxes.len() as u32, ..item });
                            self.boxes.push(crate::behind::Piece::new(reach.lo, reach.hi));
                        }
                        self.stats.submitted += 1;
                        self.stats.high += part.high as usize;
                        if !used_cluster {
                            self.stats.triangles += count as usize / 3;
                        }
                        self.stats.skinned += piece.skin.is_some() as usize;
                    } else {
                        self.stats.culled += 1;
                        // Its shadow is cut by the same posed bounds.
                        if let Some(&Some(job)) = part.cluster_jobs.get(i)
                            && piece.skin.is_some()
                        {
                            self.jobs.pose(job, joints);
                        }
                    }
                    let (mut piece_stamp, mut still_stamp) = (0u64, 0u64);
                    let compute_stamp = |from: u64, wind_moving: bool| {
                        use std::hash::Hasher;
                        let mut hash = samples::Fold::after(from);
                        if wind_moving {
                            hash.write_u32(self.wind.to_bits());
                            hash.write_u32(self.wind_clock.to_bits());
                        }
                        if bent {
                            for row in crate::bends::over(&self.bends, reach.lo, reach.hi) {
                                hash.write(bytemuck::bytes_of(row));
                            }
                        }
                        hash.finish()
                    };
                    // Shadow maps cut what the camera would cut.
                    let cut = part.cluster_jobs.get(i).copied().flatten().filter(|_| !has_wpo && !made.clear);
                    let lamp_cut = cut.is_some() && piece_shadow && self.shadow_keys.is_some() && sun_frustums.is_some();
                    let mut radius = reach.radius();
                    if piece_shadow {
                        if let Some(keys) = &mut self.shadow_keys {
                            // Lamps keep depth that only the wind has outdated.
                            still_stamp = compute_stamp(made.stamp, false);
                            if !wind_moving {
                                piece_stamp = still_stamp;
                            }
                            let gust = u64::from(self.wind.to_bits()) << 32 | u64::from(self.wind_clock.to_bits());
                            let turns = part_rigged || broken.is_some() || morph != 0 || has_pres_sim || has_wpo;
                            let can = turns || root.controller.is_some();
                            let caster = crate::shadows::Caster {
                                center: reach.center(),
                                radius,
                                stamp: still_stamp,
                                sway: if wind_moving { gust } else { 0 },
                                cut: lamp_cut,
                                step: if rests { 0. } else if turns { STRIDE } else { travelled(old, matrix, radius) },
                            };
                            // What sways has turns of its own. An exposure of a
                            // film may not depend on earlier ones.
                            // The pieces of a broken model are movers from the first moment on.
                            let moves = part.stirs[i].moves(still_stamp) || broken.is_some();
                            if can && !wind_moving && !self.filming && moves {
                                radius = -radius;
                                self.shadow_movers.push(caster);
                            } else {
                                keys.push(caster);
                            }
                        }
                        if !lamp_cut {
                            self.shadow.pending.push(Pending {
                                start,
                                count,
                                distance: bc.distance_squared(view.eye),
                                object: caster_row,
                                program: Program::Plain,
                                masked: shadow_masked,
                                deferred: false,
                                custom_master: shadow_master,
                                reach: reach.center().extend(radius),
                                boxed: 0,
                            });
                        }
                        if sun_frustums.is_none() {
                            self.stats.shadow += 1;
                            self.stats.shadow_triangles += count as usize / 3;
                        }
                    }
                    let mut sun_masks = [0u8; 2];
                    if sun_frustums.is_some() && piece_any_sun {
                        let piece_non_wind_dynamic = part_dynamic
                            || bends
                            || morph != 0
                            || has_pres_sim
                            || (bent && self.bends_moving)
                            || custom_masked_prog
                            || has_wpo;
                        // Differs between a cascade where plants sway and a calm one.
                        let attribution = |wind_moving: bool| {
                            let piece_dynamic = piece_non_wind_dynamic || wind_moving;
                            use crate::shadow_attribution::{
                                BoundsAabb, CasterBucket, CasterLod, CasterReasons,
                            };
                            let lod = if part.high {
                                CasterLod::Fine
                            } else if cut.is_some() {
                                CasterLod::Cut
                            } else if part.cluster_jobs.get(i).is_some_and(Option::is_some) {
                                CasterLod::Foundation
                            } else {
                                CasterLod::Coarse
                            };
                            let (bucket, reasons) = if piece_dynamic {
                                let mut r = CasterReasons::EMPTY;
                                if bends {
                                    r.insert(CasterReasons::SKINNED);
                                }
                                if has_pres_sim {
                                    r.insert(CasterReasons::PRESENTATION_SIM);
                                }
                                if !model.rig.is_empty() && piece.skin.is_none() {
                                    r.insert(CasterReasons::MOVED);
                                }
                                if !part_rigged && part_dynamic {
                                    r.insert(part.dynamic_reason);
                                }
                                if morph != 0 {
                                    r.insert(CasterReasons::MORPH);
                                }
                                if wind_moving {
                                    r.insert(CasterReasons::WIND);
                                }
                                if bent && self.bends_moving {
                                    r.insert(CasterReasons::FOLIAGE_BEND);
                                }
                                if custom_masked_prog || has_wpo {
                                    r.insert(CasterReasons::CUSTOM_MATERIAL);
                                }
                                if r.is_empty() {
                                    r.insert(CasterReasons::UNKNOWN);
                                }
                                (CasterBucket::Dynamic, r)
                            } else {
                                (CasterBucket::Static, CasterReasons::STATIC_FULL_REDRAW)
                            };
                            (
                                lod,
                                bucket,
                                reasons,
                                ((root_index as u64) << 32) | (part_index as u64),
                                BoundsAabb::from_min_max(reach.lo.to_array(), reach.hi.to_array()),
                            )
                        };
                        // Mix entity tag and piece index so identical instances cannot cancel.
                        let id_mix = ((u64::from(root.tag) << 32) | (i as u64)).wrapping_mul(0x9e3779b97f4a7c15);
                        let mut sun_stamps = [0u64; 2];
                        let mut static_mask = 0u8;
                        let mut dynamic_mask = 0u8;
                        let piece_dist = bc.distance_squared(view.eye);
                        for (k, &hit) in piece_cascades.iter().enumerate() {
                            if !hit {
                                continue;
                            }
                            let calm = wind_moving && sun_frustums.is_some_and(|f| f[k].calm);
                            let wind_moving = wind_moving && !calm;
                            let piece_dynamic = piece_non_wind_dynamic || wind_moving;
                            if sun_stamps[calm as usize] == 0 {
                                let stamp = if calm {
                                    if still_stamp == 0 {
                                        still_stamp = compute_stamp(made.stamp, false);
                                    }
                                    still_stamp
                                } else {
                                    if piece_stamp == 0 {
                                        piece_stamp = compute_stamp(made.stamp, wind_moving);
                                    }
                                    piece_stamp
                                };
                                // The kept depth of a cut follows the camera's detail.
                                let turn = if cut.is_some() { self.cut_detail.turn.wrapping_mul(0xd6e8_feb8_6659_fd93) } else { 0 };
                                sun_stamps[calm as usize] = (stamp ^ id_mix ^ turn).max(1);
                            }
                            let sun_stamp = sun_stamps[calm as usize];
                            let item = Pending {
                                start,
                                count,
                                distance: piece_dist,
                                object: caster_row,
                                program: Program::Plain,
                                masked: shadow_masked,
                                deferred: false,
                                custom_master: shadow_master,
                                reach: Vec4::ZERO,
                                boxed: 0,
                            };
                            if piece_dynamic {
                                if cut.is_none() {
                                    self.sun_dynamic[k].pending.push(item);
                                }
                                self.sun_dynamic_hash[k] = self.sun_dynamic_hash[k].wrapping_mul(0x100000001b3) ^ sun_stamp;
                                self.sun_dynamic_count[k] += 1;
                                if wind_moving {
                                    self.sun_wind_hash[k] = self.sun_wind_hash[k].wrapping_mul(0x100000001b3) ^ sun_stamp;
                                }
                                if piece_non_wind_dynamic {
                                    self.sun_non_wind_dynamic_hash[k] = self.sun_non_wind_dynamic_hash[k].wrapping_mul(0x100000001b3) ^ sun_stamp;
                                }
                                if self.collect_shadow_attribution {
                                    let (lod, bucket, reasons, instance_key, bounds) = attribution(wind_moving);
                                    self.sun_dynamic_attr[k].push(crate::shadow_attribution::RawCasterSubmission {
                                        cascade: k,
                                        source: crate::shadow_attribution::CasterSource::Visual,
                                        asset: model.source.clone(),
                                        lod,
                                        bucket,
                                        instance_key,
                                        draw_key: u64::from(start),
                                        triangles: count as usize / 3,
                                        bounds,
                                        reasons,
                                        entity: Some(root.id.clone()),
                                        tag: Some(root.tag),
                                    });
                                }
                                dynamic_mask |= 1u8 << k;
                            } else {
                                if cut.is_none() {
                                    self.sun_static[k].pending.push(item);
                                }
                                self.sun_static_hash[k] = self.sun_static_hash[k].wrapping_mul(0x100000001b3) ^ sun_stamp;
                                self.sun_static_places[k] = self.sun_static_places[k].wrapping_mul(0x100000001b3) ^ compute_stamp(made.place, false) ^ id_mix;
                                self.sun_static_count[k] += 1;
                                if self.collect_shadow_attribution {
                                    let (lod, bucket, reasons, instance_key, bounds) = attribution(wind_moving);
                                    self.sun_static_attr[k].push(crate::shadow_attribution::RawCasterSubmission {
                                        cascade: k,
                                        source: crate::shadow_attribution::CasterSource::Visual,
                                        asset: model.source.clone(),
                                        lod,
                                        bucket,
                                        instance_key,
                                        draw_key: u64::from(start),
                                        triangles: count as usize / 3,
                                        bounds,
                                        reasons,
                                        entity: Some(root.id.clone()),
                                        tag: Some(root.tag),
                                    });
                                }
                                static_mask |= 1u8 << k;
                            }
                        }
                        if static_mask != 0 || dynamic_mask != 0 {
                            self.sun_piece_masks.push((static_mask, dynamic_mask));
                        }
                        sun_masks = [static_mask, dynamic_mask];
                    }
                    if let Some(job) = cut.filter(|_| lamp_cut || sun_masks != [0; 2]) {
                        self.cut_casters.push(CutCaster {
                            master: shadow_master,
                            masked: shadow_masked,
                            job,
                            object: caster_row,
                            matrix,
                            wind: made.wind,
                            least: count,
                            masks: sun_masks,
                            lamps: lamp_cut,
                            reach: reach.center().extend(radius),
                        });
                    }
                }
                part.rest = kept;
                part.drawn = visible;
                if advancing {
                    (part.high,part.step,part.tress)=drawn;
                }
            }
            if self.stats.submitted != before {
                self.stats.visible += 1;
            }
            if audit {
                let mut mark = json!({"id":root.id,"tag":root.tag,"driven":driven,"controller":root.controller,
                "world":parent.to_cols_array(),"parts":root.parts.len(),"clips":clips,"targets":targets,"drawn":self.stats.submitted-before,
                "status":if self.stats.submitted>before{"submitted"}else{"culled"}});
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
        // The light picks from all of them: see `Chosen` in lighting.rs. Cut short
        // here, the list would differ with every step of the camera, and light
        // probes would start over for boxes that never moved.
        self.stats.omitted_proxies = self.proxies.len().saturating_sub(proxy_limit);
        self.opaque.compile(&self.objects, &mut self.instances, false);
        self.opaque.join_cuts(&mut self.custom_cuts);
        self.sorted_boxes.clear();
        self.sorted_boxes.extend(self.opaque.boxed.iter().flatten().map(|&i| self.boxes[i as usize]));
        self.transparent.compile(&self.objects, &mut self.instances, true);
        self.viewmodel_opaque.compile(&self.objects, &mut self.instances, false);
        self.viewmodel_transparent.compile(&self.objects, &mut self.instances, true);
        // Those of lamps wait until it is known which of them draw.
        if sun_frustums.is_none() {
            self.shadow.compile(&self.objects, &mut self.instances, false);
        }
    }
    /// After a step between two pictures, once cloth has met the limbs in their new pose.
    fn restore_shown(&mut self) {
        for (root, parts) in std::mem::take(&mut self.shown) {
            for (part, shown) in self.roots[root].parts.iter_mut().zip(parts) {
                shown.restore(part);
            }
        }
    }
    /// Compile only the per-cascade sun shadow batches that will actually draw
    /// this frame, leaving skipped or cached static batches out of `instances`.
    fn commit_shadow_batches(&mut self, actions: [crate::cascades::Action; crate::cascades::CASCADES], lamps: [&[crate::shadows::Draw]; 2]) {
        // `lamps` are the faces that draw what holds still, and those that
        // draw what moves over it.
        let wanted = |reach: Vec4| lamps[usize::from(reach.w.is_sign_negative())].iter().any(|l| l.volume.touches(reach.truncate(), reach.w.abs() + 0.01));
        self.sun_actions = actions;
        self.sun_drawn_parts = [0; crate::cascades::CASCADES];
        self.sun_drawn_draws = [0; crate::cascades::CASCADES];
        self.sun_committed_attr.clear();
        let mut static_drawn_mask = 0u8;
        let mut dynamic_drawn_mask = 0u8;
        let mut drawn_triangles = 0usize;
        for (k, action) in actions.into_iter().enumerate() {
            if action.draws_static() {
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
            self.shadow.pending.retain(|p| wanted(p.reach));
            self.shadow.compile(&self.objects, &mut self.instances, false);
        }
        // One row and one cut serve every shadow map that a caster is in.
        self.casts.clear();
        self.lamp_cuts.clear();
        self.cut_draws.iter_mut().flatten().for_each(Vec::clear);
        self.cut_casters.sort_by_key(|c| (c.master, c.masked));
        for c in &self.cut_casters {
            let drawn = [c.masks[0] & static_drawn_mask, c.masks[1] & dynamic_drawn_mask];
            let near = c.lamps && wanted(c.reach);
            let due = near || drawn != [0; 2];
            self.casts.push(crate::refinement::Cast { job: c.job, drawn: due, matrix: c.matrix, wind: c.wind });
            if !due {
                continue;
            }
            let instance = self.instances.len() as u32;
            self.instances.push(self.objects[c.object as usize]);
            let draw = CutDraw { master: c.master, masked: c.masked, job: c.job, instance, reach: c.reach };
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
                    source: wgpu::ShaderSource::Wgsl(include_str!("shaders/relocate.wgsl").into()),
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
    /// True when this scene was built with desktop-native (`game.budgets.target = "native"`) limits.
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
        let native = p.budgets().is_native();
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
                        part.traced_slot = None;
                    }
                }
            }
        }
        let cuts=Cuts::new(d,&manifest.visuals.hierarchy,&planner.jobs,&planner.cells.rows.reserved,false,budgets.cut_indices,native)?;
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
            r.sizes = pooled.iter().zip(&clustered).map(|(p, r)| (p.id, r.0 as usize * BLOCK + r.1 as usize * 4)).collect();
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
            let demand=self.need();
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
            let frame=self.cuts.as_ref().map_or(demand.seen,|c|c.frame);
            let residency=self.residency.as_mut().ok_or("cluster pool missing")?;
            let (pool_v,pool_i)=residency.pool();
            if !stream.deltas.is_empty()||!stream.keys.is_empty()||!stream.packed.is_empty()||
                stream.blocks()>pool_v as usize||words>pool_i as usize{
                return Err("invalid cluster page payload or capacity".into())
            }
            let Some(room)=residency.admit(id,stream.blocks()as u32,words as u32,frame,&demand)else{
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
        let added_sim_bytes = self.planner.pres_sim.on_detail_installed(
            slot,
            catalog,
            &stream,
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
        self.planner.forget();
        self.vertex_count += stream.vertices.len();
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
        q: &Queue,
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
        q: &Queue,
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
        frame.extract_with_custom(catalog, sight, seconds, reset, audit, limit, joints, custom, |id| {
            preview.lookup(state, id, alpha)
        });
        if frame.sun_frustums.is_none() && !frame.instances.is_empty() {
            q.write_buffer(&self.instances, 0, bytemuck::cast_slice(&frame.instances));
        }
        if !frame.joints.is_empty() {
            q.write_buffer(&self.joints, 0, bytemuck::cast_slice(&frame.joints));
        }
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
    pub(crate) fn apply_rtt_hide_tags(&mut self, q: &Queue, hide_tags: &[u32]) -> Vec<(usize, u32)> {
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
                    q.write_buffer(&self.instances, offset, bytemuck::bytes_of(&patched));
                    saved.push((idx, orig));
                }
            }
        }
        saved
    }
    /// Restores `Object.meta[0]` words patched by [`Self::apply_rtt_hide_tags`].
    pub(crate) fn restore_rtt_hide_tags(&mut self, q: &Queue, saved: Vec<(usize, u32)>) {
        if saved.is_empty() {
            return;
        }
        let stride = std::mem::size_of::<Object>() as u64;
        let meta_off = std::mem::offset_of!(Object, meta) as u64;
        for (idx, orig) in saved {
            if let Some(obj) = self.planner.instances.get_mut(idx) {
                obj.meta[0] = orig;
                let offset = idx as u64 * stride + meta_off;
                q.write_buffer(&self.instances, offset, bytemuck::bytes_of(&orig));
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
        let root = self.planner.roots.iter().find(|r| r.id == actor_id)?;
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
    pub fn commit_shadows(&mut self, q: &Queue, actions: [crate::cascades::Action; crate::cascades::CASCADES], lamps: [&[crate::shadows::Draw]; 2]) -> bool {
        self.planner.commit_shadow_batches(actions, lamps);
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
            q.write_buffer(&self.instances, 0, bytemuck::cast_slice(instances));
        }
        reallocated
    }
    /// Decide whether this frame looks for pieces behind others. Call it once
    /// a frame, after `commit_shadows`.
    pub(crate) fn find_behind(&mut self, q: &Queue, allowed: bool) {
        self.behind.prepare(&self.device, q, &self.planner.opaque.draws, &self.planner.sorted_boxes, allowed);
    }
    pub fn set_sun_cascades(&mut self, frustums: [crate::cascades::Frustum; crate::cascades::CASCADES], focus: Vec3, pair: f32, local_shadows: bool) {
        // The mapped lamps can all be in the cells of a streamed world.
        if local_shadows != self.planner.shadow_keys.is_some() {
            self.planner.shadow_keys = local_shadows.then(Vec::new);
        }
        self.planner.sun_frustums = Some(frustums);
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
            c.encode_casters(&self.device, e, uniform, &self.indices, time);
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
            let drawn = |d: &&CutDraw| near.is_none_or(|(v, moving)| d.reach.w.is_sign_negative() == moving && v.touches(d.reach.truncate(), d.reach.w.abs()));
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
    /// Bytes that missing hierarchy pages may take now, how many of them are
    /// free as it is, and the size of each such page. Other pages always have
    /// room.
    pub fn vacancy(&self)->([usize;2],Option<&BTreeMap<u32,usize>>){
        self.residency.as_ref().map_or(([usize::MAX;2],None),|r|([r.vacancy(&self.need()),r.free()],Some(&r.sizes)))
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
            .map(|entry| (entry.indices.clone(), entry.instances.clone(), entry.custom_master))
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
    pub fn planes(&self) -> &[(usize,BoxProxy)] { &self.planner.planes.0 }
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
        self.planner.transparent.draws.len() + self.planner.viewmodel_transparent.draws.len()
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
            "vertices":self.vertex_count,"indices":self.index_count,"proxies":p.proxies.len(),"orientedCandidates":p.planes.0.len(),"omittedProxies":s.omitted_proxies,
            "bytes":self.bytes,"audit":p.marks});
        report["presentationSim"]=self.presentation_sim_report();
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
            let mut waiting=BTreeMap::<u32,usize>::new();
            for (key,page) in cuts.demand(){
                if key>=0x80000000&&let Some(&slot)=self.page_models.get(&page){*waiting.entry(slot).or_default()+=1;}
            }
            report["refinement"]["waiting"]=waiting.iter()
                .map(|(&slot,pages)|json!({"slot":slot,"source":self.advice["models"].as_array().and_then(|m|m.iter().find(|m|m["slot"]==slot)).map(|m|m["source"].clone()),"pages":pages})).collect();
        }
        // Opaque pieces by forward program, and those that draw clusters.
        let names = ["plain", "deep", "living"];
        report["forwardPrograms"]=json!({"plain":s.programs[0],"deep":s.programs[1],"living":s.programs[2],
            "customClusters":s.custom_cuts,
            "clusters":names.iter().zip(s.cut_programs).filter(|(_,n)|*n>0).map(|(k,_)|*k).collect::<Vec<_>>()});
        report["poseSamples"]=json!(s.sampled);
        report["sharedPoses"]=json!(s.reused);
        report["heldPoses"]=json!(s.held);
        report["sharedPalettes"]=json!(s.shared_palettes);
        report["paletteJoints"]=json!(p.joints.len());
        report["paletteUpload"]=json!(std::mem::size_of_val(p.joints.as_slice()));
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
pub(crate) fn resolve_material_override(
    map: &BTreeMap<String, world::MaterialOverride>,
    piece_index: usize,
    material_name: Option<&str>,
) -> Option<world::MaterialOverride> {
    if map.is_empty() {
        return None;
    }
    let mut out: Option<world::MaterialOverride> = None;
    let mut apply = |slot: &world::MaterialOverride| match &mut out {
        Some(acc) => acc.merge(slot),
        None => out = Some(slot.clone()),
    };
    if let Some(wild) = map.get("*") {
        apply(wild);
    }
    let mut idx_buf = [0u8; 20];
    let idx_str = {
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
            program: if living { Program::Living } else { Program::Plain },
            masked: false,
            deferred: false,
            custom_master: 0,
            reach: Vec4::ZERO,
            boxed: 0,
        };
        let mut batch = Batch::default();
        // Two copies of one piece wear different materials: one plain, one skin.
        batch.pending.extend([piece(30, true), piece(10, false), piece(30, false), piece(30, false), piece(20, true), piece(20, true)]);
        let mut instances = vec![];
        batch.compile(&[Object::zeroed()], &mut instances, false);
        let starts: Vec<_> = batch.draws.iter().map(|d| (d.indices.start, d.instances.len())).collect();
        assert_eq!(starts, [(10, 1), (30, 2), (20, 2), (30, 1)]);
        assert_eq!(batch.starts, [0, 2, 2]);
        // With no skin or hair, every draw is plain.
        batch.pending.extend([piece(30, false), piece(10, false)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts[2], batch.of(Program::Plain).len()), (batch.draws.len(), 2));
        // The last plain piece and the first of skin can be the same piece.
        batch.pending.extend([piece(30, true), piece(30, false)]);
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts[2], batch.draws.len()), (1, 2));
        batch.compile(&[Object::zeroed()], &mut instances, false);
        assert_eq!((batch.starts, batch.draws.len()), ([0; 3], 0));
    }
    #[test]
    fn relief_and_eyes_draw_between_plain_pieces_and_skin_in_a_program_of_their_own() {
        let piece = |start, program| Pending { start, count: 3, distance: 0., object: 0, program, masked: false, deferred: false, custom_master: 0, reach: Vec4::ZERO, boxed: 0 };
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
        assert_eq!((batch.starts, batch.of(Program::Deep).len()), ([0, 1, 1], 0));
        // Families: skin and hair live, eyes are deep with or without relief.
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(|f| Program::of(f, false)), [
            Program::Plain, Program::Plain, Program::Plain, Program::Living,
            Program::Living, Program::Plain, Program::Plain, Program::Deep]);
        assert_eq!((Program::of(0, true), Program::of(3, true)), (Program::Deep, Program::Living));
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
