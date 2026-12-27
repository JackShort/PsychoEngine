//! Local-space models shared by the native cooker and the WebGPU player.
//! Geometry and animation keys are binary payloads in the verified foundation
//! page. The manifest carries topology, material parameters and clip ranges.
use crate::*;
use bytemuck::{Pod, Zeroable};
use serde::{Deserialize, Serialize};

pub use world::visual::evaluator::*;
mod address;
mod validation;
const MAX_PROXY_BOXES: usize = 24;
#[cfg(feature = "cook")]
mod identity;
mod morph;
pub use morph::*;
pub mod bodies;
pub mod flow;
pub mod glass;
pub mod pack;
pub mod pane;
pub mod groom;
pub mod light;
pub mod kept;
#[cfg(feature = "cook")]
pub mod room;
pub mod skin;
pub mod tangent;
pub mod wind;
#[cfg(feature = "cook")]
mod shape;
#[cfg(feature = "cook")]
pub use shape::build as primitive;
#[cfg(feature = "cook")]
pub mod clips;
#[cfg(feature = "cook")]
mod cook;
#[cfg(feature = "cook")]
mod proxy;
#[cfg(feature = "cook")]
mod soles;
#[cfg(feature = "cook")]
pub use soles::{SoleProbe, SoleSurface};
#[cfg(feature = "cook")]
pub use cook::{compile, compile_lit};

pub const MAX_PARTS: usize = 65_536;
/// Expanded placed part / model count ceiling for desktop-native builds
/// (`game.budgets.target = "native"`).
pub const NATIVE_MAX_PARTS: usize = 262_144;
pub const fn max_parts(native: bool) -> usize {
    if native { NATIVE_MAX_PARTS } else { MAX_PARTS }
}
const MAGIC: u32 = u32::from_le_bytes(*b"VIZ3");
const MORPH_MAGIC: u32 = u32::from_le_bytes(*b"VIZ4");
/// Opens the part of a stream that holds triangles for rays.
const TRACED_MAGIC: u32 = u32::from_le_bytes(*b"RAY1");
/// Written only with packed clips: their word count and words stand before a
/// morph record count, which may be zero.
const PACKED_MAGIC: u32 = u32::from_le_bytes(*b"VIZ5");
/// Streams written before vertices carried a tangent: 40-byte vertices,
/// read with no tangent.
const LEGACY_MAGIC: u32 = u32::from_le_bytes(*b"VIZ1");
const LEGACY_MORPH_MAGIC: u32 = u32::from_le_bytes(*b"VIZ2");
/// Vertices in [`pack`]ed groups. Then their blocks and the words of a page's
/// triangles, which are zero when plain indices follow.
const GROUPED_MAGIC: u32 = u32::from_le_bytes(*b"VIZ6");

/// Distinct from the older scenery format. Float UVs preserve repeat and
/// mirrored islands. Normalized weights sum to 255, including rigid vertices.
/// `tangent` follows the texture's +U with a handedness; see [`tangent`].
/// The renderer reads `weights` and `tangent` as one pair of words, so they
/// stay last and together.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub struct ModelVertex {
    pub pos: [f32; 3],
    pub normal: [i8; 4],
    pub color: [u8; 4],
    pub joints: [u16; 4],
    pub uv: [f32; 2],
    pub weights: [u8; 4],
    pub tangent: [i8; 4],
}
/// The vertex as streams held it before tangents.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LegacyVertex {
    head: [u32; 9],
    weights: [u8; 4],
}
impl ModelVertex {
    pub fn new(p: Vec3, n: Vec3, uv: Vec2) -> Self {
        Self {
            pos: p.to_array(),
            normal: n
                .normalize_or(Vec3::Y)
                .extend(0.)
                .to_array()
                .map(|v| (v * 127.).round() as i8),
            color: [255; 4],
            joints: [0; 4],
            uv: uv.to_array(),
            weights: [255, 0, 0, 0],
            tangent: [0; 4],
        }
    }
}

#[derive(Default, Debug)]
pub struct Stream {
    pub vertices: Vec<ModelVertex>,
    pub indices: Vec<u32>,
    pub keys: Vec<Key>,
    /// Blocks of [`packed`] clips. `Rig::packed` holds their ranges.
    pub packed: Vec<u32>,
    pub deltas: Vec<MorphDelta>,
    /// Coarser triangles of large models for rays only, over the same
    /// vertices. `trace::Coarse` says which model each run belongs to. They
    /// are never drawn.
    pub traced: Vec<u32>,
    /// `vertices` as the graphics card reads them, in [`pack`]ed groups, and
    /// the triangles of a hierarchy page with one word each. Prepared assets
    /// leave both empty.
    pub groups: Vec<u32>,
    pub triangles: Vec<u32>,
}
// A serialized visual page can be larger than any one project's preset.
// The cooker and player enforce project budgets. The wire format needs
// representable element offsets and byte spans on the target host instead.
const ADDRESS_LIMIT: usize = world::budgets::SAFE_MAX_COUNT;
fn addressable_geometry(vertices: usize, indices: usize) -> bool {
    vertices <= ADDRESS_LIMIT
        && indices <= ADDRESS_LIMIT
        && vertices <= isize::MAX as usize / size_of::<ModelVertex>()
        && indices <= isize::MAX as usize / size_of::<u32>()
}

/// Words of packed clips in a scene: as many bytes as its keys may take.
const fn max_packed(native: bool) -> usize {
    max_keys(native) * (size_of::<Key>() / 4)
}

