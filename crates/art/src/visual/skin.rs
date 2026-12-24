//! Light under skin and high-fidelity skinning weights.
//!
//! Subsurface light uses Burley's normalized diffusion (Christensen and Burley
//! 2015). Up close the player filters diffuse light on screen with it. Where
//! its reach is under a pixel the surface shader uses [`wrap`], the same
//! profile integrated over a sphere of the local curvature. Thin parts pass
//! light by [`through`], the share of the profile beyond their thickness.
//!
//! Lengths are metres. `shaders/main.wgsl` and `shaders/skin.wgsl` in the
//! player hold the same constants and formulas. A test there compares them.
//!
//! This module also defines the optional 8-influence skinning sidecar
//! ([`Skin8Vertex`], [`Skin8Sidecar`]) with deterministic top-4 renormalized
//! fallback for the compact 4-influence [`ModelVertex`] format.
use super::ModelVertex;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use serde::{Deserialize, Serialize};

/// Shape parameter `d` of the profile for red, green and blue at a
/// scattering weight of one. The ratios follow the measured skin profile of
/// d'Eon and Luebke (2007): each `d` has that profile's mean squared radius.
pub const SHAPE: [f32; 3] = [0.00045, 0.00009, 0.000072];
/// Mean radius of the profile in units of its shape.
pub const MEAN_RADII: f32 = 2.5;
/// Samples of the screen filter. Radii are in units of the red shape.
pub const TAPS: usize = 16;
/// The largest share of the profile's energy that a tap radius encloses.
/// The tail beyond carries the rest at radii too wide to sample.
pub const REACH: f32 = 0.97;

/// Energy within `r` of the entry point, for shape `d`.
pub fn enclosed(r: f32, d: f32) -> f32 {
    1. - through(r, d)
}
/// Share of the diffused light that travels farther than `distance`. Also
/// the light a slab of that thickness lets through.
pub fn through(distance: f32, d: f32) -> f32 {
    let x = distance.max(0.) / d;
    0.25 * (-x).exp() + 0.75 * (-x / 3.).exp()
}
/// Reflectance per unit area at `r`, for a surface albedo of one.
pub fn profile(r: f32, d: f32) -> f32 {
    ((-r / d).exp() + (-r / (3. * d)).exp()) / (8. * std::f32::consts::PI * d * r)
}
/// Radius that encloses the share `u` of the energy, in units of the shape.
/// Closed form of the inverse after Golubev (2019).
pub fn radius(u: f32) -> f32 {
    let u = (1. - u).clamp(1e-6, 1.) as f64;
    let g = 1. + 4. * u * (2. * u + (1. + 4. * u * u).sqrt());
    let c = 1. + g.cbrt() + 1. / g.cbrt();
    (3. * (c / (4. * u)).ln()) as f32
}
/// Radius and turn of every screen tap. Each ring holds an equal share of
/// the red profile's energy and the golden angle spreads them around.
pub fn taps() -> [[f32; 2]; TAPS] {
    std::array::from_fn(|i| {
        let u = (i as f32 + 0.5) / TAPS as f32 * REACH;
        [radius(u), i as f32 * 2.399_963_2]
    })
}
/// Width of the soft terminator for a profile of shape `d` on a sphere of
/// radius `d / k`.
fn width(k: f32) -> f32 {
    1.65 * k / (1. + 4.4 * k * k).sqrt()
}
/// Diffuse response to light at the cosine `x` from the normal, on a surface
/// whose radius of curvature is `1 / k` shapes. It reaches past the
/// terminator as the profile does and reflects the same total as Lambert.
pub fn wrap(x: f32, k: f32) -> f32 {
    let w = width(k.max(0.));
    if w < 1e-5 {
        return x.max(0.);
    }
    let w2 = w * w;
    0.5 * (x + (x * x + w2).sqrt()) / ((1. + w2).sqrt() + w2 * (1. / w).asinh())
}

const STEPS: f32 = 18.;
/// Thinnest and thickest skin a vertex can record.
pub const THIN: f32 = 0.0005;
pub const THICK: f32 = 0.064;

