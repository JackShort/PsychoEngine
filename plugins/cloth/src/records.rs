//! Native cloth component records loaded from `Entity.components.plugin_data`
//! (`Entity.components.plugin_data["cloth.*"]`) with dynamic `Vec`-backed storage
//! (removing legacy fixed `VERTS = 96` and per-sheet mesh array ceilings).

use crate::schema::{
    AnchorsComponent, EdgeCurvesComponent, EmblemComponent, FabricComponent, GarmentComponent,
    GarmentSetComponent, PlaybackComponent, QualityRangeComponent, ReactionBodyComponent,
    RenderComponent, ScatterComponent, StitchesComponent, SupportStartComponent, SurfaceComponent,
    TextileComponent, WardrobeComponent, read_entity_component_raw,
};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use world::plugin::shift_place;
use world::{Entity, Result};

#[derive(Clone, Debug, Default)]
pub struct Surface {
    pub version: u32,
    pub topology: u32,
    pub binding: u32,
    pub vertices: u32,
    pub triangles: u32,
    pub edges: u32,
    pub bends: u32,
    pub rest: Vec<[f32; 3]>,
    pub uv: Vec<[f32; 2]>,
    pub faces: Vec<u32>,
    pub links: Vec<u32>,
    pub hinges: Vec<u32>,
    pub directions: Vec<[f32; 2]>,
    pub active: bool,
    pub authority: bool,
    pub substeps: u32,
    pub iterations: u32,
    pub self_contact: bool,
    pub continuous: bool,
    pub scene_contact: bool,
    pub contact_budget: u32,
    pub collision_group: u32,
    pub collision_mask: u32,
    pub quality: u32,
    pub teleport: f32,
    pub lift: f32,
    pub overlay: u32,
    pub rebase: [f32; 3],
    pub return_impulse: f32,
}

