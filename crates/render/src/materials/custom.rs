//! Phase 2 GPU programmable custom-material runtime:
//! - Deterministic parameter table (`@group(0) @binding(16)`, a storage buffer of `vec4f`s) that
//!   grows with what a frame shows. Only the rows in use are uploaded
//! - One storage buffer for custom Masters alone (`vis_resolve` has none of it)
//! - Slot 0 reserved exclusively for the terrain ground custom-material header
//! - The `ZERO_ROWS` after it (`FALLBACK_ZERO_SLOT = 1`) permanently zeroed, for materials without
//!   parameters. No Master has more rows, so nothing reads past them
//! - Hash-consed / deduplicated parameter rows across static materials, with scene-referenced and
//!   terrain materials prioritized first
//! - Behind them the rows of per-actor overrides ([`Own`]), which stay where they are while they are shown
//! - WPO `maxDisplacementMeters` packed into `custom_mat[3]` and `has_vertex` bit 4 (`16`) in `custom_mat[2]`
//! - Fast `slot_hash(master_id, param_base)` for shadow-cache invalidation on WPO / masked parameter changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use wgpu as w;
use world::materials::{
    BlendMode, MAX_MATERIAL_PARAMS_VEC4, ParamKind, ParamLayout, ParamValue, ResolvedMaterial,
    has_programmable_materials, layout_params, master_indices, pack_instance_params, resolve,
};

/// Unbound surface slot sentinel matching `art::material::MAX_LAYERS`.
pub(crate) const UNBOUND_SURFACE_SLOT: u32 = art::material::MAX_LAYERS as u32;

/// Bytes that the GPU table starts with: the rows that a project's own materials may take.
pub(crate) const PARAM_BUFFER_BYTES: usize = MAX_MATERIAL_PARAMS_VEC4 * ROW_BYTES;
const ROW_BYTES: usize = size_of::<[f32; 4]>();

/// First of the permanently zeroed rows of `OEMaterialParamTable`. A material without parameters, or one
/// that found no room, points here. It reads clean zeros and NEVER aliases terrain header slot `0` or
/// another material's rows.
pub(crate) const FALLBACK_ZERO_SLOT: u32 = 1;
/// As many as the largest Master can have: each of its parameters takes a row at most.
const ZERO_ROWS: u32 = world::materials::MAX_PARAMS_PER_MATERIAL as u32;
/// The first row that is handed out.
const FIRST_SLOT: u32 = FALLBACK_ZERO_SLOT + ZERO_ROWS;

/// Packs custom material flags into `custom_mat.z` (and `oe_mat_params.data[0].z`):
/// - bit 0 (`1`): `two_sided`
/// - bit 1 (`2`): `has_mask` (`BlendMode::Masked`)
/// - bit 2 (`4`): `unlit`
/// - bit 3 (`8`): `translucent` (`BlendMode::Translucent`)
/// - bit 4 (`16`): `has_vertex` (World Position Offset vertex shader hook)
/// - bit 5 (`32`): [`ON_SURFACE`]
/// - bit 6 (`64`): [`scene_flags`], which the caller adds
/// - bit 7 (`128`): [`NO_FOG`]
pub(crate) fn material_flags(resolved: &ResolvedMaterial<'_>) -> u32 {
    let mut flags = 0u32;
    if resolved.two_sided {
        flags |= 1;
    }
    if resolved.blend == BlendMode::Masked {
        flags |= 2;
    }
    if resolved.unlit {
        flags |= UNLIT;
    }
    if resolved.blend == BlendMode::Translucent {
        flags |= 8;
    }
    if resolved.has_vertex() {
        flags |= 16;
    }
    if resolved.master.on_surface {
        flags |= ON_SURFACE;
    }
    if resolved.master.no_fog {
        flags |= NO_FOG;
    }
    flags
}

/// The material brings its own light. The shaders read this bit as `4u`.
pub(crate) const UNLIT: u32 = 4;
/// The layer lies on opaque surfaces and is blended into them before they are lit.
pub(crate) const ON_SURFACE: u32 = 32;
/// The air between the eye and the surface does not tint it. `main.wgsl` has the same bit.
pub(crate) const NO_FOG: u32 = 128;

/// The surface shifts what lies behind it, so the picture is copied right before it draws.
pub(crate) const BENDS_SCENE: u32 = 64;

/// What the `surface` hook of a master takes from the opaque scene behind it.
pub(crate) fn scene_flags(project: &world::Project, master: &world::materials::MaterialAsset) -> u32 {
    let mut flags = 0;
    if world::materials::surface_bends_scene(project, master) {
        flags |= BENDS_SCENE;
    }
    flags
}

