//! Unified simulation runtime (`DestructionState` + `SimPlugin` + canonical `b"PEDE"`
//! binary snapshot/restore + Psychoscript API parity).

use crate::contact;
use crate::damage;
use crate::debris::{self, DebrisPacket};
use crate::dispatch;
use crate::events;
use crate::graph::{self, Graph};
use crate::requests::{self, arg_set, arg_u32, arg_vec3};
use crate::schema::{
    BreakableComponent, CollectionComponent, ContactTailComponent, DebrisComponent, DestructionConfig,
    DispatchComponent, FragmentPolicyComponent, HistoryComponent, LinksComponent, NodeComponent,
    ScheduledComponent, read_entity_component_raw,
};
use crate::sets::{self, Edge, Flags, PartSet, Size};
use crate::wreck::{self, Wrecks};
use crate::{
    ABSENT, CONFLICT, DestructionPlugin, ID, MAX_BONDS, MAX_DEBRIS_PACKETS, MAX_PARTS, MAX_POOL, N,
    PAYLOAD_WORDS, RANGE, Reply, STALE, canon_f32,
};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use std::sync::Arc;
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEDE";
/// Every assembly small and undivided. These bytes never change.
const SNAPSHOT_VERSION: u32 = 1;
/// Sets with their length, and arrays without the zeros at their end.
const SNAPSHOT_VERSION_WIDE: u32 = 2;
/// One of the above, followed by the breakable models that were struck.
const SNAPSHOT_VERSION_WRECKS: u32 = 3;
const MAX_SNAPSHOT_COLLECTIONS: usize = 4096;
const MAX_SNAPSHOT_NODES: usize = 1 << 20;
const MAX_SNAPSHOT_CONFIG: usize = 256 << 20;

/// Complete deterministic runtime state for one destructible assembly (or standalone debris emitter).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollectionRuntime {
    pub id: String,
    pub collection: CollectionComponent,
    pub links: LinksComponent,
    pub dispatch: DispatchComponent,
    pub scheduled: ScheduledComponent,
    pub history: HistoryComponent,
    pub contact_tail: ContactTailComponent,
    pub fragment_policy: Option<FragmentPolicyComponent>,
    pub debris: Option<DebrisComponent>,
    /// Dynamic parts currently submerged in `WaterField` (for splash entry edge detection).
    pub submerged: PartSet,
    /// Lookups made from the fixed parts of the components. Never saved.
    pub made: Made,
}

/// The graph of a runtime, once made. It says nothing that the components do not.
#[derive(Clone, Debug, Default)]
pub struct Made(Option<Arc<Graph>>);

impl PartialEq for Made {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl CollectionRuntime {
    #[inline]
    pub fn has_collection(&self) -> bool {
        self.collection.revision != 0 && self.collection.count > 0
    }

    #[inline]
    pub fn has_debris(&self) -> bool {
        self.debris.as_ref().is_some_and(|d| d.revision != 0)
    }

    pub fn size(&self) -> Size {
        Size::of(&self.collection)
    }

    /// Give every array the length for this assembly and make its lookups. Free when nothing has
    /// changed since the last call.
    pub fn normalize(&mut self) {
        let size = self.size();
        let made = self.made.0.as_ref().is_some_and(|graph| graph.fits(self));
        if made
            && self.links.id.len() == size.bond_rows()
            && self.dispatch.now.len() == size.part_rows()
            && self.history.tick.len() == size.ring_rows()
        {
            return;
        }
        self.collection.normalize();
        self.links.fit(size);
        self.dispatch.fit(size);
        self.scheduled.fit(size);
        self.history.fit(size);
        self.contact_tail.fit(size);
        self.submerged.fit(size.parts);
        if let Some(ref mut fp) = self.fragment_policy {
            fp.normalize();
        }
        if let Some(ref mut d) = self.debris {
            d.fit(size);
        }
        self.made = Made(
            self.has_collection()
                .then(|| Arc::new(Graph::from_runtime(self))),
        );
    }

    pub fn graph(&self) -> Arc<Graph> {
        match &self.made.0 {
            Some(graph) if graph.fits(self) => graph.clone(),
            _ => Arc::new(Graph::from_runtime(self)),
        }
    }

    /// The form that snapshots of version 1 can hold.
    fn small(&self) -> bool {
        self.size().small()
            && !self.collection.split
            && self.dispatch.last_payload.len() == PAYLOAD_WORDS
            && self.scheduled.slots() == crate::S
            && self.scheduled.active_hi == 0
            && self
                .debris
                .as_ref()
                .is_none_or(|d| d.materials.len() <= crate::DEBRIS_PALETTE)
    }
}

/// Complete deterministic runtime state for `pe-destruction`.
#[derive(Clone, Debug, Default)]
pub struct DestructionState {
    // --- Authoritative state (serialized in canonical binary PEDE snapshot) ---
    pub tick: u32,
    pub config: DestructionConfig,
    pub collections: BTreeMap<String, CollectionRuntime>,
    pub nodes: BTreeMap<String, NodeComponent>,

    /// Finished models that break, and what has become of them.
    pub wrecks: Wrecks,

    // --- Derived deterministic cache (rebuilt on post_physics and restore) ---
    pub debris_packets: Vec<DebrisPacket>,
}

impl DestructionState {
    /// Move every place in the world, in the state and in the packets made from it.
    fn shift(&mut self, delta: [f32; 3]) {
        for rt in self.collections.values_mut() {
            if rt.collection.support.is_none() {
                shift_place(&mut rt.collection.rest, delta);
            }
            let seen = rt.history.kind.iter().zip(&mut rt.history.point);
            for (_, point) in seen.filter(|(kind, _)| **kind != 0) {
                shift_place(point, delta);
            }
            let tail = &mut rt.contact_tail;
            for (axis, by) in [&mut tail.x, &mut tail.y, &mut tail.z]
                .into_iter()
                .zip(delta)
            {
                axis.iter_mut().for_each(|v| *v += by);
            }
            if let Some(debris) = &mut rt.debris {
                debris.floor += delta[1];
            }
        }
        for packet in &mut self.debris_packets {
            shift_place(&mut packet[0], delta);
            packet[5][0] += delta[1];
        }
    }

    pub fn from_project(project: &Project, config: DestructionConfig) -> Result<Self> {
        config.validate()?;
        let mut collections: BTreeMap<String, CollectionRuntime> = BTreeMap::new();
        let mut nodes: BTreeMap<String, NodeComponent> = BTreeMap::new();

        // 1. Load inline assemblies from `game.pluginConfigs["destruction"].assemblies`.
        for asm in &config.assemblies {
            let mut rt = CollectionRuntime {
                id: asm.id.clone(),
                collection: asm.collection.clone(),
                links: asm.links.clone(),
                dispatch: asm.dispatch.clone(),
                scheduled: asm.scheduled.clone(),
                history: asm.history.clone(),
                contact_tail: asm.contact_tail.clone(),
                fragment_policy: asm.fragment_policy.clone(),
                debris: asm.debris.clone(),
                ..Default::default()
            };
            rt.normalize();
            collections.insert(asm.id.clone(), rt);
        }

        // 2. Load entity-attached `destruction.*` components (`PluginData` with legacy `Extensions` fallback).
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Node") {
                let comp: NodeComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Node: {e}", entity.id))?;
                comp.validate()?;
                nodes.insert(entity.id.clone(), comp);
            }

            let c_raw = read_entity_component_raw(entity, "Collection");
            let l_raw = read_entity_component_raw(entity, "Links");
            let d_raw = read_entity_component_raw(entity, "Dispatch");
            let s_raw = read_entity_component_raw(entity, "Scheduled");
            let h_raw = read_entity_component_raw(entity, "History");
            let t_raw = read_entity_component_raw(entity, "ContactTail");
            let fp_raw = read_entity_component_raw(entity, "FragmentPolicy");
            let deb_raw = read_entity_component_raw(entity, "Debris");

            if c_raw.is_none()
                && l_raw.is_none()
                && d_raw.is_none()
                && s_raw.is_none()
                && h_raw.is_none()
                && t_raw.is_none()
                && fp_raw.is_none()
                && deb_raw.is_none()
            {
                continue;
            }