impl Stream {
    pub fn tracks(&self) -> Keys<'_> {
        Keys { exact: &self.keys, packed: &self.packed }
    }
    /// Move all clip data out, for a reader that outlives the stream.
    pub fn take_tracks(&mut self) -> Tracks {
        Tracks { exact: std::mem::take(&mut self.keys), packed: std::mem::take(&mut self.packed) }
    }
    /// Pack the vertices for the graphics card. `vertices` then holds what it
    /// will read. Their order and the indices stay.
    pub fn pack(&mut self) {
        if self.vertices.is_empty() || !self.groups.is_empty() {
            return;
        }
        self.groups = pack::vertices(&self.vertices);
        self.unpack();
    }
    /// Pack a page of the hierarchy, triangles included. The vertices get a
    /// new order, and some of them two places.
    pub fn pack_page(&mut self) {
        if self.vertices.is_empty() || !self.groups.is_empty() {
            return;
        }
        (self.groups, self.triangles, self.vertices, self.indices) = pack::page(&self.vertices, &self.indices);
        self.unpack();
    }
    fn unpack(&mut self) {
        self.vertices.clear();
        for h in pack::heads(&self.groups) {
            h.unpack(&mut self.vertices);
        }
    }
    pub fn blocks(&self) -> usize {
        self.groups.len() / pack::BLOCK
    }
    pub fn byte_len(&self) -> usize {
        if self.vertices.is_empty() {
            return 0;
        }
        if !self.groups.is_empty() {
            let geometry = self.groups.len() + if self.triangles.is_empty() { self.indices.len() } else { self.triangles.len() };
            return 24
                + geometry * 4
                + self.keys.len() * size_of::<Key>()
                + 8
                + self.packed.len() * 4
                + self.deltas.len() * size_of::<MorphDelta>()
                + if self.traced.is_empty() { 0 } else { 8 + self.traced.len() * 4 };
        }
        16 + self.vertices.len() * std::mem::size_of::<ModelVertex>()
            + self.indices.len() * 4
            + self.keys.len() * std::mem::size_of::<Key>()
            + if self.packed.is_empty() { 0 } else { 4 + self.packed.len() * 4 }
            + if self.deltas.is_empty() && self.packed.is_empty() {
                0
            } else {
                4 + self.deltas.len() * std::mem::size_of::<MorphDelta>()
            }
            + if self.traced.is_empty() { 0 } else { 8 + self.traced.len() * 4 }
    }
    pub fn write(&self, out: &mut Vec<u8>) {
        if self.vertices.is_empty() {
            return;
        }
        if !self.groups.is_empty() {
            let header = [
                GROUPED_MAGIC,
                self.vertices.len() as u32,
                self.indices.len() as u32,
                self.keys.len() as u32,
                self.blocks() as u32,
                self.triangles.len() as u32,
            ];
            out.extend_from_slice(bytemuck::cast_slice(&header));
            out.extend_from_slice(bytemuck::cast_slice(&self.groups));
            out.extend_from_slice(bytemuck::cast_slice(if self.triangles.is_empty() { &self.indices } else { &self.triangles }));
            out.extend_from_slice(bytemuck::cast_slice(&self.keys));
            out.extend_from_slice(&(self.packed.len() as u32).to_le_bytes());
            out.extend_from_slice(bytemuck::cast_slice(&self.packed));
            out.extend_from_slice(&(self.deltas.len() as u32).to_le_bytes());
            out.extend_from_slice(bytemuck::cast_slice(&self.deltas));
            return self.write_traced(out);
        }
        let header = [
            if !self.packed.is_empty() {
                PACKED_MAGIC
            } else if self.deltas.is_empty() {
                MAGIC
            } else {
                MORPH_MAGIC
            },
            self.vertices.len() as u32,
            self.indices.len() as u32,
            self.keys.len() as u32,
        ];
        out.extend_from_slice(bytemuck::cast_slice(&header));
        out.extend_from_slice(bytemuck::cast_slice(&self.vertices));
        out.extend_from_slice(bytemuck::cast_slice(&self.indices));
        out.extend_from_slice(bytemuck::cast_slice(&self.keys));
        if !self.packed.is_empty() {
            out.extend_from_slice(&(self.packed.len() as u32).to_le_bytes());
            out.extend_from_slice(bytemuck::cast_slice(&self.packed));
        }
        if !self.deltas.is_empty() || !self.packed.is_empty() {
            out.extend_from_slice(&(self.deltas.len() as u32).to_le_bytes());
            out.extend_from_slice(bytemuck::cast_slice(&self.deltas));
        }
        self.write_traced(out);
    }
    fn write_traced(&self, out: &mut Vec<u8>) {
        if !self.traced.is_empty() {
            out.extend_from_slice(bytemuck::cast_slice(&[TRACED_MAGIC, self.traced.len() as u32]));
            out.extend_from_slice(bytemuck::cast_slice(&self.traced));
        }
    }
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        Self::read_for(bytes, false)
    }
    pub fn read_for(bytes: &[u8], native: bool) -> Result<Self, String> {
        let mut stream = Self::packed_for(bytes, native)?;
        stream.finish(native)?;
        Ok(stream)
    }
    /// Unpack the vertices of [`Self::packed_for`], and look at what the lists say.
    pub(crate) fn finish(&mut self, native: bool) -> Result<(), String> {
        if !self.groups.is_empty() {
            self.vertices = pack::unpacked(&self.groups);
        }
        if self.vertices.is_empty() && self.indices.is_empty() { Ok(()) } else { self.validate_for(native) }
    }
    /// Without the vertices, if they are packed, and without a look at what the lists say.
    pub(crate) fn packed_for(mut bytes: &[u8], native: bool) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        fn read<T: Pod>(bytes: &mut &[u8], count: usize) -> Result<Vec<T>, String> {
            let size = count
                .checked_mul(std::mem::size_of::<T>())
                .ok_or("model data overflow")?;
            let (source, tail) = bytes
                .split_at_checked(size)
                .ok_or("truncated model stream")?;
            let mut items = vec![T::zeroed(); count];
            bytemuck::cast_slice_mut(&mut items).copy_from_slice(source);
            *bytes = tail;
            Ok(items)
        }
        let h = read::<u32>(&mut bytes, 4)?;
        if !matches!(h[0], MAGIC | MORPH_MAGIC | PACKED_MAGIC | GROUPED_MAGIC | LEGACY_MAGIC | LEGACY_MORPH_MAGIC)
            || !addressable_geometry(h[1] as usize, h[2] as usize)
            || h[3] as usize > max_keys(native)
            || h[1] == 0
            || h[2] == 0
            || h[2] % 3 != 0
        {
            return Err("invalid visual stream header".into());
        }
        let legacy = matches!(h[0], LEGACY_MAGIC | LEGACY_MORPH_MAGIC);
        let grouped = h[0] == GROUPED_MAGIC;
        let mut out = Self::default();
        if grouped {
            let [blocks, triangles] = read::<u32>(&mut bytes, 2)?[..] else { unreachable!() };
            if triangles != 0 && triangles != h[2] / 3 || blocks as usize > pack::MOST_BLOCKS {
                return Err("invalid grouped geometry".into());
            }
            out.groups = read(&mut bytes, blocks as usize * pack::BLOCK)?;
            out.triangles = read(&mut bytes, triangles as usize)?;
            let (mut next, mut held) = (0, 0);
            for g in pack::heads(&out.groups) {
                if g.first != next {
                    return Err("vertex groups out of order".into());
                }
                next += g.count as u32;
                held += g.blocks;
            }
            if next != h[1] || held != blocks as usize {
                return Err("incomplete vertex groups".into());
            }
        }
        let vertices = if grouped {
            vec![]
        } else if legacy {
            read::<LegacyVertex>(&mut bytes, h[1] as usize)?
                .into_iter()
                .map(|old| {
                    let mut v = ModelVertex::zeroed();
                    bytemuck::bytes_of_mut(&mut v)[..36].copy_from_slice(bytemuck::bytes_of(&old.head));
                    v.weights = old.weights;
                    v
                })
                .collect()
        } else {
            read(&mut bytes, h[1] as usize)?
        };
        let morph_cap = max_morph_deltas(native);
        let stream = Self {
            vertices,
            indices: if out.triangles.is_empty() {
                read(&mut bytes, h[2] as usize)?
            } else {
                pack::page_indices(&out.groups, &out.triangles).ok_or("invalid packed triangles")?
            },
            keys: read(&mut bytes, h[3] as usize)?,
            packed: if h[0] == PACKED_MAGIC || grouped {
                let count = read::<u32>(&mut bytes, 1)?[0] as usize;
                if !(usize::from(!grouped)..=max_packed(native)).contains(&count) {
                    return Err("invalid packed clip size".into());
                }
                read(&mut bytes, count)?
            } else {
                vec![]
            },
            deltas: if grouped || matches!(h[0], MORPH_MAGIC | PACKED_MAGIC | LEGACY_MORPH_MAGIC) {
                let count = read::<u32>(&mut bytes, 1)?[0] as usize;
                if !(usize::from(h[0] != PACKED_MAGIC && !grouped)..=morph_cap).contains(&count) {
                    return Err("invalid morph delta count".into());
                }
                read(&mut bytes, count)?
            } else {
                vec![]
            },
            traced: if bytes.is_empty() {
                vec![]
            } else {
                let h = read::<u32>(&mut bytes, 2)?;
                if h[0] != TRACED_MAGIC || h[1] == 0 {
                    return Err("trailing visual bytes".into());
                }
                read(&mut bytes, h[1] as usize)?
            },
            groups: out.groups,
            triangles: out.triangles,
        };
        if !bytes.is_empty() {
            return Err("trailing visual bytes".into());
        }
        Ok(stream)
    }
    pub fn validate(&self) -> Result<(), String> {
        self.validate_for(false)
    }
    pub fn validate_for(&self, native: bool) -> Result<(), String> {
        if !addressable_geometry(self.vertices.len(), self.indices.len())
            || self.keys.len() > max_keys(native)
            || self.packed.len() > max_packed(native)
            || self.deltas.len() > max_morph_deltas(native)
            || self.indices.len() % 3 != 0
            || self.traced.len() % 3 != 0
            || self
                .indices
                .iter()
                .chain(&self.traced)
                .any(|&i| i as usize >= self.vertices.len())
        {
            return Err(format!(
                "invalid visual geometry range ({} vertices, {} indices, {} keys, {} morph records)",
                self.vertices.len(), self.indices.len(), self.keys.len(), self.deltas.len()
            ));
        }
        if self.vertices.iter().any(|v| {
            v.pos.iter().chain(&v.uv).any(|x| !x.is_finite())
                || v.normal[..3] == [0, 0, 0]
                || v.weights.iter().map(|&w| w as u16).sum::<u16>() != 255
        }) || self
            .keys
            .iter()
            .any(|k| !k.time.is_finite() || k.value.iter().any(|x| !x.is_finite()))
        {
            return Err("invalid visual vertex or animation key".into());
        }
        Ok(())
    }
}

