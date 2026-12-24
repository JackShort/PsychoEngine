//! Unified deterministic simulation runtime (`ClothState` + `SimPlugin`).
//!
//! Unifies procedural 7×8 split-leaf cloth panels, indexed triangle-mesh XPBD
//! cloth sheets, and cosmetic wardrobe garments inside a single replayable
//! `PluginState` with canonical binary snapshots (`b"PECL"`, v1).

use crate::ClothPlugin;
use crate::contact::Obstacle;
use crate::controls;
use crate::flow::Flow;
use crate::indexed::{
    Attachment, Edit, IndexedFrameOutputs, Measured, Sheet, SheetLayout, Stitch, Tracked,
    zero_deformation_packet,
};
use crate::pattern::{EDGES, N};
use crate::records::EntityClothRecords;
use crate::rig::BoneHistory;
use crate::schema::{
    ClothConfig, EntityPose, Metrics, PanelFabric, norm_zero, pack_vec4,
};
use crate::solve::{self, PANEL_PACKET_WORDS, Panel, PanelPacket, StepEnv};
use crate::wardrobe::{self, GarmentPacket};
use glam::Vec3;
use serde_json::Value;
use std::any::Any;
use std::collections::BTreeMap;
use world::budgets::SAFE_MAX_COUNT;
use world::plugin::{
    InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx, SimPlugin, TickCtx,
    shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PECL";
const SNAPSHOT_VERSION: u32 = 2;

/// Complete deterministic runtime state for `pe-cloth`.
#[derive(Clone, Debug)]
pub struct ClothState {
    // --- Authoritative state (serialized in canonical binary snapshot) ---
    pub tick: u32,
    pub seed: u32,
    pub config: ClothConfig,
    pub panels: BTreeMap<String, Panel>,
    pub sheets: BTreeMap<String, Sheet>,
    pub garment_history: BTreeMap<usize, Tracked>,
    pub bone_history: BoneHistory,
    pub entity_poses: BTreeMap<String, EntityPose>,
    pub entity_records: BTreeMap<String, EntityClothRecords>,
    /// How far the origin of a streamed world has moved since the level opened. The
    /// configuration, the records and `entity_poses` keep their authored places.
    pub frame: Vec3,

    // --- Derived deterministic GPU/render caches (rebuilt on init/tick/restore) ---
    pub panel_packets: Vec<PanelPacket>,
    pub indexed: IndexedFrameOutputs,
    pub garment_packets: Vec<GarmentPacket>,
}

impl ClothState {
    pub fn from_project(project: &Project, mut config: ClothConfig, seed: u32) -> Result<Self> {
        config.auto_grow_for_project(project);
        config.validate()?;

        let mut entity_poses = BTreeMap::new();
        let mut entity_records = BTreeMap::new();
        let mut panels = BTreeMap::new();
        let mut sheets = BTreeMap::new();

        for entity in &project.scene.entities {
            let pos = project.position_on_ground(entity);
            let rot = entity.components.transform.rotation;
            entity_poses.insert(
                entity.id.clone(),
                EntityPose {
                    translation: Vec3::from_array(pos),
                    rotation: rot,
                },
            );
            if let Some(rec) = EntityClothRecords::from_entity(entity)? {
                let is_sheet = rec.has_indexed_surface();
                let is_panel = rec.fabric.is_some() && !is_sheet;
                if is_sheet {
                    if sheets.len() >= config.max_sheets {
                        return Err(format!(
                            "cloth indexed sheets exceed maxSheets ({})",
                            config.max_sheets
                        ));
                    }
                    sheets.insert(entity.id.clone(), Sheet::new(entity.id.clone()));
                } else if is_panel {
                    if panels.len() >= config.max_panels {
                        return Err(format!(
                            "cloth procedural panels exceed maxPanels ({})",
                            config.max_panels
                        ));
                    }
                    panels.insert(entity.id.clone(), Panel::new(entity.id.clone()));
                }
                entity_records.insert(entity.id.clone(), rec);
            }
        }

        // Register procedural panels declared directly in `ClothConfig.panels`.
        for pcfg in &config.panels {
            if panels.contains_key(&pcfg.id) || sheets.contains_key(&pcfg.id) {
                return Err(format!(
                    "cloth.panels duplicate id {:?} collides with scene entity",
                    pcfg.id
                ));
            }
            if panels.len() >= config.max_panels {
                return Err(format!(
                    "cloth procedural panels exceed maxPanels ({})",
                    config.max_panels
                ));
            }
            panels.insert(pcfg.id.clone(), Panel::new(pcfg.id.clone()));
        }

        let mut state = Self {
            tick: 0,
            seed,
            config,
            panels,
            sheets,
            garment_history: BTreeMap::new(),
            bone_history: BoneHistory::default(),
            entity_poses,
            entity_records,
            frame: Vec3::ZERO,
            panel_packets: Vec::new(),
            indexed: IndexedFrameOutputs::default(),
            garment_packets: Vec::new(),
        };
        state.rebuild_derived();
        Ok(state)
    }

    /// Deterministically rebuild derived GPU packets from authoritative state (e.g. after restore).
    pub fn rebuild_derived(&mut self) {
        // 1. Rebuild procedural panel packets.
        self.panel_packets.clear();
        for (id, panel) in &self.panels {
            if panel.tick == 0 {
                continue;
            }
            let fab_comp = self
                .entity_records
                .get(id)
                .and_then(|r| r.fabric.as_ref())
                .or_else(|| {
                    self.config
                        .panels
                        .iter()
                        .find(|p| p.id == *id)
                        .map(|p| &p.fabric)
                });
            let mut c = fab_comp
                .map(PanelFabric::from)
                .unwrap_or_else(|| PanelFabric::from(&crate::schema::FabricComponent::default()));
            c.apply_global_config(&self.config);
            let mut pkt: PanelPacket = [[0.0; 4]; PANEL_PACKET_WORDS];
            pkt[0] = [
                panel.tick as f32,
                c.kind as f32,
                panel.broken as f32,
                c.motif as f32,
            ];
            pkt[1] = pack_vec4(c.tint, c.width);
            pkt[2] = pack_vec4(c.trim, c.height);
            pkt[3] = pack_vec4(panel.m.wind, panel.m.pascals);
            for i in 0..N {
                let pinned = if crate::pattern::fixed(panel.pins, i) {
                    1.0
                } else {
                    0.0
                };
                pkt[4 + 2 * i] = pack_vec4(panel.x[i], pinned);
                pkt[5 + 2 * i] = pack_vec4(panel.x[i], 0.0);
            }
            self.panel_packets.push(pkt);
        }

        // 2. Rebuild indexed deformation packets & draw ranges.
        self.indexed = IndexedFrameOutputs::default();
        for (id, sheet) in &self.sheets {
            if !sheet.active || sheet.tick == 0 {
                continue;
            }
            let Some(rec) = self.entity_records.get(id) else {
                continue;
            };
            let Ok(d) = rec.load_data(false) else {
                continue;
            };
            let fab_comp = rec.fabric.clone().unwrap_or_default();
            let mut c = PanelFabric::from(&fab_comp);
            c.apply_global_config(&self.config);
            let n = sheet.n as usize;
            let layout = SheetLayout::for_counts(
                sheet.n.max(d.display),
                sheet.triangles,
                sheet.rv,
                sheet.rf,
                d.display > 0,
            );
            let mut pkt = zero_deformation_packet(layout);
            let mut normal = vec![Vec3::ZERO; n];
            for j in 0..d.surface.triangles as usize {
                let a = d.surface.faces[j * 3] as usize;
                let b = d.surface.faces[j * 3 + 1] as usize;
                let e = d.surface.faces[j * 3 + 2] as usize;
                let area = (sheet.x[b] - sheet.x[a]).cross(sheet.x[e] - sheet.x[a]);
                normal[a] += area;
                normal[b] += area;
                normal[e] += area;
            }
            for i in 0..n {
                normal[i] = crate::schema::vec_unit(normal[i]);
                pkt[layout.off_before + i] = pack_vec4(sheet.x[i], sheet.depth[i]).map(f32::to_bits);
            }
            let slot = self.indexed.sheet_bases.len();
            sheet.pack_packet(&c, &d, slot, layout, &mut pkt, &normal, sheet.origin);
            if d.display > 0 {
                let _ = crate::levels::presentation(
                    sheet,
                    None,
                    &d,
                    rec.quality_range.as_ref(),
                    0,
                    &mut pkt,
                    &normal,
                );
            }
            let base = self.indexed.gpu_words.len() as u32;
            self.indexed.sheet_bases.push(base);
            self.indexed.gpu_words.extend_from_slice(&pkt);
            if d.scatter.count == 0 || d.surface.overlay != 0 {
                let faces = if matches!(d.surface.overlay, 2 | 5) {
                    sheet.triangles
                } else {
                    sheet.rf
                };
                for group in 0..faces.div_ceil(32) {
                    self.indexed.draw_ranges.push([base, group * 32]);
                }
            }
            if let Some(rows) = d.emblem {
                if self.indexed.emblems.len() <= slot {
                    self.indexed.emblems.resize(slot + 1, [0; 36]);
                }
                self.indexed.emblems[slot][..4].copy_from_slice(&[
                    sheet.tick,
                    crate::schema::fnv1a_32(&sheet.owner),
                    sheet.topology,
                    1,
                ]);
                self.indexed.emblems[slot][4..].copy_from_slice(&rows);
            }
            let _ = self.indexed.edge_curves.panel(slot, sheet, &d);
        }
        self.indexed.edge_curves.finalize();
    }

    fn resolve_pose(&self, ctx: &TickCtx<'_>, id: &str) -> Option<EntityPose> {
        if let Some(pose) = ctx.physics.pose(id) {
            return Some(EntityPose {
                translation: Vec3::from_array(pose.translation),
                rotation: pose.rotation,
            });
        }
        if let Some(pres) = ctx.poses.get(id) {
            return Some(EntityPose {
                translation: Vec3::from_array(pres.translation),
                rotation: pres.rotation,
            });
        }
        self.entity_poses.get(id).map(|pose| EntityPose {
            translation: pose.translation + self.frame,
            ..*pose
        })
    }

    /// Move every place in the world, in the state and in the packets made from it.
    fn shift(&mut self, delta: Vec3) {
        self.frame += delta;
        let by = delta.to_array();
        for panel in self.panels.values_mut().filter(|p| p.tick != 0) {
            panel.origin += delta;
            panel.m.center += delta;
            panel.x.iter_mut().for_each(|x| *x += delta);
        }
        for (id, sheet) in self.sheets.iter_mut().filter(|(_, s)| s.tick != 0) {
            sheet.origin += delta;
            sheet.m.center += delta;
            let authored = self.entity_records.get(id).and_then(|r| r.surface.as_ref());
            sheet.rebase = authored.map_or(Vec3::ZERO, |s| Vec3::from_array(s.rebase)) - self.frame;
            for mount in sheet.bind.iter_mut().filter(|b| b.count != 0) {
                mount.application += delta;
            }
        }
        for garment in self.garment_history.values_mut() {
            garment.center += delta;
        }
        for (_, bone) in self.bone_history.entries.values_mut() {
            shift_place(&mut bone[12..], by);
        }
        for packet in &mut self.panel_packets {
            packet[4..].iter_mut().for_each(|x| shift_place(x, by));
        }
        for &base in &self.indexed.sheet_bases {
            let b = base as usize;
            if b + 8 <= self.indexed.gpu_words.len() {
                for row in &mut self.indexed.gpu_words[b + 6..b + 8] {
                    let mut place = row.map(f32::from_bits);
                    shift_place(&mut place, by);
                    *row = place.map(f32::to_bits);
                }
            }
        }
        for packet in self.garment_packets.iter_mut().filter(|p| p[0][3] != 0.0) {
            shift_place(&mut packet[0], by);
            shift_place(&mut packet[2], by);
        }
    }
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (`b"PECL"`, v1)
// ============================================================================

struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Self {
        Self(Vec::with_capacity(4096))
    }
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        let norm = norm_zero(v);
        self.u32(norm.to_bits());
    }
    fn vec3(&mut self, v: Vec3) {
        self.f32(v.x);
        self.f32(v.y);
        self.f32(v.z);
    }
    fn f32s(&mut self, slice: &[f32]) {
        for &v in slice {
            self.f32(v);
        }
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
    fn opt_str(&mut self, s: &Option<String>) {
        match s {
            Some(v) => {
                self.bool(true);
                self.str(v);
            }
            None => self.bool(false),
        }
    }
    fn metrics(&mut self, m: &Metrics) {
        self.vec3(m.air);
        self.vec3(m.reaction);
        self.vec3(m.torque);
        self.vec3(m.center);
        self.vec3(m.wind);
        self.f32s(&m.strain);
        self.f32(m.tension);
        self.f32(m.opening);
        self.f32(m.area);
        self.f32(m.pascals);
        self.f32(m.depth);
        self.f32(m.kinetic);
        self.f32(m.speed);
        self.u32(m.fixed);
        self.u32(m.contacts);
        self.u32(m.transferred);
        self.vec3(m.requested);
        self.u32(m.clipped);
    }
    fn flow(&mut self, f: &Flow) {
        self.bool(f.active);
        self.bool(f.pending);
        self.u32(f.source_tick);
        self.u32(f.received_tick);
        self.u32(f.response);
        self.vec3(f.mean);
        self.vec3(f.gust);
    }
    fn tracked(&mut self, t: &Tracked) {
        self.opt_str(&t.id);
        self.vec3(t.center);
        self.f32s(&t.rotation);
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "cloth snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated cloth snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte {other} in cloth snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in cloth snapshot".into());
        }
        Ok(norm_zero(v))
    }
    fn vec3(&mut self) -> Result<Vec3> {
        Ok(Vec3::new(self.f32()?, self.f32()?, self.f32()?))
    }
    fn f32_array<const K: usize>(&mut self) -> Result<[f32; K]> {
        let mut out = [0.0; K];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in cloth snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in cloth snapshot: {e}"))
    }
    fn opt_str(&mut self, max_len: usize) -> Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.string(max_len)?))
        } else {
            Ok(None)
        }
    }
    fn metrics(&mut self) -> Result<Metrics> {
        Ok(Metrics {
            air: self.vec3()?,
            reaction: self.vec3()?,
            torque: self.vec3()?,
            center: self.vec3()?,
            wind: self.vec3()?,
            strain: self.f32_array::<3>()?,
            tension: self.f32()?,
            opening: self.f32()?,
            area: self.f32()?,
            pascals: self.f32()?,
            depth: self.f32()?,
            kinetic: self.f32()?,
            speed: self.f32()?,
            fixed: self.u32()?,
            contacts: self.u32()?,
            transferred: self.u32()?,
            requested: self.vec3()?,
            clipped: self.u32()?,
        })
    }
    fn flow(&mut self) -> Result<Flow> {
        Ok(Flow {
            active: self.bool()?,
            pending: self.bool()?,
            source_tick: self.u32()?,
            received_tick: self.u32()?,
            response: self.u32()?,
            mean: self.vec3()?,
            gust: self.vec3()?,
        })
    }
    fn tracked(&mut self) -> Result<Tracked> {
        Ok(Tracked {
            id: self.opt_str(256)?,
            center: self.vec3()?,
            rotation: self.f32_array::<4>()?,
        })
    }
}