            let mut rt = collections
                .remove(&entity.id)
                .unwrap_or_else(|| CollectionRuntime {
                    id: entity.id.clone(),
                    ..Default::default()
                });

            if let Some(raw) = c_raw {
                let c: CollectionComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Collection: {e}", entity.id))?;
                c.validate()?;
                rt.collection = c;
            }
            if let Some(raw) = l_raw {
                let l: LinksComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Links: {e}", entity.id))?;
                l.validate()?;
                rt.links = l;
            }
            if let Some(raw) = d_raw {
                let d: DispatchComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Dispatch: {e}", entity.id))?;
                d.validate()?;
                rt.dispatch = d;
            }
            if let Some(raw) = s_raw {
                let s: ScheduledComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Scheduled: {e}", entity.id))?;
                s.validate()?;
                rt.scheduled = s;
            }
            if let Some(raw) = h_raw {
                rt.history = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.History: {e}", entity.id))?;
            }
            if let Some(raw) = t_raw {
                rt.contact_tail = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.ContactTail: {e}", entity.id))?;
            }
            if let Some(raw) = fp_raw {
                let fp: FragmentPolicyComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.FragmentPolicy: {e}", entity.id))?;
                fp.validate()?;
                rt.fragment_policy = Some(fp);
            }
            if let Some(raw) = deb_raw {
                let mut deb: DebrisComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} destruction.Debris: {e}", entity.id))?;
                deb.validate()?;
                if deb.floor == 0.0 && config.default_floor != 0.0 {
                    deb.floor = config.default_floor;
                }
                rt.debris = Some(deb);
            }
            rt.normalize();
            collections.insert(entity.id.clone(), rt);
        }

        for node in nodes.values_mut() {
            if let Some(rt) = node.owner.as_ref().and_then(|owner| collections.get(owner)) {
                node.members.fit(rt.size().parts);
            }
        }

        let mut state = Self {
            tick: 0,
            config,
            collections,
            nodes,
            wrecks: Wrecks::from_project(project)?,
            debris_packets: Vec::new(),
        };
        state.rebuild_derived();
        Ok(state)
    }

    pub fn rebuild_derived(&mut self) {
        let cap = (self.config.max_debris_packets as usize).min(MAX_DEBRIS_PACKETS);
        self.debris_packets = debris::rebuild_packets(
            &self.collections,
            &self.wrecks,
            self.tick,
            cap,
            self.config.max_debris_fragments,
            self.config.default_wind,
        );
    }

    pub fn target_id(args: &Value) -> &str {
        args.get("target").and_then(Value::as_str).unwrap_or("")
    }
}

// ============================================================================
// Canonical Binary Snapshot Writer / Reader (Magic b"PEDE", versions 1 and 2)
// ============================================================================

/// A value whose zeros at the end of an array need no bytes.
trait Zero: Copy + Default + PartialEq {}
impl Zero for u32 {}
impl Zero for f32 {}
impl Zero for [f32; 3] {}

struct Writer {
    out: Vec<u8>,
    wide: bool,
}

impl Writer {
    fn new(wide: bool) -> Self {
        Self {
            out: Vec::with_capacity(4096),
            wide,
        }
    }
    fn set(&mut self, set: &PartSet) {
        if self.wide {
            self.vec_u32(set.words());
        } else {
            self.u32(set.words()[0]);
        }
    }
    fn sets(&mut self, sets: &[PartSet]) {
        self.u32(sets.len() as u32);
        sets.iter().for_each(|set| self.set(set));
    }
    fn flags(&mut self, flags: &Flags) {
        if self.wide {
            self.vec_u32(flags.words());
        } else {
            self.u32s(flags.words());
        }
    }
    fn edges(&mut self, edges: &[Edge]) {
        self.u32(edges.len() as u32);
        for edge in edges {
            match *edge {
                Edge::Mask(mask) if self.wide => {
                    self.bool(false);
                    self.u32(mask);
                }
                Edge::Pair(ends) if self.wide => {
                    self.bool(true);
                    self.u32s(&ends);
                }
                Edge::Mask(mask) => self.u32(mask),
                // Only an edge that names no two parts is still a pair here.
                Edge::Pair(_) => self.u32(0),
            }
        }
    }
    /// An array that is mostly zeros until something breaks. A wide one says how many rows it has
    /// and then holds those up to the last that is not zero.
    fn rows<T: Zero>(&mut self, rows: &[T], write: fn(&mut Self, T)) {
        self.u32(rows.len() as u32);
        let mut kept = rows;
        if self.wide {
            let used = rows
                .iter()
                .rposition(|row| *row != T::default())
                .map_or(0, |i| i + 1);
            self.u32(used as u32);
            kept = &rows[..used];
        }
        kept.iter().for_each(|row| write(self, *row));
    }
    fn rows_u32(&mut self, rows: &[u32]) {
        self.rows(rows, Self::u32);
    }
    fn rows_f32(&mut self, rows: &[f32]) {
        self.rows(rows, Self::f32);
    }
    fn rows_v3(&mut self, rows: &[[f32; 3]]) {
        self.rows(rows, |to, row| to.f32s(&row));
    }
    fn bytes(&mut self, b: &[u8]) {
        self.out.extend_from_slice(b);
    }
    fn bool(&mut self, v: bool) {
        self.out.push(u8::from(v));
    }
    fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.out.extend_from_slice(&canon_f32(v).to_le_bytes());
    }
    fn f32s(&mut self, vs: &[f32]) {
        for &v in vs {
            self.f32(v);
        }
    }
    fn u32s(&mut self, vs: &[u32]) {
        for &v in vs {
            self.u32(v);
        }
    }
    fn vec_u32(&mut self, vs: &[u32]) {
        self.u32(vs.len() as u32);
        self.u32s(vs);
    }
    fn vec_f32(&mut self, vs: &[f32]) {
        self.u32(vs.len() as u32);
        self.f32s(vs);
    }
    fn vec_v3(&mut self, vs: &[[f32; 3]]) {
        self.u32(vs.len() as u32);
        for v in vs {
            self.f32s(v);
        }
    }
    fn vec_v4(&mut self, vs: &[[f32; 4]]) {
        self.u32(vs.len() as u32);
        for v in vs {
            self.f32s(v);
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
    fn vec_opt_str(&mut self, vs: &[Option<String>]) {
        self.u32(vs.len() as u32);
        for v in vs {
            self.opt_str(v);
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    wide: bool,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            wide: false,
        }
    }
    /// The length of an array whose rows take at least `bytes` each. A length that the rest of the
    /// data cannot hold is refused before anything is allocated.
    fn len(&mut self, max_len: usize, bytes: usize) -> Result<usize> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err(format!(
                "pe-destruction snapshot array of {len} rows exceeds {max_len}"
            ));
        }
        if len * bytes > self.data.len() - self.pos {
            return Err("truncated pe-destruction snapshot".into());
        }
        Ok(len)
    }
    fn set(&mut self) -> Result<PartSet> {
        if self.wide {
            Ok(PartSet::from_words(&self.vec_u32(MAX_PARTS.div_ceil(32))?))
        } else {
            Ok(self.u32()?.into())
        }
    }
    fn sets(&mut self, max_len: usize) -> Result<Vec<PartSet>> {
        (0..self.len(max_len, 4)?).map(|_| self.set()).collect()
    }
    fn flags(&mut self) -> Result<Flags> {
        if self.wide {
            Ok(Flags::from_words(&self.vec_u32(MAX_BONDS.div_ceil(32))?))
        } else {
            Ok(self.u32_array::<3>()?.into())
        }
    }
    fn edges(&mut self, max_len: usize) -> Result<Vec<Edge>> {
        let len = self.len(max_len, 4)?;
        let edge = |_| {
            Ok(if self.wide && self.bool()? {
                Edge::Pair(self.u32_array()?)
            } else {
                Edge::Mask(self.u32()?)
            })
        };
        (0..len).map(edge).collect()
    }
    fn rows<T: Zero>(
        &mut self,
        max_len: usize,
        bytes: usize,
        read: fn(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        let len = self.len(max_len, if self.wide { 0 } else { bytes })?;
        let used = if self.wide {
            self.len(len, bytes)?
        } else {
            len
        };
        let mut out = Vec::with_capacity(len);
        for _ in 0..used {
            out.push(read(self)?);
        }
        out.resize(len, T::default());
        Ok(out)
    }
    fn rows_u32(&mut self, max_len: usize) -> Result<Vec<u32>> {
        self.rows(max_len, 4, Self::u32)
    }
    fn rows_f32(&mut self, max_len: usize) -> Result<Vec<f32>> {
        self.rows(max_len, 4, Self::f32)
    }
    fn rows_v3(&mut self, max_len: usize) -> Result<Vec<[f32; 3]>> {
        self.rows(max_len, 12, Self::f32_array)
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or("pe-destruction snapshot offset overflow")?;
        if end > self.data.len() {
            return Err("truncated pe-destruction snapshot".into());
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn bool(&mut self) -> Result<bool> {
        match self.take(1)?[0] {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!(
                "invalid bool byte {other} in pe-destruction snapshot"
            )),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> Result<f32> {
        let b = self.take(4)?;
        let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        if !v.is_finite() {
            return Err("non-finite f32 in pe-destruction snapshot".into());
        }
        Ok(canon_f32(v))
    }
    fn f32_array<const K: usize>(&mut self) -> Result<[f32; K]> {
        let mut out = [0.0f32; K];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn u32_array<const K: usize>(&mut self) -> Result<[u32; K]> {
        let mut out = [0u32; K];
        for slot in &mut out {
            *slot = self.u32()?;
        }
        Ok(out)
    }
    fn vec_u32(&mut self, max_len: usize) -> Result<Vec<u32>> {
        let len = self.len(max_len, 4)?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.u32()?);
        }
        Ok(out)
    }
    fn vec_f32(&mut self, max_len: usize) -> Result<Vec<f32>> {
        let len = self.len(max_len, 4)?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.f32()?);
        }
        Ok(out)
    }
    fn vec_v3(&mut self, max_len: usize) -> Result<Vec<[f32; 3]>> {
        let len = self.len(max_len, 12)?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.f32_array()?);
        }
        Ok(out)
    }
    fn vec_v4(&mut self, max_len: usize) -> Result<Vec<[f32; 4]>> {
        let len = self.len(max_len, 16)?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.f32_array()?);
        }
        Ok(out)
    }
    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("pe-destruction snapshot string exceeds limit".into());
        }
        let raw = self.take(len)?;
        std::str::from_utf8(raw)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 in pe-destruction snapshot".into())
    }
    fn opt_string(&mut self, max_len: usize) -> Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.string(max_len)?))
        } else {
            Ok(None)
        }
    }
    fn vec_opt_string(&mut self, max_len: usize) -> Result<Vec<Option<String>>> {
        let len = self.len(max_len, 1)?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.opt_string(128)?);
        }
        Ok(out)
    }
}