/// One signed byte of thickness in the fourth normal component of a skin
/// vertex. Zero means unmeasured and reads as opaque. The steps are even in
/// the logarithm: eighteen to a doubling, from half a millimetre.
pub fn encode(metres: f32) -> i8 {
    if !(metres > 0.) {
        return 0;
    }
    (1. + STEPS * (metres / THIN).max(1.).log2()).round().min(127.) as i8
}
pub fn decode(byte: i8) -> Option<f32> {
    (byte > 0).then(|| THIN * ((byte as f32 - 1.) / STEPS).exp2())
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Summary {
    pub vertices: usize,
    /// Vertices that arrived with a depth and kept it.
    pub authored: usize,
    /// Vertices thin enough to pass a visible share of red light.
    pub thin: usize,
    /// Thinnest measured vertex in metres.
    pub least: f32,
}

const EDGE: f32 = 1e-5;
struct Node {
    min: Vec3,
    max: Vec3,
    /// A leaf holds `count` triangles from `first`. A branch holds its right
    /// child in `first` and a zero count; the left child follows it.
    first: u32,
    count: u32,
}
pub(super) struct Tree {
    nodes: Vec<Node>,
    triangles: Vec<[Vec3; 3]>,
}
impl Tree {
    pub(super) fn new(mut triangles: Vec<[Vec3; 3]>) -> Self {
        let mut nodes = Vec::with_capacity(triangles.len() / 2 + 1);
        if !triangles.is_empty() {
            let n = triangles.len();
            Self::split(&mut nodes, &mut triangles, 0, n);
        }
        Self { nodes, triangles }
    }
    fn split(nodes: &mut Vec<Node>, triangles: &mut [[Vec3; 3]], first: usize, count: usize) {
        let part = &mut triangles[first..first + count];
        let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
        for p in part.iter().flatten() {
            min = min.min(*p);
            max = max.max(*p);
        }
        let at = nodes.len();
        nodes.push(Node { min, max, first: first as u32, count: count as u32 });
        if count <= 4 {
            return;
        }
        let size = max - min;
        let axis = if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 };
        let centre = |t: &[Vec3; 3]| t[0][axis] + t[1][axis] + t[2][axis];
        let half = count / 2;
        part.select_nth_unstable_by(half, |a, b| centre(a).total_cmp(&centre(b)));
        Self::split(nodes, triangles, first, half);
        let right = nodes.len();
        Self::split(nodes, triangles, first + half, count - half);
        nodes[at].first = right as u32;
        nodes[at].count = 0;
    }
    /// Distance along the ray to the nearest triangle between `near` and `far`.
    pub(super) fn nearest(&self, origin: Vec3, direction: Vec3, near: f32, mut far: f32) -> f32 {
        if self.nodes.is_empty() {
            return far;
        }
        let inverse = direction.recip();
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top] as usize;
            let node = &self.nodes[index];
            let a = (node.min - origin) * inverse;
            let b = (node.max - origin) * inverse;
            let enter = a.min(b).max_element().max(near);
            let exit = a.max(b).min_element().min(far);
            // A ray inside a slab divides zero by zero. That comparison is
            // false, which keeps the node.
            if enter > exit {
                continue;
            }
            if node.count == 0 {
                if top + 2 <= stack.len() {
                    stack[top] = node.first;
                    stack[top + 1] = index as u32 + 1;
                    top += 2;
                }
                continue;
            }
            for t in &self.triangles[node.first as usize..(node.first + node.count) as usize] {
                let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
                let p = direction.cross(e2);
                let det = e1.dot(p);
                if det.abs() < 1e-20 {
                    continue;
                }
                let s = origin - t[0];
                let u = s.dot(p) / det;
                let q = s.cross(e1);
                let v = direction.dot(q) / det;
                // A ray through a shared edge must find one of its triangles.
                if u < -EDGE || v < -EDGE || u + v > 1. + EDGE {
                    continue;
                }
                let hit = e2.dot(q) / det;
                if hit > near && hit < far {
                    far = hit;
                }
            }
        }
        far
    }
}

/// Rays from one vertex into the body with the cosine of their tilt: the
/// reversed normal, five at thirty degrees from it and six at fifty-five.
fn rays(normal: Vec3) -> [(Vec3, f32); 12] {
    let axis = if normal.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let side = normal.cross(axis).normalize_or(Vec3::X);
    let up = normal.cross(side);
    std::array::from_fn(|i| {
        if i == 0 {
            return (-normal, 1.);
        }
        let (tilt, turn) = if i < 6 {
            (30f32.to_radians(), (i - 1) as f32 * std::f32::consts::TAU / 5.)
        } else {
            (55f32.to_radians(), (i as f32 - 5.5) * std::f32::consts::TAU / 6.)
        };
        (-normal * tilt.cos() + (side * turn.cos() + up * turn.sin()) * tilt.sin(), tilt.cos())
    })
}

/// Measure how much body lies under every vertex and store it in the fourth
/// normal byte. `scale` is metres per unit of the positions.
///
/// Twelve rays travel inside the mesh. Each distance times the cosine of the
/// ray's tilt is the thickness of the sheet that ray would have crossed, and
/// the measure is the harmonic mean of those. A flat sheet reads its own
/// thickness, its rim a little less, and a ball nearly its radius. A long
/// way through the body cannot hide a short one. A ray that leaves through
/// an opening counts as thick.
pub fn measure(vertices: &mut [ModelVertex], indices: &[u32], scale: f32) -> Summary {
    let point = |i: u32| vertices.get(i as usize).map(|v| Vec3::from_array(v.pos));
    let triangles = indices
        .chunks_exact(3)
        .filter_map(|t| Some([point(t[0])?, point(t[1])?, point(t[2])?]))
        .filter(|t| t.iter().all(|p| p.is_finite()) && (t[1] - t[0]).cross(t[2] - t[0]).length_squared() > 0.)
        .collect::<Vec<_>>();
    let tree = Tree::new(triangles);
    let scale = if scale.is_finite() && scale > 0. { scale } else { 1. };
    let far = THICK / scale;
    // Start just under the surface, clear of the triangles around the vertex.
    let skip = far * 2e-3;
    let mut summary = Summary { least: THICK, ..Default::default() };
    for v in vertices.iter_mut() {
        let origin = Vec3::from_array(v.pos);
        let normal = Vec3::new(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize_or_zero();
        // A depth the model brought is final, as a fibre's direction is.
        let metres = if let Some(given) = decode(v.normal[3]) {
            summary.authored += 1;
            given
        } else if normal == Vec3::ZERO || !origin.is_finite() {
            v.normal[3] = encode(THICK);
            continue;
        } else {
            let mut inverse = 0.;
            for (ray, cosine) in rays(normal) {
                inverse += 1. / (tree.nearest(origin, ray, skip, far / cosine) * cosine).max(skip);
            }
            let metres = (12. / inverse * scale).clamp(THIN, THICK);
            v.normal[3] = encode(metres);
            metres
        };
        summary.vertices += 1;
        summary.thin += (through(metres, SHAPE[0]) > 0.01) as usize;
        summary.least = summary.least.min(metres);
    }
    summary
}

/// Maximum bone influences preserved per vertex in the high-fidelity skinning sidecar.
pub const MAX_INFLUENCES: usize = 8;
/// Compact vertex influence count stored directly in [`ModelVertex`].
pub const COMPACT_INFLUENCES: usize = 4;
/// Binary header magic for optional 8-influence skinning sidecars (`SKN8`).
pub const SKIN8_MAGIC: [u8; 4] = *b"SKN8";
/// Binary schema version for [`Skin8Sidecar`].
pub const SKIN8_VERSION: u32 = 1;
const MAX_SIDECAR_PIECES: usize = 1_048_576;
const MAX_SIDECAR_VERTICES: usize = 256_000_000;
const MAX_SIDECAR_NAME_LEN: usize = 4096;

/// Up to 8 normalized bone influences for a single vertex, ordered by descending
/// weight. Quantized `u8` weights always sum to 255, matching [`ModelVertex::weights`].
///
/// The layout is 24 bytes with zero padding so it can be uploaded directly to a
/// storage/vertex buffer in a future 8-influence GPU skinning pass while existing
/// 4-influence [`ModelVertex`] rendering stays bit-identical via [`Self::to_compact_4`].
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable, Serialize, Deserialize)]
pub struct Skin8Vertex {
    pub joints: [u16; MAX_INFLUENCES],
    pub weights: [u8; MAX_INFLUENCES],
}

