//! Native cloth component records loaded from `Entity.components.plugin_data`
//! from `Entity.components.plugin_data["cloth.*"]`.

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

pub const VERTS: usize = 96;

#[derive(Clone, Debug)]
pub struct Surface {
    pub version: u32,
    pub topology: u32,
    pub binding: u32,
    pub vertices: u32,
    pub triangles: u32,
    pub edges: u32,
    pub bends: u32,
    pub rest: [[f32; 3]; VERTS],
    pub uv: [[f32; 2]; VERTS],
    pub faces: [u32; 480],
    pub links: [u32; 512],
    pub hinges: [u32; 896],
    pub directions: [[f32; 2]; 256],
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

impl Default for Surface {
    fn default() -> Self {
        Self {
            version: 0,
            topology: 0,
            binding: 0,
            vertices: 0,
            triangles: 0,
            edges: 0,
            bends: 0,
            rest: [[0.0; 3]; VERTS],
            uv: [[0.0; 2]; VERTS],
            faces: [0; 480],
            links: [0; 512],
            hinges: [0; 896],
            directions: [[0.0; 2]; 256],
            active: false,
            authority: false,
            substeps: 0,
            iterations: 0,
            self_contact: false,
            continuous: false,
            scene_contact: false,
            contact_budget: 0,
            collision_group: 0,
            collision_mask: 0,
            quality: 0,
            teleport: 0.0,
            lift: 0.0,
            overlay: 0,
            rebase: [0.0; 3],
            return_impulse: 0.0,
        }
    }
}

impl From<&SurfaceComponent> for Surface {
    fn from(src: &SurfaceComponent) -> Self {
        let mut out = Self {
            version: src.version,
            topology: src.topology,
            binding: src.binding,
            vertices: src.vertices,
            triangles: src.triangles,
            edges: src.edges,
            bends: src.bends,
            rest: [[0.0; 3]; VERTS],
            uv: [[0.0; 2]; VERTS],
            faces: [0; 480],
            links: [0; 512],
            hinges: [0; 896],
            directions: [[1.0, 0.0]; 256],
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
        };
        let n_rest = src.rest.len().min(out.rest.len());
        out.rest[..n_rest].copy_from_slice(&src.rest[..n_rest]);
        let n_uv = src.uv.len().min(out.uv.len());
        out.uv[..n_uv].copy_from_slice(&src.uv[..n_uv]);
        let n_faces = src.faces.len().min(out.faces.len());
        out.faces[..n_faces].copy_from_slice(&src.faces[..n_faces]);
        let n_links = src.links.len().min(out.links.len());
        out.links[..n_links].copy_from_slice(&src.links[..n_links]);
        let n_hinges = src.hinges.len().min(out.hinges.len());
        out.hinges[..n_hinges].copy_from_slice(&src.hinges[..n_hinges]);
        let n_dir = src.directions.len().min(out.directions.len());
        out.directions[..n_dir].copy_from_slice(&src.directions[..n_dir]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct Textile {
    pub fabric: [[f32; 4]; VERTS],
    pub mass: [f32; VERTS],
    pub compliance: [[f32; 4]; 256],
    pub bend: [f32; 224],
    pub grain: [[f32; 2]; 256],
    pub region: [u32; VERTS],
    pub edge_group: [u32; 256],
}

impl Default for Textile {
    fn default() -> Self {
        Self {
            fabric: [[0.0; 4]; VERTS],
            mass: [0.0; VERTS],
            compliance: [[0.0; 4]; 256],
            bend: [0.0; 224],
            grain: [[1.0, 0.0]; 256],
            region: [0; VERTS],
            edge_group: [0; 256],
        }
    }
}

impl From<&TextileComponent> for Textile {
    fn from(src: &TextileComponent) -> Self {
        let mut out = Self::default();
        let n = src.fabric.len().min(out.fabric.len());
        out.fabric[..n].copy_from_slice(&src.fabric[..n]);
        let n = src.mass.len().min(out.mass.len());
        out.mass[..n].copy_from_slice(&src.mass[..n]);
        let n = src.compliance.len().min(out.compliance.len());
        out.compliance[..n].copy_from_slice(&src.compliance[..n]);
        let n = src.bend.len().min(out.bend.len());
        out.bend[..n].copy_from_slice(&src.bend[..n]);
        let n = src.grain.len().min(out.grain.len());
        out.grain[..n].copy_from_slice(&src.grain[..n]);
        let n = src.region.len().min(out.region.len());
        out.region[..n].copy_from_slice(&src.region[..n]);
        let n = src.edge_group.len().min(out.edge_group.len());
        out.edge_group[..n].copy_from_slice(&src.edge_group[..n]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct Anchors {
    pub count: u32,
    pub ids: [u32; 16],
    pub targets: [Option<String>; 16],
    pub spaces: [u32; 16],
    pub nodes: [u32; 16],
    pub parts: [u32; 16],
    pub assets: [u32; 16],
    pub mesh_words: [u32; 128],
    pub modes: [u32; 16],
    pub auto: [bool; 16],
    pub params: [[f32; 4]; 16],
    pub slots: [u32; VERTS],
    pub local: [[f32; 3]; VERTS],
    pub normal: [[f32; 3]; VERTS],
    pub weight: [f32; VERTS],
}

impl Default for Anchors {
    fn default() -> Self {
        Self {
            count: 0,
            ids: [0; 16],
            targets: std::array::from_fn(|_| None),
            spaces: [0; 16],
            nodes: [0; 16],
            parts: [0; 16],
            assets: [0; 16],
            mesh_words: [0; 128],
            modes: [0; 16],
            auto: [false; 16],
            params: [[0.0; 4]; 16],
            slots: [0; VERTS],
            local: [[0.0; 3]; VERTS],
            normal: [[0.0, 0.0, 1.0]; VERTS],
            weight: [0.0; VERTS],
        }
    }
}

impl From<&AnchorsComponent> for Anchors {
    fn from(src: &AnchorsComponent) -> Self {
        let mut out = Self::default();
        out.count = src.count.min(16);
        let n = src.ids.len().min(16);
        out.ids[..n].copy_from_slice(&src.ids[..n]);
        for (i, t) in src.targets.iter().take(16).enumerate() {
            out.targets[i] = t.clone();
        }
        let n = src.spaces.len().min(16);
        out.spaces[..n].copy_from_slice(&src.spaces[..n]);
        let n = src.nodes.len().min(16);
        out.nodes[..n].copy_from_slice(&src.nodes[..n]);
        let n = src.parts.len().min(16);
        out.parts[..n].copy_from_slice(&src.parts[..n]);
        let n = src.assets.len().min(16);
        out.assets[..n].copy_from_slice(&src.assets[..n]);
        let n = src.mesh_words.len().min(128);
        out.mesh_words[..n].copy_from_slice(&src.mesh_words[..n]);
        let n = src.modes.len().min(16);
        out.modes[..n].copy_from_slice(&src.modes[..n]);
        let n = src.auto.len().min(16);
        out.auto[..n].copy_from_slice(&src.auto[..n]);
        let n = src.params.len().min(16);
        out.params[..n].copy_from_slice(&src.params[..n]);
        let n = src.slots.len().min(VERTS);
        out.slots[..n].copy_from_slice(&src.slots[..n]);
        let n = src.local.len().min(VERTS);
        out.local[..n].copy_from_slice(&src.local[..n]);
        let n = src.normal.len().min(VERTS);
        out.normal[..n].copy_from_slice(&src.normal[..n]);
        let n = src.weight.len().min(VERTS);
        out.weight[..n].copy_from_slice(&src.weight[..n]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct Stitches {
    pub count: u32,
    pub seam: [u32; 64],
    pub segment: [u32; 64],
    pub pairs: [u32; 128],
    pub compliance: [f32; 64],
    pub load: [f32; 64],
    pub duration: [u32; 64],
}

impl Default for Stitches {
    fn default() -> Self {
        Self {
            count: 0,
            seam: [0; 64],
            segment: [0; 64],
            pairs: [0; 128],
            compliance: [0.0; 64],
            load: [0.0; 64],
            duration: [0; 64],
        }
    }
}

impl From<&StitchesComponent> for Stitches {
    fn from(src: &StitchesComponent) -> Self {
        let mut out = Self::default();
        out.count = src.count.min(64);
        let n = src.seam.len().min(64);
        out.seam[..n].copy_from_slice(&src.seam[..n]);
        let n = src.segment.len().min(64);
        out.segment[..n].copy_from_slice(&src.segment[..n]);
        let n = src.pairs.len().min(128);
        out.pairs[..n].copy_from_slice(&src.pairs[..n]);
        let n = src.compliance.len().min(64);
        out.compliance[..n].copy_from_slice(&src.compliance[..n]);
        let n = src.load.len().min(64);
        out.load[..n].copy_from_slice(&src.load[..n]);
        let n = src.duration.len().min(64);
        out.duration[..n].copy_from_slice(&src.duration[..n]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct Scatter {
    pub slot: u32,
    pub count: u32,
    pub map: [u32; 512],
}

impl Default for Scatter {
    fn default() -> Self {
        Self {
            slot: 0,
            count: 0,
            map: [0; 512],
        }
    }
}

impl From<&ScatterComponent> for Scatter {
    fn from(src: &ScatterComponent) -> Self {
        let mut out = Self {
            slot: src.slot,
            count: src.count.min(512),
            map: [0; 512],
        };
        let n = src.map.len().min(512);
        out.map[..n].copy_from_slice(&src.map[..n]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct Playback {
    pub enabled: bool,
    pub solver: u32,
    pub topology: u32,
    pub binding: u32,
    pub sample_tick: u32,
    pub origin: [f32; 3],
    pub previous_origin: [f32; 3],
    pub current: [[f32; 3]; VERTS],
    pub previous: [[f32; 3]; VERTS],
    pub wind: [f32; 3],
    pub pressure: f32,
    pub pinned: [u32; VERTS],
    pub events: u32,
    pub discontinuity: bool,
    pub opened: [u32; 2],
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            enabled: false,
            solver: 0,
            topology: 0,
            binding: 0,
            sample_tick: 0,
            origin: [0.0; 3],
            previous_origin: [0.0; 3],
            current: [[0.0; 3]; VERTS],
            previous: [[0.0; 3]; VERTS],
            wind: [0.0; 3],
            pressure: 0.0,
            pinned: [0; VERTS],
            events: 0,
            discontinuity: false,
            opened: [0; 2],
        }
    }
}

impl From<&PlaybackComponent> for Playback {
    fn from(src: &PlaybackComponent) -> Self {
        let mut out = Self {
            enabled: src.enabled,
            solver: src.solver,
            topology: src.topology,
            binding: src.binding,
            sample_tick: src.sample_tick,
            origin: src.origin,
            previous_origin: src.previous_origin,
            current: [[0.0; 3]; VERTS],
            previous: [[0.0; 3]; VERTS],
            wind: src.wind,
            pressure: src.pressure,
            pinned: [0; VERTS],
            events: src.events,
            discontinuity: src.discontinuity,
            opened: src.opened,
        };
        let n = src.current.len().min(VERTS);
        out.current[..n].copy_from_slice(&src.current[..n]);
        let n = src.previous.len().min(VERTS);
        out.previous[..n].copy_from_slice(&src.previous[..n]);
        for (i, &p) in src.pinned.iter().take(VERTS).enumerate() {
            out.pinned[i] = u32::from(p);
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct Render {
    pub vertices: u32,
    pub triangles: u32,
    pub uv: [[f32; 2]; 512],
    pub map_a: [[f32; 4]; 256],
    pub map_b: [[f32; 4]; 256],
    pub faces: [u32; 768],
}

impl Default for Render {
    fn default() -> Self {
        Self {
            vertices: 0,
            triangles: 0,
            uv: [[0.0; 2]; 512],
            map_a: [[0.0; 4]; 256],
            map_b: [[0.0; 4]; 256],
            faces: [0; 768],
        }
    }
}

impl From<&RenderComponent> for Render {
    fn from(src: &RenderComponent) -> Self {
        let mut out = Self {
            vertices: src.vertices.min(512),
            triangles: src.triangles.min(768),
            ..Self::default()
        };
        let n = src.uv.len().min(512);
        out.uv[..n].copy_from_slice(&src.uv[..n]);
        let n = src.map_a.len().min(256);
        out.map_a[..n].copy_from_slice(&src.map_a[..n]);
        let n = src.map_b.len().min(256);
        out.map_b[..n].copy_from_slice(&src.map_b[..n]);
        let n = src.faces.len().min(768);
        out.faces[..n].copy_from_slice(&src.faces[..n]);
        out
    }
}

#[derive(Clone, Debug)]
pub struct EdgeCurvesData {
    pub topology: u32,
    pub vertices: u32,
    pub amount: f32,
    pub map: [u32; 512],
}

impl Default for EdgeCurvesData {
    fn default() -> Self {
        Self {
            topology: 0,
            vertices: 0,
            amount: 0.0,
            map: [0; 512],
        }
    }
}

impl From<&EdgeCurvesComponent> for EdgeCurvesData {
    fn from(src: &EdgeCurvesComponent) -> Self {
        let mut out = Self {
            topology: src.topology,
            vertices: src.vertices,
            amount: src.amount,
            map: [0; 512],
        };
        let n = src.map.len().min(512);
        out.map[..n].copy_from_slice(&src.map[..n]);
        out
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
        crate::levels::validate(self, &mut d)?;
        d.edge_curves = if d.display > 0 {
            self.lower_edge_curves.clone()
        } else {
            self.edge_curves.clone()
        };
        Ok(d)
    }
}