/// Computes an aggregate BLAKE3 digest across all programmable Master Material
/// shader fingerprints in `project`. Editing ONLY `MaterialInstance` values or
/// `MaterialAsset` numeric/color defaults preserves the exact same fingerprint.
#[cfg(test)]
pub(crate) fn shader_fingerprint(project: &world::Project) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    let enabled = has_programmable_materials(project);
    h.update(&[u8::from(enabled)]);
    if !enabled {
        return *h.finalize().as_bytes();
    }
    let indices = master_indices(project);
    h.update(&(indices.len() as u32).to_le_bytes());
    for (id, &idx) in &indices {
        h.update(&idx.to_le_bytes());
        h.update(&(id.len() as u32).to_le_bytes());
        h.update(id.as_bytes());
        if let Some(fp) = world::materials::master_shader_fingerprint(project, id) {
            h.update(&fp);
        }
    }
    *h.finalize().as_bytes()
}

#[derive(Clone, Debug)]
struct StaticSlot {
    master_name: String,
    master_id: u32,
    param_base: u32,
    flags: u32,
    max_displacement_m: f32,
    has_surface: bool,
    evaluated_params: BTreeMap<String, ParamValue>,
    /// Always the actual material, even if the GPU table overflowed.
    packed: Vec<[f32; 4]>,
    /// Of all that a piece with this material takes from the slot.
    stamp: u64,
}

/// CPU-side parameter table packer with hash-consed row deduplication and
/// strict slot-0 (terrain header) + zero block (`FALLBACK_ZERO_SLOT`) isolation.
struct ParamPacker {
    /// The rows in use.
    data: Vec<[f32; 4]>,
    /// Rows that the device can bind. Millions, even in a browser.
    limit: usize,
    packed_cache: HashMap<Vec<[u32; 4]>, u32, std::hash::BuildHasherDefault<crate::visual::Fold>>,
    overflow_count: u32,
}

impl ParamPacker {
    fn new(limit: usize) -> Self {
        Self {
            data: vec![[0.0; 4]; FIRST_SLOT as usize],
            limit,
            packed_cache: HashMap::default(),
            overflow_count: 0,
        }
    }

    fn reset(&mut self) {
        self.data.truncate(FIRST_SLOT as usize);
        self.data.fill([0.0; 4]);
        self.packed_cache.clear();
        self.overflow_count = 0;
    }

    /// Hash-cons and allocate `rows` from `FIRST_SLOT` on. Identical packed rows
    /// share a single slot. Returns `None` when the device can bind no more.
    fn alloc_rows(&mut self, rows: &[[f32; 4]]) -> Option<u32> {
        if rows.is_empty() {
            return Some(FALLBACK_ZERO_SLOT);
        }
        let key: Vec<[u32; 4]> = rows.iter().map(|r| r.map(f32::to_bits)).collect();
        if let Some(&existing) = self.packed_cache.get(&key) {
            return Some(existing);
        }
        if self.data.len() + rows.len() > self.limit {
            self.overflow_count = self.overflow_count.saturating_add(1);
            return None;
        }
        let base = self.data.len() as u32;
        self.data.extend_from_slice(rows);
        self.packed_cache.insert(key, base);
        Some(base)
    }
}

/// Rows with the values that an actor lays over those of a material. A set of them stays where it is
/// for as long as something shows it, so all that was made from it stays true as well.
#[derive(Default)]
struct Own {
    /// Where they begin in the table, with some room behind those of the materials.
    from: usize,
    rows: Vec<[f32; 4]>,
    sets: Vec<Set>,
    /// The sets that are in use, by what they hold.
    known: HashMap<Vec<[u32; 4]>, u32, std::hash::BuildHasherDefault<crate::visual::Fold>>,
    /// All sets, by their first row.
    starts: HashMap<u32, u32, std::hash::BuildHasherDefault<crate::visual::Fold>>,
    /// The sets that nothing shows any more, by the number of their rows.
    free: BTreeMap<usize, Vec<u32>>,
    frame: u64,
    /// Every use of a set has a number of its own.
    serial: u64,
}
struct Set {
    start: u32,
    count: usize,
    /// When live, the key is in Own::known and the same bits are in Own::rows.
    /// While free, keep its allocation for the next set of this length.
    spare: Vec<[u32; 4]>,
    serial: u64,
    /// The last frame that asked for it.
    seen: AtomicU64,
}
impl Own {
    fn clear(&mut self) {
        *self = Self { frame: self.frame, serial: self.serial, ..Default::default() };
    }