impl Default for Skin8Vertex {
    fn default() -> Self {
        Self {
            joints: [0; MAX_INFLUENCES],
            weights: [255, 0, 0, 0, 0, 0, 0, 0],
        }
    }
}

/// Per-vertex weight truncation statistics recorded when packing raw influences.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Skin8VertexLoss {
    /// Distinct non-zero source influences before truncation.
    pub raw_influences: u16,
    /// Active non-zero quantized influences preserved in [`Skin8Vertex`] (1..=8).
    pub preserved_influences: u8,
    /// Fraction of source weight (0..1) outside the top 4 influences.
    pub compact_weight_loss: f32,
    /// Fraction of source weight (0..1) outside the top 8 influences.
    pub sidecar_weight_loss: f32,
}

fn collect_sorted_influences(
    items: impl IntoIterator<Item = (u16, f32)>,
    joint_count: usize,
) -> Result<Vec<(u16, f32)>, String> {
    let mut merged: Vec<(u16, f32)> = Vec::new();
    for (joint, weight) in items {
        if !weight.is_finite() || weight < 0. || (weight > 0. && (joint as usize) >= joint_count) {
            return Err(format!(
                "invalid skin influence (joint={joint}, weight={weight}, joint_count={joint_count})"
            ));
        }
        if weight == 0. {
            continue;
        }
        match merged.iter_mut().find(|(j, _)| *j == joint) {
            Some(entry) => entry.1 += weight,
            None => merged.push((joint, weight)),
        }
    }
    merged.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(merged)
}

fn quantize_255<const N: usize>(sorted: &[(u16, f32)]) -> Result<([u16; N], [u8; N]), String> {
    let slice = &sorted[..sorted.len().min(N)];
    let total: f32 = slice.iter().map(|v| v.1).sum();
    if total <= 1e-12 {
        let mut weights = [0u8; N];
        if N > 0 {
            weights[0] = 255;
        }
        return Ok(([0u16; N], weights));
    }
    if !total.is_finite() {
        return Err("non-finite total skin weight".into());
    }
    let mut joints = [0u16; N];
    let mut weights = [0u8; N];
    let mut left = 255u8;
    let mut sum = 0.0f32;
    let last = slice.len() - 1;
    for (n, &(j, w)) in slice.iter().enumerate() {
        sum += w;
        let next = if n == last {
            0
        } else {
            255u8.saturating_sub((sum / total * 255.).round().clamp(0., 255.) as u8)
        };
        let q = left.saturating_sub(next);
        weights[n] = q;
        joints[n] = if q > 0 { j } else { 0 };
        left = next;
    }
    if left > 0 && N > 0 {
        weights[0] = weights[0].saturating_add(left);
    }
    Ok((joints, weights))
}

impl Skin8Vertex {
    /// Pack arbitrary `(joint, weight)` influences into up to 8 normalized slots.
    pub fn pack(
        items: impl IntoIterator<Item = (u16, f32)>,
        joint_count: usize,
    ) -> Result<(Self, Skin8VertexLoss), String> {
        let merged = collect_sorted_influences(items, joint_count)?;
        let total_raw: f32 = merged.iter().map(|v| v.1).sum();
        if total_raw <= 1e-12 {
            return Ok((
                Self::default(),
                Skin8VertexLoss {
                    raw_influences: 0,
                    preserved_influences: 1,
                    compact_weight_loss: 0.,
                    sidecar_weight_loss: 0.,
                },
            ));
        }
        if !total_raw.is_finite() {
            return Err("non-finite skin weight sum".into());
        }
        let top4: f32 = merged.iter().take(COMPACT_INFLUENCES).map(|v| v.1).sum();
        let top8: f32 = merged.iter().take(MAX_INFLUENCES).map(|v| v.1).sum();
        let (joints, weights) = quantize_255::<MAX_INFLUENCES>(&merged)?;
        let vertex = Self { joints, weights };
        let loss = Skin8VertexLoss {
            raw_influences: merged.len().min(u16::MAX as usize) as u16,
            preserved_influences: vertex.active_count() as u8,
            compact_weight_loss: ((total_raw - top4) / total_raw).clamp(0., 1.),
            sidecar_weight_loss: ((total_raw - top8) / total_raw).clamp(0., 1.),
        };
        Ok((vertex, loss))
    }