impl From<&SurfaceComponent> for Surface {
    fn from(src: &SurfaceComponent) -> Self {
        let mut directions = src.directions.clone();
        let edges = src.edges as usize;
        if directions.len() < edges {
            directions.resize(edges, [1.0, 0.0]);
        }
        Self {
            version: src.version,
            topology: src.topology,
            binding: src.binding,
            vertices: src.vertices,
            triangles: src.triangles,
            edges: src.edges,
            bends: src.bends,
            rest: src.rest.clone(),
            uv: src.uv.clone(),
            faces: src.faces.clone(),
            links: src.links.clone(),
            hinges: src.hinges.clone(),
            directions,
            active: src.active,
            authority: src.authority,
            substeps: src.substeps,
            iterations: src.iterations,
            self_contact: src.self_contact,
            continuous: src.continuous,
            scene_contact: src.scene_contact,
            contact_budget: src.contact_budget,
            collision_group: src.collision_group,
            collision_mask: src.collision_mask,
            quality: src.quality,
            teleport: src.teleport,
            lift: src.lift,
            overlay: src.overlay,
            rebase: src.rebase,
            return_impulse: src.return_impulse,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Textile {
    pub fabric: Vec<[f32; 4]>,
    pub mass: Vec<f32>,
    pub compliance: Vec<[f32; 4]>,
    pub bend: Vec<f32>,
    pub grain: Vec<[f32; 2]>,
    pub region: Vec<u32>,
    pub edge_group: Vec<u32>,
}

impl From<&TextileComponent> for Textile {
    fn from(src: &TextileComponent) -> Self {
        Self {
            fabric: src.fabric.clone(),
            mass: src.mass.clone(),
            compliance: src.compliance.clone(),
            bend: src.bend.clone(),
            grain: src.grain.clone(),
            region: src.region.clone(),
            edge_group: src.edge_group.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Anchors {
    pub count: u32,
    pub ids: Vec<u32>,
    pub targets: Vec<Option<String>>,
    pub spaces: Vec<u32>,
    pub nodes: Vec<u32>,
    pub parts: Vec<u32>,
    pub assets: Vec<u32>,
    pub mesh_words: Vec<u32>,
    pub modes: Vec<u32>,
    pub auto: Vec<bool>,
    pub params: Vec<[f32; 4]>,
    pub slots: Vec<u32>,
    pub local: Vec<[f32; 3]>,
    pub normal: Vec<[f32; 3]>,
    pub weight: Vec<f32>,
}

impl From<&AnchorsComponent> for Anchors {
    fn from(src: &AnchorsComponent) -> Self {
        Self {
            count: src.count,
            ids: src.ids.clone(),
            targets: src.targets.clone(),
            spaces: src.spaces.clone(),
            nodes: src.nodes.clone(),
            parts: src.parts.clone(),
            assets: src.assets.clone(),
            mesh_words: src.mesh_words.clone(),
            modes: src.modes.clone(),
            auto: src.auto.clone(),
            params: src.params.clone(),
            slots: src.slots.clone(),
            local: src.local.clone(),
            normal: src.normal.clone(),
            weight: src.weight.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stitches {
    pub count: u32,
    pub seam: Vec<u32>,
    pub segment: Vec<u32>,
    pub pairs: Vec<u32>,
    pub compliance: Vec<f32>,
    pub load: Vec<f32>,
    pub duration: Vec<u32>,
}

impl From<&StitchesComponent> for Stitches {
    fn from(src: &StitchesComponent) -> Self {
        Self {
            count: src.count,
            seam: src.seam.clone(),
            segment: src.segment.clone(),
            pairs: src.pairs.clone(),
            compliance: src.compliance.clone(),
            load: src.load.clone(),
            duration: src.duration.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Scatter {
    pub slot: u32,
    pub count: u32,
    pub map: Vec<u32>,
}

impl From<&ScatterComponent> for Scatter {
    fn from(src: &ScatterComponent) -> Self {
        Self {
            slot: src.slot,
            count: src.count,
            map: src.map.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Playback {
    pub enabled: bool,
    pub solver: u32,
    pub topology: u32,
    pub binding: u32,
    pub sample_tick: u32,
    pub origin: [f32; 3],
    pub previous_origin: [f32; 3],
    pub current: Vec<[f32; 3]>,
    pub previous: Vec<[f32; 3]>,
    pub wind: [f32; 3],
    pub pressure: f32,
    pub pinned: Vec<u32>,
    pub events: u32,
    pub discontinuity: bool,
    pub opened: Vec<u32>,
}

impl From<&PlaybackComponent> for Playback {
    fn from(src: &PlaybackComponent) -> Self {
        Self {
            enabled: src.enabled,
            solver: src.solver,
            topology: src.topology,
            binding: src.binding,
            sample_tick: src.sample_tick,
            origin: src.origin,
            previous_origin: src.previous_origin,
            current: src.current.clone(),
            previous: src.previous.clone(),
            wind: src.wind,
            pressure: src.pressure,
            pinned: src.pinned.iter().map(|&p| u32::from(p)).collect(),
            events: src.events,
            discontinuity: src.discontinuity,
            opened: src.opened.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Render {
    pub vertices: u32,
    pub triangles: u32,
    pub uv: Vec<[f32; 2]>,
    /// Unified per-render-vertex barycentric mapping (`[tri, b, c, offset]`).
    pub map: Vec<[f32; 4]>,
    /// Unpacked 32-bit render triangle vertex indices (`3 * triangles`),
    /// supporting arbitrarily large render vertex counts without 10-bit packing limits.
    pub face_indices: Vec<u32>,
    /// Optional explicit 32-bit display triangle vertex triples (`[a, b, c]`) used when
    /// `QualityRange.reconstruct > 0` (arbitrary vertex counts up to `SAFE_MAX_COUNT`).
    pub display_faces: Vec<[u32; 3]>,
}

impl From<&RenderComponent> for Render {
    fn from(src: &RenderComponent) -> Self {
        let mut map = src.map_a.clone();
        if !src.map_b.is_empty() {
            if map.len() < 256 {
                map.resize(256, [0.0; 4]);
            }
            map.extend_from_slice(&src.map_b);
        }
        let face_indices = if !src.indices.is_empty() {
            src.indices.clone()
        } else {
            let tri_count = (src.triangles as usize).min(src.faces.len());
            let mut out = Vec::with_capacity(tri_count * 3);
            for &abc in &src.faces[..tri_count] {
                out.push(abc & 1023);
                out.push((abc >> 10) & 1023);
                out.push(abc >> 20);
            }
            out
        };
        Self {
            vertices: src.vertices,
            triangles: src.triangles,
            uv: src.uv.clone(),
            map,
            face_indices,
            display_faces: src.display_faces.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EdgeCurvesData {
    pub topology: u32,
    pub vertices: u32,
    pub amount: f32,
    pub map: Vec<u32>,
}

impl From<&EdgeCurvesComponent> for EdgeCurvesData {
    fn from(src: &EdgeCurvesComponent) -> Self {
        Self {
            topology: src.topology,
            vertices: src.vertices,
            amount: src.amount,
            map: src.map.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClipFrameData {
    pub enabled: bool,
    pub words: Vec<u32>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClipMotionData {
    pub before: u32,
    pub after: u32,
    pub velocity: Vec<[f32; 3]>,
}

/// Complete resolved indexed-surface input bundle for one tick.
#[derive(Clone, Debug, Default)]
pub struct Data {
    /// How far the origin of a streamed world has moved since the level opened.
    pub frame: Vec3,
    pub small: bool,
    pub level: u32,
    pub display: u32,
    pub distant: bool,
    pub capture: bool,
    pub surface: Box<Surface>,
    pub textile: Box<Textile>,
    pub anchors: Box<Anchors>,
    pub stitches: Box<Stitches>,
    pub scatter: Box<Scatter>,
    pub playback: Box<Playback>,
    pub render: Box<Render>,
    pub edge_curves: Option<EdgeCurvesData>,
    pub emblem: Option<[u32; 32]>,
}

impl Data {
    /// Move the authored places along with the origin of a streamed world.
    pub fn enter(&mut self, frame: Vec3) {
        self.frame = frame;
        let by = frame.to_array();
        shift_place(&mut self.surface.rebase, by.map(|v| -v));
        shift_place(&mut self.playback.origin, by);
        shift_place(&mut self.playback.previous_origin, by);
    }

    /// Ensure optional and default-padded arrays match active mesh element counts
    /// without truncating authored data or hiding missing required geometry.
    pub fn normalize_sizes(&mut self) {
        let n = self.surface.vertices as usize;
        let edges = self.surface.edges as usize;
        let mounts = self.anchors.count as usize;
        let seams = self.stitches.count as usize;
        let rv = self.render.vertices as usize;
        let scatter_n = self.scatter.count as usize;

        if self.surface.directions.len() < edges {
            self.surface.directions.resize(edges, [1.0, 0.0]);
        }
        if self.textile.grain.len() < edges {
            self.textile.grain.resize(edges, [1.0, 0.0]);
        }
        if self.textile.region.len() < n {
            self.textile.region.resize(n, 0);
        }
        if self.textile.edge_group.len() < edges {
            self.textile.edge_group.resize(edges, 0);
        }

        let a = &mut self.anchors;
        if a.ids.len() < mounts {
            a.ids.resize(mounts, 0);
        }
        if a.targets.len() < mounts {
            a.targets.resize(mounts, None);
        }
        if a.spaces.len() < mounts {
            a.spaces.resize(mounts, 0);
        }
        if a.nodes.len() < mounts {
            a.nodes.resize(mounts, 0);
        }
        if a.parts.len() < mounts {
            a.parts.resize(mounts, 0);
        }
        if a.assets.len() < mounts {
            a.assets.resize(mounts, 0);
        }
        if a.mesh_words.len() < mounts.saturating_mul(8) {
            a.mesh_words.resize(mounts.saturating_mul(8), 0);
        }
        if a.modes.len() < mounts {
            a.modes.resize(mounts, 0);
        }
        if a.auto.len() < mounts {
            a.auto.resize(mounts, false);
        }
        if a.params.len() < mounts {
            a.params.resize(mounts, [0.0; 4]);
        }
        if a.slots.len() < n {
            a.slots.resize(n, 0);
        }
        if a.local.len() < n {
            a.local.resize(n, [0.0; 3]);
        }
        if a.normal.len() < n {
            a.normal.resize(n, [0.0, 0.0, 1.0]);
        }
        if a.weight.len() < n {
            a.weight.resize(n, 0.0);
        }

        let st = &mut self.stitches;
        if st.seam.len() < seams {
            st.seam.resize(seams, 0);
        }
        if st.segment.len() < seams {
            st.segment.resize(seams, 0);
        }
        if st.pairs.len() < seams.saturating_mul(2) {
            st.pairs.resize(seams.saturating_mul(2), 0);
        }
        if st.compliance.len() < seams {
            st.compliance.resize(seams, 0.0);
        }
        if st.load.len() < seams {
            st.load.resize(seams, 0.0);
        }
        if st.duration.len() < seams {
            st.duration.resize(seams, 0);
        }

        if self.scatter.map.len() < scatter_n {
            self.scatter.map.resize(scatter_n, 0);
        }

        let pb = &mut self.playback;
        if pb.current.len() < n {
            pb.current.resize(n, [0.0; 3]);
        }
        if pb.previous.len() < n {
            pb.previous.resize(n, [0.0; 3]);
        }
        if pb.pinned.len() < n {
            pb.pinned.resize(n, 0);
        }
        let open_words = seams.div_ceil(32).max(2);
        if pb.opened.len() < open_words {
            pb.opened.resize(open_words, 0);
        }

        if self.render.uv.len() < rv {
            self.render.uv.resize(rv, [0.0; 2]);
        }
    }
}

/// All authored cloth components belonging to one scene entity (loaded once on `init`
/// and updated cleanly by runtime commands like `activate` / `setDistance`).
#[derive(Clone, Debug, Default)]
pub struct EntityClothRecords {
    pub fabric: Option<FabricComponent>,
    pub reaction_accept: bool,
    pub is_mini: bool,
    pub surface: Option<Box<Surface>>,
    pub textile: Option<Box<Textile>>,
    pub render: Option<Box<Render>>,
    pub anchors: Option<Box<Anchors>>,
    pub stitches: Option<Box<Stitches>>,
    pub lower_surface: Option<Box<Surface>>,
    pub lower_textile: Option<Box<Textile>>,
    pub lower_render: Option<Box<Render>>,
    pub lower_anchors: Option<Box<Anchors>>,
    pub lower_stitches: Option<Box<Stitches>>,
    pub scatter: Option<Box<Scatter>>,
    pub playback: Option<Box<Playback>>,
    pub quality_range: Option<QualityRangeComponent>,
    pub edge_curves: Option<EdgeCurvesData>,
    pub lower_edge_curves: Option<EdgeCurvesData>,
    pub emblem: Option<[u32; 32]>,
    pub support_start: Option<SupportStartComponent>,
    pub clip_frame: Option<ClipFrameData>,
    pub clip_motion: Option<ClipMotionData>,
    pub garment: Option<GarmentComponent>,
    pub wardrobe: Option<WardrobeComponent>,
    pub garment_set: Option<GarmentSetComponent>,
}

#[inline(never)]
fn box_from<'a, T, U>(src: &'a T, f: impl FnOnce(&'a T) -> U) -> Box<U> {
    Box::new(f(src))
}

impl EntityClothRecords {
    pub fn has_indexed_surface(&self) -> bool {
        self.surface.is_some()
    }

    pub fn from_entity(entity: &Entity) -> Result<Option<Self>> {
        let mut rec = Self::default();
        let mut any = false;

        if let Some(raw) = read_entity_component_raw(entity, "Fabric") {
            let comp: FabricComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Fabric: {e}", entity.id))?;
            comp.validate()?;
            rec.fabric = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "ReactionBody") {
            let comp: ReactionBodyComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.ReactionBody: {e}", entity.id))?;
            rec.reaction_accept = comp.accept;
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Surface") {
            let comp: SurfaceComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Surface: {e}", entity.id))?;
            rec.surface = Some(box_from(&comp, Surface::from));
            rec.is_mini = false;
            any = true;
        } else if let Some(raw) = read_entity_component_raw(entity, "MiniSurface") {
            let comp: SurfaceComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.MiniSurface: {e}", entity.id))?;
            rec.surface = Some(box_from(&comp, Surface::from));
            rec.is_mini = true;
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Textile")
            .or_else(|| read_entity_component_raw(entity, "MiniTextile"))
        {
            let comp: TextileComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Textile: {e}", entity.id))?;
            rec.textile = Some(box_from(&comp, Textile::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Render")
            .or_else(|| read_entity_component_raw(entity, "MiniRender"))
        {
            let comp: RenderComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Render: {e}", entity.id))?;
            rec.render = Some(box_from(&comp, Render::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Anchors")
            .or_else(|| read_entity_component_raw(entity, "MiniAnchors"))
        {
            let comp: AnchorsComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Anchors: {e}", entity.id))?;
            rec.anchors = Some(box_from(&comp, Anchors::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Stitches")
            .or_else(|| read_entity_component_raw(entity, "MiniStitches"))
        {
            let comp: StitchesComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Stitches: {e}", entity.id))?;
            rec.stitches = Some(box_from(&comp, Stitches::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerSurface") {
            let comp: SurfaceComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerSurface: {e}", entity.id))?;
            rec.lower_surface = Some(box_from(&comp, Surface::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerTextile") {
            let comp: TextileComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerTextile: {e}", entity.id))?;
            rec.lower_textile = Some(box_from(&comp, Textile::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerRender") {
            let comp: RenderComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerRender: {e}", entity.id))?;
            rec.lower_render = Some(box_from(&comp, Render::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerAnchors") {
            let comp: AnchorsComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerAnchors: {e}", entity.id))?;
            rec.lower_anchors = Some(box_from(&comp, Anchors::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerStitches") {
            let comp: StitchesComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerStitches: {e}", entity.id))?;
            rec.lower_stitches = Some(box_from(&comp, Stitches::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Scatter") {
            let comp: ScatterComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Scatter: {e}", entity.id))?;
            rec.scatter = Some(box_from(&comp, Scatter::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Playback") {
            let comp: PlaybackComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Playback: {e}", entity.id))?;
            rec.playback = Some(box_from(&comp, Playback::from));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "QualityRange") {
            let comp: QualityRangeComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.QualityRange: {e}", entity.id))?;
            rec.quality_range = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "EdgeCurves") {
            let comp: EdgeCurvesComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.EdgeCurves: {e}", entity.id))?;
            rec.edge_curves = Some(EdgeCurvesData::from(&comp));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "LowerEdgeCurves") {
            let comp: EdgeCurvesComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.LowerEdgeCurves: {e}", entity.id))?;
            rec.lower_edge_curves = Some(EdgeCurvesData::from(&comp));
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Emblem") {
            let comp: EmblemComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Emblem: {e}", entity.id))?;
            let mut rows = [0u32; 32];
            let n = comp.rows.len().min(32);
            rows[..n].copy_from_slice(&comp.rows[..n]);
            rec.emblem = Some(rows);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "SupportStart") {
            let comp: SupportStartComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.SupportStart: {e}", entity.id))?;
            rec.support_start = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "ClipFrame") {
            let comp: ClipFrameData = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.ClipFrame: {e}", entity.id))?;
            rec.clip_frame = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "ClipMotion") {
            let comp: ClipMotionData = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.ClipMotion: {e}", entity.id))?;
            rec.clip_motion = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Garment") {
            let comp: GarmentComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Garment: {e}", entity.id))?;
            comp.validate()?;
            rec.garment = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "Wardrobe") {
            let comp: WardrobeComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.Wardrobe: {e}", entity.id))?;
            comp.validate()?;
            rec.wardrobe = Some(comp);
            any = true;
        }
        if let Some(raw) = read_entity_component_raw(entity, "GarmentSet") {
            let comp: GarmentSetComponent = world::parse_json_value(raw)
                .map_err(|e| format!("entity {} cloth.GarmentSet: {e}", entity.id))?;
            comp.validate()?;
            rec.garment_set = Some(comp);
            any = true;
        }

        Ok(any.then_some(rec))
    }

    /// Resolve a `Data` snapshot for an indexed sheet entity (selecting upper or lower LOD tier).
    pub fn load_data(&self, resolving: bool) -> Result<Data> {
        let mut d = Data::default();
        d.level = crate::levels::select(self.quality_range.as_ref(), resolving)?;
        if d.level == 2 {
            let (Some(surf), Some(tex), Some(ren)) = (
                self.lower_surface.as_ref(),
                self.lower_textile.as_ref(),
                self.lower_render.as_ref(),
            ) else {
                return Err("cloth LowerSurface/LowerTextile/LowerRender missing for quality tier 2".into());
            };
            d.surface = surf.clone();
            d.textile = tex.clone();
            d.render = ren.clone();
            if let Some(a) = &self.lower_anchors {
                d.anchors = a.clone();
            }
            if let Some(st) = &self.lower_stitches {
                d.stitches = st.clone();
            }
            if let Some(upper) = &self.surface {
                d.surface.active = upper.active;
                d.surface.rebase = upper.rebase;
            }
        } else {
            let (Some(surf), Some(tex), Some(ren)) = (
                self.surface.as_ref(),
                self.textile.as_ref(),
                self.render.as_ref(),
            ) else {
                return Err("cloth indexed sheet requires Surface, Textile, and Render records".into());
            };
            d.surface = surf.clone();
            d.textile = tex.clone();
            d.render = ren.clone();
            d.small = self.is_mini;
            if let Some(a) = &self.anchors {
                d.anchors = a.clone();
            }
            if let Some(st) = &self.stitches {
                d.stitches = st.clone();
            }
        }
        if let Some(sc) = &self.scatter {
            d.scatter = sc.clone();
        }
        if let Some(pb) = &self.playback {
            d.playback = pb.clone();
        }
        d.emblem = self.emblem;
        d.normalize_sizes();
        crate::levels::validate(self, &mut d)?;
        d.edge_curves = if d.display > 0 {
            self.lower_edge_curves.clone()
        } else {
            self.edge_curves.clone()
        };
        Ok(d)
    }
}