    /// Start a frame in which those of the materials take the rows before `end`.
    fn begin(&mut self, end: usize) {
        if end > self.from {
            self.clear();
            self.from = (end + end / 4).next_multiple_of(256);
        }
        self.frame += 1;
        for (i, set) in self.sets.iter_mut().enumerate() {
            // The one before the last can have been the last to show it.
            if set.serial != 0 && *set.seen.get_mut() + 2 < self.frame {
                let at = set.start as usize - self.from;
                let key: &[[u32; 4]] = bytemuck::cast_slice(&self.rows[at..at + set.count]);
                self.free.entry(set.count).or_default().push(i as u32);
                set.spare = self.known.remove_entry(key).expect("live set has a key").0;
                set.serial = 0;
            }
        }
    }

    fn alloc(&mut self, rows: &[[f32; 4]], limit: usize) -> Option<u32> {
        // A repeated set is identified by its bits, including signed zero.
        // The lookup borrows the packed rows and makes no temporary key.
        let key: &[[u32; 4]] = bytemuck::cast_slice(rows);
        if let Some(&i) = self.known.get(key) {
            let set = &mut self.sets[i as usize];
            *set.seen.get_mut() = self.frame;
            return Some(set.start);
        }
        self.serial += 1;
        let i = if let Some(i) = self.free.get_mut(&rows.len()).and_then(Vec::pop) {
            i
        } else {
            let start = self.from + self.rows.len();
            if start + rows.len() > limit {
                return None;
            }
            self.rows.extend_from_slice(rows);
            let i = self.sets.len() as u32;
            self.starts.insert(start as u32, i);
            self.sets.push(Set { start: start as u32, count: rows.len(), spare: vec![], serial: 0, seen: AtomicU64::new(0) });
            i
        };
        let set = &mut self.sets[i as usize];
        let at = set.start as usize - self.from;
        self.rows[at..at + rows.len()].copy_from_slice(rows);
        (set.serial, *set.seen.get_mut()) = (self.serial, self.frame);
        key.clone_into(&mut set.spare);
        self.known.insert(std::mem::take(&mut set.spare), i);
        Some(set.start)
    }
}

fn visit_visual_materials<'a>(
    v: &'a world::Visual,
    project: &'a world::Project,
    out: &mut BTreeSet<&'a str>,
) {
    if let Some(id) = v.material.as_deref() {
        out.insert(id);
    }
    for id in v.materials.values() {
        out.insert(id.as_str());
    }
    if let Some(asset_id) = v.asset.as_deref()
        && let Some(asset) = project.assets.get(asset_id)
        && let Some(mats) = asset.settings.get("materials").and_then(|m| m.as_object())
    {
        for entry in mats.values() {
            if let Some(id) = entry.get("material").and_then(|s| s.as_str()) {
                out.insert(id);
            }
        }
    }
    for child in &v.parts {
        visit_visual_materials(child, project, out);
    }
}

/// Deterministic packing order that prioritizes:
/// 0. Terrain ground custom material (and its master)
/// 1. Scene-referenced and actively animated materials (and their masters)
/// 2. Remaining programmable master materials (so overflowing instances can
///    inherit their own master's valid defaults)
/// 3. Remaining unreferenced material instances
///
/// Finding what the scene uses means a look at all of its entities. Without
/// `used` that step is left out, which is enough while all of them fit.
fn collect_prioritized_ids<'a>(
    project: &'a world::Project,
    used: Option<&'a world::State>,
) -> Vec<&'a str> {
    let mut seen = BTreeSet::new();
    let mut ordered =
        Vec::with_capacity(project.materials.len() + project.material_instances.len());
    let mut push = |id: &'a str| {
        if (project.materials.contains_key(id) || project.material_instances.contains_key(id))
            && seen.insert(id)
        {
            ordered.push(id);
        }
    };

    if let Some(surfaces) = &project.game.terrain().surfaces {
        let gid = surfaces.ground.material.as_str();
        if let Some(resolved) = resolve(project, gid) {
            push(resolved.master_id);
        }
        push(gid);
    }

    let mut active = BTreeSet::new();
    for e in project.scene.entities.iter().filter(|_| used.is_some()) {
        if let Some(v) = &e.components.visual {
            visit_visual_materials(v, project, &mut active);
        }
    }
    if let Some(play) = used.and_then(|state| state.play.as_ref()) {
        for id in play.named_material_params.keys() {
            active.insert(id.as_str());
        }
        for id in play.previous_named_material_params.keys() {
            active.insert(id.as_str());
        }
    }
    for &id in &active {
        if let Some(resolved) = resolve(project, id) {
            push(resolved.master_id);
        }
    }
    for id in active {
        push(id);
    }

    for id in project.materials.keys() {
        push(id.as_str());
    }
    for id in project.material_instances.keys() {
        push(id.as_str());
    }
    ordered
}

/// Resident GPU runtime state for programmable custom materials.
pub(crate) struct CustomMaterials {
    pub buffer: w::Buffer,
    pub parameters: Parameters,
}