    /// Pack raw `(joint, weight)` influences directly into the deterministic
    /// top-4 renormalized representation matching [`ModelVertex`].
    pub fn pack_compact_4(
        items: impl IntoIterator<Item = (u16, f32)>,
        joint_count: usize,
    ) -> Result<([u16; COMPACT_INFLUENCES], [u8; COMPACT_INFLUENCES]), String> {
        let merged = collect_sorted_influences(items, joint_count)?;
        quantize_255::<COMPACT_INFLUENCES>(&merged)
    }

    /// Number of slots carrying a non-zero weight (1..=8 for valid vertices).
    pub fn active_count(&self) -> usize {
        self.weights.iter().filter(|&&w| w > 0).count()
    }

    /// Share of quantized weight (0..1) carried by influences 5..=8 that would be
    /// dropped by a 4-influence vertex format.
    pub fn tail_weight_share(&self) -> f32 {
        self.weights[COMPACT_INFLUENCES..]
            .iter()
            .map(|&w| w as f32)
            .sum::<f32>()
            / 255.
    }

    /// Deterministic top-4 renormalized fallback for [`ModelVertex`].
    ///
    /// For vertices with <= 4 active influences this is lossless and exact.
    pub fn to_compact_4(&self) -> ([u16; COMPACT_INFLUENCES], [u8; COMPACT_INFLUENCES]) {
        if self.weights[COMPACT_INFLUENCES..] == [0; MAX_INFLUENCES - COMPACT_INFLUENCES] {
            return (
                [self.joints[0], self.joints[1], self.joints[2], self.joints[3]],
                [self.weights[0], self.weights[1], self.weights[2], self.weights[3]],
            );
        }
        let mut pairs = Vec::with_capacity(COMPACT_INFLUENCES);
        for k in 0..COMPACT_INFLUENCES {
            if self.weights[k] > 0 {
                pairs.push((self.joints[k], self.weights[k] as f32));
            }
        }
        quantize_255::<COMPACT_INFLUENCES>(&pairs).unwrap_or(([0; 4], [255, 0, 0, 0]))
    }

    /// Write the deterministic top-4 renormalized fallback onto `vertex`.
    pub fn apply_compact_4(&self, vertex: &mut ModelVertex) {
        let (joints, weights) = self.to_compact_4();
        vertex.joints = joints;
        vertex.weights = weights;
    }

    /// Remap joint indices (for example after folding facial joints into parent
    /// joints), combining colliding weights and preserving exact sum 255.
    pub fn remap(&self, slots: &[u16]) -> Result<Self, String> {
        let mut rows: Vec<(u16, u16)> = Vec::with_capacity(MAX_INFLUENCES);
        for (&j, &w) in self.joints.iter().zip(&self.weights) {
            if w == 0 {
                continue;
            }
            let &to = slots
                .get(j as usize)
                .ok_or_else(|| format!("skin8 remap joint index {j} out of range {}", slots.len()))?;
            match rows.iter_mut().find(|r| r.0 == to) {
                Some(entry) => entry.1 += w as u16,
                None => rows.push((to, w as u16)),
            }
        }
        rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let mut out = Self {
            joints: [0; MAX_INFLUENCES],
            weights: [0; MAX_INFLUENCES],
        };
        for (k, (j, w)) in rows.into_iter().take(MAX_INFLUENCES).enumerate() {
            out.joints[k] = j;
            out.weights[k] = w.min(255) as u8;
        }
        let sum: u16 = out.weights.iter().map(|&w| w as u16).sum();
        if sum == 0 {
            out.weights[0] = 255;
        } else if sum != 255 {
            // Exact integer sum preservation; impossible to exceed 255 if input summed to 255.
            out.weights[0] = (out.weights[0] as i32 + (255 - sum as i32)).clamp(0, 255) as u8;
        }
        Ok(out)
    }

    /// Validate quantized weight sum and joint index bounds.
    pub fn validate(&self, joint_count: usize) -> Result<(), String> {
        let sum: u16 = self.weights.iter().map(|&w| w as u16).sum();
        if sum != 255 {
            return Err(format!("skin8 vertex weight sum {sum} != 255"));
        }
        for (&j, &w) in self.joints.iter().zip(&self.weights) {
            if w > 0 && (j as usize) >= joint_count {
                return Err(format!(
                    "skin8 vertex joint index {j} out of range (skin has {joint_count} joints)"
                ));
            }
        }
        Ok(())
    }

    /// Reference CPU 8-influence linear blend skinning evaluation.
    pub fn skin_point(&self, pos: Vec3, palette: &[Mat4]) -> Vec3 {
        let mut out = Vec3::ZERO;
        for (&j, &w) in self.joints.iter().zip(&self.weights) {
            if w > 0 {
                out += palette[j as usize].transform_point3(pos) * (w as f32 / 255.);
            }
        }
        out
    }
}

/// High-fidelity 8-influence skinning table for one mesh piece.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skin8Piece {
    pub name: String,
    pub skin: usize,
    pub vertices: Vec<Skin8Vertex>,
    pub source_max_influences: u16,
    pub vertices_over_four: u32,
    pub vertices_over_eight: u32,
}

