//! Indexed triangle-mesh cloth instance state, validation, GPU packet packing,
//! and dynamic multi-sheet stepping (lifting legacy `LIVE = 4` static limits).

use crate::contact::Obstacle;
use crate::curves::Curves;
use crate::distance;
use crate::flow::Flow;
use crate::levels;
use crate::records::{Data, EntityClothRecords, VERTS};
use crate::rig::BoneHistory;
use crate::schema::{
    ClothConfig, DEFAULT_SCENE_CAST_BUDGET, DEFAULT_VERTEX_BUDGET, EntityPose, Metrics,
    PanelFabric, fnv1a_32, pack_vec4, vec_len,
};
use crate::surface::{self, SurfaceStepCtx};
use glam::Vec3;
use std::collections::BTreeMap;
use world::plugin::services::{AtmosphereField, PoseProvider};
use world::{Physics, Result, Stage};

pub const DEFORMATION_STRIDE: usize = 1376;
pub type DeformationPacket = Box<[[u32; 4]; DEFORMATION_STRIDE]>;
pub type ScatterSlot = [[u32; 4]; 129];
pub type TimelinePacket = [[u32; 4]; 70];
pub type EmblemPacket = [u32; 36];

pub fn zero_deformation_packet() -> DeformationPacket {
    vec![[0u32; 4]; DEFORMATION_STRIDE]
        .into_boxed_slice()
        .try_into()
        .unwrap()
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
    pub x: [Vec3; VERTS],
    pub v: [Vec3; VERTS],
    pub target: [Vec3; VERTS],
    pub pinned: [u32; VERTS],
    pub strain: [f32; VERTS],
    pub masses: [f32; VERTS],
    pub depth: [f32; VERTS],
    pub bind: [Attachment; 16],
    pub weld: [Stitch; 64],
    pub history: [u32; 64],
    pub previous: [Tracked; 3],
    pub edits: [Edit; 16],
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
            x: [Vec3::ZERO; VERTS],
            v: [Vec3::ZERO; VERTS],
            target: [Vec3::ZERO; VERTS],
            pinned: [0; VERTS],
            strain: [0.0; VERTS],
            masses: [0.0; VERTS],
            depth: [0.0; VERTS],
            bind: std::array::from_fn(|_| Attachment::default()),
            weld: [Stitch::default(); 64],
            history: [0; 64],
            previous: std::array::from_fn(|_| Tracked::default()),
            edits: [Edit::default(); 16],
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
        let a = &self.anchors;
        let t = &self.textile;
        if s.version != 1 || s.topology == 0 || s.binding == 0 {
            return Err("cloth Surface requires version == 1 and nonzero topology/binding".into());
        }
        if n > VERTS || s.triangles as usize > 160 || s.edges as usize > 256 || s.bends as usize > 224 {
            return Err("cloth Surface exceeds per-sheet mesh capacity".into());
        }
        if s.faces[..3 * s.triangles as usize]
            .iter()
            .chain(&s.links[..2 * s.edges as usize])
            .chain(&s.hinges[..4 * s.bends as usize])
            .chain(&self.stitches.pairs[..2 * self.stitches.count as usize])
            .any(|&x| x >= s.vertices)
        {
            return Err("cloth Surface index out of vertex bounds".into());
        }
        for i in 0..n {
            let [density, r, mu, damping] = t.fabric[i];
            if !(0.01..=20.0).contains(&density)
                || !(0.0001..=0.25).contains(&r)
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
        for k in 0..self.stitches.count as usize {
            let q = &self.stitches;
            if q.seam[k] == 0
                || q.segment[k] > 63
                || q.duration[k] == 0
                || q.load[k] < 0.0
                || !(0.0..=25.0).contains(&q.compliance[k])
                || q.pairs[k * 2] == q.pairs[k * 2 + 1]
            {
                return Err("cloth Stitches segment invalid".into());
            }
        }
        let r = &self.render;
        for j in 0..r.vertices as usize {
            let [tri, b, c, d] = if j < 256 {
                r.map_a[j]
            } else {
                r.map_b[j - 256]
            };
            if !levels::valid_triangle(self, tri)
                || (tri as u32) as f32 != tri
                || b.abs() > 32.0
                || c.abs() > 32.0
                || d.abs() > 1000.0
            {
                return Err("cloth Render barycentric binding invalid".into());
            }
        }
        for &abc in &r.faces[..r.triangles as usize] {
            if (abc & 1023) >= r.vertices
                || ((abc >> 10) & 1023) >= r.vertices
                || (abc >> 20) >= r.vertices
            {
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
        self.constraints = s.edges
            + s.bends
            + z.count
            + a.slots[..self.n as usize]
                .iter()
                .filter(|&&v| v != 0)
                .count() as u32;
        for k in 0..self.mounts as usize {
            self.bind[k] = Attachment {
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
            };
        }
        for k in 0..self.seams as usize {
            self.weld[k] = Stitch {
                id: z.seam[k],
                segment: z.segment[k],
                duration: z.duration[k],
                a: z.pairs[k * 2],
                b: z.pairs[k * 2 + 1],
                ..Stitch::default()
            };
        }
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
        if (self.events as usize) < self.history.len() {
            self.history[self.events as usize] = k as u32;
        }
        self.events += 1;
        self.broken |= 1 << k.min(31);
    }

    pub fn pack_packet(
        &self,
        c: &PanelFabric,
        d: &Data,
        out: &mut DeformationPacket,
        normal: &[Vec3; VERTS],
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
        for i in 0..self.n as usize {
            out[8 + i] = pack_vec4(self.x[i], self.pinned[i] as f32).map(f32::to_bits);
            out[104 + i][3] = self.depth[i].to_bits();
            out[200 + i] = pack_vec4(normal[i], self.strain[i]).map(f32::to_bits);
        }
        // Pack faces (480 u32 -> 120 vec4u at 296..416)
        for (idx, chunk) in s.faces.chunks_exact(4).enumerate() {
            out[296 + idx] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        }
        // Pack render UVs (512 vec2f -> 256 vec4u at 416..672)
        for idx in 0..256 {
            let a = r.uv[2 * idx];
            let b = r.uv[2 * idx + 1];
            out[416 + idx] = [
                a[0].to_bits(),
                a[1].to_bits(),
                b[0].to_bits(),
                b[1].to_bits(),
            ];
        }
        // Pack map_a (256 vec4f at 672..928) and map_b (256 vec4f at 928..1184)
        for idx in 0..256 {
            out[672 + idx] = r.map_a[idx].map(f32::to_bits);
            out[928 + idx] = r.map_b[idx].map(f32::to_bits);
        }
        // Pack render faces (768 u32 -> 192 vec4u at 1184..1376)
        for (idx, chunk) in r.faces.chunks_exact(4).enumerate() {
            out[1184 + idx] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        }
    }
}

/// Aggregated GPU & diagnostic outputs from stepping all active indexed sheets in one tick.
#[derive(Clone, Debug, Default)]
pub struct IndexedFrameOutputs {
    pub packets: Vec<DeformationPacket>,
    pub draw_ranges: Vec<u32>,
    pub scatter_map: Vec<ScatterSlot>,
    pub emblems: Vec<EmblemPacket>,
    pub edge_curves: Curves,
    pub timeline: Vec<TimelinePacket>,
    pub quality_trace: levels::Trace,
    pub quality_motion: distance::Samples,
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
    let mut vertices = panel_count as u32 * 56;
    let mut checks = 0u32;
    let mut work = panel_count as u32 * 750_000;
    let max_vertices = DEFAULT_VERTEX_BUDGET.max(config.max_sheets as u32 * 96 + config.max_panels as u32 * 56);
    let max_work = config.work_budget;
    let max_casts = DEFAULT_SCENE_CAST_BUDGET;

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
        let passes = p.substeps * p.iterations;
        let obstacles = u32::from(c.collide_owner)
            + u32::from(c.supports[0].is_some())
            + u32::from(c.supports[1].is_some());
        let continuous_u = u32::from(s.continuous);
        let scene_u = u32::from(s.scene_contact);
        let self_u = u32::from(s.self_contact);
        p.stats.work = 68_000
            + p.limit.saturating_sub(128) * 3200
            + p.n * 4800
            + s.triangles * 1950
            + passes * (s.edges * 520 + s.bends * 770 + p.seams * 500)
            + p.substeps
                * (p.n
                    * (1300 + obstacles * (640 + continuous_u * 1400) + scene_u * 850)
                    + continuous_u * obstacles * (p.n * 170 + s.triangles * 1380)
                    + self_u * s.vertices * s.triangles * 780);
        vertices += p.n;
        work += p.stats.work;
        checks += scene_u * s.vertices * p.substeps;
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

        let slot = out.packets.len();
        let mut packet = zero_deformation_packet();
        let mut normal = [Vec3::ZERO; VERTS];
        let prior = if d.playback.enabled {
            restore_playback(p, &d, tick, dt, &mut packet, &mut normal)?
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
                &mut packet,
                &mut normal,
            )?
        };
        out.quality_motion.finish(p, &d, &guarded);
        p.pack_packet(&c, &d, &mut packet, &normal, prior);
        levels::presentation(
            p,
            saved.as_deref(),
            &d,
            rec.quality_range.as_ref(),
            prev,
            &mut packet,
            &normal,
        )?;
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
            if out.scatter_map.len() <= sc_slot {
                out.scatter_map.resize(sc_slot + 1, [[0; 4]; 129]);
            }
            if out.scatter_map[sc_slot][0][0] != 0 {
                return Err(format!("duplicate cloth Scatter slot {sc_slot}"));
            }
            out.scatter_map[sc_slot][0] = [
                d.scatter.count,
                slot as u32,
                fnv1a_32(&p.owner),
                p.tick,
            ];
            for k in 0..d.scatter.count as usize {
                let idx = d.scatter.map[k];
                if idx != u32::MAX && idx >= p.rv {
                    return Err("cloth Scatter index exceeds render vertex count".into());
                }
                out.scatter_map[sc_slot][1 + k / 4][k % 4] = idx;
            }
        }
        if d.scatter.count == 0 || s.overlay != 0 {
            let faces = if matches!(s.overlay, 2 | 5) {
                p.triangles
            } else {
                p.rf
            };
            for group in 0..faces.div_ceil(32) {
                out.draw_ranges.push(((slot as u32) << 8) | group);
            }
        }
        out.edge_curves.panel(slot, p, &d)?;
        out.packets.push(packet);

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

    Ok(out)
}