fn normalize_json_floats(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(normalize_json_floats),
        Value::Object(o) => o.values_mut().for_each(normalize_json_floats),
        Value::Number(n) => {
            if let Some(f) = n.as_f64()
                && f == 0.0
            {
                *n = serde_json::Number::from(0);
            }
        }
        _ => {}
    }
}

impl PluginState for ClothState {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn snapshot(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);
        w.u32(self.tick);
        w.u32(self.seed);

        // Config as canonical JSON.
        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        normalize_json_floats(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        // Panels (BTreeMap canonical order)
        w.u32(self.panels.len() as u32);
        for (id, p) in &self.panels {
            w.str(id);
            w.u32(p.tick);
            w.u32(p.broken);
            w.u32(p.pins);
            w.vec3(p.origin);
            w.f32s(&p.pattern);
            for &x in &p.x {
                w.vec3(x);
            }
            for &v in &p.v {
                w.vec3(v);
            }
            w.f32s(&p.rest);
            w.metrics(&p.m);
            w.flow(&p.flow);
        }

        // Sheets (BTreeMap canonical order)
        w.u32(self.sheets.len() as u32);
        for (id, s) in &self.sheets {
            w.str(id);
            w.u32(s.tick);
            w.u32(s.topology);
            w.u32(s.binding);
            w.bool(s.active);
            w.bool(s.authority);
            w.u32(s.quality);
            w.u32(s.substeps);
            w.u32(s.iterations);
            w.u32(s.n);
            w.u32(s.triangles);
            w.u32(s.constraints);
            w.u32(s.rv);
            w.u32(s.rf);
            w.u32(s.limit);
            w.u32(s.seams);
            w.u32(s.mounts);
            w.u32(s.broken);
            w.u32(s.events);
            w.bool(s.restart);
            w.vec3(s.origin);
            w.vec3(s.rebase);
            w.u32(s.packet_bytes);
            let n = (s.n as usize).min(s.x.len());
            for i in 0..n {
                w.vec3(s.x[i]);
                w.vec3(s.v[i]);
                w.vec3(s.target[i]);
                w.u32(s.pinned[i]);
                w.f32(s.strain[i]);
                w.f32(s.masses[i]);
                w.f32(s.depth[i]);
            }
            let mounts = (s.mounts as usize).min(s.bind.len());
            for k in 0..mounts {
                let a = &s.bind[k];
                w.u32(a.id);
                w.bool(a.attached);
                w.bool(a.automatic);
                w.str(&a.body);
                w.u32(a.mode);
                w.u32(a.space);
                w.bool(a.relocated);
                w.vec3(a.point);
                w.f32(a.strength);
                w.f32(a.distance);
                w.f32(a.compliance);
                w.vec3(a.reaction);
                w.vec3(a.torque);
                w.vec3(a.application);
                w.f32(a.error);
                w.u32(a.count);
                w.bool(a.submitted);
                w.bool(a.queued);
                w.f32(a.scale);
            }
            let seams = (s.seams as usize).min(s.weld.len());
            for k in 0..seams {
                let st = &s.weld[k];
                w.u32(st.id);
                w.u32(st.segment);
                w.u32(st.at);
                w.u32(st.cause);
                w.u32(st.over);
                w.u32(st.duration);
                w.f32(st.tension);
                w.f32(st.gap);
                w.u32(st.a);
                w.u32(st.b);
            }
            let ev = (s.events as usize).min(s.history.len());
            for k in 0..ev {
                w.u32(s.history[k]);
            }
            for tr in &s.previous {
                w.tracked(tr);
            }
            w.u32(s.edits.len() as u32);
            for ed in &s.edits {
                w.u32(ed.region);
                w.u32(ed.property);
                w.f32(ed.value);
            }
            w.metrics(&s.m);
            w.flow(&s.flow);
            let st = &s.stats;
            w.u32(st.contacts);
            w.u32(st.checks);
            w.u32(st.self_hits);
            w.u32(st.sweeps);
            w.f32(st.residual);
            w.u32(st.exhausted);
            w.u32(st.clipped);
            w.f32(st.mass);
            w.f32(st.pin_error);
            w.u32(st.samples);
            w.u32(st.teleported);
            w.u32(st.work);
            w.u32(st.panels);
            w.u32(st.limiting);
            w.u32(st.rejections);
            w.u32(st.first_rejected);
            w.u32(st.initial_tests);
            w.u32(st.initial_overlaps);
            w.f32(st.initial_depth);
            w.u32(st.coupled_hits);
        }

        // Garment history
        w.u32(self.garment_history.len() as u32);
        for (&slot, tr) in &self.garment_history {
            w.u32(slot as u32);
            w.tracked(tr);
        }

        // Bone history
        w.u32(self.bone_history.entries.len() as u32);
        for ((ent, node), &(t, ref mat)) in &self.bone_history.entries {
            w.str(ent);
            w.u32(*node);
            w.u32(t);
            w.f32s(mat);
        }

        // Entity mutable record flags (active + quality_range dynamic fields)
        w.u32(self.entity_records.len() as u32);
        for (id, rec) in &self.entity_records {
            w.str(id);
            w.bool(rec.surface.as_ref().is_some_and(|s| s.active));
            if let Some(qr) = &rec.quality_range {
                w.bool(true);
                w.f32(qr.distance);
                w.bool(qr.selected);
                w.bool(qr.at_distance);
                w.u32(qr.representation);
                w.u32(qr.refusal);
            } else {
                w.bool(false);
            }
        }

        // Only a world whose origin has moved has these.
        if self.frame != Vec3::ZERO {
            w.vec3(self.frame);
        }
        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        let magic = r.take(4)?;
        if magic != SNAPSHOT_MAGIC {
            return Err("invalid cloth snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported cloth snapshot version {version}"));
        }
        let tick = r.u32()?;
        let seed = r.u32()?;