/// The CPU-only portion of the material store. Worker threads can read
/// slots and record their use without borrowing any WebGPU handles.
pub(crate) struct Parameters {
    pub enabled: bool,
    pub master_ids: BTreeMap<String, u32>,
    pub layouts: BTreeMap<String, ParamLayout>,
    pub terrain_master_id: u32,
    #[cfg(test)]
    pub shader_fingerprint: [u8; 32],
    master_row_counts: BTreeMap<u32, u32>,
    /// Row and lane of each surface parameter of the masters that have any.
    surface_lanes: Vec<Vec<(u32, u32)>>,
    packer: ParamPacker,
    own: Own,
    override_rows: Vec<[f32; 4]>,
    /// The parameters of this project's materials don't all fit on this device.
    crowded: bool,
    static_slots: BTreeMap<String, StaticSlot>,
    /// [`scene_flags`] of the masters that have any.
    scene_readers: BTreeMap<u32, u32>,
    /// Goes up when any slot differs from that of the last frame.
    epoch: u64,
}

impl std::ops::Deref for CustomMaterials {
    type Target = Parameters;
    fn deref(&self) -> &Parameters { &self.parameters }
}
impl std::ops::DerefMut for CustomMaterials {
    fn deref_mut(&mut self) -> &mut Parameters { &mut self.parameters }
}

impl CustomMaterials {
    pub fn new(device: &w::Device, project: &world::Project) -> Self {
        let buffer = crate::gpu::empty(
            device,
            "custom material params",
            w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
            PARAM_BUFFER_BYTES,
        );
        let limits = device.limits();
        let most = limits.max_buffer_size.min(limits.max_storage_buffer_binding_size as u64);
        let mut parameters = Parameters {
            enabled: false,
            master_ids: BTreeMap::new(),
            layouts: BTreeMap::new(),
            terrain_master_id: 0,
            #[cfg(test)]
            shader_fingerprint: [0u8; 32],
            master_row_counts: BTreeMap::new(),
            surface_lanes: Vec::new(),
            packer: ParamPacker::new((most / ROW_BYTES as u64).min(u32::MAX as u64) as usize),
            own: Own::default(),
            override_rows: Vec::new(),
            crowded: false,
            static_slots: BTreeMap::new(),
            scene_readers: Default::default(),
            epoch: 0,
        };
        parameters.refresh(project);
        Self { buffer, parameters }
    }

}

impl Parameters {
    /// Whether the surface of `master` shifts what lies behind it.
    pub(crate) fn bends_scene(&self, master: u32) -> bool {
        self.scene_readers.get(&master).is_some_and(|reads| reads & BENDS_SCENE != 0)
    }

    /// Refreshes master indices, parameter layouts, row counts, and terrain
    /// ground master ID from `project` while keeping the same GPU buffer.
    pub fn refresh(&mut self, project: &world::Project) {
        self.enabled = has_programmable_materials(project);
        #[cfg(test)]
        {
            self.shader_fingerprint = shader_fingerprint(project);
        }
        self.master_ids = master_indices(project);
        self.layouts.clear();
        self.master_row_counts.clear();
        // master_indices assigns consecutive IDs from one. The same surface
        // slots are looked up on every visible prop, in every camera.
        self.surface_lanes.clear();
        self.surface_lanes.resize_with(self.master_ids.len() + 1, Vec::new);
        self.scene_readers.clear();
        for (id, &master_id) in &self.master_ids {
            if let Some(mat) = project.materials.get(id) {
                let layout = layout_params(&mat.params);
                self.master_row_counts.insert(master_id, layout.vec4_count);
                let lanes: Vec<_> = layout
                    .entries
                    .iter()
                    .filter(|e| e.kind == ParamKind::Surface)
                    .map(|e| (e.vec4_index, e.lane))
                    .collect();
                self.surface_lanes[master_id as usize] = lanes;
                let reads = scene_flags(project, mat);
                if reads != 0 {
                    self.scene_readers.insert(master_id, reads);
                }
                self.layouts.insert(id.clone(), layout);
            }
        }
        self.terrain_master_id = 0;
        if self.enabled
            && let Some(surfaces) = &project.game.terrain().surfaces
            && let Some(resolved) = resolve(project, &surfaces.ground.material)
            && resolved.master.surface.is_some()
            && let Some(&mid) = self.master_ids.get(resolved.master_id)
        {
            self.terrain_master_id = mid;
        }
        self.static_slots.clear();
        self.packer.reset();
        self.own.clear();
        self.crowded = false;
        self.epoch += 1;
    }