fn canon_json_f32_zero(v: &mut Value) {
    match v {
        Value::Array(arr) => arr.iter_mut().for_each(canon_json_f32_zero),
        Value::Object(map) => map.values_mut().for_each(canon_json_f32_zero),
        Value::Number(n) => {
            if let Some(x) = n.as_f64()
                && x == 0.0
                && x.is_sign_negative()
            {
                *n = serde_json::Number::from_f64(0.0).unwrap();
            }
        }
        _ => {}
    }
}

impl PluginState for DestructionState {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn clone_box(&self) -> Box<dyn PluginState> {
        Box::new(self.clone())
    }

    fn pieces(&self, entity: &str, alpha: f32) -> Option<world::visual::Pieces> {
        self.wrecks.pieces(entity, alpha)
    }

    fn broken(&self, entity: &str) -> bool {
        self.wrecks.broken(entity)
    }

    fn snapshot(&self) -> Vec<u8> {
        let own = self.snapshot_assemblies();
        if self.wrecks.is_empty() {
            return own;
        }
        let mut w = Writer::new(false);
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION_WRECKS);
        w.u32(own.len() as u32);
        w.bytes(&own);
        w.bytes(&self.wrecks.save());
        w.out
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-destruction snapshot magic".into());
        }
        if r.u32()? != SNAPSHOT_VERSION_WRECKS {
            self.restore_assemblies(bytes)?;
            self.wrecks.clear();
            self.rebuild_derived();
            return Ok(());
        }
        let own = r.u32()? as usize;
        let own = r.take(own)?;
        let mut wrecks = self.wrecks.clone();
        wrecks.load(&bytes[12 + own.len()..])?;
        self.restore_assemblies(own)?;
        self.wrecks = wrecks;
        self.rebuild_derived();
        Ok(())
    }
}