fn build_timeline(p: &Sheet, d: &Data) -> TimelinePacket {
    let mut words: TimelinePacket = [[0; 4]; 70];
    let sample = if d.playback.enabled {
        d.playback.sample_tick
    } else {
        p.tick
    };
    words[0] = [1, fnv1a_32(&p.owner), p.tick, p.events];
    words[1] = [
        p.topology,
        p.binding,
        p.flow.source_tick,
        p.flow.received_tick,
    ];
    words[2] = pack_vec4(p.m.wind, u32::from(p.flow.active) as f32).map(f32::to_bits);
    words[3] = pack_vec4(p.flow.mean, p.m.clipped as f32).map(f32::to_bits);
    words[4] = pack_vec4(p.flow.gust, p.flow.response as f32).map(f32::to_bits);
    words[5] = [
        SOLVER,
        u32::from(p.authority),
        sample,
        u32::from(d.playback.enabled),
    ];
    if d.playback.enabled && d.level == 0 {
        return words;
    }
    for j in 0..(p.events as usize).min(64) {
        let e = p.weld[p.history[j] as usize];
        words[6 + j] = [e.id, e.segment, e.cause, e.at];
    }
    words
}

fn restore_playback(
    p: &mut Sheet,
    d: &Data,
    tick: u32,
    dt: f32,
    out: &mut DeformationPacket,
    normals: &mut [Vec3; VERTS],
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
    for i in 0..p.n as usize {
        p.x[i] = Vec3::from_array(b.current[i]);
        let old = if b.discontinuity {
            p.x[i]
        } else {
            Vec3::from_array(b.previous[i])
        };
        p.v[i] = (p.origin - prior + p.x[i] - old) * (1.0 / dt);
        p.pinned[i] = b.pinned[i];
        out[104 + i] = pack_vec4(old, 0.0).map(f32::to_bits);
    }
    for i in 0..s.triangles as usize {
        let a = s.faces[3 * i] as usize;
        let b_idx = s.faces[3 * i + 1] as usize;
        let c = s.faces[3 * i + 2] as usize;
        let n = (p.x[b_idx] - p.x[a]).cross(p.x[c] - p.x[a]);
        normals[a] += n;
        normals[b_idx] += n;
        normals[c] += n;
    }
    for n in &mut normals[..p.n as usize] {
        *n *= 1.0 / vec_len(*n).max(1e-8);
    }
    Ok(prior)
}