        let cfg_len = r.u32()? as usize;
        if cfg_len > 64 * 1024 * 1024 || cfg_len > r.remaining() {
            return Err("cloth snapshot config exceeds limit".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: ClothConfig = serde_json::from_slice(cfg_bytes)
            .map_err(|e| format!("invalid cloth snapshot config: {e}"))?;
        config.validate()?;

        let panel_count = r.u32()? as usize;
        if panel_count > SAFE_MAX_COUNT || panel_count > r.remaining() {
            return Err("cloth snapshot panel count exceeds limit".into());
        }
        let mut panels = BTreeMap::new();
        for _ in 0..panel_count {
            let id = r.string(256)?;
            let mut p = Panel::new(id.clone());
            p.tick = r.u32()?;
            p.broken = r.u32()?;
            p.pins = r.u32()?;
            p.origin = r.vec3()?;
            p.pattern = r.f32_array::<8>()?;
            for slot in &mut p.x {
                *slot = r.vec3()?;
            }
            for slot in &mut p.v {
                *slot = r.vec3()?;
            }
            p.rest = r.f32_array::<EDGES>()?;
            p.m = r.metrics()?;
            p.flow = r.flow()?;
            panels.insert(id, p);
        }

        let sheet_count = r.u32()? as usize;
        if sheet_count > SAFE_MAX_COUNT || sheet_count > r.remaining() {
            return Err("cloth snapshot sheet count exceeds limit".into());
        }
        let mut sheets = BTreeMap::new();
        for _ in 0..sheet_count {
            let id = r.string(256)?;
            let mut s = Sheet::new(id.clone());
            s.tick = r.u32()?;
            s.topology = r.u32()?;
            s.binding = r.u32()?;
            s.active = r.bool()?;
            s.authority = r.bool()?;
            s.quality = r.u32()?;
            s.substeps = r.u32()?;
            s.iterations = r.u32()?;
            s.n = r.u32()?;
            s.triangles = r.u32()?;
            s.constraints = r.u32()?;
            s.rv = r.u32()?;
            s.rf = r.u32()?;
            s.limit = r.u32()?;
            s.seams = r.u32()?;
            s.mounts = r.u32()?;
            s.broken = r.u32()?;
            s.events = r.u32()?;
            s.restart = r.bool()?;
            s.origin = r.vec3()?;
            s.rebase = r.vec3()?;
            s.packet_bytes = r.u32()?;
            let n = s.n as usize;
            let mounts = s.mounts as usize;
            let seams = s.seams as usize;
            let events = s.events as usize;
            if n > SAFE_MAX_COUNT
                || mounts > SAFE_MAX_COUNT
                || seams > SAFE_MAX_COUNT
                || events > SAFE_MAX_COUNT
                || n > r.remaining() / 52
                || mounts > r.remaining() / 64
                || seams > r.remaining() / 40
                || events > r.remaining() / 4
            {
                return Err("cloth snapshot sheet array bounds exceeded".into());
            }
            s.x = Vec::with_capacity(n);
            s.v = Vec::with_capacity(n);
            s.target = Vec::with_capacity(n);
            s.pinned = Vec::with_capacity(n);
            s.strain = Vec::with_capacity(n);
            s.masses = Vec::with_capacity(n);
            s.depth = Vec::with_capacity(n);
            for _ in 0..n {
                s.x.push(r.vec3()?);
                s.v.push(r.vec3()?);
                s.target.push(r.vec3()?);
                s.pinned.push(r.u32()?);
                s.strain.push(r.f32()?);
                s.masses.push(r.f32()?);
                s.depth.push(r.f32()?);
            }
            s.bind = Vec::with_capacity(mounts);
            for _ in 0..mounts {
                s.bind.push(Attachment {
                    id: r.u32()?,
                    attached: r.bool()?,
                    automatic: r.bool()?,
                    body: r.string(256)?,
                    mode: r.u32()?,
                    space: r.u32()?,
                    relocated: r.bool()?,
                    point: r.vec3()?,
                    strength: r.f32()?,
                    distance: r.f32()?,
                    compliance: r.f32()?,
                    reaction: r.vec3()?,
                    torque: r.vec3()?,
                    application: r.vec3()?,
                    error: r.f32()?,
                    count: r.u32()?,
                    submitted: r.bool()?,
                    queued: r.bool()?,
                    scale: r.f32()?,
                });
            }
            s.weld = Vec::with_capacity(seams);
            for _ in 0..seams {
                s.weld.push(Stitch {
                    id: r.u32()?,
                    segment: r.u32()?,
                    at: r.u32()?,
                    cause: r.u32()?,
                    over: r.u32()?,
                    duration: r.u32()?,
                    tension: r.f32()?,
                    gap: r.f32()?,
                    a: r.u32()?,
                    b: r.u32()?,
                });
            }
            s.history = Vec::with_capacity(events);
            for _ in 0..events {
                s.history.push(r.u32()?);
            }
            for slot in &mut s.previous {
                *slot = r.tracked()?;
            }
            let edit_count = r.u32()? as usize;
            if edit_count > SAFE_MAX_COUNT || edit_count > r.remaining() / 12 {
                return Err("cloth snapshot sheet edits count exceeds limit".into());
            }
            s.edits = Vec::with_capacity(edit_count);
            for _ in 0..edit_count {
                s.edits.push(Edit {
                    region: r.u32()?,
                    property: r.u32()?,
                    value: r.f32()?,
                });
            }
            s.m = r.metrics()?;
            s.flow = r.flow()?;
            s.stats = Measured {
                contacts: r.u32()?,
                checks: r.u32()?,
                self_hits: r.u32()?,
                sweeps: r.u32()?,
                residual: r.f32()?,
                exhausted: r.u32()?,
                clipped: r.u32()?,
                mass: r.f32()?,
                pin_error: r.f32()?,
                samples: r.u32()?,
                teleported: r.u32()?,
                work: r.u32()?,
                panels: r.u32()?,
                limiting: r.u32()?,
                rejections: r.u32()?,
                first_rejected: r.u32()?,
                initial_tests: r.u32()?,
                initial_overlaps: r.u32()?,
                initial_depth: r.f32()?,
                coupled_hits: r.u32()?,
            };
            sheets.insert(id, s);
        }

        let gh_count = r.u32()? as usize;
        if gh_count > SAFE_MAX_COUNT || gh_count > r.remaining() / 4 {
            return Err("cloth snapshot garment history count exceeds limit".into());
        }
        let mut garment_history = BTreeMap::new();
        for _ in 0..gh_count {
            let slot = r.u32()? as usize;
            let tr = r.tracked()?;
            garment_history.insert(slot, tr);
        }

        let bh_count = r.u32()? as usize;
        if bh_count > SAFE_MAX_COUNT || bh_count > r.remaining() / 64 {
            return Err("cloth snapshot bone history count exceeds limit".into());
        }
        let mut bone_history = BoneHistory::default();
        for _ in 0..bh_count {
            let ent = r.string(256)?;
            let node = r.u32()?;
            let t = r.u32()?;
            let mat = r.f32_array::<16>()?;
            bone_history.entries.insert((ent, node), (t, mat));
        }

        let mut entity_flags = Vec::new();
        let rec_count = r.u32()? as usize;
        if rec_count > SAFE_MAX_COUNT || rec_count > r.remaining() / 4 {
            return Err("cloth snapshot entity records count exceeds limit".into());
        }
        for _ in 0..rec_count {
            let id = r.string(256)?;
            let active = r.bool()?;
            let qr_state = if r.bool()? {
                Some((r.f32()?, r.bool()?, r.bool()?, r.u32()?, r.u32()?))
            } else {
                None
            };
            entity_flags.push((id, active, qr_state));
        }

        let frame = if r.pos == bytes.len() { Vec3::ZERO } else { r.vec3()? };
        if r.pos != bytes.len() {
            return Err("trailing bytes in cloth snapshot".into());
        }

        self.tick = tick;
        self.seed = seed;
        self.config = config;
        self.panels = panels;
        self.sheets = sheets;
        self.garment_history = garment_history;
        self.bone_history = bone_history;
        self.frame = frame;
        for (id, active, qr_state) in entity_flags {
            if let Some(rec) = self.entity_records.get_mut(&id) {
                if let Some(surf) = rec.surface.as_mut() {
                    surf.active = active;
                }
                if let (Some(qr), Some((dist, sel, at_dist, repr, refu))) =
                    (rec.quality_range.as_mut(), qr_state)
                {
                    qr.distance = dist;
                    qr.selected = sel;
                    qr.at_distance = at_dist;
                    qr.representation = repr;
                    qr.refusal = refu;
                }
            }
        }
        self.rebuild_derived();
        Ok(())
    }
}

// ============================================================================
// `SimPlugin` Implementation
// ============================================================================

impl SimPlugin for ClothPlugin {
    fn id(&self) -> PluginId {
        "cloth"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "character-animation"]
    }

