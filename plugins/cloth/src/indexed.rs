//! Indexed triangle-mesh cloth instance state, validation, dynamic variable-length
//! GPU packet packing, and multi-sheet stepping (unconstrained per-surface vertex,
//! triangle, edge, bend, anchor, and stitch counts).

use crate::contact::Obstacle;
use crate::curves::Curves;
use crate::distance;
use crate::flow::Flow;
use crate::levels;
use crate::records::{Data, EntityClothRecords};
use crate::rig::BoneHistory;
use crate::schema::{
    ClothConfig, EntityPose, Metrics, PanelFabric, fnv1a_32, pack_vec4, vec_len,
};
use crate::surface::{self, SurfaceStepCtx};
use glam::Vec3;
use std::collections::BTreeMap;
use world::budgets::SAFE_MAX_COUNT;
use world::plugin::services::{AtmosphereField, PoseProvider};
use world::{Physics, Result, Stage};

/// Dynamic `vec4` section offsets for one indexed cloth sheet inside the GPU `fabric` buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SheetLayout {
    pub verts: usize,
    pub off_now: usize,
    pub off_before: usize,
    pub off_normal: usize,
    pub off_sim_faces: usize,
    pub off_uv: usize,
    pub off_map: usize,
    pub off_render_faces: usize,
    /// Offset of explicit `vec4u(a, b, c, 0)` display triangle vertex indices per render vertex
    /// (`0` when `display_face_count == 0`, i.e., non-reconstructed sheets).
    pub off_display_faces: usize,
    pub display_face_count: usize,
    pub total_vec4s: usize,
}

impl SheetLayout {
    pub fn for_counts(
        verts: u32,
        sim_tris: u32,
        rv: u32,
        rf: u32,
        has_display_faces: bool,
    ) -> Self {
        let verts = verts as usize;
        let sim_face_words = (3 * sim_tris as usize).div_ceil(4);
        let uv_words = (rv as usize).div_ceil(2);
        let map_words = rv as usize;
        let ren_face_words = (3 * rf as usize).div_ceil(4);
        let display_face_count = if has_display_faces { rv as usize } else { 0 };
        let off_now = 11;
        let off_before = off_now + verts;
        let off_normal = off_before + verts;
        let off_sim_faces = off_normal + verts;
        let off_uv = off_sim_faces + sim_face_words;
        let off_map = off_uv + uv_words;
        let off_render_faces = off_map + map_words;
        let off_display_faces = if display_face_count > 0 {
            off_render_faces + ren_face_words
        } else {
            0
        };
        let total_vec4s = off_render_faces + ren_face_words + display_face_count;
        Self {
            verts,
            off_now,
            off_before,
            off_normal,
            off_sim_faces,
            off_uv,
            off_map,
            off_render_faces,
            off_display_faces,
            display_face_count,
            total_vec4s,
        }
    }

    pub fn byte_len(self) -> usize {
        self.total_vec4s * 16
    }
}

pub type DeformationPacket = Vec<[u32; 4]>;
pub type TimelinePacket = Vec<[u32; 4]>;
pub type EmblemPacket = [u32; 36];

pub fn zero_deformation_packet(layout: SheetLayout) -> DeformationPacket {
    let mut out = vec![[0u32; 4]; layout.total_vec4s];
    if layout.total_vec4s >= 11 {
        out[8] = [
            layout.off_now as u32,
            layout.off_before as u32,
            layout.off_normal as u32,
            layout.off_sim_faces as u32,
        ];
        out[9] = [
            layout.off_uv as u32,
            layout.off_map as u32,
            layout.off_render_faces as u32,
            0,
        ];
        out[10] = [
            layout.off_display_faces as u32,
            layout.display_face_count as u32,
            0,
            0,
        ];
    }
    out
}