impl DestructionState {
    fn snapshot_assemblies(&self) -> Vec<u8> {
        let wide = self.collections.values().any(|rt| !rt.small())
            || self
                .nodes
                .values()
                .any(|node| node.members.words().len() > 1);
        let mut w = Writer::new(wide);
        w.bytes(SNAPSHOT_MAGIC);
        w.u32(if wide {
            SNAPSHOT_VERSION_WIDE
        } else {
            SNAPSHOT_VERSION
        });
        w.u32(self.tick);

        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        canon_json_f32_zero(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        // Nodes in deterministic BTreeMap order
        w.u32(self.nodes.len() as u32);
        for (id, node) in &self.nodes {
            w.str(id);
            w.opt_str(&node.owner);
            w.set(&node.members);
        }

        // Collections in deterministic BTreeMap order
        w.u32(self.collections.len() as u32);
        for (id, rt) in &self.collections {
            w.str(id);
            w.set(&rt.submerged);

            // CollectionComponent
            let c = &rt.collection;
            w.u32(c.revision);
            w.u32(c.count);
            w.u32(c.bonds);
            w.bool(c.free);
            w.vec_u32(&c.part);
            w.vec_v3(&c.local);
            w.vec_u32(&c.material);
            w.vec_opt_str(&c.hold);
            w.vec_v3(&c.radius);
            w.f32s(&c.rest);
            w.f32s(&c.rotation);
            w.bool(c.holder_frames);
            w.vec_v3(&c.holder_pivot);
            w.vec_v4(&c.holder_rotation);
            w.opt_str(&c.support);
            w.set(&c.original);
            w.u32(c.active);
            w.u32(c.rate);
            w.f32(c.impulse_scale);
            w.f32(c.impact_radius);
            w.f32(c.impact_floor);
            w.u32(c.layer);
            w.u32(c.mask);
            if wide {
                w.bool(c.split);
            }

            // LinksComponent
            let l = &rt.links;
            w.vec_u32(&l.id);
            w.edges(&l.edge);
            w.vec_v3(&l.centre);
            w.vec_u32(&l.material);
            w.vec_f32(&l.threshold);
            w.vec_f32(&l.original);
            w.vec_f32(&l.retention);
            w.vec_f32(&l.brittle);
            w.rows_f32(&l.retained);
            w.rows_f32(&l.input);
            w.rows_f32(&l.weight);
            w.rows_u32(&l.cause);
            w.rows_u32(&l.at);
            w.flags(&l.failed);
            w.flags(&l.goal);

            // DispatchComponent
            let d = &rt.dispatch;
            w.sets(&d.members);
            w.vec_opt_str(&d.bodies);
            w.vec_v3(&d.centre);
            w.vec_v4(&d.orientation);
            w.u32(d.pool_size);
            w.vec_opt_str(&d.now);
            w.vec_opt_str(&d.next);
            w.set(&d.supported);
            w.set(&d.next_supported);
            w.set(&d.pins);
            w.set(&d.goal_pins);
            w.u32(d.effective);
            w.u32(d.commit);
            w.u32(d.abort);
            w.flags(&d.plan);
            w.set(&d.plan_pins);
            w.rows_u32(&d.pin_cause);
            w.rows_u32(&d.plan_pin_cause);
            w.u32(d.pending);
            w.set(&d.restoring);
            w.u32(d.state_tick);
            w.u32(d.topology);
            w.set(&d.moved);
            w.u32(d.status);
            w.u32(d.load);
            w.set(&d.landed);
            w.set(&d.sleep);
            w.u32(d.contact_count);
            w.u32(d.truncated);
            w.u32(d.extra_contacts);
            w.u32(d.overflow_bodies);
            w.u32(d.impact_count);
            w.u32(d.loaded_bonds);
            w.u32(d.last_request);
            w.vec_u32(&d.last_payload);
            w.u32(d.last_method);
            w.u32(d.last_code);
            w.u32(d.last_affected);
            w.u32(d.last_tick);
            w.set(&d.impulse_part);
            w.f32s(&d.impulse_point);
            w.f32s(&d.impulse);

            // ScheduledComponent
            let s = &rt.scheduled;
            w.u32(s.active);
            if wide {
                w.u32(s.active_hi);
            }
            w.vec_u32(&s.request);
            w.vec_u32(&s.end);
            w.vec_u32(&s.start);
            w.vec_f32(&s.amount);
            w.vec_u32(&s.mode);
            w.rows_u32(&s.affected);
            w.rows_f32(&s.weights);
            w.vec_u32(&s.cause);
            w.vec_u32(&s.reason);
            w.vec_u32(&s.last);
            w.vec_u32(&s.code);

            // HistoryComponent
            let h = &rt.history;
            w.u32(h.sequence);
            w.u32(h.regular);
            w.u32(h.lost);
            w.u32(h.extra_from);
            w.u32(h.extra_to);
            w.rows_u32(&h.tick);
            w.rows_u32(&h.kind);
            w.rows_u32(&h.part);
            w.rows_u32(&h.bond);
            w.rows_v3(&h.point);
            w.rows_u32(&h.cause);
            w.rows_u32(&h.material);
            w.rows_f32(&h.input);
            w.rows_f32(&h.applied);

            // ContactTailComponent
            let t = &rt.contact_tail;
            w.u32(t.tick);
            w.rows_u32(&t.part);
            w.rows_u32(&t.material);
            w.rows_u32(&t.cause);
            w.rows_f32(&t.x);
            w.rows_f32(&t.y);
            w.rows_f32(&t.z);
            w.rows_f32(&t.input);

            // Optional FragmentPolicyComponent
            match &rt.fragment_policy {
                Some(fp) => {
                    w.bool(true);
                    w.u32(fp.length);
                    w.vec_u32(&fp.keys);
                    w.vec_u32(&fp.styles);
                    w.vec_u32(&fp.counts);
                }
                None => w.bool(false),
            }

            // Optional DebrisComponent
            match &rt.debris {
                Some(deb) => {
                    w.bool(true);
                    w.u32(deb.revision);
                    w.vec_u32(&deb.materials);
                    w.vec_v4(&deb.styles);
                    w.vec_v4(&deb.finish);
                    w.vec_u32(&deb.counts);
                    w.f32s(&deb.launch);
                    w.f32s(&deb.physics);
                    w.f32s(&deb.cleanup);
                    w.f32(deb.floor);
                    w.u32(deb.capacity);
                    w.u32(deb.cues);
                    w.f32(deb.wind);
                    w.bool(deb.splash);
                    w.f32s(&deb.air);
                    w.u32(deb.air_tick);
                    w.rows_v3(&deb.drift);
                    w.rows_u32(&deb.generation);
                    w.rows_u32(&deb.admitted);
                    w.rows_u32(&deb.reason);
                    w.rows_u32(&deb.last_change);
                    w.u32(deb.sources);
                    w.u32(deb.allocated);
                    w.u32(deb.dropped);
                    w.u32(deb.expired);
                    w.u32(deb.cleaned);
                    w.u32(deb.evicted);
                    w.u32(deb.through);
                    w.u32(deb.regular);
                    w.u32(deb.lost);
                    w.u32(deb.extra_from);
                    w.u32(deb.extra_to);
                    w.u32(deb.last_request);
                    w.vec_u32(&deb.last_payload);
                    w.u32(deb.last_tick);
                    w.u32(deb.last_affected);
                    w.u32(deb.last_method);
                }
                None => w.bool(false),
            }
        }

        w.out
    }

    fn restore_assemblies(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-destruction snapshot magic".into());
        }
        let ver = r.u32()?;
        r.wide = ver == SNAPSHOT_VERSION_WIDE;
        if !r.wide && ver != SNAPSHOT_VERSION {
            return Err(format!("unsupported pe-destruction snapshot version {ver}"));
        }
        let tick = r.u32()?;
        let cfg_len = r.u32()? as usize;
        if cfg_len > MAX_SNAPSHOT_CONFIG {
            return Err("pe-destruction snapshot config exceeds 256 MiB".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: DestructionConfig = world::parse_json_slice(cfg_bytes)?;
        config.validate()?;

        let node_count = r.u32()? as usize;
        if node_count > MAX_SNAPSHOT_NODES {
            return Err("pe-destruction snapshot node count out of bounds".into());
        }
        let mut nodes = BTreeMap::new();
        for _ in 0..node_count {
            let id = r.string(128)?;
            let owner = r.opt_string(128)?;
            let members = r.set()?;
            nodes.insert(id, NodeComponent { owner, members });
        }

        let col_count = r.u32()? as usize;
        if col_count > MAX_SNAPSHOT_COLLECTIONS {
            return Err("pe-destruction snapshot collection count out of bounds".into());
        }
        let mut collections = BTreeMap::new();
        for _ in 0..col_count {
            let id = r.string(128)?;
            let submerged = r.set()?;

            let [revision, count, bonds] = r.u32_array()?;
            let size = Size {
                parts: count as usize,
                bonds: bonds as usize,
            };
            if size.parts > MAX_PARTS || size.bonds > MAX_BONDS || !(r.wide || size.small()) {
                return Err(format!(
                    "pe-destruction snapshot of {count} parts and {bonds} bonds is out of bounds"
                ));
            }
            let (parts, rows, ring, tail) = (
                size.part_rows(),
                size.bond_rows(),
                size.ring_rows(),
                size.tail_rows(),
            );

            let collection = CollectionComponent {
                revision,
                count,
                bonds,
                free: r.bool()?,
                part: r.vec_u32(parts)?,
                local: r.vec_v3(parts)?,
                material: r.vec_u32(parts)?,
                hold: r.vec_opt_string(parts)?,
                radius: r.vec_v3(parts)?,
                rest: r.f32_array()?,
                rotation: r.f32_array()?,
                holder_frames: r.bool()?,
                holder_pivot: r.vec_v3(parts)?,
                holder_rotation: r.vec_v4(parts)?,
                support: r.opt_string(128)?,
                original: r.set()?,
                active: r.u32()?,
                rate: r.u32()?,
                impulse_scale: r.f32()?,
                impact_radius: r.f32()?,
                impact_floor: r.f32()?,
                layer: r.u32()?,
                mask: r.u32()?,
                split: r.wide && r.bool()?,
            };

            let links = LinksComponent {
                id: r.vec_u32(rows)?,
                edge: r.edges(rows)?,
                centre: r.vec_v3(rows)?,
                material: r.vec_u32(rows)?,
                threshold: r.vec_f32(rows)?,
                original: r.vec_f32(rows)?,
                retention: r.vec_f32(rows)?,
                brittle: r.vec_f32(rows)?,
                retained: r.rows_f32(rows)?,
                input: r.rows_f32(rows)?,
                weight: r.rows_f32(rows)?,
                cause: r.rows_u32(rows)?,
                at: r.rows_u32(rows)?,
                failed: r.flags()?,
                goal: r.flags()?,
            };

            let dispatch = DispatchComponent {
                members: r.sets(MAX_POOL)?,
                bodies: r.vec_opt_string(MAX_POOL)?,
                centre: r.vec_v3(MAX_POOL)?,
                orientation: r.vec_v4(MAX_POOL)?,
                pool_size: r.u32()?,
                now: r.vec_opt_string(parts)?,
                next: r.vec_opt_string(parts)?,
                supported: r.set()?,
                next_supported: r.set()?,
                pins: r.set()?,
                goal_pins: r.set()?,
                effective: r.u32()?,
                commit: r.u32()?,
                abort: r.u32()?,
                plan: r.flags()?,
                plan_pins: r.set()?,
                pin_cause: r.rows_u32(parts)?,
                plan_pin_cause: r.rows_u32(parts)?,
                pending: r.u32()?,
                restoring: r.set()?,
                state_tick: r.u32()?,
                topology: r.u32()?,
                moved: r.set()?,
                status: r.u32()?,
                load: r.u32()?,
                landed: r.set()?,
                sleep: r.set()?,
                contact_count: r.u32()?,
                truncated: r.u32()?,
                extra_contacts: r.u32()?,
                overflow_bodies: r.u32()?,
                impact_count: r.u32()?,
                loaded_bonds: r.u32()?,
                last_request: r.u32()?,
                last_payload: r.vec_u32(PAYLOAD_WORDS + MAX_PARTS / 32)?,
                last_method: r.u32()?,
                last_code: r.u32()?,
                last_affected: r.u32()?,
                last_tick: r.u32()?,
                impulse_part: r.set()?,
                impulse_point: r.f32_array()?,
                impulse: r.f32_array()?,
            };

            let max_sched = if r.wide {
                crate::MAX_SCHEDULED_FIELDS
            } else {
                crate::S
            };
            let scheduled = ScheduledComponent {
                active: r.u32()?,
                active_hi: if r.wide { r.u32()? } else { 0 },
                request: r.vec_u32(max_sched)?,
                end: r.vec_u32(max_sched)?,
                start: r.vec_u32(max_sched)?,
                amount: r.vec_f32(max_sched)?,
                mode: r.vec_u32(max_sched)?,
                affected: r.rows_u32(size.flag_words() * max_sched)?,
                weights: r.rows_f32(rows * max_sched)?,
                cause: r.vec_u32(max_sched)?,
                reason: r.vec_u32(max_sched)?,
                last: r.vec_u32(max_sched)?,
                code: r.vec_u32(max_sched)?,
            };

            let history = HistoryComponent {
                sequence: r.u32()?,
                regular: r.u32()?,
                lost: r.u32()?,
                extra_from: r.u32()?,
                extra_to: r.u32()?,
                tick: r.rows_u32(ring)?,
                kind: r.rows_u32(ring)?,
                part: r.rows_u32(ring)?,
                bond: r.rows_u32(ring)?,
                point: r.rows_v3(ring)?,
                cause: r.rows_u32(ring)?,
                material: r.rows_u32(ring)?,
                input: r.rows_f32(ring)?,
                applied: r.rows_f32(ring)?,
            };

            let contact_tail = ContactTailComponent {
                tick: r.u32()?,
                part: r.rows_u32(tail)?,
                material: r.rows_u32(tail)?,
                cause: r.rows_u32(tail)?,
                x: r.rows_f32(tail)?,
                y: r.rows_f32(tail)?,
                z: r.rows_f32(tail)?,
                input: r.rows_f32(tail)?,
            };

            let policy = if r.wide {
                MAX_PARTS + MAX_BONDS
            } else {
                N + crate::B
            };
            let fragment_policy = if r.bool()? {
                Some(FragmentPolicyComponent {
                    length: r.u32()?,
                    keys: r.vec_u32(policy)?,
                    styles: r.vec_u32(policy)?,
                    counts: r.vec_u32(policy)?,
                })
            } else {
                None
            };

            let max_palette = if r.wide {
                crate::MAX_DEBRIS_PALETTE
            } else {
                crate::DEBRIS_PALETTE
            };
            let debris = if r.bool()? {
                Some(DebrisComponent {
                    revision: r.u32()?,
                    materials: r.vec_u32(max_palette)?,
                    styles: r.vec_v4(max_palette)?,
                    finish: r.vec_v4(max_palette)?,
                    counts: r.vec_u32(max_palette)?,
                    launch: r.f32_array()?,
                    physics: r.f32_array()?,
                    cleanup: r.f32_array()?,
                    floor: r.f32()?,
                    capacity: r.u32()?,
                    cues: r.u32()?,
                    wind: r.f32()?,
                    splash: r.bool()?,
                    air: r.f32_array()?,
                    air_tick: r.u32()?,
                    drift: r.rows_v3(ring)?,
                    generation: r.rows_u32(ring)?,
                    admitted: r.rows_u32(ring)?,
                    reason: r.rows_u32(ring)?,
                    last_change: r.rows_u32(ring)?,
                    sources: r.u32()?,
                    allocated: r.u32()?,
                    dropped: r.u32()?,
                    expired: r.u32()?,
                    cleaned: r.u32()?,
                    evicted: r.u32()?,
                    through: r.u32()?,
                    regular: r.u32()?,
                    lost: r.u32()?,
                    extra_from: r.u32()?,
                    extra_to: r.u32()?,
                    last_request: r.u32()?,
                    last_payload: r.vec_u32(PAYLOAD_WORDS)?,
                    last_tick: r.u32()?,
                    last_affected: r.u32()?,
                    last_method: r.u32()?,
                })
            } else {
                None
            };

            // `normalize` makes room for as many rows as these say.
            if dispatch.pool_size as usize > MAX_POOL
                || fragment_policy
                    .as_ref()
                    .is_some_and(|p| p.length as usize > policy)
            {
                return Err(
                    "pe-destruction snapshot pool or fragment policy is out of bounds".into(),
                );
            }
            let mut rt = CollectionRuntime {
                id: id.clone(),
                collection,
                links,
                dispatch,
                scheduled,
                history,
                contact_tail,
                fragment_policy,
                debris,
                submerged,
                ..Default::default()
            };
            rt.normalize();
            collections.insert(id, rt);
        }

        if r.pos != r.data.len() {
            return Err("trailing bytes in pe-destruction snapshot".into());
        }

        self.tick = tick;
        self.config = config;
        self.nodes = nodes;
        self.collections = collections;
        Ok(())
    }
}

// ============================================================================
// Query & Command Helpers
// ============================================================================

fn query_owner_motion(
    state: &DestructionState,
    target: &str,
    source: &str,
    physics: &world::Physics,
) -> Value {
    let attached = !target.is_empty()
        && !source.is_empty()
        && state.collections.get(target).is_some_and(|rt| {
            rt.has_collection()
                && (state
                    .nodes
                    .get(source)
                    .is_some_and(|n| n.owner.as_deref() == Some(target))
                    || rt.collection.support.as_deref() == Some(source))
        });
    if attached && let (Some(pose), Some(body)) = (physics.pose(source), physics.body(source)) {
        let wcom =
            damage::world_center_of_mass(pose.translation, pose.rotation, body.center_of_mass);
        json!({
            "available": true,
            "enabled": pose.enabled,
            "translation": pose.translation,
            "rotation": pose.rotation,
            "velocity": pose.velocity,
            "angularVelocity": pose.angular_velocity,
            "worldCenterOfMass": wcom,
        })
    } else {
        json!({
            "available": false,
            "enabled": false,
            "translation": [0.0, 0.0, 0.0],
            "rotation": [0.0, 0.0, 0.0, 1.0],
            "velocity": [0.0, 0.0, 0.0],
            "angularVelocity": [0.0, 0.0, 0.0],
            "worldCenterOfMass": [0.0, 0.0, 0.0],
        })
    }
}

fn query_handoff(rt: Option<&CollectionRuntime>, maps: bool) -> Value {
    let Some(rt) = rt else {
        let mut v = json!({
            "available": false,
            "revision": 0,
            "effective": 0,
            "restoring": 0,
            "status": 0,
            "supported": 0,
            "sequence": 0,
            "lastRequest": 0,
            "lastCue": 0,
        });
        if maps {
            v["now"] = json!(vec![Value::Null; N]);
            v["next"] = json!(vec![Value::Null; N]);
        }
        return v;
    };
    let available = rt.has_collection();
    let mut v = json!({
        "available": available,
        "revision": rt.collection.revision,
        "effective": rt.dispatch.effective,
        "restoring": rt.dispatch.restoring,
        "status": rt.dispatch.status,
        "supported": rt.dispatch.supported,
        "sequence": rt.history.sequence,
        "lastRequest": rt.dispatch.last_request,
        "lastCue": rt.debris.as_ref().map_or(0, |d| d.last_request),
    });
    if maps {
        let rows = rt.size().part_rows();
        let map = |names: &[Option<String>]| -> Vec<Value> {
            (0..rows)
                .map(|i| json!(names.get(i).and_then(Option::as_ref)))
                .collect()
        };
        v["now"] = json!(map(&rt.dispatch.now));
        v["next"] = json!(map(&rt.dispatch.next));
    }
    v
}

fn query_inspect(rt: Option<&CollectionRuntime>, group: Option<PartSet>) -> Value {
    let Some(rt) = rt else {
        return json!({
            "available": false,
            "revision": 0,
            "attached": false,
            "supported": 0,
            "owner": Value::Null,
            "pending": 0,
            "topology": 0,
            "sequence": 0,
            "active": 0,
            "landings": 0,
            "sleeping": 0,
            "contacts": 0,
            "dropped": 0,
            "extraContacts": 0,
            "overflowBodies": 0,
            "impacts": 0,
            "loadedBonds": 0,
            "asOf": 0,
            "status": 0,
        });
    };
    let revision = rt.collection.revision;
    let supported = &rt.dispatch.supported;
    let g = rt.graph();
    let owners = g.owners(&rt.dispatch.now);
    let selection = group.as_ref().filter(|group| group.within(&g.bits));
    let valid = revision != 0 && selection.is_some();
    let selection = selection
        .filter(|group| !group.is_empty())
        .unwrap_or(&g.bits);
    let body = |i: usize| rt.dispatch.now.get(i).and_then(Option::as_ref);
    let first = selection.first().and_then(body);
    let uniform = selection.iter().all(|i| body(i) == first);
    // Bodies whose lowest part is in the set. Every part of a body has the same mark.
    let count_unique = |set: &PartSet| -> usize {
        set.iter()
            .take_while(|i| *i < g.n)
            .filter(|i| owners.first(owners.slot[*i]) == Some(*i))
            .count()
    };

    json!({
        "available": valid,
        "revision": revision,
        "attached": valid && selection.within(supported),
        "supported": supported,
        "owner": first.filter(|_| uniform && valid),
        "pending": rt.dispatch.pending,
        "topology": rt.dispatch.topology,
        "sequence": rt.history.sequence,
        "active": rt.dispatch.load,
        "landings": count_unique(&rt.dispatch.landed),
        "sleeping": count_unique(&rt.dispatch.sleep),
        "contacts": rt.dispatch.contact_count,
        "dropped": rt.dispatch.truncated,
        "extraContacts": rt.dispatch.extra_contacts,
        "overflowBodies": rt.dispatch.overflow_bodies,
        "impacts": rt.dispatch.impact_count,
        "loadedBonds": rt.dispatch.loaded_bonds,
        "asOf": rt.dispatch.state_tick,
        "status": rt.dispatch.status,
    })
}

fn dispatch_structural_command(
    rt: &mut CollectionRuntime,
    method: &str,
    args: &Value,
    tick: u32,
    physics: &world::Physics,
    terrain: &world::Terrain,
) -> Reply {
    if !rt.has_collection() {
        return Reply::fail(ABSENT);
    }
    if rt.collection.revision != arg_u32(args, "revision") {
        return Reply::fail(STALE);
    }
    if method == "commit" || method == "abortRestore" {
        let when = arg_u32(args, "effective");
        if when != tick || when != rt.dispatch.effective {
            return Reply::fail(STALE);
        }
        if rt.dispatch.commit != 0 {
            return Reply::fail(CONFLICT);
        }
        if method == "abortRestore" {
            let group = &rt.dispatch.restoring;
            if group.is_empty() {
                return Reply::fail(CONFLICT);
            }
            match damage::clearance(rt, &rt.graph(), group, physics, terrain) {
                Err(reason) => rt.dispatch.abort = reason,
                Ok(()) => return Reply::fail(CONFLICT),
            }
        }
        rt.dispatch.commit = when;
        return Reply::ok(1, when);
    }

    let request = arg_u32(args, "request");
    let last = rt.dispatch.last_request;
    if request == 0 || request < last {
        return Reply::fail(ID);
    }
    if arg_set(args, "group").is_err() {
        return Reply::fail(RANGE);
    }
    let payload = requests::signature(method, args);
    let mid = requests::method_id(method);
    if request == last {
        if mid != rt.dispatch.last_method
            || rt.dispatch.last_payload.as_slice() != payload.as_slice()
        {
            return Reply::fail(ID);
        }
        return Reply {
            code: rt.dispatch.last_code,
            count: rt.dispatch.last_affected,
            tick: rt.dispatch.last_tick,
        };
    }

    let response = damage::command(rt, method, args, request, tick, physics, terrain);
    if response.code != 0 {
        return response;
    }
    rt.dispatch.last_payload = payload;
    rt.dispatch.status = 0;
    rt.dispatch.last_request = request;
    rt.dispatch.last_code = response.code;
    rt.dispatch.last_affected = response.count;
    rt.dispatch.last_tick = response.tick;
    rt.dispatch.last_method = mid;
    response
}

// ============================================================================
// SimPlugin Implementation for DestructionPlugin
// ============================================================================

impl SimPlugin for DestructionPlugin {
    fn id(&self) -> PluginId {
        "destruction"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        DestructionConfig::is_project_active(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        DestructionConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            DestructionConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            DestructionConfig::from_value(ctx.config)?
        };
        let state = DestructionState::from_project(ctx.project, config)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let dest = state
            .as_any_mut()
            .downcast_mut::<DestructionState>()
            .ok_or("invalid DestructionState")?;
        dest.tick = ctx.tick;
        let nodes = &dest.nodes;
        for (id, rt) in dest.collections.iter_mut() {
            if !rt.has_collection() {
                continue;
            }
            if let Err(code) =
                dispatch::before(rt, ctx.tick, ctx.physics, &ctx.stage.terrain, nodes)
            {
                return Err(format!(
                    "destruction.pre_physics failed on collection {id} (code {code})"
                ));
            }
        }
        let most = dest.config.loose_bodies as usize;
        dest.wrecks.before(ctx, most)
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let dest = state
            .as_any_mut()
            .downcast_mut::<DestructionState>()
            .ok_or("invalid DestructionState")?;
        dest.tick = ctx.tick;
        let water_field = ctx.water();
        let atmo_field = ctx.atmosphere();
        let couple_ocean = dest.config.couple_ocean;
        let couple_atmo = dest.config.couple_atmosphere;
        let min_floor = dest.config.min_impact_floor;

        let mut contacts = None;
        for (id, rt) in dest.collections.iter_mut() {
            if !rt.has_collection() {
                continue;
            }
            if let Err(code) = dispatch::after(
                rt,
                ctx.tick,
                ctx.physics,
                contacts.get_or_insert_with(|| contact::Index::new(ctx.physics.events())),
                water_field,
                couple_ocean,
                min_floor,
            ) {
                return Err(format!(
                    "destruction.post_physics failed on collection {id} (code {code})"
                ));
            }
        }

        dest.wrecks.after_with_config(ctx, min_floor, couple_ocean)?;
        let max_packets = (dest.config.max_debris_packets as usize).min(MAX_DEBRIS_PACKETS);
        dest.debris_packets = debris::publish(
            &mut dest.collections,
            &dest.wrecks,
            ctx.tick,
            max_packets,
            dest.config.max_debris_fragments,
            dest.config.default_wind,
            atmo_field,
            couple_atmo,
        )
        .map_err(|code| format!("destruction.debris.publish failed (code {code})"))?;
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let destruction = state
            .as_any_mut()
            .downcast_mut::<DestructionState>()
            .ok_or("invalid DestructionState")?;
        destruction.shift(delta);
        destruction.wrecks.shift(delta);
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<DestructionState>(),
            next.as_any_mut().downcast_mut::<DestructionState>(),
        ) else {
            return Ok(());
        };
        let carry_all = carry.extensions.contains("destruction");
        if carry_all {
            for (id, rt) in &old.collections {
                new.collections.insert(id.clone(), rt.clone());
            }
            for (id, node) in &old.nodes {
                new.nodes.insert(id.clone(), node.clone());
            }
        } else {
            for id in &carry.entities {
                if let Some(rt) = old.collections.get(id) {
                    new.collections.insert(id.clone(), rt.clone());
                }
                if let Some(node) = old.nodes.get(id) {
                    new.nodes.insert(id.clone(), node.clone());
                }
            }
        }
        new.wrecks.carry(&old.wrecks, |id| carry_all || carry.entities.iter().any(|e| e == id));
        new.rebuild_derived();
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let vec3 =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let quat =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
        let entity = json!({"type": "entity"});
        let parts = sets::part_set_schema();
        let edge = sets::edge_schema();
        let flags = sets::flags_schema();
        let weights = json!({"type": "array", "items": {"type": "number"}});
        let u32_arr = json!({"type": "array", "items": {"type": "integer"}});
        let f32_arr = json!({"type": "array", "items": {"type": "number"}});
        let bool_arr = json!({"type": "array", "items": {"type": "boolean"}});
        let vec3_arr = json!({"type": "array", "items": vec3});
        let entity_arr = json!({"type": "array", "items": entity});

        let ack = json!({
            "type": "object",
            "required": ["accepted", "code", "affected", "effective"],
            "properties": {
                "accepted": {"type": "boolean"},
                "code": {"type": "integer"},
                "affected": {"type": "integer"},
                "effective": {"type": "integer"}
            }
        });

        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: CollectionComponent::COMPONENT_NAME,
                    summary: CollectionComponent::COMPONENT_SUMMARY,
                    schema: CollectionComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: LinksComponent::COMPONENT_NAME,
                    summary: LinksComponent::COMPONENT_SUMMARY,
                    schema: LinksComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: DispatchComponent::COMPONENT_NAME,
                    summary: DispatchComponent::COMPONENT_SUMMARY,
                    schema: DispatchComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: ScheduledComponent::COMPONENT_NAME,
                    summary: ScheduledComponent::COMPONENT_SUMMARY,
                    schema: ScheduledComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: HistoryComponent::COMPONENT_NAME,
                    summary: HistoryComponent::COMPONENT_SUMMARY,
                    schema: HistoryComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: ContactTailComponent::COMPONENT_NAME,
                    summary: ContactTailComponent::COMPONENT_SUMMARY,
                    schema: ContactTailComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: NodeComponent::COMPONENT_NAME,
                    summary: NodeComponent::COMPONENT_SUMMARY,
                    schema: NodeComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: FragmentPolicyComponent::COMPONENT_NAME,
                    summary: FragmentPolicyComponent::COMPONENT_SUMMARY,
                    schema: FragmentPolicyComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: DebrisComponent::COMPONENT_NAME,
                    summary: DebrisComponent::COMPONENT_SUMMARY,
                    schema: DebrisComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: BreakableComponent::COMPONENT_NAME,
                    summary: BreakableComponent::COMPONENT_SUMMARY,
                    schema: BreakableComponent::component_schema(),
                },
            ],
            methods: [wreck::methods(), vec![
                // --- Queries ---
                ScriptMethodDesc::query(
                    "event",
                    "Query a single committed destruction event by sequence number.",
                    json!({"type": "object", "properties": {"target": entity, "sequence": {"type": "integer"}}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "id": {"type": "integer"}, "sequence": {"type": "integer"},
                        "tick": {"type": "integer"}, "kind": {"type": "integer"}, "part": {"type": "integer"},
                        "bond": {"type": "integer"}, "point": vec3, "cause": {"type": "integer"},
                        "material": {"type": "integer"}, "input": {"type": "number"}, "applied": {"type": "number"},
                        "cosmetic": {"type": "boolean"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "events",
                    "Read a page of up to 32 committed destruction events after a sequence watermark.",
                    json!({"type": "object", "properties": {"target": entity, "after": {"type": "integer"}}}),
                    json!({"type": "object", "properties": {
                        "oldest": {"type": "integer"}, "through": {"type": "integer"}, "missed": {"type": "integer"},
                        "ahead": {"type": "boolean"}, "count": {"type": "integer"}, "sequence": u32_arr, "id": u32_arr,
                        "cosmetic": bool_arr, "tick": u32_arr, "kind": u32_arr, "part": u32_arr, "bond": u32_arr,
                        "point": vec3_arr, "cause": u32_arr, "material": u32_arr, "input": f32_arr, "applied": f32_arr
                    }}),
                ),
                ScriptMethodDesc::query(
                    "ownerMotion",
                    "Read committed translation, rotation, velocity, angularVelocity, and worldCenterOfMass of an attached body or support.",
                    json!({"type": "object", "properties": {"target": entity, "source": entity}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "enabled": {"type": "boolean"}, "translation": vec3,
                        "rotation": quat, "velocity": vec3, "angularVelocity": vec3, "worldCenterOfMass": vec3
                    }}),
                ),
                ScriptMethodDesc::query(
                    "handoff",
                    "Read the current and planned owner maps, effective handoff tick, support mask, and request cursors.",
                    json!({"type": "object", "properties": {"target": entity}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "revision": {"type": "integer"}, "now": entity_arr,
                        "next": entity_arr, "effective": {"type": "integer"}, "restoring": parts,
                        "status": {"type": "integer"}, "supported": parts, "sequence": {"type": "integer"},
                        "lastRequest": {"type": "integer"}, "lastCue": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "signal",
                    "Compact scalar handoff status signal without serializing owner maps.",
                    json!({"type": "object", "properties": {"target": entity}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "revision": {"type": "integer"}, "effective": {"type": "integer"},
                        "restoring": parts, "status": {"type": "integer"}, "supported": parts,
                        "sequence": {"type": "integer"}, "lastRequest": {"type": "integer"}, "lastCue": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "inspect",
                    "Inspect assembly topology, support state, active dynamic bodies, contacts, landings, and impacts.",
                    json!({"type": "object", "properties": {"target": entity, "group": parts}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "revision": {"type": "integer"}, "attached": {"type": "boolean"},
                        "supported": parts, "owner": entity, "pending": {"type": "integer"},
                        "topology": {"type": "integer"}, "sequence": {"type": "integer"}, "active": {"type": "integer"},
                        "landings": {"type": "integer"}, "sleeping": {"type": "integer"}, "contacts": {"type": "integer"},
                        "dropped": {"type": "integer"}, "extraContacts": {"type": "integer"}, "overflowBodies": {"type": "integer"},
                        "impacts": {"type": "integer"}, "loadedBonds": {"type": "integer"}, "asOf": {"type": "integer"},
                        "status": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "connection",
                    "Inspect a single structural bond's failure state, retained damage, threshold, material, and midpoint.",
                    json!({"type": "object", "properties": {"target": entity, "bond": {"type": "integer"}}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "failed": {"type": "boolean"}, "pending": {"type": "boolean"},
                        "input": {"type": "number"}, "weight": {"type": "number"}, "retained": {"type": "number"},
                        "threshold": {"type": "number"}, "cause": {"type": "integer"}, "at": {"type": "integer"},
                        "material": {"type": "integer"}, "edge": edge, "point": vec3
                    }}),
                ),
                ScriptMethodDesc::query(
                    "select",
                    "Dry-run spatial/material/group bond selection and return per-bond falloff weights.",
                    json!({"type": "object", "properties": {
                        "target": entity, "group": parts, "bond": {"type": "integer"},
                        "point": vec3, "extent": vec3, "world": {"type": "boolean"},
                        "shape": {"type": "integer", "minimum": 0, "maximum": 4},
                        "falloff": {"type": "number", "minimum": 0, "maximum": 1},
                        "material": {"type": "integer"}
                    }}),
                    json!({"type": "object", "properties": {
                        "affected": flags, "weights": weights, "selected": {"type": "integer"}, "code": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "field",
                    "Inspect a scheduled multi-tick damage field by request ID.",
                    json!({"type": "object", "properties": {"target": entity, "field": {"type": "integer"}}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "active": {"type": "boolean"}, "field": {"type": "integer"},
                        "start": {"type": "integer"}, "end": {"type": "integer"}, "last": {"type": "integer"},
                        "code": {"type": "integer"}, "mode": {"type": "integer"}, "amount": {"type": "number"},
                        "cause": {"type": "integer"}, "reason": {"type": "integer"}, "affected": flags, "weights": weights
                    }}),
                ),
                ScriptMethodDesc::query(
                    "clearance",
                    "Check whether restoration slots for a group are free of third-party body overlaps.",
                    json!({"type": "object", "properties": {"target": entity, "group": parts, "shift": vec3}}),
                    json!({"type": "object", "properties": {"clear": {"type": "boolean"}, "code": {"type": "integer"}}}),
                ),
                ScriptMethodDesc::query(
                    "support",
                    "Compute the shortest intact structural bond path from a part to an anchored pin.",
                    json!({"type": "object", "properties": {"target": entity, "part": {"type": "integer"}}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "supported": {"type": "boolean"}, "part": {"type": "integer"},
                        "group": parts, "anchor": {"type": "integer"}, "count": {"type": "integer"},
                        "parts": u32_arr, "bonds": u32_arr, "reachable": parts,
                        "pins": parts, "topology": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "emission",
                    "Resolve effective cosmetic debris style, color, finish, and fragment count for a material/part/bond.",
                    json!({"type": "object", "properties": {
                        "target": entity, "material": {"type": "integer"}, "part": {"type": "integer"}, "bond": {"type": "integer"}
                    }}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "source": {"type": "integer"}, "specific": {"type": "boolean"},
                        "count": {"type": "integer"}, "style": {"type": "integer"}, "color": vec3, "finish": quat
                    }}),
                ),
                ScriptMethodDesc::query(
                    "bursts",
                    "Inspect cosmetic debris budget counters (sources, allocated, dropped, expired, cleaned, evicted).",
                    json!({"type": "object", "properties": {"target": entity}}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "sequence": {"type": "integer"}, "oldest": {"type": "integer"},
                        "sources": {"type": "integer"}, "allocated": {"type": "integer"}, "dropped": {"type": "integer"},
                        "expired": {"type": "integer"}, "cleaned": {"type": "integer"}, "evicted": {"type": "integer"},
                        "through": {"type": "integer"}
                    }}),
                ),
                ScriptMethodDesc::query(
                    "landings",
                    "Forecast attributed cosmetic chip first-floor crossings and 48 kHz audio sample offsets.",
                    json!({"type": "object", "properties": {
                        "target": entity, "sequence": {"type": "integer"}, "wind": {"type": "number", "minimum": -10000, "maximum": 10000}
                    }}),
                    json!({"type": "object", "properties": {
                        "available": {"type": "boolean"}, "cosmetic": {"type": "boolean"}, "source": {"type": "integer"},
                        "tick": {"type": "integer"}, "part": {"type": "integer"}, "material": {"type": "integer"},
                        "cause": {"type": "integer"}, "admitted": {"type": "integer"}, "reason": {"type": "integer"},
                        "lastChange": {"type": "integer"}, "drift": vec3, "splash": {"type": "boolean"},
                        "count": {"type": "integer"}, "lanes": {"type": "integer"}, "offsetSamples": u32_arr, "points": vec3_arr
                    }}),
                ),
                // --- Commands ---
                ScriptMethodDesc::command(
                    "apply",
                    "Apply immediate or scheduled damage/weakening/break/repair load across selected bonds.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "group": parts, "bond": {"type": "integer"}, "point": vec3, "extent": vec3,
                        "world": {"type": "boolean"}, "shape": {"type": "integer", "minimum": 0, "maximum": 4},
                        "falloff": {"type": "number", "minimum": 0, "maximum": 1}, "material": {"type": "integer"},
                        "mode": {"type": "integer", "minimum": 0, "maximum": 4}, "amount": {"type": "number", "minimum": 0, "maximum": 100000},
                        "cause": {"type": "integer"}, "delay": {"type": "integer", "minimum": 0, "maximum": 36000},
                        "duration": {"type": "integer", "minimum": 0, "maximum": 36000}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "cancel",
                    "Cancel an active scheduled damage field by request ID.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"}, "field": {"type": "integer"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "detach",
                    "Explicitly sever a structural bond or detach a part group from its anchors and incident bonds.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "group": parts, "bond": {"type": "integer"}, "cause": {"type": "integer"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "anchor",
                    "Pin or release structural anchor bits on supported parts.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "group": parts, "release": {"type": "boolean"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "connect",
                    "Reconnect a broken bond between two supported parts.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"}, "bond": {"type": "integer"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "restore",
                    "Restore detached parts and their incident bonds back to rest pose after clearance validation.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"}, "group": parts
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "impulse",
                    "Queue a world-space impulse at a point onto a detached dynamic fragment.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "group": parts, "point": vec3, "vector": vec3
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "cue",
                    "Emit a standalone cosmetic debris burst or water-entry splash at a world point.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "point": vec3, "material": {"type": "integer"}, "part": {"type": "integer"},
                        "cause": {"type": "integer"}, "water": {"type": "boolean"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "retire",
                    "Clean up active cosmetic debris sources within a shape volume or up to a sequence watermark.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "request": {"type": "integer"},
                        "point": vec3, "extent": vec3, "shape": {"type": "integer", "minimum": 0, "maximum": 2},
                        "material": {"type": "integer"}, "through": {"type": "integer"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "commit",
                    "Acknowledge that the world script has staged the planned body handoff for this tick.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "effective": {"type": "integer"}
                    }}),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "abortRestore",
                    "Abort a pending restoration handoff when a late obstruction blocks clearance.",
                    json!({"type": "object", "properties": {
                        "target": entity, "revision": {"type": "integer"}, "effective": {"type": "integer"}
                    }}),
                    ack,
                ),
            ]]
            .concat(),
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let dest = state
            .as_any()
            .downcast_ref::<DestructionState>()
            .ok_or("invalid DestructionState")?;
        let target = DestructionState::target_id(args);
        let rt = dest.collections.get(target);
        match method {
            "event" => Ok(events::query(
                target,
                rt.map(|r| &r.history),
                rt.map(|r| &r.contact_tail),
                arg_u32(args, "sequence"),
            )),
            "events" => Ok(events::page(
                target,
                rt.map(|r| &r.history),
                rt.map(|r| &r.contact_tail),
                arg_u32(args, "after"),
            )),
            "ownerMotion" => {
                let source = args.get("source").and_then(Value::as_str).unwrap_or("");
                Ok(query_owner_motion(dest, target, source, ctx.physics))
            }
            "handoff" => Ok(query_handoff(rt, true)),
            "signal" => Ok(query_handoff(rt, false)),
            "inspect" => Ok(query_inspect(rt, arg_set(args, "group").ok())),
            "connection" => Ok(damage::connection(rt, arg_u32(args, "bond"))),
            "select" => Ok(damage::preview(rt, args, ctx.physics)),
            "field" => Ok(crate::timeline::query(rt, arg_u32(args, "field"))),
            "clearance" => {
                let code = match rt {
                    Some(r) if r.has_collection() => {
                        let g = r.graph();
                        arg_set(args, "group")
                            .and_then(|group| {
                                let group = if group.is_empty() { &g.bits } else { &group };
                                let shift = arg_vec3(args, "shift");
                                damage::shifted(
                                    r,
                                    &g,
                                    group,
                                    shift,
                                    ctx.physics,
                                    &ctx.stage.terrain,
                                )
                            })
                            .err()
                            .unwrap_or(0)
                    }
                    _ => ABSENT,
                };
                Ok(json!({"clear": code == 0, "code": code}))
            }
            "support" => Ok(graph::support(rt, arg_u32(args, "part"))),
            "emission" => Ok(debris::emission(rt, args)),
            "bursts" => Ok(debris::bursts(rt)),
            "landings" => Ok(debris::landings(rt, args)),
            _ => wreck::query(&dest.wrecks, method, args, ctx).ok_or_else(|| format!("unknown destruction query destruction.{method}")),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let dest = state
            .as_any_mut()
            .downcast_mut::<DestructionState>()
            .ok_or("invalid DestructionState")?;
        let target = DestructionState::target_id(args);
        let tick = ctx.tick.max(dest.tick);

        match method {
            "cue" | "retire" => {
                let reply = match dest.collections.get_mut(target) {
                    Some(rt) => debris::command(rt, method, args, tick),
                    None => Reply::fail(ABSENT),
                };
                Ok(reply.to_json())
            }
            "apply" | "cancel" | "detach" | "anchor" | "connect" | "restore" | "impulse"
            | "commit" | "abortRestore" => {
                let reply = match dest.collections.get_mut(target) {
                    Some(rt) => dispatch_structural_command(
                        rt,
                        method,
                        args,
                        tick,
                        ctx.physics,
                        &ctx.stage.terrain,
                    ),
                    None => Reply::fail(ABSENT),
                };
                Ok(reply.to_json())
            }
            _ => wreck::command(&mut dest.wrecks, method, args, ctx)?.ok_or_else(|| format!("unknown destruction command destruction.{method}")),
        }
    }
}