    /// Goes up when what [`Self::stamp`] says of any material has changed.
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Of all that a piece with this material takes from its slot, without
    /// overrides of its own.
    pub fn stamp(&self, id: &str) -> Option<u64> {
        self.static_slots.get(id).map(|s| s.stamp)
    }

    /// What tells later whether the rows from `param_base` on still hold what they hold now.
    /// `None` for those of a material, which its [`Self::stamp`] speaks for.
    pub fn own(&self, param_base: u32) -> Option<(u32, u64)> {
        let &i = self.own.starts.get(&param_base)?;
        Some((i, self.own.sets[i as usize].serial))
    }

    /// Whether they do. Whoever shows them has to ask in every frame, or others get them.
    pub fn keeps(&self, (i, serial): (u32, u64)) -> bool {
        let kept = self.own.sets.get(i as usize).filter(|s| s.serial == serial);
        kept.inspect(|s| s.seen.store(self.own.frame, Relaxed)).is_some()
    }

    fn row(&self, i: usize) -> Option<&[f32; 4]> {
        match i.checked_sub(self.own.from) {
            Some(i) if self.own.from > 0 => self.own.rows.get(i),
            _ => self.packer.data.get(i),
        }
    }

    /// Empties the table down to `FIRST_SLOT` (slot `0` is reserved for terrain and
    /// the rows at `FALLBACK_ZERO_SLOT` stay zero), pre-allocates
    /// deduplicated static slots for programmable `MaterialAsset` and
    /// `MaterialInstance` entries prioritizing terrain & scene-referenced
    /// materials first, and populates `data[0]` when `terrain.surfaces.ground`
    /// resolves to a programmable material.
    pub fn begin_frame(
        &mut self,
        project: &world::Project,
        state: &world::State,
        alpha: f32,
        materials: &crate::materials::Materials,
    ) {
        self.begin_frame_with(project, state, alpha, |surf_id| {
            materials.slot(surf_id).unwrap_or(UNBOUND_SURFACE_SLOT)
        });
    }

    /// Testable variant of [`begin_frame`] taking an explicit surface-slot resolver.
    pub fn begin_frame_with(
        &mut self,
        project: &world::Project,
        state: &world::State,
        alpha: f32,
        surface_slot: impl Fn(&str) -> u32,
    ) {
        self.terrain_master_id = 0;
        let before = std::mem::take(&mut self.static_slots);
        self.fill(project, state, alpha, &surface_slot);
        if self.packer.overflow_count > 0 && !self.crowded {
            // Now it matters which of them come first.
            self.crowded = true;
            self.fill(project, state, alpha, &surface_slot);
        }
        self.stamp_slots(&before);
        self.own.begin(self.packer.data.len());
        if !self.enabled {
            return;
        }

        if let Some(surfaces) = &project.game.terrain().surfaces
            && let Some(slot) = self.static_slots.get(&surfaces.ground.material)
        {
            self.packer.data[0] = [
                f32::from_bits(slot.master_id),
                f32::from_bits(slot.param_base),
                f32::from_bits(slot.flags),
                0.0,
            ];
            if slot.has_surface {
                self.terrain_master_id = slot.master_id;
            }
        }
    }

    /// Stamps the slots of this frame and compares them with those `before`.
    fn stamp_slots(&mut self, before: &BTreeMap<String, StaticSlot>) {
        let stamps: Vec<u64> = self
            .static_slots
            .values()
            .map(|s| {
                [u64::from(s.param_base), u64::from(s.flags), u64::from(s.max_displacement_m.to_bits())]
                    .into_iter()
                    .fold(self.slot_hash(s.master_id, s.param_base), |h, v| (h ^ v).wrapping_mul(0x100000001b3))
            })
            .collect();
        self.static_slots.values_mut().zip(stamps).for_each(|(slot, stamp)| slot.stamp = stamp);
        let same = before.len() == self.static_slots.len()
            && before.iter().zip(&self.static_slots).all(|(a, b)| a.0 == b.0 && a.1.stamp == b.1.stamp);
        self.epoch += u64::from(!same);
    }