/// Solver version identity for seekable playback records.
pub const SOLVER: u32 = 102;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Attachment {
    pub id: u32,
    pub attached: bool,
    pub automatic: bool,
    pub body: String,
    pub mode: u32,
    pub space: u32,
    pub relocated: bool,
    pub point: Vec3,
    pub strength: f32,
    pub distance: f32,
    pub compliance: f32,
    pub reaction: Vec3,
    pub torque: Vec3,
    pub application: Vec3,
    pub error: f32,
    pub count: u32,
    pub submitted: bool,
    pub queued: bool,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stitch {
    pub id: u32,
    pub segment: u32,
    pub at: u32,
    pub cause: u32,
    pub over: u32,
    pub duration: u32,
    pub tension: f32,
    pub gap: f32,
    pub a: u32,
    pub b: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measured {
    pub contacts: u32,
    pub checks: u32,
    pub self_hits: u32,
    pub sweeps: u32,
    pub residual: f32,
    pub exhausted: u32,
    pub clipped: u32,
    pub mass: f32,
    pub pin_error: f32,
    pub samples: u32,
    pub teleported: u32,
    pub work: u32,
    pub panels: u32,
    pub limiting: u32,
    pub rejections: u32,
    pub first_rejected: u32,
    pub initial_tests: u32,
    pub initial_overlaps: u32,
    pub initial_depth: f32,
    pub coupled_hits: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edit {
    pub region: u32,
    pub property: u32,
    pub value: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tracked {
    pub id: Option<String>,
    pub center: Vec3,
    pub rotation: [f32; 4],
}

impl Default for Tracked {
    fn default() -> Self {
        Self {
            id: None,
            center: Vec3::ZERO,
            rotation: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sheet {
    pub owner: String,
    pub tick: u32,
    pub topology: u32,
    pub binding: u32,
    pub active: bool,
    pub authority: bool,
    pub quality: u32,
    pub substeps: u32,
    pub iterations: u32,
    pub n: u32,
    pub triangles: u32,
    pub constraints: u32,
    pub rv: u32,
    pub rf: u32,
    pub limit: u32,
    pub seams: u32,
    pub mounts: u32,
    pub broken: u32,
    pub events: u32,
    pub restart: bool,
    pub origin: Vec3,
    pub rebase: Vec3,
    pub x: Vec<Vec3>,
    pub v: Vec<Vec3>,
    pub target: Vec<Vec3>,
    pub pinned: Vec<u32>,
    pub strain: Vec<f32>,
    pub masses: Vec<f32>,
    pub depth: Vec<f32>,
    pub bind: Vec<Attachment>,
    pub weld: Vec<Stitch>,
    pub history: Vec<u32>,
    pub previous: [Tracked; 3],
    pub edits: Vec<Edit>,
    pub packet_bytes: u32,
    pub m: Metrics,
    pub flow: Flow,
    pub stats: Measured,
}

impl Default for Sheet {
    fn default() -> Self {
        Self {
            owner: String::new(),
            tick: 0,
            topology: 0,
            binding: 0,
            active: false,
            authority: false,
            quality: 0,
            substeps: 0,
            iterations: 0,
            n: 0,
            triangles: 0,
            constraints: 0,
            rv: 0,
            rf: 0,
            limit: 0,
            seams: 0,
            mounts: 0,
            broken: 0,
            events: 0,
            restart: false,
            origin: Vec3::ZERO,
            rebase: Vec3::ZERO,
            x: Vec::new(),
            v: Vec::new(),
            target: Vec::new(),
            pinned: Vec::new(),
            strain: Vec::new(),
            masses: Vec::new(),
            depth: Vec::new(),
            bind: Vec::new(),
            weld: Vec::new(),
            history: Vec::new(),
            previous: std::array::from_fn(|_| Tracked::default()),
            edits: Vec::new(),
            packet_bytes: 0,
            m: Metrics::default(),
            flow: Flow::default(),
            stats: Measured::default(),
        }
    }
}

impl Data {
    pub fn validate(&self) -> Result<()> {
        let s = &self.surface;
        let n = s.vertices as usize;
        let tris = s.triangles as usize;
        let edges = s.edges as usize;
        let bends = s.bends as usize;
        let a = &self.anchors;
        let t = &self.textile;
        let st = &self.stitches;
        let r = &self.render;
        if s.version != 1 || s.topology == 0 || s.binding == 0 {
            return Err("cloth Surface requires version == 1 and nonzero topology/binding".into());
        }
        if n < 3
            || n > SAFE_MAX_COUNT
            || tris == 0
            || tris > SAFE_MAX_COUNT
            || edges > SAFE_MAX_COUNT
            || bends > SAFE_MAX_COUNT
            || (a.count as usize) > SAFE_MAX_COUNT
            || (st.count as usize) > SAFE_MAX_COUNT
            || (r.vertices as usize) > SAFE_MAX_COUNT
            || (r.triangles as usize) > SAFE_MAX_COUNT
        {
            return Err("cloth Surface element counts out of valid bounds".into());
        }
        if s.rest.len() < n
            || s.faces.len() < 3 * tris
            || s.links.len() < 2 * edges
            || s.hinges.len() < 4 * bends
            || t.fabric.len() < n
            || t.mass.len() < n
            || t.compliance.len() < edges
            || t.bend.len() < bends
            || st.pairs.len() < 2 * st.count as usize
            || r.map.len() < r.vertices as usize
            || r.face_indices.len() < 3 * r.triangles as usize
        {
            return Err("cloth Surface/Textile/Render arrays shorter than declared element counts".into());
        }
        if s.faces[..3 * tris]
            .iter()
            .chain(&s.links[..2 * edges])
            .chain(&s.hinges[..4 * bends])
            .chain(&st.pairs[..2 * st.count as usize])
            .any(|&x| x >= s.vertices)
        {
            return Err("cloth Surface index out of vertex bounds".into());
        }
        for i in 0..n {
            let [density, radius, mu, damping] = t.fabric[i];
            if !(0.01..=20.0).contains(&density)
                || !(0.0001..=0.25).contains(&radius)
                || !(0.0..=1.0).contains(&mu)
                || !(0.0..=50.0).contains(&damping)
                || !(1e-10..=1e6).contains(&t.mass[i])
                || Vec3::from_array(s.rest[i]).length_squared() > 1e8
            {
                return Err(format!("cloth Textile vertex {i} out of valid range"));
            }
            if a.slots[i] > a.count
                || !(0.0..=1.0).contains(&a.weight[i])
                || Vec3::from_array(a.local[i]).length_squared() > 1e12
                || Vec3::from_array(a.normal[i]).length_squared() > 1e8
            {
                return Err(format!("cloth Anchors vertex {i} out of valid range"));
            }
        }
        for k in 0..a.count as usize {
            if a.spaces[k] > 3 {
                return Err("cloth Anchors space out of 0..=3".into());
            }
            if a.ids[k] == 0
                || a.ids[..k].contains(&a.ids[k])
                || a.modes[k] > 4
                || !(0.0..=25.0).contains(&a.params[k][0])
                || a.params[k][1] < 0.0
                || a.params[k][2] < 0.0
            {
                return Err("cloth Anchors group parameters invalid".into());
            }
            if !s.authority && a.auto[k] {
                return Err("cloth Anchors automatic reaction transfer requires authority".into());
            }
        }
        for k in 0..st.count as usize {
            if st.seam[k] == 0
                || st.duration[k] == 0
                || st.load[k] < 0.0
                || !(0.0..=25.0).contains(&st.compliance[k])
                || st.pairs[k * 2] == st.pairs[k * 2 + 1]
            {
                return Err("cloth Stitches segment invalid".into());
            }
        }
        for j in 0..r.vertices as usize {
            let [tri, b, c, d] = r.map[j];
            if !levels::valid_triangle(self, tri)
                || (tri as u32) as f32 != tri
                || b.abs() > 32.0
                || c.abs() > 32.0
                || d.abs() > 1000.0
            {
                return Err("cloth Render barycentric binding invalid".into());
            }
        }
        for &idx in &r.face_indices[..3 * r.triangles as usize] {
            if idx >= r.vertices {
                return Err("cloth Render face index out of bounds".into());
            }
        }
        Ok(())
    }
}

impl Sheet {
    pub fn new(owner: String) -> Self {
        Self {
            owner,
            ..Self::default()
        }
    }

    pub fn init(
        &mut self,
        d: &Data,
        qr: Option<&crate::schema::QualityRangeComponent>,
    ) -> Result<Option<Box<Sheet>>> {
        let s = &d.surface;
        let a = &d.anchors;
        let z = &d.stitches;
        d.validate()?;
        if self.topology == s.topology && self.binding == s.binding && self.topology != 0 {
            if self.n != s.vertices
                || self.triangles != s.triangles
                || self.rv != d.render.vertices
                || self.rf != d.render.triangles
                || self.seams != z.count
                || self.mounts != a.count
                || self.authority != s.authority
            {
                return Err("cloth Surface topology/binding mismatch with cached sheet".into());
            }
            return Ok(None);
        }
        let transfer = self.topology != 0 && d.level != 0;
        let saved = if transfer {
            Some(Box::new(self.clone()))
        } else {
            None
        };
        let owner = std::mem::take(&mut self.owner);
        let flow = self.flow;
        *self = Sheet::new(owner.clone());
        self.flow = flow;
        self.n = s.vertices;
        self.triangles = s.triangles;
        self.rv = d.render.vertices;
        self.rf = d.render.triangles;
        self.topology = s.topology;
        self.binding = s.binding;
        self.authority = s.authority;
        self.limit = s.contact_budget;
        self.seams = z.count;
        self.mounts = a.count;
        let n = self.n as usize;
        self.x = vec![Vec3::ZERO; n];
        self.v = vec![Vec3::ZERO; n];
        self.target = vec![Vec3::ZERO; n];
        self.pinned = vec![0; n];
        self.strain = vec![0.0; n];
        self.masses = vec![0.0; n];
        self.depth = vec![0.0; n];
        self.constraints = s.edges
            + s.bends
            + z.count
            + a.slots[..n].iter().filter(|&&v| v != 0).count() as u32;
        self.bind = (0..self.mounts as usize)
            .map(|k| Attachment {
                id: a.ids[k],
                mode: a.modes[k],
                space: a.spaces[k],
                body: a.targets[k].clone().unwrap_or_else(|| owner.clone()),
                attached: true,
                strength: 1.0,
                compliance: a.params[k][0],
                distance: a.params[k][1],
                automatic: a.auto[k],
                ..Attachment::default()
            })
            .collect();
        self.weld = (0..self.seams as usize)
            .map(|k| Stitch {
                id: z.seam[k],
                segment: z.segment[k],
                duration: z.duration[k],
                a: z.pairs[k * 2],
                b: z.pairs[k * 2 + 1],
                ..Stitch::default()
            })
            .collect();
        self.packet_bytes = SheetLayout::for_counts(
            self.n.max(d.display),
            self.triangles,
            self.rv,
            self.rf,
            d.display > 0,
        )
        .byte_len() as u32;
        if let Some(ref old) = saved {
            let qr = qr.ok_or("cloth QualityRange missing during LOD transfer")?;
            levels::restore(self, old, d, qr)?;
        }
        Ok(saved)
    }

    pub fn tear(&mut self, k: usize, tick: u32, cause: u32) {
        let s = &mut self.weld[k];
        if s.cause != 0 {
            return;
        }
        s.at = tick;
        s.cause = cause;
        self.history.push(k as u32);
        self.events += 1;
        if k < 32 {
            self.broken |= 1 << k;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn pack_packet(
        &self,
        c: &PanelFabric,
        d: &Data,
        slot: usize,
        layout: SheetLayout,
        out: &mut DeformationPacket,
        normal: &[Vec3],
        prior: Vec3,
    ) {
        let s = &d.surface;
        let r = &d.render;
        let owner_tok = fnv1a_32(&self.owner);
        out[0] = [
            self.tick as f32,
            c.kind as f32,
            if d.playback.enabled {
                d.playback.events as f32
            } else {
                self.events as f32
            },
            c.motif as f32,
        ]
        .map(f32::to_bits);
        out[1] = pack_vec4(c.tint, c.width).map(f32::to_bits);
        out[2] = pack_vec4(c.trim, c.height).map(f32::to_bits);
        out[3] = pack_vec4(self.m.wind, self.m.pascals).map(f32::to_bits);
        out[4] = [owner_tok, self.topology, self.binding, 1];
        out[5] = [self.n, self.triangles, self.rv, self.rf];
        out[6] = pack_vec4(self.origin, s.overlay as f32).map(f32::to_bits);
        let discontinuity = self.stats.teleported != 0
            || self.weld[..self.seams as usize]
                .iter()
                .any(|e| e.at == self.tick);
        let sample = if discontinuity {
            -1.0
        } else {
            self.quality as f32
        };
        out[7] = pack_vec4(prior, sample).map(f32::to_bits);
        out[8] = [
            layout.off_now as u32,
            layout.off_before as u32,
            layout.off_normal as u32,
            layout.off_sim_faces as u32,
        ];
        out[9] = [
            layout.off_uv as u32,
            layout.off_map as u32,
            layout.off_render_faces as u32,
            slot as u32,
        ];
        out[10] = [
            layout.off_display_faces as u32,
            layout.display_face_count as u32,
            0,
            0,
        ];

        let n = self.n as usize;
        for i in 0..n {
            out[layout.off_now + i] = pack_vec4(self.x[i], self.pinned[i] as f32).map(f32::to_bits);
            out[layout.off_before + i][3] = self.depth[i].to_bits();
            out[layout.off_normal + i] = pack_vec4(normal[i], self.strain[i]).map(f32::to_bits);
        }

        // Pack simulation faces (3 * triangles u32 -> 4 per vec4u)
        let sim_len = 3 * s.triangles as usize;
        for (idx, chunk) in s.faces[..sim_len].chunks(4).enumerate() {
            let mut w = [0u32; 4];
            w[..chunk.len()].copy_from_slice(chunk);
            out[layout.off_sim_faces + idx] = w;
        }

        // Pack render UVs (2 vec2f per vec4f)
        let rv = r.vertices as usize;
        for idx in 0..rv.div_ceil(2) {
            let a = r.uv[2 * idx];
            let b = if 2 * idx + 1 < rv {
                r.uv[2 * idx + 1]
            } else {
                [0.0; 2]
            };
            out[layout.off_uv + idx] = [
                a[0].to_bits(),
                a[1].to_bits(),
                b[0].to_bits(),
                b[1].to_bits(),
            ];
        }

        // Pack unified render barycentric bindings (rv vec4f)
        for idx in 0..rv {
            out[layout.off_map + idx] = r.map[idx].map(f32::to_bits);
        }

        // Pack unpacked 32-bit render triangle indices (3 * rf u32 -> 4 per vec4u)
        let ren_len = 3 * r.triangles as usize;
        for (idx, chunk) in r.face_indices[..ren_len].chunks(4).enumerate() {
            let mut w = [0u32; 4];
            w[..chunk.len()].copy_from_slice(chunk);
            out[layout.off_render_faces + idx] = w;
        }

        // Pack explicit 32-bit display triangle vertex triples per render vertex when reconstructed.
        if layout.off_display_faces != 0 && layout.display_face_count >= rv {
            for idx in 0..rv {
                let tri = levels::resolve_display_triangle(d, r.map[idx][0])
                    .unwrap_or([u32::MAX, u32::MAX, u32::MAX]);
                out[layout.off_display_faces + idx] = [tri[0], tri[1], tri[2], 0];
            }
        }
    }
}

/// Aggregated GPU & diagnostic outputs from stepping all active indexed sheets in one tick.
#[derive(Clone, Debug, Default)]
pub struct IndexedFrameOutputs {
    /// Flat concatenated variable-length sheet packets for GPU upload (`fabric: array<vec4f>`).
    pub gpu_words: Vec<[u32; 4]>,
    /// Starting `vec4` index of each active sheet inside `gpu_words`.
    pub sheet_bases: Vec<u32>,
    /// Per-draw-batch `[sheet_base_vec4, first_face_index]` (`draw_ranges: array<vec2u>`).
    pub draw_ranges: Vec<[u32; 2]>,
    /// Self-describing scatter remap buffer (`remap: array<vec4u>`).
    pub scatter_gpu_words: Vec<[u32; 4]>,
    /// Number of active scatter slots.
    pub scatter_slots: u32,
    /// Per-slot vertex stride (multiple of 64, >= 512 for core compatibility, grows dynamically).
    pub scatter_slot_stride: u32,
    /// Total vertex entries required in the output vertex-delta buffer.
    pub scatter_total_verts: u32,
    pub emblems: Vec<EmblemPacket>,
    pub edge_curves: Curves,
    pub timeline: Vec<TimelinePacket>,
    pub quality_trace: levels::Trace,
    pub quality_motion: distance::Samples,
}

#[derive(Clone, Debug)]
struct ScatterEntry {
    sheet_base: u32,
    sheet_slot: u32,
    owner_tok: u32,
    map: Vec<u32>,
}

fn pack_scatter_gpu(entries: &[Option<ScatterEntry>]) -> (Vec<[u32; 4]>, u32, u32, u32) {
    let slots = entries.len() as u32;
    if slots == 0 {
        return (Vec::new(), 0, 0, 0);
    }
    let max_count = entries
        .iter()
        .flatten()
        .map(|e| e.map.len() as u32)
        .max()
        .unwrap_or(0);
    let stride = max_count.max(512).next_multiple_of(64);
    let total_verts = slots.saturating_mul(stride);
    let mut words = vec![[0u32; 4]; (slots as usize) * 2];
    for (s, entry_opt) in entries.iter().enumerate() {
        let Some(entry) = entry_opt else {
            continue;
        };
        let data_off = words.len() as u32;
        words[s * 2] = [
            entry.map.len() as u32,
            entry.sheet_base,
            entry.owner_tok,
            data_off,
        ];
        words[s * 2 + 1] = [(s as u32).saturating_mul(stride), entry.sheet_slot, 0, 0];
        for chunk in entry.map.chunks(4) {
            let mut w = [0u32; 4];
            w[..chunk.len()].copy_from_slice(chunk);
            words.push(w);
        }
    }
    (words, slots, stride, total_verts)
}

#[allow(clippy::too_many_arguments)]
pub fn step_all(
    sheets: &mut BTreeMap<String, Sheet>,
    records: &mut BTreeMap<String, EntityClothRecords>,
    sheet_ids: &[String],
    panel_count: usize,
    tick: u32,
    dt: f32,
    seconds: f32,
    gravity: Vec3,
    config: &ClothConfig,
    frame: Vec3,
    stage: &Stage,
    atmo: Option<&dyn AtmosphereField>,
    pose_provider: Option<&dyn PoseProvider>,
    pose_of: &impl Fn(&str) -> Option<EntityPose>,
    bone_history: &mut BoneHistory,
    physics: &mut Physics,
    extra_colliders: &[Obstacle],
) -> Result<IndexedFrameOutputs> {
    let mut out = IndexedFrameOutputs::default();
    let mut scatter_entries: Vec<Option<ScatterEntry>> = Vec::new();
    let mut vertices: u64 = (panel_count as u64).saturating_mul(56);
    let mut checks: u64 = 0;
    let mut work: u64 = (panel_count as u64).saturating_mul(750_000);
    let max_vertices = (config.vertex_budget as u64).max(
        (config.max_sheets as u64)
            .saturating_mul(256)
            .saturating_add((config.max_panels as u64).saturating_mul(56)),
    );
    let max_work = config.work_budget as u64;
    let max_casts = config.scene_cast_budget as u64;

    // Collect read-only record snapshot for collision & reaction authorization lookups.
    let records_ro = records.clone();

    for id in sheet_ids {
        let p = sheets
            .entry(id.clone())
            .or_insert_with(|| Sheet::new(id.clone()));
        let rec = records
            .get_mut(id)
            .ok_or_else(|| format!("cloth indexed sheet {id} missing records"))?;
        let mut d = rec.load_data(true)?;
        d.enter(frame);
        let prev = if p.tick == 0 { 0 } else { p.topology };
        let saved = p.init(&d, rec.quality_range.as_ref())?;
        out.quality_trace
            .commit(p, saved.as_deref(), &d, rec.quality_range.as_mut(), tick, prev)?;
        if !d.surface.active {
            p.active = false;
            p.restart = true;
            p.m = Metrics::default();
            p.stats = Measured::default();
            continue;
        }
        p.active = true;
        p.stats = Measured::default();
        p.stats.panels = (sheet_ids.len() + panel_count) as u32;

        let fabric_comp = rec.fabric.clone().unwrap_or_default();
        let mut c = PanelFabric::from(&fabric_comp);
        c.apply_global_config(config);
        p.flow.deliver(&mut c, &p.m, tick);
        let pose = pose_of(id).ok_or_else(|| format!("cloth sheet {id} has no pose"))?;
        let guarded = distance::prepare(p, &mut d, &c, &pose, tick, gravity, rec)?;
        let s = &d.surface;
        p.quality = if !s.authority { s.quality } else { 0 };
        p.substeps = if d.distant || (p.quality > 0 && d.level != 2) {
            1
        } else {
            s.substeps.max(1)
        };
        p.iterations = if d.distant || (p.quality > 0 && d.level != 2) {
            1
        } else {
            s.iterations.max(1)
        };
        p.limit = s.contact_budget;
        let passes = (p.substeps as u64).saturating_mul(p.iterations as u64);
        let obstacles = (u32::from(c.collide_owner)
            + u32::from(c.supports[0].is_some())
            + u32::from(c.supports[1].is_some())) as u64;
        let continuous_u = u64::from(s.continuous);
        let scene_u = u64::from(s.scene_contact);
        let self_u = u64::from(s.self_contact);
        let pn = p.n as u64;
        let tris = s.triangles as u64;
        let sheet_work = 68_000u64
            .saturating_add((p.limit.saturating_sub(128) as u64).saturating_mul(3200))
            .saturating_add(pn.saturating_mul(4800))
            .saturating_add(tris.saturating_mul(1950))
            .saturating_add(
                passes.saturating_mul(
                    (s.edges as u64)
                        .saturating_mul(520)
                        .saturating_add((s.bends as u64).saturating_mul(770))
                        .saturating_add((p.seams as u64).saturating_mul(500)),
                ),
            )
            .saturating_add(
                (p.substeps as u64).saturating_mul(
                    pn.saturating_mul(
                        1300u64
                            .saturating_add(
                                obstacles.saturating_mul(640 + continuous_u * 1400),
                            )
                            .saturating_add(scene_u * 850),
                    )
                    .saturating_add(
                        continuous_u
                            .saturating_mul(obstacles)
                            .saturating_mul(pn * 170 + tris * 1380),
                    )
                    .saturating_add(self_u.saturating_mul(pn).saturating_mul(tris).saturating_mul(780)),
                ),
            );
        p.stats.work = sheet_work.min(u32::MAX as u64) as u32;
        vertices = vertices.saturating_add(pn);
        work = work.saturating_add(sheet_work);
        checks = checks.saturating_add(scene_u.saturating_mul(pn).saturating_mul(p.substeps as u64));
        if vertices > max_vertices {
            return Err(format!(
                "cloth active vertices {vertices} exceeds budget {max_vertices}"
            ));
        }
        if work > max_work {
            return Err(format!("cloth work {work} exceeds budget {max_work}"));
        }
        if checks > max_casts {
            return Err(format!(
                "cloth scene casts {checks} exceeds budget {max_casts}"
            ));
        }

        let slot = out.sheet_bases.len();
        let layout = SheetLayout::for_counts(
            p.n.max(d.display),
            p.triangles,
            p.rv,
            p.rf,
            d.display > 0,
        );
        p.packet_bytes = layout.byte_len() as u32;
        let mut packet = zero_deformation_packet(layout);
        let mut normal = vec![Vec3::ZERO; p.n as usize];
        let prior = if d.playback.enabled {
            restore_playback(p, &d, tick, dt, layout, &mut packet, &mut normal)?
        } else {
            let step_ctx = SurfaceStepCtx {
                tick,
                dt,
                seconds,
                gravity,
                wind_coupling: config.wind_coupling,
                stage,
                atmo,
                pose_provider,
                records: &records_ro,
                extra_colliders,
            };
            surface::advance(
                p,
                &c,
                &d,
                &step_ctx,
                pose,
                pose_of,
                bone_history,
                physics,
                layout,
                &mut packet,
                &mut normal,
            )?
        };
        out.quality_motion.finish(p, &d, &guarded);
        p.pack_packet(&c, &d, slot, layout, &mut packet, &normal, prior);
        levels::presentation(
            p,
            saved.as_deref(),
            &d,
            rec.quality_range.as_ref(),
            prev,
            &mut packet,
            &normal,
        )?;
        let base = out.gpu_words.len() as u32;
        out.sheet_bases.push(base);
        out.gpu_words.extend_from_slice(&packet);
        out.timeline.push(build_timeline(p, &d));
        if let Some(rows) = d.emblem {
            if out.emblems.len() <= slot {
                out.emblems.resize(slot + 1, [0; 36]);
            }
            out.emblems[slot][..4].copy_from_slice(&[tick, fnv1a_32(&p.owner), p.topology, 1]);
            out.emblems[slot][4..].copy_from_slice(&rows);
        }
        if d.scatter.count > 0 {
            let sc_slot = d.scatter.slot as usize;
            if scatter_entries.len() <= sc_slot {
                scatter_entries.resize_with(sc_slot + 1, || None);
            }
            if scatter_entries[sc_slot].is_some() {
                return Err(format!("duplicate cloth Scatter slot {sc_slot}"));
            }
            let count = d.scatter.count as usize;
            let mut map = Vec::with_capacity(count);
            for k in 0..count {
                let idx = d.scatter.map[k];
                if idx != u32::MAX && idx >= p.rv {
                    return Err("cloth Scatter index exceeds render vertex count".into());
                }
                map.push(idx);
            }
            scatter_entries[sc_slot] = Some(ScatterEntry {
                sheet_base: base,
                sheet_slot: slot as u32,
                owner_tok: fnv1a_32(&p.owner),
                map,
            });
        }
        if d.scatter.count == 0 || s.overlay != 0 {
            let faces = if matches!(s.overlay, 2 | 5) {
                p.triangles
            } else {
                p.rf
            };
            for group in 0..faces.div_ceil(32) {
                out.draw_ranges.push([base, group * 32]);
            }
        }
        out.edge_curves.panel(slot, p, &d)?;

        // Mirror authoritative telemetry onto entity's FabricComponent.
        if let Some(fab) = rec.fabric.as_mut() {
            if p.authority {
                fab.air = p.m.air.to_array();
                fab.reaction = p.m.reaction.to_array();
                fab.strain = p.m.strain;
                fab.contacts = p.m.contacts;
                fab.torn = p.broken;
                fab.opening = p.m.opening;
            } else {
                fab.air = [0.0; 3];
                fab.reaction = [0.0; 3];
                fab.strain = [0.0; 3];
                fab.contacts = 0;
                fab.torn = 0;
                fab.opening = 0.0;
            }
        }
    }

    out.edge_curves.finalize();
    let (sc_words, sc_slots, sc_stride, sc_verts) = pack_scatter_gpu(&scatter_entries);
    out.scatter_gpu_words = sc_words;
    out.scatter_slots = sc_slots;
    out.scatter_slot_stride = sc_stride;
    out.scatter_total_verts = sc_verts;

    Ok(out)
}

fn build_timeline(p: &Sheet, d: &Data) -> TimelinePacket {
    let ev_count = if d.playback.enabled && d.level == 0 {
        0
    } else {
        (p.events as usize).min(p.history.len())
    };
    let mut words: TimelinePacket = Vec::with_capacity(6 + ev_count);
    let sample = if d.playback.enabled {
        d.playback.sample_tick
    } else {
        p.tick
    };
    words.push([1, fnv1a_32(&p.owner), p.tick, p.events]);
    words.push([
        p.topology,
        p.binding,
        p.flow.source_tick,
        p.flow.received_tick,
    ]);
    words.push(pack_vec4(p.m.wind, u32::from(p.flow.active) as f32).map(f32::to_bits));
    words.push(pack_vec4(p.flow.mean, p.m.clipped as f32).map(f32::to_bits));
    words.push(pack_vec4(p.flow.gust, p.flow.response as f32).map(f32::to_bits));
    words.push([
        SOLVER,
        u32::from(p.authority),
        sample,
        u32::from(d.playback.enabled),
    ]);
    for &idx in p.history.iter().take(ev_count) {
        let e = p.weld[idx as usize];
        words.push([e.id, e.segment, e.cause, e.at]);
    }
    words
}

fn restore_playback(
    p: &mut Sheet,
    d: &Data,
    tick: u32,
    dt: f32,
    layout: SheetLayout,
    out: &mut DeformationPacket,
    normals: &mut [Vec3],
) -> Result<Vec3> {
    let b = &d.playback;
    let s = &d.surface;
    if p.authority || b.solver != SOLVER || b.topology != p.topology || b.binding != p.binding {
        return Err("cloth Playback sample incompatible with sheet".into());
    }
    p.m = Metrics::default();
    p.quality = 2;
    p.substeps = 0;
    p.iterations = 0;
    p.origin = Vec3::from_array(b.origin);
    p.stats.teleported = u32::from(b.discontinuity);
    p.m.wind = Vec3::from_array(b.wind);
    p.m.pascals = b.pressure;
    p.strain.fill(0.0);
    p.depth.fill(0.0);
    p.tick = tick;
    p.restart = true;
    let prior = if b.discontinuity {
        p.origin
    } else {
        Vec3::from_array(b.previous_origin)
    };
    let n = p.n as usize;
    for i in 0..n {
        p.x[i] = Vec3::from_array(b.current[i]);
        let old = if b.discontinuity {
            p.x[i]
        } else {
            Vec3::from_array(b.previous[i])
        };
        p.v[i] = (p.origin - prior + p.x[i] - old) * (1.0 / dt);
        p.pinned[i] = b.pinned[i];
        out[layout.off_before + i] = pack_vec4(old, 0.0).map(f32::to_bits);
    }
    for i in 0..s.triangles as usize {
        let a = s.faces[3 * i] as usize;
        let b_idx = s.faces[3 * i + 1] as usize;
        let c = s.faces[3 * i + 2] as usize;
        let n_vec = (p.x[b_idx] - p.x[a]).cross(p.x[c] - p.x[a]);
        normals[a] += n_vec;
        normals[b_idx] += n_vec;
        normals[c] += n_vec;
    }
    for nv in &mut normals[..n] {
        *nv *= 1.0 / vec_len(*nv).max(1e-8);
    }
    Ok(prior)
}