    fn is_active(&self, project: &Project) -> bool {
        ClothConfig::is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        self.is_active(project) || crate::schema::uses_live_models(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        ClothConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            ClothConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            ClothConfig::from_value(ctx.config)?
        };
        let state = ClothState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let cloth = state
            .as_any_mut()
            .downcast_mut::<ClothState>()
            .ok_or("invalid ClothState")?;
        cloth.tick = ctx.tick;
        Ok(())
    }

    fn animation(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let cloth = state
            .as_any_mut()
            .downcast_mut::<ClothState>()
            .ok_or("invalid ClothState")?;
        let Some(provider) = ctx.pose() else {
            return Ok(());
        };
        // Pre-sample any bone/socket joints bound on active sheets or garments.
        let tick = ctx.tick;
        for (id, rec) in &cloth.entity_records {
            if let Some(anchors) = &rec.anchors {
                for k in 0..anchors.count as usize {
                    if anchors.spaces.get(k).copied().unwrap_or(0) >= 2 {
                        let target = anchors
                            .targets
                            .get(k)
                            .and_then(|t| t.as_deref())
                            .unwrap_or(id.as_str());
                        let node = anchors.nodes.get(k).copied().unwrap_or(0);
                        let _ = cloth
                            .bone_history
                            .sample_joint(Some(provider), target, node, tick);
                    }
                }
            }
            if let Some(g) = &rec.garment
                && g.joint != [0, 0, 0]
            {
                let _ = cloth
                    .bone_history
                    .sample_joint(Some(provider), id, g.joint[2], tick);
            }
        }
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let cloth = state
            .as_any_mut()
            .downcast_mut::<ClothState>()
            .ok_or("invalid ClothState")?;
        cloth.tick = ctx.tick;
        let tick = ctx.tick;
        let dt = ctx.dt;
        let seconds = tick as f32 / world::HZ as f32;
        let gravity = Vec3::from_array(ctx.physics.config().gravity);
        let atmo = ctx.atmosphere();
        let pose_provider = ctx.pose();

        // Snapshot latest poses into a map for uniform closure lookup without borrow conflicts.
        let mut live_poses = cloth.entity_poses.clone();
        for pose in live_poses.values_mut() {
            pose.translation += cloth.frame;
        }
        for (id, pres) in ctx.poses.iter() {
            live_poses.insert(
                id.clone(),
                EntityPose {
                    translation: Vec3::from_array(pres.translation),
                    rotation: pres.rotation,
                },
            );
        }
        for (id, pose) in ctx.physics.poses() {
            live_poses.insert(
                id.to_string(),
                EntityPose {
                    translation: Vec3::from_array(pose.translation),
                    rotation: pose.rotation,
                },
            );
        }
        let pose_of = |id: &str| -> Option<EntityPose> { live_poses.get(id).copied() };

        // Resolve analytical config colliders.
        let config = cloth.config.placed(cloth.frame);
        let extra_colliders: Vec<Obstacle> = config
            .colliders
            .iter()
            .map(|c| Obstacle::from_config(c, &pose_of))
            .collect();

        // 1. Update cosmetic wardrobe / garments.
        cloth.garment_packets = wardrobe::update(
            &mut cloth.garment_history,
            &cloth.entity_records,
            &config,
            tick,
            seconds,
            ctx.stage,
            atmo,
            pose_provider,
            &pose_of,
            &mut cloth.bone_history,
        )?;

        // 2. Partition active indexed sheets vs procedural panels.
        let sheet_ids: Vec<String> = cloth
            .entity_records
            .iter()
            .filter(|(_, r)| r.has_indexed_surface())
            .map(|(id, _)| id.clone())
            .collect();
        let panel_ids: Vec<String> = cloth.panels.keys().cloned().collect();

        // 3. Step all indexed triangle-mesh sheets.
        cloth.indexed = crate::indexed::step_all(
            &mut cloth.sheets,
            &mut cloth.entity_records,
            &sheet_ids,
            panel_ids.len(),
            tick,
            dt,
            seconds,
            gravity,
            &config,
            cloth.frame,
            ctx.stage,
            atmo,
            pose_provider,
            &pose_of,
            &mut cloth.bone_history,
            ctx.physics,
            &extra_colliders,
        )?;

        // 4. Step all procedural 7×8 split-leaf panels (unlimited up to `config.max_panels`).
        cloth.panel_packets.clear();
        cloth.panel_packets.reserve(panel_ids.len());
        let env = StepEnv {
            tick,
            dt,
            gravity,
            seconds,
            substeps: cloth.config.substeps,
            iterations: cloth.config.iterations,
            wind_coupling: cloth.config.wind_coupling,
            stage: ctx.stage,
            atmo,
            extra_colliders: &extra_colliders,
        };
        for id in &panel_ids {
            let (pose, fab_comp) = if let Some(rec) = cloth.entity_records.get(id) {
                let pose = cloth
                    .resolve_pose(ctx, id)
                    .ok_or_else(|| format!("cloth panel entity {id:?} has no pose"))?;
                let fab = rec.fabric.clone().unwrap_or_default();
                (pose, fab)
            } else if let Some(pcfg) = config.panels.iter().find(|p| p.id == *id) {
                let pose = pcfg
                    .follow
                    .as_deref()
                    .and_then(|f| cloth.resolve_pose(ctx, f))
                    .unwrap_or(EntityPose {
                        translation: Vec3::from_array(pcfg.position),
                        rotation: pcfg.rotation,
                    });
                (pose, pcfg.fabric.clone())
            } else {
                continue;
            };
            let mut cfg = PanelFabric::from(&fab_comp);
            cfg.apply_global_config(&cloth.config);
            let p = cloth.panels.get_mut(id).unwrap();
            p.flow.deliver(&mut cfg, &p.m, tick);
            let mut pkt: PanelPacket = [[0.0; 4]; PANEL_PACKET_WORDS];
            solve::frame(p, &cfg, pose, &env, ctx.physics, &mut pkt);
            let m_copy = p.m;
            let broken = p.broken;
            cloth.panel_packets.push(pkt);

            if let Some(fab) = cloth
                .entity_records
                .get_mut(id)
                .and_then(|r| r.fabric.as_mut())
            {
                fab.air = m_copy.air.to_array();
                fab.reaction = m_copy.reaction.to_array();
                fab.strain = m_copy.strain;
                fab.contacts = m_copy.contacts;
                fab.torn = broken;
                fab.opening = m_copy.opening;
            }
        }

        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let cloth = state
            .as_any_mut()
            .downcast_mut::<ClothState>()
            .ok_or("invalid ClothState")?;
        cloth.shift(Vec3::from_array(delta));
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<ClothState>(),
            next.as_any_mut().downcast_mut::<ClothState>(),
        ) else {
            return Ok(());
        };
        let carry_all = carry.extensions.contains("cloth");
        for (id, panel) in &old.panels {
            if carry_all || carry.entities.contains(id) {
                if new.panels.len() < new.config.max_panels || new.panels.contains_key(id) {
                    new.panels.insert(id.clone(), panel.clone());
                }
            }
        }
        for (id, sheet) in &old.sheets {
            if carry_all || carry.entities.contains(id) {
                if new.sheets.len() < new.config.max_sheets || new.sheets.contains_key(id) {
                    let mut sheet = sheet.clone();
                    sheet.rebase += old.frame - new.frame;
                    new.sheets.insert(id.clone(), sheet);
                }
            }
        }
        // Reset transient skeletal & garment interpolation histories across level handoff.
        new.garment_history.clear();
        new.bone_history.entries.clear();
        new.rebuild_derived();
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        controls::build_script_schema()
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let cloth = state
            .as_any()
            .downcast_ref::<ClothState>()
            .ok_or("invalid ClothState")?;
        controls::handle_query(cloth, method, args, ctx)
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let cloth = state
            .as_any_mut()
            .downcast_mut::<ClothState>()
            .ok_or("invalid ClothState")?;
        controls::handle_command(cloth, method, args, ctx)
    }
}