/// A visual's preorder sequence of non-group parts resolves to this sequence
/// of model slots. Entity IDs and hierarchy remain in the world for inspection.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    pub models: Vec<Model>,
    pub slots: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hierarchy: Vec<crate::refinement::Group>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub conventional: std::collections::BTreeMap<u32,String>,
    /// Models that the cells of a streamed world place, by
    /// `world::Visual::geometry_key`. They have no entry in `slots`.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub cells: std::collections::BTreeMap<String,CellModel>,
    /// Where the light of placed parts lies, in a level that was baked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light: Option<light::Light>,
    /// The large models of the resident stream. Only the cook knows them.
    #[serde(skip)]
    pub shares: Vec<crate::scene::foundation::Share>,
}
/// One model that streamed cells share.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CellModel {
    pub slot: u32,
    /// The most copies that can be live together. The player reserves these.
    pub places: u32,
}
impl Catalog {
    /// Copies of each model: placed in the scene, and reserved for cells.
    pub fn copies(&self) -> Result<Vec<[u64; 2]>, String> {
        let mut out = vec![[0u64; 2]; self.models.len()];
        for &slot in &self.slots {
            out.get_mut(slot as usize).ok_or("invalid visual model slot")?[0] += 1;
        }
        for c in self.cells.values() {
            out.get_mut(c.slot as usize).ok_or("invalid visual model slot")?[1] += u64::from(c.places);
        }
        Ok(out)
    }
    /// Turn the last `keys.len()` slots, one per key, into shared models that
    /// streamed cells place. Posed models share fixed pools, so their copies
    /// are halved until the pools hold every placement.
    pub fn bind_cells(&mut self, keys: &[String], places: &std::collections::BTreeMap<String, u32>) -> Result<(), String> {
        self.bind_cells_for(keys, places, true)
    }
    /// Variant of [`Self::bind_cells`] checking `placement_counts_for(native)`.
    pub fn bind_cells_for(&mut self, keys: &[String], places: &std::collections::BTreeMap<String, u32>, native: bool) -> Result<(), String> {
        let first = self.slots.len().checked_sub(keys.len()).ok_or("missing cell model slots")?;
        for (key, slot) in keys.iter().zip(self.slots.split_off(first)) {
            let places = places.get(key).copied().unwrap_or(1).max(1);
            self.cells.insert(key.clone(), CellModel { slot, places });
        }
        while let Err(error) = self.placement_counts_for(native) {
            let models = &self.models;
            let posed = |c: &CellModel| !models[c.slot as usize].rig.is_empty() || models[c.slot as usize].morph_rows() > 0;
            let most = self.cells.values_mut().filter(|c| c.places > 1 && posed(c)).max_by_key(|c| c.places).ok_or(error)?;
            most.places /= 2;
        }
        Ok(())
    }
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.models.is_empty() && self.hierarchy.is_empty()
    }
    pub fn validate(&self, stream: &Stream) -> Result<(), String> {
        self.validate_for(stream, false)
    }
    pub fn validate_for(&self, stream: &Stream, native: bool) -> Result<(), String> {
        let part_cap = max_parts(native);
        if self.slots.len() > part_cap
            || self.models.len() > part_cap
            || self.slots.iter().any(|&i| i as usize >= self.models.len())
        {
            return Err("invalid visual model slot".into());
        }
        let mut indices = 0usize;
        let mut deltas = 0usize;
        let support = self.hierarchy.iter().map(|g|((g.slot,g.piece),g.extra_indices()))
            .collect::<std::collections::BTreeMap<_,_>>();
        for (slot,model) in self.models.iter().enumerate() {
            if model.page.is_some() {
                if support.keys().any(|k| k.0 == slot as u32) {
                    return Err("a clustered model has a page of its own".into());
                }
                model.validate_paged(stream, native)?;
                continue;
            }
            for (part,piece) in model.pieces.iter().enumerate() {
                if let Some(span) = &piece.morph {
                    if span.first as usize != deltas {
                        return Err(model.issue(part,"overlapping blend shapes"));
                    }
                    deltas = deltas.saturating_add(span.count());
                }
                if piece.first as usize != indices {
                    return Err(model.issue(part,format_args!("overlapping visual geometry at first {}, expected {indices}",piece.first)));
                }
                indices = indices
                    .checked_add(piece.count as usize)
                    .and_then(|n|n.checked_add(support.get(&(slot as u32,part as u32)).copied().unwrap_or(0) as usize))
                    .filter(|&n| n <= stream.indices.len())
                    .ok_or_else(|| model.issue(part,"excess visual geometry in index range or support"))?;
            }
            model.validate_for(stream, native)?;
        }
        if indices != stream.indices.len() {
            return Err("missing visual geometry".into());
        }
        self.validate_addresses(stream)?;
        if deltas != stream.deltas.len()
            || deltas.saturating_add(self.detail_deltas()) > max_morph_deltas(native)
        {
            return Err("missing or excessive blend shape geometry".into());
        }
        self.placement_counts_for(native).map(|_| ())
    }

    /// A placement identifies one model, not one draw per material section.
    /// Count each rig and piece list once even for heavily repeated models.
    /// GPU allocation additionally depends on the player's shadow passes and
    /// device limits. Check those before expanding any per-placement data.
    pub fn placement_counts(&self) -> Result<(usize, usize), String> {
        self.placement_counts_for(false)
    }
    pub fn placement_counts_for(&self, native: bool) -> Result<(usize, usize), String> {
        let part_cap = max_parts(native);
        if self.slots.len() > part_cap || self.models.len() > part_cap {
            return Err("invalid visual model slot".into());
        }
        let uses = self.copies()?;
        let (mut parts, mut joints, mut nodes, mut rows) = (0u64, 0u64, 0u64, 0u64);
        for (model, [placed, reserved]) in self.models.iter().zip(uses) {
            let count = placed + reserved;
            if count == 0 {
                continue;
            }
            parts += count * model.pieces.len() as u64;
            joints += count * model.rig.joint_count() as u64;
            nodes += count * model.rig.nodes.len() as u64;
            rows += count * model.morph_rows() as u64;
        }
        if rows > MAX_MORPH_ROWS as u64 {
            return Err(format!("placed morph targets need {rows} rows, limit {MAX_MORPH_ROWS}"));
        }
        if joints > MAX_PALETTE as u64 || nodes > MAX_PALETTE as u64 {
            return Err(format!("placed poses need {joints} joints and {nodes} nodes, limit {MAX_PALETTE} each"));
        }
        // The planner can address two vec4 descriptors per placed section.
        // The model/slot count is not a limit on that expanded address space.
        if parts > ADDRESS_LIMIT as u64 || parts > (isize::MAX as u64 / 32) {
            return Err(format!("{parts} placed visual pieces exceed descriptor address space"));
        }
        Ok((parts as usize, joints as usize))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Model {
    pub source: String,
    /// Immutable asset-local binding before atlas, cluster or catalog remap.
    /// Cluster hierarchies replace the source topology and must be excluded
    /// when resolving a writable vertex address by this ID.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mesh_id: String,
    #[serde(default, skip_serializing_if = "address::zero")]
    pub vertex_base: u32,
    #[serde(default, skip_serializing_if = "address::zero")]
    pub vertex_count: u32,
    /// Fine streams start at vertex zero within their own page.
    #[serde(default, skip_serializing_if = "address::zero")]
    pub detail_vertex_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Detail>,
    /// The page with this model's own geometry, when only streamed cells
    /// place it. Its pieces and vertices then count from zero in that page.
    /// Animation keys stay in the foundation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    pub pieces: Vec<Piece>,
    #[serde(default, skip_serializing_if = "Rig::is_empty")]
    pub rig: Rig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correction: Option<[f32; 16]>,
    /// Width on screen, in pixels, of the grown hair at which its strands
    /// join its cards. Zero when the model holds no strands.
    #[serde(default, skip_serializing_if = "address::zero_f32")]
    pub strand_pixels: f32,
    /// Levels between `detail` and the stream that is always there, from fine
    /// to coarse. Their indices follow those of `detail` on the same page.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}
/// A level that replaces the finer ones while the model is small.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// Pixels across the model below which this level will do.
    pub below: f32,
    /// First index and count of each piece.
    pub ranges: Vec<[u32; 2]>,
}
impl Model {
    /// The indices of a piece on the detail page at this size on the screen.
    /// `last` is the step that was drawn before, counted from one, and nothing
    /// for the finest level: it stays until the size is clearly past it.
    pub fn step(&self, pixels: f32, last: u8) -> u8 {
        let will = |i: usize| pixels < self.steps[i].below * if i < last as usize { 1. } else { 0.82 };
        (0..self.steps.len()).rev().find(|&i| will(i)).map_or(0, |i| i as u8 + 1)
    }
    /// Triangles of the finest level on the detail page. Zero without one.
    pub fn fine_triangles(&self) -> usize {
        self.detail.iter().flat_map(|d| &d.ranges).map(|r| r[1] as usize / 3).sum()
    }
    /// Where a piece lies on the detail page at one of the steps.
    pub fn range(&self, step: u8, piece: usize) -> [u32; 2] {
        match step {
            0 => self.detail.as_ref().map_or([0; 2], |d| d.ranges[piece]),
            n => self.steps[n as usize - 1].ranges[piece],
        }
    }
    pub fn validate_detail(&self, stream: &Stream) -> Result<(), String> {
        self.validate_detail_for(stream, false)
    }
    pub fn validate_detail_for(&self, stream: &Stream, native: bool) -> Result<(), String> {
        if !self.mesh_id.is_empty() && self.detail_vertex_count as usize != stream.vertices.len() {
            return Err("visual detail vertex count mismatch".into());
        }
        let Some(detail) = &self.detail else {
            if !stream.vertices.is_empty() {
                return Err("unbound detail data".into());
            }
            return Ok(());
        };
        if detail.ranges.len() != self.pieces.len() || !stream.keys.is_empty() || !stream.packed.is_empty() {
            return Err("detail coverage mismatch".into());
        }
        let mut next = 0usize;
        let mut deltas = 0usize;
        let mut below = f32::INFINITY;
        for step in &self.steps {
            if step.ranges.len() != self.pieces.len() || step.below < detail.threshold || step.below >= below || step.below > 8192. {
                return Err("levels must cover every piece, from fine to coarse, above the detail threshold".into());
            }
            below = step.below;
        }
        let steps = self.steps.iter().map(|s| (&s.ranges, false));
        let all = std::iter::once((&detail.ranges, true)).chain(steps).flat_map(|(ranges, fine)| self.pieces.iter().zip(ranges).enumerate().map(move |x| (x, fine)));
        for ((part, (piece, &[start, count])), fine) in all {
            if start as usize != next || count == 0 || count % 3 != 0 {
                return Err(self.issue(part,format_args!("invalid detail range with first {start}, count {count}, expected first {next} and complete triangles")));
            }
            next = next
                .checked_add(count as usize)
                .filter(|&end| end <= stream.indices.len())
                .ok_or_else(|| self.issue(part,"detail range overflow"))?;
            piece.validate_morph_for(
                stream,
                true,
                &stream.indices[start as usize..next],
                &self.rig,
                native,
            ).map_err(|error|self.issue(part,error))?;
            if let Some(span) = piece.detail_morph.as_ref().filter(|_| fine) {
                if span.first as usize != deltas {
                    return Err(self.issue(part,"overlapping detail morphs"));
                }
                deltas += span.count();
            }
            if let Some(i) = piece.skin {
                let n = self.rig.skins.get(i).ok_or_else(|| self.issue(part,"invalid detail skin"))?.joints.len();
                if stream.indices[start as usize..next].iter().any(|&k| {
                    stream
                        .vertices
                        .get(k as usize)
                        .is_none_or(|v| v.joints.iter().any(|&j| j as usize >= n))
                }) {
                    return Err(self.issue(part,"invalid detail joint"));
                }
            }
        }
        if next != stream.indices.len() || deltas != stream.deltas.len() {
            return Err("incomplete detail model".into());
        }
        Ok(())
    }
    pub fn validate(&self, stream: &Stream) -> Result<(), String> {
        self.validate_for(stream, false)
    }
    pub fn validate_for(&self, stream: &Stream, native: bool) -> Result<(), String> {
        self.validate_address(stream)?;
        self.validate_form(stream, native)?;
        for (part,piece) in self.pieces.iter().enumerate() {
            let end = self.checked_end(part,piece,stream.indices.len())?;
            self.validate_piece(part, piece, stream, end, native)?;
        }
        Ok(())
    }
    /// Everything about a model with a page of its own that the foundation
    /// tells: its keys, and pieces that follow each other from zero.
    fn validate_paged(&self, foundation: &Stream, native: bool) -> Result<(), String> {
        self.validate_form(foundation, native)?;
        if self.vertex_base != 0 || self.vertex_count == 0 || self.morph_rows() > 0 {
            return Err("invalid model with a page of its own".into());
        }
        let mut next = 0;
        for (part,piece) in self.pieces.iter().enumerate() {
            let end = self.checked_end(part,piece,usize::MAX)?;
            if piece.first as usize != next || piece.morph.is_some() || piece.detail_morph.is_some() {
                return Err(self.issue(part,"overlapping geometry in a model's own page"));
            }
            next = end;
        }
        Ok(())
    }
    /// Check the page that arrived for a model which has one of its own.
    pub fn validate_page(&self, page: &Stream, native: bool) -> Result<(), String> {
        let last = self.pieces.last().ok_or("empty model page")?;
        if page.vertices.len() != self.vertex_count as usize
            || page.indices.len() != (last.first + last.count) as usize
            || !page.keys.is_empty()
            || !page.deltas.is_empty()
        {
            return Err("model page and catalog differ".into());
        }
        for (part,piece) in self.pieces.iter().enumerate() {
            let end = self.checked_end(part,piece,page.indices.len())?;
            self.validate_piece(part, piece, page, end, native)?;
        }
        Ok(())
    }
    fn validate_form(&self, stream: &Stream, native: bool) -> Result<(), String> {
        if self.pieces.is_empty()
            || self.pieces.len() > max_parts(native)
            || self
                .correction
                .as_ref()
                .is_some_and(|v| !Mat4::from_cols_array(v).is_finite())
        {
            return Err("invalid model geometry or coordinate transform".into());
        }
        self.rig.validate(stream.tracks())?;
        if !self.rig.morphs.is_empty() {
            let bound = self
                .pieces
                .iter()
                .filter(|p| p.morph.is_some())
                .filter_map(|p| p.node)
                .collect::<std::collections::BTreeSet<_>>();
            if self.rig.morphs.keys().any(|n| !bound.contains(n)) {
                return Err("unbound blend shape set".into());
            }
        }
        if let Some(detail) = &self.detail {
            if detail.ranges.len() != self.pieces.len()
                || !(1.0..=1_048_576.).contains(&detail.threshold)
            {
                return Err("invalid detail model ranges".into());
            }
        }
        Ok(())
    }
    fn validate_piece(&self, part: usize, piece: &Piece, stream: &Stream, end: usize, native: bool) -> Result<(), String> {
        let indices = &stream.indices[piece.first as usize..end];
        piece.validate_morph_for(stream, false, indices, &self.rig, native).map_err(|error|self.issue(part,error))?;
        if self.detail.is_some() && piece.morph.is_some() != piece.detail_morph.is_some()
            || self.detail.is_none() && piece.detail_morph.is_some()
        {
            return Err(self.issue(part,"detail morph metadata mismatch"));
        }
        let levels = piece.level_materials.len();
        if levels != 0 && (self.detail.is_none() || levels != self.steps.len() + 1) {
            return Err(self.issue(part, format_args!("{levels} level materials for {} levels after the finest", if self.detail.is_some() { self.steps.len() + 1 } else { 0 })));
        }
        if let Some(skin) = piece.skin {
            let count = self.rig.skins[skin].joints.len();
            if indices.iter().any(|&i| {
                stream
                    .vertices
                    .get(i as usize)
                    .is_none_or(|v| v.joints.iter().any(|&j| j as usize >= count))
            }) {
                return Err(self.issue(part,"model references a missing joint"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Detail {
    pub page: u32,
    pub threshold: f32,
    pub ranges: Vec<[u32; 2]>,
}
/// The two parts of one head of grown hair. The cards always draw and
/// cast its shadow. Up close the strands draw over them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tress {
    Cards,
    Strands,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Piece {
    pub first: u32,
    pub count: u32,
    pub min: [f32; 3],
    pub max: [f32; 3],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub boxes: Vec<[[f32; 3]; 2]>,
    /// For each box that stands for one surface of the ground, how far it rises along x and z.
    /// Its sides are upright, its top and bottom slanted, and the box itself is what bounds it.
    /// Below it there is no light. Empty if no box is ground.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slopes: Vec<Option<[f32; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skin: Option<usize>,
    /// One joint alone carries each triangle, so no skin stretches between
    /// joints. The cooker finds out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub one_joint: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub morph: Option<MorphSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail_morph: Option<MorphSpan>,
    #[serde(default, skip_serializing_if = "Finish::is_default")]
    pub material: Finish,
    /// Materials of the coarser levels of detail, for levels with maps of
    /// their own: none at all, or one for each level after the finest up to
    /// the one that is always there. A level without one wears `material`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub level_materials: Vec<Option<Finish>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tress: Option<Tress>,
}
/// One of the boxes that stand for a piece.
#[derive(Clone, Copy, Debug)]
pub struct Solid {
    /// Its corners while it is upright.
    pub bounds: [Vec3; 2],
    /// What slants it, if its top and bottom follow a slope.
    pub slant: Option<Mat4>,
    /// Whether it is the ground, with no light below it.
    pub ground: bool,
}
impl Piece {
    /// What the piece wears at a level, counted from the finest.
    pub fn material_at(&self, level: usize) -> &Finish {
        let own = level.checked_sub(1).and_then(|i| self.level_materials.get(i));
        own.and_then(Option::as_ref).unwrap_or(&self.material)
    }
    /// What it wears in the stream that is always there.
    pub fn coarse_material(&self) -> &Finish {
        self.material_at(self.level_materials.len())
    }
    pub fn materials(&self) -> impl Iterator<Item = &Finish> {
        std::iter::once(&self.material).chain(self.level_materials.iter().flatten())
    }
    pub fn materials_mut(&mut self) -> impl Iterator<Item = &mut Finish> {
        std::iter::once(&mut self.material).chain(self.level_materials.iter_mut().flatten())
    }
    /// Its `boxes`, as what they stand for.
    pub fn solids(&self) -> impl Iterator<Item = Solid> + '_ {
        self.boxes.iter().enumerate().map(|(i, &[lo, hi])| {
            let (lo, hi) = (Vec3::from_array(lo), Vec3::from_array(hi));
            let slope = self.slopes.get(i).copied().flatten();
            let ground = slope.is_some();
            let Some([x, z]) = slope.filter(|s| *s != [0.; 2]) else {
                return Solid { bounds: [lo, hi], slant: None, ground };
            };
            let (d, middle) = (hi - lo, (lo + hi) * 0.5);
            let half = ((d.y - x.abs() * d.x - z.abs() * d.z) * 0.5).max(0.);
            let mut slant = Mat4::IDENTITY;
            (slant.x_axis.y, slant.z_axis.y, slant.w_axis.y) = (x, z, -x * middle.x - z * middle.z);
            Solid { bounds: [lo.with_y(middle.y - half), hi.with_y(middle.y + half)], slant: Some(slant), ground }
        })
    }
    pub fn measure(stream: &Stream, first: usize) -> Result<Self, String> {
        let indices = stream
            .indices
            .get(first..)
            .filter(|i| !i.is_empty())
            .ok_or("model has no triangles")?;
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        for &i in indices {
            let pos = Vec3::from_array(
                stream
                    .vertices
                    .get(i as usize)
                    .ok_or("model index out of range")?
                    .pos,
            );
            lo = lo.min(pos);
            hi = hi.max(pos);
        }
        Ok(Self {
            first: first as u32,
            count: indices.len() as u32,
            min: lo.to_array(),
            max: hi.to_array(),
            ..Default::default()
        })
    }
}

/// All factors are linear. Texture indices refer to the streamed material table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Finish {
    pub color: [f32; 4],
    pub roughness: f32,
    pub metallic: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<world::shading::Shading>,
    pub glow: [f32; 3],
    pub texture: Option<u32>,
    pub emissive_map: Option<u32>,
    /// Occlusion, height and anisotropy of `texture`. See material::relief.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relief_map: Option<u32>,
    /// Metres from the lowest to the highest point of the relief map's
    /// height. Zero leaves the surface flat.
    #[serde(skip_serializing_if = "is_zero")]
    pub height: f32,
    /// A second layer's colour and response maps, laid over `texture` where
    /// the relief map's mask lets them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_map: Option<u32>,
    /// How far the relief's height draws the second layer into hollows
    /// first, and how sharp its edge is, each 0 to 1.
    #[serde(skip_serializing_if = "is_zero_pair")]
    pub layer_edge: [f32; 2],
    /// Skin's wrinkle maps: its normal map with the face stretched and
    /// compressed, laid over `texture` by the regions in the relief map as
    /// far as the blend shapes ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stretched_map: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressed_map: Option<u32>,
    /// Linear mean radiance multiplier. Older packages can recover this from
    /// the base tile when loading a model with a mapped emissive channel.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emissive_average: Option<[f32; 3]>,
    pub cutoff: f32,
    pub blend: bool,
    pub repeat: f32,
    pub average: [f32; 3],
    /// Linear mean base colour including vertex paint and procedural layers,
    /// before part tint and metallic response. Only diffuse box proxies use
    /// this value. Leave it unset for the ordinary vertex and texture average.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proxy_albedo: Option<[f32; 3]>,
    /// Opt-in procedural wind sway for imported plants (bend weights in `ModelVertex.normal[3]`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wind: Option<wind::Wind>,
    /// Rain wetness response multiplier in `[0, 1]`. `1.0` (default) applies full scene wetness;
    /// `0.0` keeps porous materials like dry bark matte in rain.
    #[serde(skip_serializing_if = "is_one")]
    pub wetness: f32,
    /// Stream this material's maps as if it were already in the foreground.
    /// Export moves the hint to the texture layers.
    #[serde(skip_serializing_if = "is_false")]
    pub load_early: bool,
    /// Optional first-class `Material` or `MaterialInstance` ID assigned at
    /// import time via `settings.materials.<slot>.material`.
    #[serde(default, rename = "materialRef", skip_serializing_if = "Option::is_none")]
    pub material_ref: Option<String>,
    /// Set where the vertex colours are the weights of four layers of a
    /// custom material instead of paint: the linear mean colour of each. The
    /// fourth weighs what the others leave. Bounce light reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertex_layers: Option<[[f32; 3]; 4]>,
}
impl Default for Finish {
    fn default() -> Self {
        Self {
            color: [1.; 4],
            roughness: 0.55,
            metallic: 0.,
            shading: None,
            glow: [0.; 3],
            texture: None,
            emissive_map: None,
            relief_map: None,
            height: 0.,
            layer_map: None,
            layer_edge: [0.; 2],
            stretched_map: None,
            compressed_map: None,
            emissive_average: None,
            cutoff: 0.,
            blend: false,
            repeat: 1.,
            average: [1.; 3],
            proxy_albedo: None,
            wind: None,
            wetness: 1.,
            load_early: false,
            material_ref: None,
            vertex_layers: None,
        }
    }
}
impl Finish {
    /// Linear mean colour of the surface at a vertex, without `color`.
    pub fn at_vertex(&self, c: [u8; 4]) -> Vec3 {
        let v = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 255.;
        let v = v * v;
        let Some(layers) = self.vertex_layers else { return v * Vec3::from_array(self.average) };
        let [a, b, c, d] = layers.map(Vec3::from_array);
        a * v.x + b * v.y + c * v.z + d * (1. - v.element_sum()).max(0.)
    }
}
fn is_zero_pair(v: &[f32; 2]) -> bool {
    *v == [0.; 2]
}
fn is_zero(v: &f32) -> bool {
    *v == 0.
}
fn is_one(v: &f32) -> bool {
    *v == 1.
}
fn is_false(v: &bool) -> bool {
    !v
}
impl Finish {
    /// These maps on the material that `old` is. What maps do not say, such
    /// as how it shades and whether light passes, stays.
    pub fn over(&self, old: &Self) -> Self {
        Self { shading: old.shading, blend: old.blend, cutoff: old.cutoff, wind: old.wind, wetness: old.wetness, material_ref: old.material_ref.clone(), ..self.clone() }
    }
    /// The layers that it reads.
    pub fn layers(&self) -> impl Iterator<Item = u32> {
        [self.texture, self.emissive_map, self.relief_map, self.layer_map, self.stretched_map, self.compressed_map].into_iter().flatten()
    }
    pub fn layers_mut(&mut self) -> impl Iterator<Item = &mut u32> {
        [&mut self.texture, &mut self.emissive_map, &mut self.relief_map, &mut self.layer_map, &mut self.stretched_map, &mut self.compressed_map].into_iter().flatten()
    }
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[cfg(feature = "cook")]
#[derive(Default, Debug)]
pub struct Imported {
    pub model: Model,
    pub stream: Stream,
    pub detail: Stream,
}

#[cfg(all(test, feature = "cook"))]
mod tests;

#[cfg(test)]
mod finish_material_ref_tests {
    use super::*;

    #[test]
    fn finish_material_ref_omitted_when_none_and_roundtrips_as_camel_case() {
        let bare = Finish::default();
        assert!(bare.is_default());
        let bare_json = serde_json::to_string(&bare).unwrap();
        assert!(!bare_json.contains("materialRef"), "{bare_json}");
        let parsed: Finish = serde_json::from_str(&bare_json).unwrap();
        assert_eq!(parsed, bare);
        assert_eq!(parsed.material_ref, None);

        let with_ref = Finish {
            material_ref: Some("chrome_inst".into()),
            ..Default::default()
        };
        assert!(!with_ref.is_default());
        let ref_json = serde_json::to_string(&with_ref).unwrap();
        assert!(ref_json.contains("\"materialRef\":\"chrome_inst\""), "{ref_json}");
        let parsed_ref: Finish = serde_json::from_str(&ref_json).unwrap();
        assert_eq!(parsed_ref, with_ref);
    }
}