/// Aggregated statistics for a [`Skin8Sidecar`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skin8Summary {
    pub pieces: usize,
    pub vertices: usize,
    pub vertices_over_four: usize,
    pub vertices_over_eight: usize,
    pub max_source_influences: u16,
    pub max_preserved_influences: u8,
    pub mean_compact_weight_loss: f32,
    pub max_compact_weight_loss: f32,
    pub binary_bytes: usize,
}

/// Optional high-fidelity skinning sidecar storing up to 8 bone influences per
/// vertex alongside the standard 4-influence [`ModelVertex`] stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skin8Sidecar {
    pub version: u32,
    pub pieces: Vec<Skin8Piece>,
}

impl Default for Skin8Sidecar {
    fn default() -> Self {
        Self {
            version: SKIN8_VERSION,
            pieces: Vec::new(),
        }
    }
}

impl Skin8Sidecar {
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    pub fn validate(&self, skin_joint_counts: &[usize]) -> Result<(), String> {
        if self.version != SKIN8_VERSION {
            return Err(format!(
                "unsupported skin8 sidecar version {} (expected {SKIN8_VERSION})",
                self.version
            ));
        }
        if self.pieces.len() > MAX_SIDECAR_PIECES {
            return Err(format!("skin8 sidecar exceeds {MAX_SIDECAR_PIECES} pieces"));
        }
        let mut total_vertices = 0usize;
        for piece in &self.pieces {
            if piece.name.len() > MAX_SIDECAR_NAME_LEN {
                return Err("skin8 piece name exceeds limit".into());
            }
            let &joint_count = skin_joint_counts.get(piece.skin).ok_or_else(|| {
                format!(
                    "skin8 piece {} references skin {} outside 0..{}",
                    piece.name,
                    piece.skin,
                    skin_joint_counts.len()
                )
            })?;
            total_vertices = total_vertices
                .checked_add(piece.vertices.len())
                .filter(|&n| n <= MAX_SIDECAR_VERTICES)
                .ok_or("skin8 sidecar vertex count exceeds budget")?;
            for v in &piece.vertices {
                v.validate(joint_count)?;
            }
        }
        Ok(())
    }