    /// Gives each programmable material its static slot, from an empty table.
    fn fill(
        &mut self,
        project: &world::Project,
        state: &world::State,
        alpha: f32,
        surface_slot: &impl Fn(&str) -> u32,
    ) {
        self.packer.reset();
        self.static_slots.clear();
        if !self.enabled {
            return;
        }
        for id in collect_prioritized_ids(project, self.crowded.then_some(state)) {
            let Some(resolved) = resolve(project, id) else {
                continue;
            };
            if !resolved.is_programmable() {
                continue;
            }
            let Some(&master_id) = self.master_ids.get(resolved.master_id) else {
                continue;
            };
            let Some(layout) = self.layouts.get(resolved.master_id) else {
                continue;
            };
            let values = state.named_material_params(id, resolved.master, &resolved.params, alpha);
            let rows = pack_instance_params(layout, &values, surface_slot);
            let param_base = match self.packer.alloc_rows(&rows) {
                Some(base) => base,
                None => self
                    .static_slots
                    .get(resolved.master_id)
                    .map(|s| s.param_base)
                    .filter(|&b| b >= FIRST_SLOT)
                    .unwrap_or(FALLBACK_ZERO_SLOT),
            };
            debug_assert_ne!(param_base, 0);
            let flags = material_flags(&resolved)
                | self.scene_readers.get(&master_id).copied().unwrap_or(0);
            let max_displacement_m = resolved.max_displacement_m.unwrap_or(0.0).max(0.0);
            self.static_slots.insert(
                id.to_owned(),
                StaticSlot {
                    master_name: resolved.master_id.to_owned(),
                    master_id,
                    param_base,
                    flags,
                    max_displacement_m,
                    has_surface: resolved.master.surface.is_some(),
                    evaluated_params: values,
                    packed: rows,
                    stamp: 0,
                },
            );
        }
    }

    /// Resolves `custom_mat = [master_id, param_base, flags, max_displacement_m.to_bits()]`
    /// for a piece bound to `mat_id`, reusing its pre-allocated static slot unless
    /// `override_params` overrides one of its named parameters.
    pub fn resolve_slot(
        &mut self,
        mat_id: &str,
        override_params: Option<&BTreeMap<String, ParamValue>>,
        surface_slot: impl Fn(&str) -> u32,
    ) -> Option<[u32; 4]> {
        if !self.enabled {
            return None;
        }
        let slot = self.static_slots.get(mat_id)?;
        let master_id = slot.master_id;
        let flags = slot.flags;
        let max_disp_bits = slot.max_displacement_m.to_bits();
        let mut param_base = slot.param_base;
        if let Some(ov) = override_params
            && !ov.is_empty()
            && let Some(layout) = self.layouts.get(&slot.master_name)
            && layout.entries.iter().any(|p| ov.contains_key(&p.name))
        {
            self.override_rows.clear();
            self.override_rows.extend_from_slice(&slot.packed);
            world::materials::shader::patch_instance_params(
                layout, &mut self.override_rows, &slot.evaluated_params, ov, surface_slot,
            );
            param_base = self.own.alloc(&self.override_rows, self.packer.limit).unwrap_or(param_base);
        }
        debug_assert_ne!(param_base, 0);
        Some([master_id, param_base, flags, max_disp_bits])
    }

    /// Layers bound to the surface parameters of a resolved slot. The hooks sample them with
    /// `oe_sample`, so they are on screen wherever the piece is.
    pub fn surfaces(&self, master_id: u32, param_base: u32) -> impl Iterator<Item = u32> + '_ {
        let lanes = if param_base < FIRST_SLOT {
            &[][..]
        } else {
            self.surface_lanes.get(master_id as usize).map_or(&[][..], Vec::as_slice)
        };
        lanes.iter()
            .filter_map(move |&(row, lane)| self.row((param_base + row) as usize).map(|r| r[lane as usize].to_bits()))
            .filter(|&slot| slot < UNBOUND_SURFACE_SLOT)
    }

    /// Deterministic hash of the packed `[f32; 4]` parameter slice for
    /// `(master_id, param_base)`. Used by shadow cache stamping so changing
    /// WPO or custom-mask parameters invalidates cached shadow tiles/cascades.
    pub fn slot_hash(&self, master_id: u32, param_base: u32) -> u64 {
        let rows = self.master_row_counts.get(&master_id).copied().unwrap_or(0) as usize;
        let base = param_base as usize;
        if rows == 0 || base < FIRST_SLOT as usize {
            return u64::from(master_id);
        }
        let mut h: u64 = 0xcbf29ce484222325 ^ u64::from(master_id);
        for row in (base..base + rows).map_while(|i| self.row(i)) {
            for f in row {
                h ^= u64::from(f.to_bits());
                h = h.wrapping_mul(0x100000001b3);
            }
        }
        h
    }

}

impl CustomMaterials {
    /// Uploads the rows in use when enabled. Returns `true` when they needed a larger
    /// buffer: every bind group that holds the old one must be made again.
    #[must_use]
    pub fn upload(&mut self, device: &w::Device, queue: &w::Queue) -> bool {
        if !self.enabled {
            return false;
        }
        let bytes = match self.own.rows.len() {
            0 => self.packer.data.len() * ROW_BYTES,
            n => (self.own.from + n) * ROW_BYTES,
        };
        let grows = bytes as u64 > self.buffer.size();
        if grows {
            // Twice the room, so that a battle that builds up does this a few times and not on every frame
            let bytes = bytes.next_power_of_two().min(self.packer.limit * ROW_BYTES);
            self.buffer = crate::gpu::empty(device, "custom material params", self.buffer.usage(), bytes);
        }
        queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.packer.data));
        queue.write_buffer(&self.buffer, (self.own.from * ROW_BYTES) as u64, bytemuck::cast_slice(&self.own.rows));
        grows
    }

    #[cfg(test)]
    pub fn data(&self) -> Vec<[f32; 4]> {
        let mut all = self.packer.data.clone();
        all.resize(self.own.from.max(all.len()), [0.; 4]);
        all.extend(&self.own.rows);
        all
    }

    #[cfg(test)]
    pub fn cursor(&self) -> u32 {
        self.packer.data.len() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use world::materials::{MaterialAsset, MaterialInstance, ParamSpec};

    fn scalar_spec(default: f32) -> ParamSpec {
        ParamSpec {
            kind: ParamKind::Scalar,
            default: ParamValue::Scalar(default),
            min: None,
            max: None,
            description: None,
        }
    }

    #[test]
    fn borrowed_override_keys_deduplicate_by_bits_and_survive_scratch_reuse() {
        let mut own = Own::default();
        own.begin(4);
        let mut scratch = [[0., 1., 2., f32::from_bits(19)]];
        let first = own.alloc(&scratch, 1024).unwrap();
        scratch[0][0] = -0.;
        let second = own.alloc(&scratch, 1024).unwrap();
        assert_ne!(first, second);
        scratch[0][0] = 0.;
        assert_eq!(own.alloc(&scratch, 1024), Some(first));
        assert_eq!(own.known.len(), 2);
        assert_eq!(own.rows[1][0].to_bits(), (-0.0_f32).to_bits());

        let original = own.known.keys().find(|key| key[0][0] == (-0.0_f32).to_bits()).unwrap().as_ptr();
        let serial = own.sets[1].serial;
        for _ in 0..3 {
            own.begin(4);
            assert_eq!(own.alloc(&scratch, 1024), Some(first));
        }
        assert_eq!(own.known.len(), 1);
        assert_eq!(own.sets[1].spare.as_ptr(), original);
        scratch[0][0] = f32::from_bits(0x7fc0_1234);
        assert_eq!(own.alloc(&scratch, 1024), Some(second));
        assert_ne!(own.sets[1].serial, serial);
        assert_eq!(own.known.keys().find(|k| k[0][0] == 0x7fc0_1234).unwrap().as_ptr(), original);
        assert_eq!(own.alloc(&scratch, 1024), Some(second));
    }

    #[test]
    fn param_packer_deduplicates_identical_rows_and_isolates_slot_zero_and_zero_rows() {
        let limit = 3000;
        let mut packer = ParamPacker::new(limit);
        let row_a = [[0.25, 0.5, 0.75, 1.0], [1.0, 2.0, 3.0, 4.0]];
        // 5,000 identical allocations hash-cons into a single 2-row slice.
        for _ in 0..5_000 {
            assert_eq!(packer.alloc_rows(&row_a), Some(FIRST_SLOT));
        }
        assert_eq!(packer.data.len(), FIRST_SLOT as usize + 2);
        assert_eq!(packer.overflow_count, 0);

        // Fill every remaining row that the device could bind.
        let remaining = limit - packer.data.len();
        for i in 0..remaining {
            let base = packer.alloc_rows(&[[(i as f32) + 10.0, 0.0, 0.0, 0.0]]);
            assert_eq!(base, Some(FIRST_SLOT + 2 + i as u32));
        }
        assert_eq!(packer.data.len(), limit);
        // Existing identical rows still resolve cleanly even when the table is full.
        assert_eq!(packer.alloc_rows(&row_a), Some(FIRST_SLOT));
        // A new unique row overflows cleanly without overwriting slot 0 or the zero rows.
        assert_eq!(packer.alloc_rows(&[[99999.0, 1.0, 2.0, 3.0]]), None);
        assert_eq!(packer.overflow_count, 1);
        assert!(packer.data[..FIRST_SLOT as usize].iter().all(|row| *row == [0.0; 4]));
        // Paramless materials resolve to FALLBACK_ZERO_SLOT, never slot 0.
        assert_eq!(packer.alloc_rows(&[]), Some(FALLBACK_ZERO_SLOT));
    }

    #[test]
    fn prioritize_and_overflow_never_alias_terrain_header_slot_zero() {
        let mut project = world::fixtures::example();
        project.materials.insert(
            "m_ground".into(),
            MaterialAsset {
                params: BTreeMap::from([("v".into(), scalar_spec(7.0))]),
                surface: Some("var o = oe_surface(p); o.roughness = params.v; return o;".into()),
                ..Default::default()
            },
        );
        project.materials.insert(
            "m_prop".into(),
            MaterialAsset {
                params: BTreeMap::from([("v".into(), scalar_spec(42.0))]),
                surface: Some("var o = oe_surface(p); o.roughness = params.v; return o;".into()),
                ..Default::default()
            },
        );
        // Add 2,500 alphabetically earlier unused instances plus 1 late active scene instance.
        for i in 0..2_500usize {
            project.material_instances.insert(
                format!("a_unused_{i:04}"),
                MaterialInstance {
                    parent: "m_prop".into(),
                    params: BTreeMap::from([("v".into(), ParamValue::Scalar(100.0 + i as f32))]),
                    ..Default::default()
                },
            );
        }
        project.material_instances.insert(
            "z_active_hero".into(),
            MaterialInstance {
                parent: "m_prop".into(),
                params: BTreeMap::from([("v".into(), ParamValue::Scalar(0.3125))]),
                ..Default::default()
            },
        );
        project.scene.entities.push(
            serde_json::from_value(serde_json::json!({
                "id": "hero_box",
                "name": "Hero",
                "components": {
                    "Transform": {"translation": [0, 1, 0]},
                    "Visual": {"kind": "box", "material": "z_active_hero"}
                }
            }))
            .unwrap(),
        );
        let nav = world::Navigation::cook(&project);
        let state = world::State::start(&project, &nav, 1, 0).unwrap();

        let ids = collect_prioritized_ids(&project, Some(&state));
        let pos_hero = ids.iter().position(|&id| id == "z_active_hero").unwrap();
        let pos_unused = ids.iter().position(|&id| id == "a_unused_0000").unwrap();
        assert!(
            pos_hero < pos_unused,
            "scene-referenced z_active_hero ({pos_hero}) must pack before unused a_unused_0000 ({pos_unused})"
        );

        // Simulate full packing of all 2,503 materials and verify ZERO slot-0 aliasing.
        let layouts: BTreeMap<String, ParamLayout> = project
            .materials
            .iter()
            .map(|(k, m)| (k.clone(), layout_params(&m.params)))
            .collect();
        let mut packer = ParamPacker::new(MAX_MATERIAL_PARAMS_VEC4);
        let mut bases: BTreeMap<&str, u32> = BTreeMap::new();
        for id in ids {
            let resolved = resolve(&project, id).unwrap();
            let layout = &layouts[resolved.master_id];
            let values = state.named_material_params(id, resolved.master, &resolved.params, 1.0);
            let rows = pack_instance_params(layout, &values, |_| UNBOUND_SURFACE_SLOT);
            let base = match packer.alloc_rows(&rows) {
                Some(b) => b,
                None => bases
                    .get(resolved.master_id)
                    .copied()
                    .filter(|&b| b >= FIRST_SLOT)
                    .unwrap_or(FALLBACK_ZERO_SLOT),
            };
            assert_ne!(base, 0, "material {id} must never alias terrain header slot 0");
            bases.insert(id, base);
        }
        // Active hero material got its exact unique parameter value, not evicted by unused instances.
        let hero_base = bases["z_active_hero"] as usize;
        assert!(hero_base >= FIRST_SLOT as usize);
        assert!((packer.data[hero_base][0] - 0.3125).abs() < 1e-6);
        // Overflowing unused instances inherited master m_prop's valid default row, never slot 0.
        assert!(packer.overflow_count > 0);
        let master_base = bases["m_prop"];
        assert_eq!(bases["a_unused_2499"], master_base);
        // The zero rows remain clean.
        assert!(packer.data[..FIRST_SLOT as usize].iter().all(|row| *row == [0.0; 4]));

        // A frame notices that they don't fit and starts over with those in use.
        let Some((device, _)) = crate::test_card::device() else { return };
        let mut custom = CustomMaterials::new(&device, &project);
        let real = std::mem::replace(&mut custom.packer.limit, MAX_MATERIAL_PARAMS_VEC4);
        custom.begin_frame_with(&project, &state, 1.0, |_| UNBOUND_SURFACE_SLOT);
        assert!(custom.crowded);
        let base = custom.static_slots["z_active_hero"].param_base as usize;
        assert!((custom.packer.data[base][0] - 0.3125).abs() < 1e-6);
        // With what the device can really bind, all of them fit.
        custom.packer.limit = real;
        custom.refresh(&project);
        custom.begin_frame_with(&project, &state, 1.0, |_| UNBOUND_SURFACE_SLOT);
        assert!(!custom.crowded);
        let base = custom.static_slots["z_active_hero"].param_base as usize;
        assert!((custom.packer.data[base][0] - 0.3125).abs() < 1e-6);
    }
}