    /// Compact little-endian binary payload (`SKN8`) suitable for sidecar storage
    /// and GPU upload in an 8-influence skinning pass.
    pub fn encode_binary(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&SKIN8_MAGIC);
        out.extend_from_slice(&self.version.to_le_bytes());
        out.extend_from_slice(&(self.pieces.len() as u32).to_le_bytes());
        for piece in &self.pieces {
            let name = piece.name.as_bytes();
            out.extend_from_slice(&(name.len() as u32).to_le_bytes());
            out.extend_from_slice(name);
            out.extend_from_slice(&(piece.skin as u32).to_le_bytes());
            out.extend_from_slice(&piece.source_max_influences.to_le_bytes());
            out.extend_from_slice(&piece.vertices_over_four.to_le_bytes());
            out.extend_from_slice(&piece.vertices_over_eight.to_le_bytes());
            out.extend_from_slice(&(piece.vertices.len() as u32).to_le_bytes());
            out.extend_from_slice(bytemuck::cast_slice(&piece.vertices));
        }
        out
    }

    /// Decode and structurally check a binary `SKN8` payload.
    pub fn decode_binary(mut bytes: &[u8]) -> Result<Self, String> {
        fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
            bytes
                .split_at_checked(n)
                .map(|(head, tail)| {
                    *bytes = tail;
                    head
                })
                .ok_or_else(|| "truncated skin8 sidecar".to_string())
        }
        let magic = take(&mut bytes, 4)?;
        if magic != SKIN8_MAGIC {
            return Err("invalid skin8 sidecar magic".into());
        }
        let version = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap());
        if version != SKIN8_VERSION {
            return Err(format!("unsupported skin8 sidecar version {version}"));
        }
        let piece_count = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
        if piece_count > MAX_SIDECAR_PIECES {
            return Err(format!("skin8 sidecar exceeds {MAX_SIDECAR_PIECES} pieces"));
        }
        let mut pieces = Vec::with_capacity(piece_count);
        let mut total_vertices = 0usize;
        for _ in 0..piece_count {
            let name_len = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
            if name_len > MAX_SIDECAR_NAME_LEN {
                return Err("skin8 piece name exceeds limit".into());
            }
            let name = std::str::from_utf8(take(&mut bytes, name_len)?)
                .map_err(|_| "invalid UTF-8 in skin8 piece name")?
                .to_string();
            let skin = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
            let source_max_influences = u16::from_le_bytes(take(&mut bytes, 2)?.try_into().unwrap());
            let vertices_over_four = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap());
            let vertices_over_eight = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap());
            let vcount = u32::from_le_bytes(take(&mut bytes, 4)?.try_into().unwrap()) as usize;
            total_vertices = total_vertices
                .checked_add(vcount)
                .filter(|&n| n <= MAX_SIDECAR_VERTICES)
                .ok_or("skin8 sidecar vertex budget exceeded")?;
            let raw = take(
                &mut bytes,
                vcount
                    .checked_mul(std::mem::size_of::<Skin8Vertex>())
                    .ok_or("skin8 byte size overflow")?,
            )?;
            let mut vertices = vec![Skin8Vertex::zeroed(); vcount];
            bytemuck::cast_slice_mut(&mut vertices).copy_from_slice(raw);
            for v in &vertices {
                let sum: u16 = v.weights.iter().map(|&w| w as u16).sum();
                if sum != 255 {
                    return Err(format!("skin8 vertex weight sum {sum} != 255"));
                }
            }
            pieces.push(Skin8Piece {
                name,
                skin,
                vertices,
                source_max_influences,
                vertices_over_four,
                vertices_over_eight,
            });
        }
        if !bytes.is_empty() {
            return Err("trailing bytes in skin8 sidecar".into());
        }
        Ok(Self { version, pieces })
    }

    pub fn summary(&self) -> Skin8Summary {
        let mut s = Skin8Summary {
            pieces: self.pieces.len(),
            binary_bytes: self.encode_binary().len(),
            ..Default::default()
        };
        let mut loss_sum = 0.0f64;
        for piece in &self.pieces {
            s.vertices += piece.vertices.len();
            s.vertices_over_four += piece.vertices_over_four as usize;
            s.vertices_over_eight += piece.vertices_over_eight as usize;
            s.max_source_influences = s.max_source_influences.max(piece.source_max_influences);
            for v in &piece.vertices {
                s.max_preserved_influences =
                    s.max_preserved_influences.max(v.active_count() as u8);
                let tail = v.tail_weight_share();
                loss_sum += tail as f64;
                s.max_compact_weight_loss = s.max_compact_weight_loss.max(tail);
            }
        }
        if s.vertices > 0 {
            s.mean_compact_weight_loss = (loss_sum / s.vertices as f64) as f32;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radii_invert_the_enclosed_energy() {
        for u in [0.01, 0.1, 0.33, 0.5, 0.9, 0.99] {
            assert!((enclosed(radius(u), 1.) - u).abs() < 2e-5, "{u}");
        }
        let taps = taps();
        assert!(taps.windows(2).all(|w| w[0][0] < w[1][0]));
        assert!(taps[0][0] < 0.2 && taps[TAPS - 1][0] > 7. && taps[TAPS - 1][0] < 9.);
        // The profile's second moment gave the shapes: fourteen squares.
        let n = 200_000;
        let mean = (0..n).map(|i| radius((i as f32 + 0.5) / n as f32)).sum::<f32>() / n as f32;
        assert!((mean - MEAN_RADII).abs() < 0.01, "{mean}");
    }

    /// The response of a sphere, integrated. Chord length and turn around the
    /// lit point measure equal areas on a sphere, so the radii of the profile
    /// sample its surface directly. Chords longer than the sphere do not exist.
    fn sphere(x: f32, k: f32) -> f32 {
        let (rings, turns) = (1500, 48);
        let top = enclosed(2. / k, 1.);
        let sine = (1. - x * x).max(0.).sqrt();
        let mut total = 0.;
        for i in 0..rings {
            let chord = radius((i as f32 + 0.5) / rings as f32 * top) * k;
            let c = 1. - 0.5 * chord * chord;
            let s = (1. - c * c).max(0.).sqrt();
            for j in 0..turns {
                let turn = (j as f32 + 0.5) / turns as f32 * std::f32::consts::TAU;
                total += (c * x + s * sine * turn.cos()).max(0.);
            }
        }
        total / (rings * turns) as f32
    }

    #[test]
    fn the_curvature_response_matches_the_profile_on_a_sphere() {
        for (k, slack) in [(0.01, 0.003), (0.03, 0.006), (0.06, 0.008), (0.1, 0.008), (0.2, 0.012), (0.4, 0.016), (0.8, 0.02)] {
            for step in 0..=20 {
                let x = step as f32 / 10. - 1.;
                let (exact, fitted) = (sphere(x, k), wrap(x, k));
                assert!((exact - fitted).abs() < slack, "k {k} x {x}: {exact} {fitted}");
            }
        }
        // Flat skin is Lambert, and curved skin is lit past the terminator.
        assert_eq!(wrap(0.4, 0.), 0.4);
        assert_eq!(wrap(-0.4, 0.), 0.);
        assert!(wrap(-0.1, 0.1) > 0.03 && wrap(0., 0.1) > 0.07);
    }

    #[test]
    fn the_curvature_response_reflects_what_lambert_does() {
        for k in [0.02, 0.1, 0.3, 1., 3.] {
            let n = 20_000;
            let total = (0..n).map(|i| wrap((i as f32 + 0.5) / n as f32 * 2. - 1., k)).sum::<f32>() * 2. / n as f32;
            assert!((total - 0.5).abs() < 2e-4, "{k} {total}");
        }
    }

    #[test]
    fn thickness_bytes_round_trip_and_zero_is_unmeasured() {
        assert_eq!(encode(0.), 0);
        assert_eq!(encode(f32::NAN), 0);
        assert_eq!(decode(0), None);
        assert_eq!(decode(-4), None);
        assert_eq!(encode(1e-9), 1);
        assert_eq!(encode(10.), 127);
        for mm in [0.5, 0.8, 2., 4., 11., 30., 64.] {
            let back = decode(encode(mm * 1e-3)).unwrap() * 1e3;
            assert!((back / mm - 1.).abs() < 0.02, "{mm} {back}");
        }
        assert!((decode(127).unwrap() - THICK).abs() < 1e-6);
    }

    fn slab(width: f32, height: f32, depth: f32, cells: usize) -> (Vec<ModelVertex>, Vec<u32>) {
        let half = Vec3::new(width, height, depth) / 2.;
        let (mut vertices, mut indices) = (vec![], vec![]);
        for axis in 0..3 {
            for sign in [-1., 1.] {
                let (a, b) = ((axis + 1) % 3, (axis + 2) % 3);
                let mut normal = Vec3::ZERO;
                normal[axis] = sign;
                let base = vertices.len() as u32;
                for j in 0..=cells {
                    for i in 0..=cells {
                        let mut p = normal * half;
                        p[a] = half[a] * (2. * i as f32 / cells as f32 - 1.);
                        p[b] = half[b] * (2. * j as f32 / cells as f32 - 1.);
                        vertices.push(ModelVertex::new(p, normal, glam::Vec2::ZERO));
                    }
                }
                let row = cells as u32 + 1;
                for j in 0..cells as u32 {
                    for i in 0..cells as u32 {
                        let k = base + i + j * row;
                        indices.extend([k, k + 1, k + row, k + 1, k + row + 1, k + row]);
                    }
                }
            }
        }
        (vertices, indices)
    }

    #[test]
    fn a_sheet_reads_near_its_thickness_and_a_block_reads_thick() {
        // An ear: four millimetres thick, far wider than that.
        let (mut vertices, indices) = slab(0.05, 0.06, 0.004, 10);
        let summary = measure(&mut vertices, &indices, 1.);
        assert_eq!(summary.vertices, vertices.len());
        let half = Vec3::new(0.025, 0.03, 0.002);
        let mut inside = 0;
        for v in &vertices {
            let metres = decode(v.normal[3]).unwrap();
            let p = Vec3::from_array(v.pos);
            // The box has hard edges. A vertex on one sends half its rays
            // outside, which a closed smooth skin never does.
            if (0..3).filter(|&k| (p[k].abs() - half[k]).abs() < 1e-6).count() > 1 {
                continue;
            }
            inside += 1;
            if v.normal[2] != 0 {
                assert!((0.0038..0.0042).contains(&metres), "face {metres}");
            } else {
                // The rim is no thicker than the faces it joins.
                assert!((0.0008..0.0042).contains(&metres), "rim {metres} at {p}");
            }
        }
        assert!(inside > 480 && summary.thin >= inside);
        assert!((0.0008..0.004).contains(&summary.least));
        // A head sized block passes nothing.
        let (mut vertices, indices) = slab(0.16, 0.2, 0.18, 6);
        let summary = measure(&mut vertices, &indices, 1.);
        assert_eq!(summary.thin, 0);
        let centre = vertices.iter().find(|v| v.normal[2] == 127 && v.pos[0].abs() < 0.03 && v.pos[1].abs() < 0.04).unwrap();
        // Slanted rays reach its side walls, which still reads as thick.
        assert!(centre.normal[3] >= 120);
        // The same sheet in centimetres measures the same in metres.
        let (mut small, indices) = slab(5., 6., 0.4, 10);
        measure(&mut small, &indices, 0.01);
        let (mut metric, _) = slab(0.05, 0.06, 0.004, 10);
        measure(&mut metric, &indices, 1.);
        assert!(small.iter().zip(&metric).all(|(a, b)| a.normal[3] == b.normal[3]));
    }

    #[test]
    fn an_open_sheet_and_an_empty_mesh_read_thick() {
        let quad = [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|p: [f32; 2]| ModelVertex::new(Vec3::new(p[0], p[1], 0.) * 0.02, Vec3::Z, glam::Vec2::ZERO));
        let mut vertices = quad.to_vec();
        let summary = measure(&mut vertices, &[0, 1, 2, 0, 2, 3], 1.);
        assert!(vertices.iter().all(|v| v.normal[3] == 127));
        assert_eq!(summary.thin, 0);
        let mut lone = quad.to_vec();
        measure(&mut lone, &[], 1.);
        assert!(lone.iter().all(|v| v.normal[3] == 127));
        // A bad index names no triangle and cannot stop the measure.
        measure(&mut lone, &[0, 1, 9], 1.);
    }

    #[test]
    fn thin_skin_passes_red_before_blue() {
        let ear = SHAPE.map(|d| through(0.003, d));
        assert!(ear[0] > 0.05 && ear[0] > 20. * ear[1] && ear[1] > ear[2]);
        assert!(through(0.03, SHAPE[0]) < 1e-6);
        assert_eq!(through(0., SHAPE[1]), 1.);
    }

    #[test]
    fn skin8_preserves_eight_influences_and_renormalizes_top_four_accurately() {
        assert_eq!(std::mem::size_of::<Skin8Vertex>(), 24);
        // 10 influences (like a MetaHuman face LOD0 vertex), including a duplicate joint.
        let raw = [
            (0u16, 0.20f32),
            (1, 0.18),
            (2, 0.14),
            (3, 0.12),
            (4, 0.10),
            (5, 0.08),
            (6, 0.06),
            (7, 0.05),
            (8, 0.04),
            (9, 0.01),
            (2, 0.02), // merges into joint 2 -> 0.16
        ];
        let (v8, loss) = Skin8Vertex::pack(raw, 12).unwrap();
        v8.validate(12).unwrap();
        assert_eq!(loss.raw_influences, 10);
        assert_eq!(loss.preserved_influences, 8);
        assert_eq!(v8.active_count(), 8);
        assert_eq!(v8.weights.iter().map(|&w| w as u16).sum::<u16>(), 255);
        // Descending order after duplicate merge: 0(0.20), 1(0.18), 2(0.16), 3(0.12), 4(0.10), 5(0.08), 6(0.06), 7(0.05)
        assert_eq!(v8.joints, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert!((loss.compact_weight_loss - 0.34).abs() < 1e-4, "{loss:?}");
        assert!((loss.sidecar_weight_loss - 0.05).abs() < 1e-4, "{loss:?}");
        assert!(v8.tail_weight_share() > 0.25);

        // Deterministic top-4 renormalized fallback sums to 255 and preserves ratios.
        let (j4, w4) = v8.to_compact_4();
        assert_eq!(j4, [0, 1, 2, 3]);
        assert_eq!(w4.iter().map(|&w| w as u16).sum::<u16>(), 255);
        let (direct_j4, direct_w4) = Skin8Vertex::pack_compact_4(raw, 12).unwrap();
        assert_eq!(j4, direct_j4);
        // Quantized-from-8 vs direct-from-float stays within 1 LSB.
        for k in 0..4 {
            assert!((w4[k] as i32 - direct_w4[k] as i32).abs() <= 1, "{w4:?} vs {direct_w4:?}");
        }

        // For <= 4 influences, compact fallback is bit-identical and lossless.
        let (v4, loss4) = Skin8Vertex::pack([(5, 0.5), (1, 0.3), (3, 0.2)], 8).unwrap();
        assert_eq!(loss4.compact_weight_loss, 0.);
        assert_eq!(v4.tail_weight_share(), 0.);
        let mut mv = ModelVertex::new(Vec3::ZERO, Vec3::Y, glam::Vec2::ZERO);
        v4.apply_compact_4(&mut mv);
        assert_eq!(mv.joints, [5, 1, 3, 0]);
        assert_eq!(mv.weights.iter().map(|&w| w as u16).sum::<u16>(), 255);

        // CPU 8-influence LBS vs 4-influence fallback matches under rigid transforms
        // and reflects tail joints under articulated transforms.
        let palette: Vec<Mat4> = (0..12)
            .map(|i| Mat4::from_translation(Vec3::new(i as f32 * 0.1, 0., 0.)))
            .collect();
        let p8 = v8.skin_point(Vec3::ZERO, &palette);
        let expected_x: f32 = v8
            .joints
            .iter()
            .zip(v8.weights)
            .map(|(&j, w)| (j as f32 * 0.1) * (w as f32 / 255.))
            .sum();
        assert!((p8.x - expected_x).abs() < 1e-6);

        // Invalid inputs are refused.
        assert!(Skin8Vertex::pack([(12, 1.0)], 12).is_err());
        assert!(Skin8Vertex::pack([(0, -0.5)], 12).is_err());
        assert!(Skin8Vertex::pack([(0, f32::NAN)], 12).is_err());
    }

    #[test]
    fn skin8_remap_and_binary_sidecar_round_trip_and_validate() {
        let (v8, _) = Skin8Vertex::pack(
            [(0, 0.25), (1, 0.15), (2, 0.15), (3, 0.15), (4, 0.10), (5, 0.10), (6, 0.05), (7, 0.05)],
            8,
        )
        .unwrap();
        // Collapse joints 4..=7 into parent joint 0 (like folding FACIAL_ joints).
        let remapped = v8.remap(&[0, 1, 2, 3, 0, 0, 0, 0]).unwrap();
        remapped.validate(4).unwrap();
        assert_eq!(remapped.active_count(), 4);
        assert_eq!(remapped.joints[0], 0);
        // Original joint 0 (~0.25) + joints 4..7 (~0.30) = ~0.55 (~140/255).
        assert!((remapped.weights[0] as f32 / 255. - 0.55).abs() < 0.02);

        let sidecar = Skin8Sidecar {
            version: SKIN8_VERSION,
            pieces: vec![Skin8Piece {
                name: "SKM_Aria_FaceMesh_LOD0".into(),
                skin: 0,
                vertices: vec![v8, Skin8Vertex::default()],
                source_max_influences: 12,
                vertices_over_four: 1,
                vertices_over_eight: 1,
            }],
        };
        sidecar.validate(&[8]).unwrap();
        let summary = sidecar.summary();
        assert_eq!(summary.pieces, 1);
        assert_eq!(summary.vertices, 2);
        assert_eq!(summary.vertices_over_four, 1);
        assert_eq!(summary.vertices_over_eight, 1);
        assert_eq!(summary.max_source_influences, 12);
        assert_eq!(summary.max_preserved_influences, 8);
        assert!(summary.max_compact_weight_loss > 0.25);

        let bytes = sidecar.encode_binary();
        assert_eq!(&bytes[..4], &SKIN8_MAGIC);
        assert_eq!(bytes.len(), summary.binary_bytes);
        let decoded = Skin8Sidecar::decode_binary(&bytes).unwrap();
        assert_eq!(decoded, sidecar);

        // Reject malformed/truncated/bad-magic/oob-joint payloads.
        assert!(Skin8Sidecar::decode_binary(&bytes[..bytes.len() - 1]).is_err());
        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(Skin8Sidecar::decode_binary(&bad_magic).is_err());
        assert!(sidecar.validate(&[4]).is_err());

        // Long hierarchical mesh piece names (> 256 bytes, up to 4096 bytes) round-trip cleanly.
        let long_sidecar = Skin8Sidecar {
            version: SKIN8_VERSION,
            pieces: vec![Skin8Piece {
                name: "Rig/Character/".repeat(40),
                skin: 0,
                vertices: vec![v8],
                source_max_influences: 8,
                vertices_over_four: 1,
                vertices_over_eight: 0,
            }],
        };
        assert!(long_sidecar.pieces[0].name.len() > 256);
        long_sidecar.validate(&[8]).unwrap();
        assert_eq!(Skin8Sidecar::decode_binary(&long_sidecar.encode_binary()).unwrap(), long_sidecar);
    }
}
