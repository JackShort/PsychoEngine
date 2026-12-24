//! Unified simulation runtime (`CrowdsState` + `SimPlugin` + canonical `PECR` snapshot/restore
//! + full 40-method Psychoscript API).
//!
//! Eliminates the legacy `#![no_std]` 384 KiB static-state `memcpy` Wasm cap in favor of
//! clean deterministic `Vec` storage, direct `world::Stage` / `world::Physics` /
//! `ServiceLookup` (`NavProvider`, `WaterField`) coupling, and zero-marshalling GPU packets.

use crate::CrowdsPlugin;
use crate::controller::{self, ContactReport};
use crate::formation;
use crate::inspect;
use crate::junction::{Arm, Zone};
use crate::math::{Row, V, Z, ZERO, canon_f32, canon_row, fnv1a_key, forward};
use crate::plan::{FlowField, NavEdge, NavNode, NavProfileInfo, Planner};
use crate::schema::{
    CrowdsConfig, EVENT_RING_SIZE, MemberComponent, ObstacleComponent, STATUS_ARRIVED,
    STATUS_IDLE, STATUS_OVERSIZE, STATUS_REVERSAL, STATUS_STUCK, STATUS_UNREACHABLE,
    read_entity_component_raw,
};
use crate::service::{self, InteractionPoint};
use crate::steer::{self, SpatialGrid};
use crate::transit::{District, Lane};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use world::physics::{BodyKind, Shape};
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PECR";
const SNAPSHOT_VERSION: u32 = 1;

pub type Ack = std::result::Result<u32, (u32, u32)>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Booking {
    pub point: u32,
    pub preferred: u32,
    pub priority: u32,
    pub requested: u32,
    pub ttl: u32,
    pub rank: u32,
    pub seat: u32,
    pub token: u32,
    pub expiry: u32,
    pub occupied: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Member {
    pub entity_id: String,
    pub actor_key: u32,
    /// `0` = none/observer, `2` = Kinematic, `3` = Dynamic.
    pub body_kind: u32,
    pub owner: u32,
    pub partner: u32,
    pub monitor: u32,
    pub generation: u32,
    pub group: u32,
    pub slot: u32,
    pub role: u32,
    pub tags: u32,
    pub priority: f32,
    pub radius: f32,
    pub half: f32,
    pub pos: V,
    pub velocity: V,
    pub accepted: V,
    pub facing: V,
    pub phase: f32,
    pub old: V,
    pub status: u32,
    pub since: u32,
    pub tick: u32,
    pub target: V,
    pub wish: V,
    pub request: V,
    pub correction: V,
    pub error: f32,
    pub remaining: f32,
    pub progress: f32,
    pub last_remaining: f32,
    pub stall: u32,
    pub reversals: u32,
    pub reversed: u32,
    pub seen: u32,
    pub hit: u32,
    pub near: [u32; 8],
    pub lost: u32,
    pub conflicts: u32,
    pub field: u32,
    pub cell: u32,
    pub next: u32,
    pub order: u32,
    pub crossed: u32,
    pub lane: u32,
    pub ahead: u32,
    pub columns: u32,
    pub personal: u32,
    pub goal: V,
    pub tier: u32,
    pub enabled: u32,
    pub sample: u32,
    pub age: u32,
    pub booking: Booking,
    // Mirrored live diagnostics corresponding to legacy Member component writes.
    pub motion_out: Row,
    pub pose_out: Row,
    pub social_out: Row,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gate {
    pub id: u32,
    pub center: V,
    pub width: f32,
    pub thickness: f32,
    pub approach: f32,
    pub clearance: f32,
    pub pitch: f32,
    pub open: u32,
    pub columns: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Group {
    pub motor: Row,
    pub carry: u32,
    pub profile: u32,
    pub volume: u32,
    pub seed: u32,
    pub limits: Row,
    pub bounds: [f32; 2],
    pub weights: Row,
    pub radii: Row,
    pub current: V,
    pub stride: u32,
    pub style: u32,
    pub tint: V,
    pub scale: f32,
    pub seek: f32,
    pub follow: u32,
    pub interest: V,
    pub influences: Row,
    pub distances: Row,
    pub shape: u32,
    pub columns: u32,
    pub spacing: [f32; 2],
    pub heading: V,
    pub radius: f32,
    pub arc: f32,
    pub leader: u32,
    pub policy: u32,
    pub quorum: f32,
    pub adaptive: u32,
    pub switch_cost: f32,
    pub goal: V,
    pub field: u32,
    pub active: u32,
    pub paused: u32,
    pub order: u32,
    pub changed: u32,
    pub gate: Gate,
    pub largest: f32,
    pub count: u32,
    pub crossings: u32,
    pub vacant: u32,
    pub reassigned: u32,
    pub checks: u32,
    pub updates: u32,
    pub overlap: f32,
    pub overlap_ticks: u32,
    pub soft: f32,
}

impl Default for Group {
    fn default() -> Self {
        Self::init()
    }
}

impl Group {
    pub fn init() -> Self {
        Self {
            motor: [0.3, 0.26, 50.0, 5.0],
            carry: 1,
            profile: 1,
            volume: 0,
            seed: 73,
            limits: [1.6, 5.0, 6.0, 0.08],
            bounds: [-9999.0, 9999.0],
            weights: [0.38, 0.0, 0.0, 0.84],
            radii: [0.12, 2.6, 1.05, 1.2],
            current: ZERO,
            stride: 1,
            style: 0,
            tint: [0.18, 0.36, 0.72],
            scale: 1.0,
            seek: 1.0,
            follow: 0,
            interest: ZERO,
            influences: [0.0; 4],
            distances: [5.0, 1.0, 2.0, 2.0],
            shape: 0,
            columns: 1,
            spacing: [1.2, 1.5],
            heading: Z,
            radius: 3.0,
            arc: core::f32::consts::PI,
            leader: 0,
            policy: 0,
            quorum: 1.0,
            adaptive: 1,
            switch_cost: 2.0,
            goal: ZERO,
            field: 0,
            active: 0,
            paused: 0,
            order: 0,
            changed: 0,
            gate: Gate::default(),
            largest: 0.0,
            count: 0,
            crossings: 0,
            vacant: 0,
            reassigned: 0,
            checks: 0,
            updates: 0,
            overlap: 0.0,
            overlap_ticks: 0,
            soft: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CrowdEvent {
    pub sequence: u32,
    pub tick: u32,
    pub id: u32,
    pub generation: u32,
    pub kind: u32,
    pub source: u32,
    pub value: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Offset {
    pub group: u32,
    pub role: u32,
    pub slot: u32,
    pub point: V,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ObstacleReg {
    pub entity_id: String,
    pub actor_key: u32,
    pub margin: f32,
    pub weight: f32,
}

/// Complete deterministic runtime state for `pe-crowds`.
#[derive(Clone, Debug)]
pub struct CrowdsState {
    // --- Authoritative state (serialized in canonical PECR snapshot) ---
    pub tick: u32,
    pub world_seed: u32,
    pub config: CrowdsConfig,
    pub max_members: usize,
    pub max_groups: usize,
    pub max_points: usize,
    pub sequence: u32,
    pub token: u32,
    pub ids: Vec<u32>,
    pub reports: Vec<ContactReport>,
    pub members: Vec<Member>,
    pub groups: Vec<Group>,
    pub offsets: Vec<Offset>,
    pub points: Vec<InteractionPoint>,
    pub obstacles: Vec<ObstacleReg>,
    pub planner: Planner,
    pub district: District,
    pub events: Vec<CrowdEvent>,

    // --- Derived deterministic caches (rebuilt on init/tick/restore) ---
    pub grid: SpatialGrid,
    pub gpu_figures: Vec<Row>,
    pub gpu_district: Vec<Row>,
    pub gpu_draw_rows: Vec<u32>,
    pub gpu_generation: u64,
}

impl CrowdsState {
    pub fn ensure_group(&mut self, gi: usize) {
        if gi >= self.groups.len() && gi <= self.max_groups {
            self.groups.resize(gi + 1, Group::init());
        }
    }

    pub fn ensure_point(&mut self, pt: usize) {
        if pt >= self.points.len() && pt <= self.max_points {
            self.points.resize(pt + 1, InteractionPoint::default());
        }
    }

    pub fn from_project(project: &Project, mut config: CrowdsConfig, seed: u32) -> Result<Self> {
        config.auto_grow_for_project(project);
        config.validate()?;
        let max_members = config.budgets.max_members as usize;
        let max_groups = config.budgets.max_groups as usize;
        let max_points = config.budgets.max_points as usize;
        let max_nodes = config.budgets.max_nodes as usize;
        let max_edges = config.budgets.max_edges as usize;
        let max_fields = config.budgets.max_fields as usize;
        let max_logical = config.budgets.max_logical as usize;
        let max_ambient = config.budgets.max_ambient as usize;
        let max_streams = config.budgets.max_streams as usize;
        let max_obstacles = config.budgets.max_obstacles as usize;

        let mut members = vec![Member::default(); 1];
        let mut max_group_used = config
            .groups
            .iter()
            .map(|g| g.group as usize)
            .max()
            .unwrap_or(0);
        let mut obstacles = Vec::new();
        let mut member_count = 0usize;

        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Member") {
                member_count += 1;
                if member_count > max_members {
                    return Err(format!(
                        "crowds supports at most {max_members} Member entities"
                    ));
                }
                let comp: MemberComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} crowds.Member: {e}", entity.id))?;
                comp.validate_for_budgets(max_members, max_groups)?;
                let id = comp.id as usize;
                if id >= members.len() {
                    members.resize(id + 1, Member::default());
                }
                if members[id].actor_key != 0 {
                    return Err(format!("duplicate crowds.Member id {id}"));
                }
                max_group_used = max_group_used.max(comp.group as usize);
                let pos = project.position_on_ground(entity);
                let rot = entity.components.transform.rotation;
                let actor_key = fnv1a_key(&entity.id);

                if comp.owner == 2 {
                    members[id] = Member {
                        entity_id: entity.id.clone(),
                        actor_key,
                        body_kind: 0,
                        owner: 2,
                        partner: comp.partner,
                        monitor: comp.monitor.max(1),
                        generation: comp.generation,
                        group: comp.group,
                        slot: comp.slot,
                        role: comp.role,
                        tags: comp.tags,
                        priority: comp.priority,
                        radius: comp.footprint[0],
                        half: comp.footprint[1],
                        pos,
                        old: pos,
                        facing: forward(rot),
                        enabled: 1,
                        pose_out: [forward(rot)[0], forward(rot)[1], forward(rot)[2], 0.0],
                        ..Default::default()
                    };
                } else {
                    let body = entity.components.body.as_ref().ok_or_else(|| {
                        format!(
                            "entity {} crowds.Member (owner {}) requires a Body",
                            entity.id, comp.owner
                        )
                    })?;
                    let body_kind = match body.kind {
                        BodyKind::Kinematic => 2,
                        BodyKind::Dynamic => 3,
                        BodyKind::Static => {
                            return Err(format!(
                                "entity {} crowds.Member Body must be dynamic or kinematic",
                                entity.id
                            ));
                        }
                    };
                    let (radius, half) = match body.shape {
                        Shape::Sphere { radius } => (radius, radius),
                        Shape::Capsule {
                            radius,
                            half_height,
                        } => (radius, radius + half_height),
                        _ => {
                            return Err(format!(
                                "entity {} crowds.Member Body shape must be sphere or capsule",
                                entity.id
                            ));
                        }
                    };
                    members[id] = Member {
                        entity_id: entity.id.clone(),
                        actor_key,
                        body_kind,
                        owner: comp.owner,
                        partner: comp.partner,
                        monitor: comp.monitor.max(1),
                        generation: comp.generation,
                        group: comp.group,
                        slot: comp.slot,
                        role: comp.role,
                        tags: comp.tags,
                        priority: comp.priority,
                        radius,
                        half,
                        pos,
                        old: pos,
                        facing: forward(rot),
                        enabled: u32::from(body.enabled),
                        pose_out: [forward(rot)[0], forward(rot)[1], forward(rot)[2], 0.0],
                        ..Default::default()
                    };
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Obstacle") {
                if obstacles.len() >= max_obstacles {
                    return Err(format!(
                        "crowds supports at most {max_obstacles} Obstacle entities"
                    ));
                }
                let comp: ObstacleComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} crowds.Obstacle: {e}", entity.id))?;
                comp.validate()?;
                obstacles.push(ObstacleReg {
                    entity_id: entity.id.clone(),
                    actor_key: fnv1a_key(&entity.id),
                    margin: comp.margin,
                    weight: comp.weight,
                });
            }
        }

        // Reserve explicitly authored slots before assigning implicit slots (O(M log M), no O(M*G) table).
        let mut occupied: BTreeSet<(u32, u32)> = BTreeSet::new();
        for m in members.iter().skip(1) {
            if m.actor_key == 0 || m.slot == 0 || m.group == 0 {
                continue;
            }
            if !occupied.insert((m.group, m.slot)) {
                return Err(format!(
                    "duplicate crowds.Member slot {} in group {}",
                    m.slot, m.group
                ));
            }
        }

        let mut cursor: BTreeMap<u32, u32> = BTreeMap::new();
        let mut ids = Vec::with_capacity(member_count);
        for id in 1..members.len() {
            if members[id].actor_key == 0 {
                continue;
            }
            let partner = members[id].partner as usize;
            if partner != 0 && (partner >= members.len() || members[partner].partner != id as u32) {
                return Err(format!(
                    "crowds.Member {id} partner {partner} must be reciprocal"
                ));
            }
            ids.push(id as u32);
            let g = members[id].group;
            if g != 0 && members[id].slot == 0 {
                let c = cursor.entry(g).or_insert(1);
                while (*c as usize) <= max_members && occupied.contains(&(g, *c)) {
                    *c += 1;
                }
                if (*c as usize) > max_members {
                    return Err(format!("crowd group {g} out of slots"));
                }
                members[id].slot = *c;
                occupied.insert((g, *c));
                *c += 1;
            }
        }

        let initial_groups = max_group_used
            .max(crate::schema::DEFAULT_MAX_GROUPS.min(max_groups))
            .min(max_groups);
        let mut groups = vec![Group::init(); initial_groups + 1];

        // Apply declarative group profiles from game.pluginConfigs["crowds"].
        for gc in &config.groups {
            let g = &mut groups[gc.group as usize];
            g.profile = gc.profile;
            g.volume = u32::from(gc.volume);
            g.seed = if gc.seed == 0 { seed } else { gc.seed };
            g.limits = gc.limits;
            g.bounds = gc.bounds;
            g.weights = gc.weights;
            g.radii = gc.radii;
            g.current = gc.current;
            g.stride = gc.stride;
            g.style = gc.style;
            g.tint = gc.tint;
            g.scale = gc.scale;
        }

        let mut district = District::with_capacities(
            max_logical,
            max_ambient,
            max_streams,
            (max_members as u32).saturating_add(1),
        );
        for sc in &config.streams {
            district
                .add_stream(
                    sc.stream as usize,
                    sc.count,
                    sc.columns,
                    sc.origin,
                    sc.direction,
                    sc.spacing,
                    sc.distance,
                    sc.speed,
                    sc.acceleration,
                    sc.radius,
                    sc.stride,
                    sc.seed,
                    sc.tint,
                    sc.film_ids,
                    0,
                )
                .map_err(|(code, detail)| {
                    format!(
                        "invalid crowds.streams entry {}: code {code}, detail {detail}",
                        sc.stream
                    )
                })?;
        }
        if let Some(aud) = &config.audience {
            district
                .set_audience(
                    aud.count,
                    aud.columns,
                    aud.origin,
                    aud.step,
                    aud.tint,
                    aud.seated,
                    aud.film_ids,
                )
                .map_err(|(code, detail)| {
                    format!("invalid crowds.audience: code {code}, detail {detail}")
                })?;
        }

        let planner = Planner::with_capacities(
            max_nodes,
            max_edges,
            max_fields,
            config.flow_field.expansions_per_tick,
        );

        let member_table_len = members.len();
        let grid_cap = member_table_len.saturating_sub(1).max(1);
        let mut state = Self {
            tick: 0,
            world_seed: seed,
            config,
            max_members,
            max_groups,
            max_points,
            sequence: 0,
            token: 0,
            ids,
            reports: vec![ContactReport::default(); member_table_len],
            members,
            groups,
            offsets: Vec::new(),
            points: vec![InteractionPoint::default(); 1],
            obstacles,
            planner,
            district,
            events: vec![CrowdEvent::default(); EVENT_RING_SIZE],
            grid: SpatialGrid::with_capacity(grid_cap),
            gpu_figures: vec![[0.0; 4]],
            gpu_district: Vec::new(),
            gpu_draw_rows: Vec::new(),
            gpu_generation: 0,
        };
        state.recensus();
        formation::schedule(&mut state);
        steer::rebuild_derived(&mut state);
        Ok(state)
    }

    pub fn emit_event(&mut self, id: usize, kind: u32, source: u32, value: u32) {
        self.sequence = self.sequence.wrapping_add(1).max(1);
        let generation = self.members.get(id).map_or(0, |m| m.generation);
        let ring_len = self.events.len().max(1);
        self.events[((self.sequence - 1) as usize) % ring_len] = CrowdEvent {
            sequence: self.sequence,
            tick: self.tick,
            id: id as u32,
            generation,
            kind,
            source,
            value,
        };
    }

    pub fn set_member_status(&mut self, id: usize, s: u32) {
        let changed = {
            let m = &mut self.members[id];
            if m.status != s {
                m.status = s;
                m.since = self.tick;
                Some(m.group)
            } else {
                None
            }
        };
        if let Some(group) = changed {
            if matches!(
                s,
                STATUS_ARRIVED
                    | STATUS_UNREACHABLE
                    | STATUS_OVERSIZE
                    | STATUS_STUCK
                    | STATUS_REVERSAL
            ) {
                self.emit_event(id, 1, group, s);
            }
        }
    }

    pub fn recensus(&mut self) {
        for g in &mut self.groups {
            g.count = 0;
            g.largest = 0.0;
        }
        for &id in &self.ids {
            let m = &self.members[id as usize];
            if m.enabled == 0 || m.group == 0 {
                continue;
            }
            let g = &mut self.groups[m.group as usize];
            g.count += 1;
            if g.gate.id == 0 || 2.0 * (m.radius + g.gate.clearance) <= g.gate.width {
                g.largest = g.largest.max(m.radius);
            }
        }
        for g in self.groups.iter_mut().skip(1) {
            let gate = &mut g.gate;
            if gate.id == 0 {
                continue;
            }
            let diameter = 2.0 * (g.largest + gate.clearance);
            gate.columns = if gate.width < diameter {
                0
            } else {
                (1 + ((gate.width - diameter) / diameter.max(0.001)) as u32).min(g.columns.max(1))
            };
        }
    }

    pub fn check_member_active(&self, id: usize, generation: u32) -> std::result::Result<(), (u32, u32)> {
        if id == 0 || id >= self.members.len() {
            return Err((1, id as u32));
        }
        let m = &self.members[id];
        if m.actor_key == 0 || m.enabled == 0 || m.owner == 2 {
            return Err((1, id as u32));
        }
        if m.generation != generation {
            return Err((2, m.generation));
        }
        Ok(())
    }

    pub fn rebuild_gpu_district(&mut self) {
        self.district
            .build_gpu_packets(&mut self.gpu_district, &mut self.gpu_draw_rows);
    }

    /// Move every place in the world, in the state and in the packets made from it.
    fn shift(&mut self, delta: V) {
        for m in self.members.iter_mut().filter(|m| m.actor_key != 0) {
            for place in [&mut m.pos, &mut m.old, &mut m.target, &mut m.goal] {
                shift_place(place, delta);
            }
        }
        for g in self.groups.iter_mut().skip(1) {
            for place in [&mut g.goal, &mut g.interest, &mut g.gate.center] {
                shift_place(place, delta);
            }
            g.bounds = g.bounds.map(|y| y + delta[1]);
        }
        for p in self.points.iter_mut().filter(|p| p.capacity != 0) {
            shift_place(&mut p.pos, delta);
            if p.owner_entity.is_none() {
                shift_place(&mut p.origin, delta);
            }
        }
        for node in self.planner.nodes.iter_mut().filter(|n| n.valid != 0) {
            shift_place(&mut node.pos, delta);
        }
        self.district.shift(delta);
        for figure in self.gpu_figures.iter_mut().skip(1).step_by(4) {
            shift_place(figure, delta);
        }
        self.rebuild_gpu_district();
        self.gpu_generation = self.gpu_generation.wrapping_add(1);
    }

    /// Number of visible active procedural figures packed in `gpu_figures`.
    pub fn figure_count(&self) -> u32 {
        self.gpu_figures.first().map_or(0, |h| h[0] as u32)
    }

    /// Total active distant instances (`logical + ambient`) in `district`.
    pub fn district_total(&self) -> u32 {
        self.district.n + self.district.ambient
    }
}

// ============================================================================
// Canonical Deterministic Binary Snapshot / Restore (`PECR` v1)
// ============================================================================

struct BinWriter {
    buf: Vec<u8>,
}

impl BinWriter {
    fn new() -> Self {
        Self {
            buf: Vec::with_capacity(8192),
        }
    }
    fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }
    fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    fn u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        self.buf
            .extend_from_slice(&canon_f32(v).to_bits().to_le_bytes());
    }
    fn f32s<const K: usize>(&mut self, arr: [f32; K]) {
        for x in arr {
            self.f32(x);
        }
    }
    fn u32s<const K: usize>(&mut self, arr: [u32; K]) {
        for x in arr {
            self.u32(x);
        }
    }
    fn bytes(&mut self, b: &[u8]) {
        self.u32(b.len() as u32);
        self.buf.extend_from_slice(b);
    }
    fn string(&mut self, s: &str) {
        self.bytes(s.as_bytes());
    }
}

struct BinReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "PECR snapshot offset overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated PECR snapshot".into());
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
            b => Err(format!("invalid boolean byte {b} in PECR snapshot")),
        }
    }
    fn u16(&mut self) -> Result<u16> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in PECR snapshot".into());
        }
        Ok(canon_f32(v))
    }
    fn f32s<const K: usize>(&mut self) -> Result<[f32; K]> {
        let mut out = [0.0; K];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn u32s<const K: usize>(&mut self) -> Result<[u32; K]> {
        let mut out = [0u32; K];
        for slot in &mut out {
            *slot = self.u32()?;
        }
        Ok(out)
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let len = self.u32()? as usize;
        self.take(len)
    }
    fn string(&mut self) -> Result<String> {
        let b = self.bytes()?;
        std::str::from_utf8(b)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 string in PECR snapshot".into())
    }
    fn finish(&self) -> Result<()> {
        if self.pos != self.data.len() {
            return Err(format!(
                "trailing bytes in PECR snapshot ({} unread)",
                self.data.len() - self.pos
            ));
        }
        Ok(())
    }
}

impl PluginState for CrowdsState {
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
        let mut w = BinWriter::new();
        w.buf.extend_from_slice(SNAPSHOT_MAGIC);
        w.u32(SNAPSHOT_VERSION);

        w.u32(self.tick);
        w.u32(self.world_seed);
        let cfg_bytes = serde_json::to_vec(&self.config).unwrap_or_default();
        w.bytes(&cfg_bytes);

        w.u32(self.max_members as u32);
        w.u32(self.max_groups as u32);
        w.u32(self.max_points as u32);
        w.u32(self.sequence);
        w.u32(self.token);
        w.u32(self.members.len() as u32);

        // Active member IDs.
        w.u32(self.ids.len() as u32);
        for &id in &self.ids {
            w.u32(id);
        }

        // Only serialize populated member records + reports (compact & fast!).
        let populated: Vec<usize> = (1..self.members.len())
            .filter(|&i| self.members[i].actor_key != 0)
            .collect();
        w.u32(populated.len() as u32);
        for i in populated {
            w.u32(i as u32);
            let m = &self.members[i];
            w.string(&m.entity_id);
            w.u32(m.actor_key);
            w.u32(m.body_kind);
            w.u32(m.owner);
            w.u32(m.partner);
            w.u32(m.monitor);
            w.u32(m.generation);
            w.u32(m.group);
            w.u32(m.slot);
            w.u32(m.role);
            w.u32(m.tags);
            w.f32(m.priority);
            w.f32(m.radius);
            w.f32(m.half);
            w.f32s(m.pos);
            w.f32s(m.velocity);
            w.f32s(m.accepted);
            w.f32s(m.facing);
            w.f32(m.phase);
            w.f32s(m.old);
            w.u32(m.status);
            w.u32(m.since);
            w.u32(m.tick);
            w.f32s(m.target);
            w.f32s(m.wish);
            w.f32s(m.request);
            w.f32s(m.correction);
            w.f32(m.error);
            w.f32(m.remaining);
            w.f32(m.progress);
            w.f32(m.last_remaining);
            w.u32(m.stall);
            w.u32(m.reversals);
            w.u32(m.reversed);
            w.u32(m.seen);
            w.u32(m.hit);
            w.u32s(m.near);
            w.u32(m.lost);
            w.u32(m.conflicts);
            w.u32(m.field);
            w.u32(m.cell);
            w.u32(m.next);
            w.u32(m.order);
            w.u32(m.crossed);
            w.u32(m.lane);
            w.u32(m.ahead);
            w.u32(m.columns);
            w.u32(m.personal);
            w.f32s(m.goal);
            w.u32(m.tier);
            w.u32(m.enabled);
            w.u32(m.sample);
            w.u32(m.age);
            let b = &m.booking;
            w.u32(b.point);
            w.u32(b.preferred);
            w.u32(b.priority);
            w.u32(b.requested);
            w.u32(b.ttl);
            w.u32(b.rank);
            w.u32(b.seat);
            w.u32(b.token);
            w.u32(b.expiry);
            w.u32(b.occupied);
            w.f32s(m.motion_out);
            w.f32s(m.pose_out);
            w.f32s(m.social_out);

            let r = &self.reports[i];
            w.u32(r.tick);
            w.u32(r.flags);
            w.f32s(r.normal);
            w.u32(r.support);
            w.u32(r.blocker);
            w.f32s(r.accepted);
            w.u32(r.hits);
            w.u32(r.total);
        }

        // Groups (`1..=max_groups`).
        w.u32(self.groups.len() as u32);
        for g in &self.groups {
            w.f32s(g.motor);
            w.u32(g.carry);
            w.u32(g.profile);
            w.u32(g.volume);
            w.u32(g.seed);
            w.f32s(g.limits);
            w.f32s(g.bounds);
            w.f32s(g.weights);
            w.f32s(g.radii);
            w.f32s(g.current);
            w.u32(g.stride);
            w.u32(g.style);
            w.f32s(g.tint);
            w.f32(g.scale);
            w.f32(g.seek);
            w.u32(g.follow);
            w.f32s(g.interest);
            w.f32s(g.influences);
            w.f32s(g.distances);
            w.u32(g.shape);
            w.u32(g.columns);
            w.f32s(g.spacing);
            w.f32s(g.heading);
            w.f32(g.radius);
            w.f32(g.arc);
            w.u32(g.leader);
            w.u32(g.policy);
            w.f32(g.quorum);
            w.u32(g.adaptive);
            w.f32(g.switch_cost);
            w.f32s(g.goal);
            w.u32(g.field);
            w.u32(g.active);
            w.u32(g.paused);
            w.u32(g.order);
            w.u32(g.changed);
            w.u32(g.gate.id);
            w.f32s(g.gate.center);
            w.f32(g.gate.width);
            w.f32(g.gate.thickness);
            w.f32(g.gate.approach);
            w.f32(g.gate.clearance);
            w.f32(g.gate.pitch);
            w.u32(g.gate.open);
            w.u32(g.gate.columns);
            w.f32(g.largest);
            w.u32(g.count);
            w.u32(g.crossings);
            w.u32(g.vacant);
            w.u32(g.reassigned);
            w.u32(g.checks);
            w.u32(g.updates);
            w.f32(g.overlap);
            w.u32(g.overlap_ticks);
            w.f32(g.soft);
        }

        // Custom offsets.
        w.u32(self.offsets.len() as u32);
        for o in &self.offsets {
            w.u32(o.group);
            w.u32(o.role);
            w.u32(o.slot);
            w.f32s(o.point);
        }

        // Interaction points (only configured points).
        w.u32(self.points.len() as u32);
        let active_pts: Vec<usize> = (1..self.points.len())
            .filter(|&i| self.points[i].capacity != 0)
            .collect();
        w.u32(active_pts.len() as u32);
        for i in active_pts {
            w.u32(i as u32);
            let p = &self.points[i];
            w.u32(p.capacity);
            w.bool(p.owner_entity.is_some());
            if let Some(ref oe) = p.owner_entity {
                w.string(oe);
            }
            w.u32(p.owner_key);
            w.f32s(p.origin);
            for off in p.offsets {
                w.f32s(off);
            }
            w.f32s(p.direction);
            w.f32s(p.wait);
            w.f32s(p.step);
            w.f32s(p.tolerance);
            w.u32(p.closed);
            w.u32(p.tags);
            w.u32(p.aging);
            w.f32s(p.pos);
            w.f32s(p.rotation);
            w.u32s(p.owners);
            w.u32(p.blocked);
            w.u32(p.invalidations);
            w.u32(p.active);
        }

        // Obstacles.
        w.u32(self.obstacles.len() as u32);
        for o in &self.obstacles {
            w.string(&o.entity_id);
            w.u32(o.actor_key);
            w.f32(o.margin);
            w.f32(o.weight);
        }

        // Planner.
        let pl = &self.planner;
        w.u32(pl.max_nodes as u32);
        w.u32(pl.max_edges as u32);
        w.u32(pl.max_fields as u32);
        w.u32(pl.expansions_per_tick);
        w.u32(pl.n);
        w.u32(pl.e);
        w.u32(pl.revision);
        w.u32(pl.cursor);
        w.u32(pl.nav.profile);
        w.u32(pl.nav.tick);
        w.u32(pl.nav.flags);
        w.u32(pl.nav.cell_count);
        w.u32(pl.nav.edge_count);
        w.u32(pl.nav.link_count);
        w.f32(pl.nav.radius);
        w.f32(pl.nav.body_height);
        w.f32(pl.nav.clearance_radius);
        w.u32s(pl.nav.static_revision);
        w.u32s(pl.nav.live_revision);
        w.u32(pl.available);
        w.u32(pl.blocked);
        w.u32(pl.accepted);
        for j in 1..=pl.n as usize {
            let nd = pl.nodes[j];
            w.f32s(nd.pos);
            w.u32(nd.floor);
            w.u32(nd.head);
            w.u32(nd.valid);
        }
        for j in 1..=pl.e as usize {
            let ed = pl.edges[j];
            w.u32(ed.from);
            w.u32(ed.to);
            w.f32(ed.cost);
            w.f32(ed.width);
            w.u32(ed.flags);
            w.u32(ed.open);
            w.u32(ed.next);
            w.u32(ed.link);
            w.u32(ed.blocker);
            w.u32(ed.attributes);
        }
        w.u32(pl.alias.len() as u32);
        for &a in &pl.alias {
            w.u32(a);
        }
        let active_fields: Vec<usize> = (1..pl.fields.len())
            .filter(|&k| pl.fields[k].goal != 0)
            .collect();
        w.u32(active_fields.len() as u32);
        for k in active_fields {
            w.u32(k as u32);
            let f = &pl.fields[k];
            w.u32(f.goal);
            w.u32(f.profile);
            w.u32(f.region);
            w.u32(f.policy);
            w.u32(f.allow);
            w.f32(f.radius);
            w.u32(f.budget);
            w.u32(f.interval);
            w.f32(f.smoothing);
            w.f32(f.penalty);
            w.f32(f.threshold);
            w.u32(f.start);
            w.u32(f.status);
            w.u32(f.revision);
            w.u32(f.hits);
            w.u32(f.invalidations);
            w.u32(f.expansions);
            w.u32(f.work);
            w.u32(f.visits);
            for j in 1..=pl.n as usize {
                w.f32(f.dist[j]);
                w.u32(f.link[j]);
                w.u8(f.done[j]);
                w.f32(f.density[j]);
                w.u32(f.prior[j]);
            }
        }

        // District.
        let d = &self.district;
        w.u32(d.max_logical as u32);
        w.u32(d.max_ambient as u32);
        w.u32(d.max_streams as u32);
        w.u32(d.base_id);
        for row in d.header {
            w.f32s(row);
        }
        w.u32(d.n);
        w.u32(d.ambient);
        w.u32(d.paused);
        w.u32(d.integrated);
        w.bool(d.had_gpu_data);
        w.u32(d.lanes.len() as u32);
        for l in &d.lanes {
            w.u32(l.first);
            w.u32(l.n);
            w.u32(l.columns);
            w.u32(l.created);
            w.u32(l.seed);
            w.u32(l.stride);
            w.f32s(l.origin);
            w.f32s(l.heading);
            w.f32s(l.step);
            w.f32(l.travel);
            w.f32s(l.speed);
            w.f32(l.accel);
            w.f32(l.radius);
            w.f32s(l.tint);
            w.bool(l.film_ids);
            w.u32(l.closed);
            w.f32(l.stop);
            w.u32(l.revision);
            w.u32(l.changed);
            w.u32(l.replans);
            w.u32(l.checked);
            w.u32(l.updated);
            w.u32(l.age);
            w.u32(l.held);
            w.u32(l.reached);
            w.u32(l.busiest);
            w.f32(l.least);
        }
        w.u32(d.arms.len() as u32);
        for a in &d.arms {
            w.u32(a.zone);
            w.u32(a.other);
            w.u32(a.closed);
            w.u32(a.grant);
            w.f32(a.trigger);
            w.f32(a.lo);
            w.f32(a.hi);
            w.u32(a.entered);
            w.u32(a.exited);
            w.u32(a.grants);
            w.u32(a.demand);
            w.u32(a.waiting);
            w.u32(a.oldest);
            w.u32(a.peak);
            w.u32(a.checks);
        }
        w.u32(d.zones.len() as u32);
        for z in &d.zones {
            w.u32s(z.pair);
            w.f32s(z.center);
            w.f32(z.clearance);
            w.u32(z.quantum);
            w.u32(z.owner);
            w.u32(z.token);
            w.u32(z.elapsed);
            w.u32(z.draining);
            w.u32(z.baseline);
            w.u32(z.previous);
        }
        for bal in &d.balance {
            w.u32(bal.len() as u32);
            for &[b0, b1] in bal {
                w.u16(b0);
                w.u16(b1);
            }
        }
        let rec_len = (d.n as usize).min(d.records.len());
        w.u32(rec_len as u32);
        for r in &d.records[..rec_len] {
            w.f32s(*r);
        }

        // Event ring buffer.
        w.u32(self.events.len() as u32);
        for ev in &self.events {
            w.u32(ev.sequence);
            w.u32(ev.tick);
            w.u32(ev.id);
            w.u32(ev.generation);
            w.u32(ev.kind);
            w.u32(ev.source);
            w.u32(ev.value);
        }

        w.buf
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = BinReader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid PECR snapshot magic".into());
        }
        let ver = r.u32()?;
        if ver != SNAPSHOT_VERSION {
            return Err(format!("unsupported PECR snapshot version {ver}"));
        }

        let tick = r.u32()?;
        let world_seed = r.u32()?;
        let cfg_bytes = r.bytes()?;
        let config: CrowdsConfig = world::parse_json_slice(cfg_bytes)?;
        config.validate()?;

        let max_members = r.u32()? as usize;
        let max_groups = r.u32()? as usize;
        let max_points = r.u32()? as usize;
        if max_members == 0 || max_groups == 0 || max_points == 0 {
            return Err("invalid zero capacity in PECR snapshot".into());
        }
        let sequence = r.u32()?;
        let token = r.u32()?;
        let members_len = r.u32()? as usize;
        if members_len == 0 || members_len > max_members.saturating_add(1) {
            return Err("invalid member table length in PECR snapshot".into());
        }

        let ids_len = r.u32()? as usize;
        if ids_len >= members_len {
            return Err("member id count exceeds member table in PECR snapshot".into());
        }
        let mut ids = Vec::with_capacity(ids_len);
        for _ in 0..ids_len {
            let id = r.u32()?;
            if id == 0 || id as usize >= members_len {
                return Err("out-of-range member id in PECR snapshot".into());
            }
            ids.push(id);
        }

        let mut members = vec![Member::default(); members_len];
        let mut reports = vec![ContactReport::default(); members_len];
        let pop_len = r.u32()? as usize;
        if pop_len >= members_len {
            return Err("populated member count exceeds member table in PECR snapshot".into());
        }
        for _ in 0..pop_len {
            let idx = r.u32()? as usize;
            if idx == 0 || idx >= members_len {
                return Err("out-of-range member slot in PECR snapshot".into());
            }
            members[idx] = Member {
                entity_id: r.string()?,
                actor_key: r.u32()?,
                body_kind: r.u32()?,
                owner: r.u32()?,
                partner: r.u32()?,
                monitor: r.u32()?,
                generation: r.u32()?,
                group: r.u32()?,
                slot: r.u32()?,
                role: r.u32()?,
                tags: r.u32()?,
                priority: r.f32()?,
                radius: r.f32()?,
                half: r.f32()?,
                pos: r.f32s()?,
                velocity: r.f32s()?,
                accepted: r.f32s()?,
                facing: r.f32s()?,
                phase: r.f32()?,
                old: r.f32s()?,
                status: r.u32()?,
                since: r.u32()?,
                tick: r.u32()?,
                target: r.f32s()?,
                wish: r.f32s()?,
                request: r.f32s()?,
                correction: r.f32s()?,
                error: r.f32()?,
                remaining: r.f32()?,
                progress: r.f32()?,
                last_remaining: r.f32()?,
                stall: r.u32()?,
                reversals: r.u32()?,
                reversed: r.u32()?,
                seen: r.u32()?,
                hit: r.u32()?,
                near: r.u32s()?,
                lost: r.u32()?,
                conflicts: r.u32()?,
                field: r.u32()?,
                cell: r.u32()?,
                next: r.u32()?,
                order: r.u32()?,
                crossed: r.u32()?,
                lane: r.u32()?,
                ahead: r.u32()?,
                columns: r.u32()?,
                personal: r.u32()?,
                goal: r.f32s()?,
                tier: r.u32()?,
                enabled: r.u32()?,
                sample: r.u32()?,
                age: r.u32()?,
                booking: Booking {
                    point: r.u32()?,
                    preferred: r.u32()?,
                    priority: r.u32()?,
                    requested: r.u32()?,
                    ttl: r.u32()?,
                    rank: r.u32()?,
                    seat: r.u32()?,
                    token: r.u32()?,
                    expiry: r.u32()?,
                    occupied: r.u32()?,
                },
                motion_out: r.f32s()?,
                pose_out: r.f32s()?,
                social_out: r.f32s()?,
            };
            reports[idx] = ContactReport {
                tick: r.u32()?,
                flags: r.u32()?,
                normal: r.f32s()?,
                support: r.u32()?,
                blocker: r.u32()?,
                accepted: r.f32s()?,
                hits: r.u32()?,
                total: r.u32()?,
            };
        }

        let groups_len = r.u32()? as usize;
        if groups_len == 0 || groups_len > max_groups.saturating_add(1) {
            return Err("mismatched group table length in PECR snapshot".into());
        }
        let mut groups = Vec::with_capacity(groups_len);
        for _ in 0..groups_len {
            groups.push(Group {
                motor: r.f32s()?,
                carry: r.u32()?,
                profile: r.u32()?,
                volume: r.u32()?,
                seed: r.u32()?,
                limits: r.f32s()?,
                bounds: r.f32s()?,
                weights: r.f32s()?,
                radii: r.f32s()?,
                current: r.f32s()?,
                stride: r.u32()?,
                style: r.u32()?,
                tint: r.f32s()?,
                scale: r.f32()?,
                seek: r.f32()?,
                follow: r.u32()?,
                interest: r.f32s()?,
                influences: r.f32s()?,
                distances: r.f32s()?,
                shape: r.u32()?,
                columns: r.u32()?,
                spacing: r.f32s()?,
                heading: r.f32s()?,
                radius: r.f32()?,
                arc: r.f32()?,
                leader: r.u32()?,
                policy: r.u32()?,
                quorum: r.f32()?,
                adaptive: r.u32()?,
                switch_cost: r.f32()?,
                goal: r.f32s()?,
                field: r.u32()?,
                active: r.u32()?,
                paused: r.u32()?,
                order: r.u32()?,
                changed: r.u32()?,
                gate: Gate {
                    id: r.u32()?,
                    center: r.f32s()?,
                    width: r.f32()?,
                    thickness: r.f32()?,
                    approach: r.f32()?,
                    clearance: r.f32()?,
                    pitch: r.f32()?,
                    open: r.u32()?,
                    columns: r.u32()?,
                },
                largest: r.f32()?,
                count: r.u32()?,
                crossings: r.u32()?,
                vacant: r.u32()?,
                reassigned: r.u32()?,
                checks: r.u32()?,
                updates: r.u32()?,
                overlap: r.f32()?,
                overlap_ticks: r.u32()?,
                soft: r.f32()?,
            });
        }

        let off_len = r.u32()? as usize;
        if off_len > max_members.saturating_mul(2) {
            return Err("excessive offsets in PECR snapshot".into());
        }
        let mut offsets = Vec::with_capacity(off_len);
        for _ in 0..off_len {
            offsets.push(Offset {
                group: r.u32()?,
                role: r.u32()?,
                slot: r.u32()?,
                point: r.f32s()?,
            });
        }

        let points_len = r.u32()? as usize;
        if points_len == 0 || points_len > max_points.saturating_add(1) {
            return Err("invalid interaction point table length in PECR snapshot".into());
        }
        let mut points = vec![InteractionPoint::default(); points_len];
        let pt_len = r.u32()? as usize;
        if pt_len >= points_len {
            return Err("excessive interaction points in PECR snapshot".into());
        }
        for _ in 0..pt_len {
            let idx = r.u32()? as usize;
            if idx == 0 || idx >= points_len {
                return Err("out-of-range point id in PECR snapshot".into());
            }
            let capacity = r.u32()?;
            let has_owner = r.bool()?;
            let owner_entity = if has_owner { Some(r.string()?) } else { None };
            let owner_key = r.u32()?;
            let origin = r.f32s()?;
            let mut pt_offsets = [ZERO; 8];
            for slot in &mut pt_offsets {
                *slot = r.f32s()?;
            }
            points[idx] = InteractionPoint {
                capacity,
                owner_entity,
                owner_key,
                origin,
                offsets: pt_offsets,
                direction: r.f32s()?,
                wait: r.f32s()?,
                step: r.f32s()?,
                tolerance: r.f32s()?,
                closed: r.u32()?,
                tags: r.u32()?,
                aging: r.u32()?,
                pos: r.f32s()?,
                rotation: r.f32s()?,
                owners: r.u32s()?,
                blocked: r.u32()?,
                invalidations: r.u32()?,
                active: r.u32()?,
            };
        }

        let obs_len = r.u32()? as usize;
        if obs_len > crate::schema::MAX_CONFIGURABLE_OBSTACLES {
            return Err("excessive obstacles in PECR snapshot".into());
        }
        let mut obstacles = Vec::with_capacity(obs_len);
        for _ in 0..obs_len {
            obstacles.push(ObstacleReg {
                entity_id: r.string()?,
                actor_key: r.u32()?,
                margin: r.f32()?,
                weight: r.f32()?,
            });
        }

        // Planner.
        let p_max_nodes = r.u32()? as usize;
        let p_max_edges = r.u32()? as usize;
        let p_max_fields = r.u32()? as usize;
        let p_exp = r.u32()?;
        let mut planner = Planner::with_capacities(p_max_nodes, p_max_edges, p_max_fields, p_exp);
        planner.n = r.u32()?;
        planner.e = r.u32()?;
        if planner.n as usize > p_max_nodes || planner.e as usize > p_max_edges {
            return Err("planner graph count exceeds bounds in PECR snapshot".into());
        }
        planner.revision = r.u32()?;
        planner.cursor = r.u32()?;
        planner.nav = NavProfileInfo {
            profile: r.u32()?,
            tick: r.u32()?,
            flags: r.u32()?,
            cell_count: r.u32()?,
            edge_count: r.u32()?,
            link_count: r.u32()?,
            radius: r.f32()?,
            body_height: r.f32()?,
            clearance_radius: r.f32()?,
            static_revision: r.u32s()?,
            live_revision: r.u32s()?,
        };
        planner.available = r.u32()?;
        planner.blocked = r.u32()?;
        planner.accepted = r.u32()?;
        planner
            .nodes
            .resize(planner.n as usize + 1, NavNode::default());
        for j in 1..=planner.n as usize {
            planner.nodes[j] = NavNode {
                pos: r.f32s()?,
                floor: r.u32()?,
                head: r.u32()?,
                valid: r.u32()?,
            };
        }
        planner
            .edges
            .resize(planner.e as usize + 1, NavEdge::default());
        for j in 1..=planner.e as usize {
            planner.edges[j] = NavEdge {
                from: r.u32()?,
                to: r.u32()?,
                cost: r.f32()?,
                width: r.f32()?,
                flags: r.u32()?,
                open: r.u32()?,
                next: r.u32()?,
                link: r.u32()?,
                blocker: r.u32()?,
                attributes: r.u32()?,
            };
        }
        let alias_len = r.u32()? as usize;
        if alias_len == 0 || alias_len > p_max_fields.saturating_add(1) {
            return Err("mismatched planner alias length in PECR snapshot".into());
        }
        planner.alias.resize(alias_len, 0);
        for j in 0..alias_len {
            planner.alias[j] = r.u32()?;
        }
        let active_fields = r.u32()? as usize;
        if active_fields > p_max_fields {
            return Err("excessive flow fields in PECR snapshot".into());
        }
        for _ in 0..active_fields {
            let k = r.u32()? as usize;
            if k == 0 || k > p_max_fields {
                return Err("out-of-range flow field slot in PECR snapshot".into());
            }
            if k >= planner.fields.len() {
                planner.fields.resize(k + 1, FlowField::empty());
            }
            let mut f = FlowField::new(planner.n as usize);
            f.goal = r.u32()?;
            f.profile = r.u32()?;
            f.region = r.u32()?;
            f.policy = r.u32()?;
            f.allow = r.u32()?;
            f.radius = r.f32()?;
            f.budget = r.u32()?;
            f.interval = r.u32()?;
            f.smoothing = r.f32()?;
            f.penalty = r.f32()?;
            f.threshold = r.f32()?;
            f.start = r.u32()?;
            f.status = r.u32()?;
            f.revision = r.u32()?;
            f.hits = r.u32()?;
            f.invalidations = r.u32()?;
            f.expansions = r.u32()?;
            f.work = r.u32()?;
            f.visits = r.u32()?;
            for j in 1..=planner.n as usize {
                f.dist[j] = r.f32()?;
                f.link[j] = r.u32()?;
                f.done[j] = r.u8()?;
                f.density[j] = r.f32()?;
                f.prior[j] = r.u32()?;
            }
            planner.fields[k] = f;
        }

        // District.
        let d_max_logical = r.u32()? as usize;
        let d_max_ambient = r.u32()? as usize;
        let d_max_streams = r.u32()? as usize;
        let d_base_id = r.u32()?;
        let mut district =
            District::with_capacities(d_max_logical, d_max_ambient, d_max_streams, d_base_id);
        for row in &mut district.header {
            *row = r.f32s()?;
        }
        district.n = r.u32()?;
        district.ambient = r.u32()?;
        district.paused = r.u32()?;
        district.integrated = r.u32()?;
        district.had_gpu_data = r.bool()?;
        let lanes_len = r.u32()? as usize;
        if lanes_len > d_max_streams {
            return Err("mismatched district lanes length in PECR snapshot".into());
        }
        district.lanes = Vec::with_capacity(lanes_len);
        for _ in 0..lanes_len {
            district.lanes.push(Lane {
                first: r.u32()?,
                n: r.u32()?,
                columns: r.u32()?,
                created: r.u32()?,
                seed: r.u32()?,
                stride: r.u32()?,
                origin: r.f32s()?,
                heading: r.f32s()?,
                step: r.f32s()?,
                travel: r.f32()?,
                speed: r.f32s()?,
                accel: r.f32()?,
                radius: r.f32()?,
                tint: r.f32s()?,
                film_ids: r.bool()?,
                closed: r.u32()?,
                stop: r.f32()?,
                revision: r.u32()?,
                changed: r.u32()?,
                replans: r.u32()?,
                checked: r.u32()?,
                updated: r.u32()?,
                age: r.u32()?,
                held: r.u32()?,
                reached: r.u32()?,
                busiest: r.u32()?,
                least: r.f32()?,
            });
        }
        let arms_len = r.u32()? as usize;
        if arms_len != lanes_len {
            return Err("mismatched district arms length in PECR snapshot".into());
        }
        district.arms = Vec::with_capacity(arms_len);
        for _ in 0..arms_len {
            district.arms.push(Arm {
                zone: r.u32()?,
                other: r.u32()?,
                closed: r.u32()?,
                grant: r.u32()?,
                trigger: r.f32()?,
                lo: r.f32()?,
                hi: r.f32()?,
                entered: r.u32()?,
                exited: r.u32()?,
                grants: r.u32()?,
                demand: r.u32()?,
                waiting: r.u32()?,
                oldest: r.u32()?,
                peak: r.u32()?,
                checks: r.u32()?,
            });
        }
        let zones_len = r.u32()? as usize;
        if zones_len > (d_max_streams / 2).max(1) {
            return Err("mismatched district zones length in PECR snapshot".into());
        }
        district.zones = Vec::with_capacity(zones_len);
        for _ in 0..zones_len {
            district.zones.push(Zone {
                pair: r.u32s()?,
                center: r.f32s()?,
                clearance: r.f32()?,
                quantum: r.u32()?,
                owner: r.u32()?,
                token: r.u32()?,
                elapsed: r.u32()?,
                draining: r.u32()?,
                baseline: r.u32()?,
                previous: r.u32()?,
            });
        }
        district.balance = Vec::with_capacity(lanes_len);
        for _ in 0..lanes_len {
            let cols = r.u32()? as usize;
            if cols > d_max_logical.max(256) {
                return Err("column balance exceeds logical budget in PECR snapshot".into());
            }
            let mut bal = Vec::with_capacity(cols);
            for _ in 0..cols {
                bal.push([r.u16()?, r.u16()?]);
            }
            district.balance.push(bal);
        }
        let rec_len = r.u32()? as usize;
        if rec_len > d_max_logical {
            return Err("invalid district record length in PECR snapshot".into());
        }
        district.records = Vec::with_capacity(rec_len);
        for _ in 0..rec_len {
            district.records.push(r.f32s()?);
        }

        let ev_len = r.u32()? as usize;
        if ev_len == 0 || ev_len > world::budgets::SAFE_MAX_COUNT {
            return Err("invalid event ring length in PECR snapshot".into());
        }
        let mut events = Vec::with_capacity(ev_len);
        for _ in 0..ev_len {
            events.push(CrowdEvent {
                sequence: r.u32()?,
                tick: r.u32()?,
                id: r.u32()?,
                generation: r.u32()?,
                kind: r.u32()?,
                source: r.u32()?,
                value: r.u32()?,
            });
        }

        r.finish()?;

        self.tick = tick;
        self.world_seed = world_seed;
        self.config = config;
        self.max_members = max_members;
        self.max_groups = max_groups;
        self.max_points = max_points;
        self.sequence = sequence;
        self.token = token;
        self.ids = ids;
        self.reports = reports;
        self.members = members;
        self.groups = groups;
        self.offsets = offsets;
        self.points = points;
        self.obstacles = obstacles;
        self.planner = planner;
        self.district = district;
        self.events = events;
        self.grid = SpatialGrid::with_capacity(members_len.saturating_sub(1).max(1));
        steer::rebuild_derived(self);
        Ok(())
    }
}

// ============================================================================
// JSON Argument Extractors for Psychoscript Commands & Queries
// ============================================================================

fn arg_u32(args: &Value, key: &str, default: Option<u32>, lo: u32, hi: u32) -> Result<u32> {
    let val = match args.get(key) {
        None | Some(Value::Null) => {
            return default.ok_or_else(|| format!("missing required integer parameter {key}"));
        }
        Some(v) => v,
    };
    let n = val
        .as_f64()
        .filter(|x| x.is_finite() && x.fract() == 0.0 && *x >= lo as f64 && *x <= hi as f64)
        .ok_or_else(|| format!("{key} must be an integer within [{lo}, {hi}]"))?;
    Ok(n as u32)
}

fn arg_f32(args: &Value, key: &str, default: Option<f32>, lo: f32, hi: f32) -> Result<f32> {
    let val = match args.get(key) {
        None | Some(Value::Null) => {
            return default.ok_or_else(|| format!("missing required numeric parameter {key}"));
        }
        Some(v) => v,
    };
    let n = val
        .as_f64()
        .filter(|x| x.is_finite() && *x >= lo as f64 && *x <= hi as f64)
        .ok_or_else(|| format!("{key} must be a finite number within [{lo}, {hi}]"))?;
    Ok(canon_f32(n as f32))
}

fn arg_bool(args: &Value, key: &str, default: bool) -> Result<bool> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(format!("{key} must be a boolean")),
    }
}

fn arg_opt_str<'a>(args: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        _ => Err(format!("{key} must be a string or null")),
    }
}

fn arg_vec<const K: usize>(
    args: &Value,
    key: &str,
    default: Option<[f32; K]>,
    lo: f32,
    hi: f32,
) -> Result<[f32; K]> {
    let val = match args.get(key) {
        None | Some(Value::Null) => {
            return default.ok_or_else(|| format!("missing required vector parameter {key}"));
        }
        Some(v) => v,
    };
    let arr = val
        .as_array()
        .filter(|a| a.len() == K)
        .ok_or_else(|| format!("{key} must be a {K}-element numeric array"))?;
    let mut out = [0.0; K];
    for (i, item) in arr.iter().enumerate() {
        let n = item
            .as_f64()
            .filter(|x| x.is_finite() && *x >= lo as f64 && *x <= hi as f64)
            .ok_or_else(|| format!("{key}[{i}] must be within [{lo}, {hi}]"))?;
        out[i] = canon_f32(n as f32);
    }
    Ok(out)
}

fn arg_vec3_list(
    args: &Value,
    key: &str,
    min_len: usize,
    max_len: usize,
) -> Result<Vec<V>> {
    let arr = args
        .get(key)
        .and_then(Value::as_array)
        .filter(|a| a.len() >= min_len && a.len() <= max_len)
        .ok_or_else(|| format!("{key} must be an array of {min_len}..={max_len} vec3 entries"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let a = item
            .as_array()
            .filter(|v| v.len() == 3)
            .ok_or_else(|| format!("{key}[{i}] must be [x,y,z]"))?;
        let mut p = ZERO;
        for j in 0..3 {
            let x = a[j]
                .as_f64()
                .filter(|v| v.is_finite() && v.abs() <= 100_000.0)
                .ok_or_else(|| format!("{key}[{i}][{j}] must be finite within ±100000"))?;
            p[j] = canon_f32(x as f32);
        }
        out.push(p);
    }
    Ok(out)
}

fn arg_vec4_list(
    args: &Value,
    key: &str,
    min_len: usize,
    max_len: usize,
) -> Result<Vec<Row>> {
    let arr = args
        .get(key)
        .and_then(Value::as_array)
        .filter(|a| a.len() >= min_len && a.len() <= max_len)
        .ok_or_else(|| format!("{key} must be an array of {min_len}..={max_len} vec4 entries"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let a = item
            .as_array()
            .filter(|v| v.len() == 4)
            .ok_or_else(|| format!("{key}[{i}] must be [a,b,c,d]"))?;
        let mut r = [0.0; 4];
        for j in 0..4 {
            let x = a[j]
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("{key}[{i}][{j}] must be finite"))?;
            r[j] = canon_f32(x as f32);
        }
        out.push(r);
    }
    Ok(out)
}

fn arg_u32_list(args: &Value, key: &str, max_len: usize) -> Result<Vec<u32>> {
    let Some(val) = args.get(key) else {
        return Ok(Vec::new());
    };
    if val.is_null() {
        return Ok(Vec::new());
    }
    let arr = val
        .as_array()
        .filter(|a| a.len() <= max_len)
        .ok_or_else(|| format!("{key} must be an array of at most {max_len} integers"))?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let x = item
            .as_f64()
            .filter(|v| v.is_finite() && v.fract() == 0.0 && *v >= 0.0 && *v <= u32::MAX as f64)
            .ok_or_else(|| format!("{key}[{i}] must be a u32"))?;
        out.push(x as u32);
    }
    Ok(out)
}

fn ack_json(res: Ack, tick: u32) -> Value {
    let (code, detail) = match res {
        Ok(d) => (0, d),
        Err(e) => e,
    };
    json!({
        "accepted": code == 0,
        "code": code,
        "detail": detail,
        "tick": tick,
    })
}

// ============================================================================
// Command Dispatch
// ============================================================================

impl CrowdsState {
    pub fn execute_command(&mut self, method: &str, args: &Value, ctx: &mut TickCtx<'_>) -> Result<Value> {
        self.tick = ctx.tick;
        let max_g = self.max_groups as u32;
        let max_m = self.max_members as u32;
        let max_f = self.planner.max_fields as u32;
        let max_p = self.max_points as u32;
        let max_s = self.district.max_streams as u32;
        let max_c = self.planner.max_nodes as u32;
        let max_e = self.planner.max_edges as u32;
        let max_l = self.district.max_logical as u32;
        let max_a = self.district.max_ambient as u32;

        let ans: Ack = match method {
            "motor" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let step_h = arg_f32(args, "stepHeight", Some(0.3), 0.0, 2.0)?;
                let snap = arg_f32(args, "snapDistance", Some(0.26), 0.0, 2.0)?;
                let slope = arg_f32(args, "slope", Some(50.0), 0.0, 89.0)?;
                let slides = arg_u32(args, "slides", Some(5), 1, 8)?;
                let carry = arg_bool(args, "carry", true)?;
                self.ensure_group(gi);
                let g = &mut self.groups[gi];
                g.motor = [step_h, snap, slope, slides as f32];
                g.carry = u32::from(carry);
                Ok(g.carry)
            }
            "configure" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let volume = arg_bool(args, "volume", false)?;
                let profile = arg_u32(args, "profile", Some(1), 1, u32::MAX)?;
                let limits = arg_vec(args, "limits", Some([1.6, 5.0, 6.0, 0.08]), 0.001, 300.0)?;
                let bounds = arg_vec(args, "bounds", Some([-9999.0, 9999.0]), -100_000.0, 100_000.0)?;
                let weights = arg_vec(args, "weights", Some([0.38, 0.0, 0.0, 0.84]), 0.0, 10.0)?;
                let radii = arg_vec(args, "radii", Some([0.12, 2.6, 1.05, 1.2]), 0.0, 20.0)?;
                let current = arg_vec(args, "current", Some(ZERO), -100_000.0, 100_000.0)?;
                let seed = arg_u32(args, "seed", Some(73), 0, u32::MAX)?;
                let stride = arg_u32(args, "stride", Some(1), 1, 16)?;
                let style = arg_u32(args, "style", Some(0), 0, 7)?;
                let tint = arg_vec(args, "tint", Some([0.18, 0.36, 0.72]), 0.0, 4.0)?;
                let scale = arg_f32(args, "scale", Some(1.0), 0.02, 30.0)?;
                if bounds[0] >= bounds[1] || radii[1] < 0.05 {
                    Err((4, 0))
                } else {
                    self.ensure_group(gi);
                    let g = &mut self.groups[gi];
                    g.profile = profile;
                    g.volume = u32::from(volume);
                    g.seed = seed;
                    g.limits = limits;
                    g.bounds = bounds;
                    g.current = current;
                    g.stride = stride;
                    g.style = style;
                    g.tint = tint;
                    g.scale = scale;
                    g.radii = radii;
                    g.weights = weights;
                    g.changed = self.tick;
                    Ok(g.profile)
                }
            }
            "steering" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let seek = arg_f32(args, "seek", Some(1.0), 0.0, 8.0)?;
                let follow = arg_u32(args, "follow", Some(0), 0, max_m)?;
                let interest = arg_vec(args, "interest", Some(ZERO), -100_000.0, 100_000.0)?;
                let influences = arg_vec(args, "influences", Some([0.0; 4]), -10.0, 10.0)?;
                let distances = arg_vec(args, "distances", Some([5.0, 1.0, 2.0, 2.0]), 0.001, 200.0)?;
                let weights = arg_vec(args, "weights", Some([0.38, 0.0, 0.0, 0.84]), 0.0, 10.0)?;
                let radii = arg_vec(args, "radii", Some([0.12, 2.6, 1.05, 1.2]), 0.0, 20.0)?;
                self.ensure_group(gi);
                let g = &mut self.groups[gi];
                g.weights = weights;
                g.radii = radii;
                g.influences = influences;
                g.distances = distances;
                g.interest = interest;
                g.follow = follow;
                g.seek = seek;
                g.changed = self.tick;
                Ok(g.follow)
            }
            "formation" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let shape = arg_u32(args, "shape", Some(1), 0, 9)?;
                let columns = arg_u32(args, "columns", Some(1), 1, max_m)?;
                let spacing = arg_vec(args, "spacing", Some([1.2, 1.5]), 0.01, 100.0)?;
                let facing = arg_vec(args, "facing", Some([0.0, 1.0]), -1.0, 1.0)?;
                let radius = arg_f32(args, "radius", Some(3.0), 0.02, 500.0)?;
                let arc = arg_f32(args, "arc", Some(core::f32::consts::PI), 0.01, 6.284)?;
                let leader = arg_u32(args, "leader", Some(0), 0, max_m)?;
                let policy = arg_u32(args, "policy", Some(0), 0, 2)?;
                let quorum = arg_f32(args, "quorum", Some(1.0), 0.0, 1.0)?;
                let adaptive = arg_bool(args, "adaptive", true)?;
                let switch_cost = arg_f32(args, "switchCost", Some(2.0), 0.0, 500.0)?;
                formation::edit_formation(
                    self,
                    gi,
                    shape,
                    columns,
                    spacing,
                    facing,
                    radius,
                    arc,
                    leader,
                    policy,
                    quorum,
                    adaptive,
                    switch_cost,
                )
            }
            "offsets" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let first = arg_u32(args, "first", None, 1, max_m)? as usize;
                let count = arg_u32(args, "count", None, 1, max_m)? as usize;
                let list_cap = (max_m as usize).max(16);
                let points = arg_vec3_list(args, "points", count, list_cap)?;
                let roles = arg_u32_list(args, "roles", list_cap)?;
                formation::set_offsets(self, gi, first, count, &points, &roles)
            }
            "gate" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let id = arg_u32(args, "id", Some(1), 1, 65_535)?;
                let center = arg_vec(args, "center", None, -100_000.0, 100_000.0)?;
                let width = arg_f32(args, "width", None, 0.02, 500.0)?;
                let thickness = arg_f32(args, "thickness", Some(0.6), 0.01, 200.0)?;
                let approach = arg_f32(args, "approach", Some(6.0), 0.3, 200.0)?;
                let clearance = arg_f32(args, "clearance", Some(0.045), 0.0, 2.0)?;
                let pitch = arg_f32(args, "pitch", Some(0.9), 0.1, 20.0)?;
                let open = arg_bool(args, "open", true)?;
                let enabled = arg_bool(args, "enabled", true)?;
                formation::edit_gate(
                    self, gi, id, center, width, thickness, approach, clearance, pitch, open,
                    enabled,
                )
            }
            "move" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                let goal = arg_vec(args, "destination", None, -100_000.0, 100_000.0)?;
                let field = arg_u32(args, "field", Some(0), 0, max_f)? as usize;
                let stamp = arg_u32(args, "stamp", Some(0), 0, u32::MAX)?;
                self.ensure_group(gi);
                let g = &self.groups[gi];
                if g.volume != 0 && (goal[1] < g.bounds[0] || goal[1] > g.bounds[1]) {
                    Err((4, gi as u32))
                } else if field != 0 && !self.planner.compatible(field, g.profile) {
                    Err((5, field as u32))
                } else if stamp != 0 && stamp <= g.order {
                    if stamp == g.order {
                        Ok(g.order)
                    } else {
                        Err((3, g.order))
                    }
                } else {
                    let g = &mut self.groups[gi];
                    g.goal = goal;
                    g.field = field as u32;
                    g.active = 1;
                    g.order = if stamp == 0 {
                        g.order.wrapping_add(1).max(1)
                    } else {
                        stamp
                    };
                    g.crossings = 0;
                    g.changed = self.tick;
                    Ok(g.order)
                }
            }
            "stop" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                self.ensure_group(gi);
                let g = &mut self.groups[gi];
                g.active = 0;
                g.order = g.order.wrapping_add(1).max(1);
                g.crossings = 0;
                g.changed = self.tick;
                Ok(g.order)
            }
            "pause" => {
                let gi = arg_u32(args, "group", Some(0), 0, max_g)? as usize;
                let paused = u32::from(arg_bool(args, "paused", true)?);
                if gi == 0 {
                    self.district.pause(paused);
                } else {
                    self.ensure_group(gi);
                    self.groups[gi].paused = paused;
                    self.groups[gi].changed = self.tick;
                }
                Ok(paused)
            }
            "goal" => {
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                let generation = arg_u32(args, "generation", Some(1), 1, u32::MAX)?;
                let dest = arg_vec(args, "destination", None, -100_000.0, 100_000.0)?;
                let enabled = u32::from(arg_bool(args, "enabled", true)?);
                match self.check_member_active(id, generation) {
                    Err(e) => Err(e),
                    Ok(()) => {
                        let m = &mut self.members[id];
                        m.order = 0;
                        m.field = 0;
                        m.cell = 0;
                        m.next = 0;
                        m.stall = 0;
                        m.goal = dest;
                        m.personal = enabled;
                        Ok(enabled)
                    }
                }
            }
            "join" | "replace" => {
                let replace = method == "replace";
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                let generation = arg_u32(args, "generation", Some(1), 1, u32::MAX)?;
                let group = if replace {
                    arg_u32(args, "group", None, 1, max_g)?
                } else {
                    arg_u32(args, "group", Some(0), 0, max_g)?
                };
                let req_slot = arg_u32(args, "slot", Some(0), 0, max_m)?;
                self.handle_join_or_replace(id, generation, group, req_slot, replace, ctx.physics)
            }
            "interactionPoint" => {
                let point = arg_u32(args, "point", None, 1, max_p)? as usize;
                let capacity = arg_u32(args, "capacity", None, 1, 8)? as usize;
                let owner = arg_opt_str(args, "owner")?.map(str::to_owned);
                let origin = arg_vec(args, "origin", None, -100_000.0, 100_000.0)?;
                let raw_offs = arg_vec3_list(args, "offsets", capacity, 8)?;
                let mut offsets = [ZERO; 8];
                for (i, p) in raw_offs.into_iter().enumerate() {
                    offsets[i] = p;
                }
                let facing = arg_vec(args, "facing", Some([0.0, 1.0]), -1.0, 1.0)?;
                let wait = arg_vec(args, "wait", Some([0.0, 0.0, -1.0]), -100_000.0, 100_000.0)?;
                let step_v = arg_vec(args, "step", Some([0.0, 0.0, -1.0]), -100_000.0, 100_000.0)?;
                let tolerances = arg_vec(args, "tolerances", Some([0.12, 0.2]), 0.001, 4.0)?;
                let closed = arg_u32(args, "closed", Some(0), 0, 255)?;
                let tags = arg_u32(args, "tags", Some(0), 0, u32::MAX)?;
                let aging = arg_u32(args, "aging", Some(120), 1, 36_000)?;
                service::edit_point(
                    self,
                    ctx.physics,
                    point,
                    capacity,
                    owner,
                    origin,
                    offsets,
                    facing,
                    wait,
                    step_v,
                    tolerances,
                    closed,
                    tags,
                    aging,
                )
            }
            "reserve" => {
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                let generation = arg_u32(args, "generation", Some(1), 1, u32::MAX)?;
                let point = arg_u32(args, "point", None, 1, max_p)? as usize;
                let slot = arg_u32(args, "slot", Some(0), 0, 8)?;
                let priority = arg_u32(args, "priority", Some(0), 0, 255)?;
                let ttl = arg_u32(args, "ttl", Some(1800), 1, 360_000)?;
                service::reserve(self, id, generation, point, slot, priority, ttl)
            }
            "release" => {
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                let generation = arg_u32(args, "generation", Some(1), 1, u32::MAX)?;
                let token = arg_u32(args, "token", None, 0, u32::MAX)?;
                service::release_cmd(self, id, generation, token)
            }
            "surface" => {
                let index = arg_u32(args, "index", Some(0), 0, world::budgets::SAFE_MAX_U32)? as usize;
                let ignore = arg_opt_str(args, "ignore")?;
                let baked = arg_bool(args, "baked", false)?;
                self.planner
                    .import_surface(ctx.stage, ctx.physics, self.tick, index, ignore, baked)
            }
            "nodes" => {
                let first = arg_u32(args, "first", None, 1, max_c)? as usize;
                let count = arg_u32(args, "count", None, 1, max_c)? as usize;
                let list_cap = (max_c as usize).max(32);
                let points = arg_vec3_list(args, "points", count, list_cap)?;
                let floors = arg_u32_list(args, "floors", list_cap)?;
                self.planner.set_nodes(first, count, &points, &floors, self.tick)
            }
            "links" => {
                let first = arg_u32(args, "first", None, 1, max_e)? as usize;
                let count = arg_u32(args, "count", None, 1, max_e)? as usize;
                let list_cap = (max_e as usize).max(32);
                let rows = arg_vec4_list(args, "rows", count, list_cap)?;
                let flags = arg_u32_list(args, "flags", list_cap)?;
                self.planner.set_links(first, count, &rows, &flags, self.tick)
            }
            "link" => {
                let id = arg_u32(args, "id", None, 1, max_e)? as usize;
                let open = arg_bool(args, "open", true)?;
                self.planner.set_link_open(id, open, self.tick)
            }
            "flowField" => {
                let field = arg_u32(args, "field", None, 1, max_f)? as usize;
                let goal = arg_u32(args, "goal", None, 1, max_c)? as usize;
                let profile = arg_u32(args, "profile", Some(1), 1, u32::MAX)?;
                let radius = arg_f32(args, "radius", Some(0.3), 0.01, 20.0)?;
                let region = arg_u32(args, "region", Some(0), 0, 65_535)?;
                let policy = arg_u32(args, "policy", Some(0), 0, 65_535)?;
                let allow = arg_u32(args, "allow", Some(u32::MAX), 0, u32::MAX)?;
                let budget = arg_u32(args, "budget", Some(8), 1, world::budgets::SAFE_MAX_U32)?;
                let interval = arg_u32(args, "interval", Some(0), 0, 3600)?;
                let smoothing = arg_f32(args, "smoothing", Some(0.4), 0.0, 1.0)?;
                let penalty = arg_f32(args, "penalty", Some(0.0), 0.0, 50.0)?;
                let threshold = arg_f32(args, "threshold", Some(0.12), 0.0, 50.0)?;
                self.planner.configure_flow_field(
                    field,
                    goal,
                    profile,
                    radius,
                    region,
                    policy,
                    allow,
                    budget,
                    interval,
                    smoothing,
                    penalty,
                    threshold,
                    self.tick,
                )
            }
            "stream" => {
                let film_ids = arg_bool(args, "filmIds", false)?;
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let count = arg_u32(args, "count", None, 1, max_l)?;
                let columns = arg_u32(args, "columns", None, 1, count)?;
                let origin = arg_vec(args, "origin", None, -100_000.0, 100_000.0)?;
                let direction = arg_vec(args, "direction", Some(Z), -100_000.0, 100_000.0)?;
                let spacing = arg_vec(args, "spacing", Some([1.4, 1.55]), 0.1, 80.0)?;
                let distance = arg_f32(args, "distance", Some(30.0), 1.0, 10_000.0)?;
                let speed = arg_vec(args, "speed", Some([1.2, 1.85]), 0.1, 12.0)?;
                let accel = arg_f32(args, "acceleration", Some(2.6), 0.1, 30.0)?;
                let radius = arg_f32(args, "radius", Some(0.28), 0.06, 2.0)?;
                let stride = arg_u32(args, "stride", Some(1), 1, 16)?;
                let seed = arg_u32(args, "seed", Some(73), 0, u32::MAX)?;
                let tint = arg_vec(args, "tint", Some([0.48, 0.18, 0.1]), 0.0, 4.0)?;
                self.district.add_stream(
                    stream, count, columns, origin, direction, spacing, distance, speed, accel,
                    radius, stride, seed, tint, film_ids, self.tick,
                )
            }
            "audience" => {
                let film_ids = arg_bool(args, "filmIds", false)?;
                let count = arg_u32(args, "count", Some(0), 0, max_a)?;
                let columns =
                    arg_u32(args, "columns", Some(100), 1, world::budgets::SAFE_MAX_U32)?;
                let origin = arg_vec(args, "origin", None, -100_000.0, 100_000.0)?;
                let step = arg_vec(args, "step", Some([1.0, 0.0, 1.0]), -100_000.0, 100_000.0)?;
                let tint = arg_vec(args, "tint", Some([0.39, 0.18, 0.07]), 0.0, 4.0)?;
                let seated = arg_bool(args, "seated", true)?;
                self.district
                    .set_audience(count, columns, origin, step, tint, seated, film_ids)
            }
            "junction" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let other = arg_u32(args, "other", None, 1, max_s)? as usize;
                let quantum = arg_u32(args, "quantum", Some(180), 1, 3600)?;
                let clearance = arg_f32(args, "clearance", Some(0.12), 0.04, 10.0)?;
                self.district
                    .connect_junction(stream, other, quantum, clearance, self.tick)
            }
            "admission" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let open = arg_bool(args, "open", true)?;
                self.district.set_admission(stream, open, self.tick)
            }
            "barrier" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let distance = arg_f32(args, "distance", None, 0.0, 10_000.0)?;
                let closed = arg_bool(args, "closed", true)?;
                self.district
                    .set_barrier(stream, distance, closed, self.tick)
            }
            "redirect" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let min_id = self.district.base_id;
                let max_id = min_id.saturating_add(max_l).saturating_sub(1);
                let id = arg_u32(args, "id", None, min_id, max_id)?;
                let distance = arg_f32(args, "distance", None, -10_000.0, 10_000.0)?;
                self.district.redirect(stream, id, distance)
            }
            _ => return Err(format!("unknown plugin command crowds.{method}")),
        };

        if ans.is_ok()
            && matches!(
                method,
                "move" | "formation" | "gate" | "join" | "replace" | "goal"
            )
        {
            formation::schedule(self);
        }
        Ok(ack_json(ans, self.tick))
    }

    fn handle_join_or_replace(
        &mut self,
        id: usize,
        generation: u32,
        group: u32,
        req_slot: u32,
        replace: bool,
        physics: &world::Physics,
    ) -> Ack {
        if id == 0 || id >= self.members.len() {
            return Err((1, id as u32));
        }
        let prev = self.members[id].clone();
        if replace {
            if prev.owner == 2 {
                return Err((1, id as u32));
            }
            if prev.actor_key == 0 || prev.generation >= generation {
                return Err((2, prev.generation));
            }
        } else {
            self.check_member_active(id, generation)?;
        }

        let mut slot = 0u32;
        if group != 0 {
            self.ensure_group(group as usize);
            let mut seats: BTreeSet<u32> = BTreeSet::new();
            for &i in &self.ids {
                let m = &self.members[i as usize];
                if m.enabled != 0 && m.group == group && i as usize != id && m.slot != 0 {
                    seats.insert(m.slot);
                }
            }
            slot = req_slot;
            if slot == 0 {
                slot = if prev.group == group && prev.slot != 0 && !seats.contains(&prev.slot) {
                    prev.slot
                } else {
                    (1..=self.max_members as u32)
                        .find(|s| !seats.contains(s))
                        .unwrap_or(0)
                };
            }
            if slot == 0 || seats.contains(&slot) {
                return Err((8, slot));
            }
            if self.groups[group as usize].shape >= 8
                && !self
                    .offsets
                    .iter()
                    .any(|x| x.group == group && x.slot == slot)
            {
                return Err((9, slot));
            }
        }

        if replace {
            let Some(pose) = physics.pose(&prev.entity_id) else {
                return Err((1, id as u32));
            };
            if !pose.enabled {
                return Err((1, id as u32));
            }
            service::release(self, id, 5);
            let f = forward(pose.rotation);
            self.members[id] = Member {
                entity_id: prev.entity_id,
                actor_key: prev.actor_key,
                body_kind: prev.body_kind,
                owner: prev.owner,
                partner: prev.partner,
                monitor: prev.monitor,
                generation,
                role: prev.role,
                tags: prev.tags,
                priority: prev.priority,
                radius: prev.radius,
                half: prev.half,
                enabled: 1,
                pos: pose.translation,
                old: pose.translation,
                facing: f,
                pose_out: canon_row([f[0], f[1], f[2], 0.0]),
                ..Default::default()
            };
        } else if group == 0 {
            service::release(self, id, 5);
        }

        {
            let m = &mut self.members[id];
            m.order = 0;
            m.field = 0;
            m.cell = 0;
            m.next = 0;
            m.stall = 0;
            m.crossed = 0;
            m.group = group;
            m.slot = slot;
        }
        if group == 0 {
            self.set_member_status(id, STATUS_IDLE);
        }
        self.recensus();
        Ok(group)
    }

    pub fn execute_query(&self, method: &str, args: &Value) -> Result<Value> {
        let max_g = self.max_groups as u32;
        let max_m = self.max_members as u32;
        let max_f = self.planner.max_fields as u32;
        let max_p = self.max_points as u32;
        let max_s = self.district.max_streams as u32;
        let max_c = self.planner.max_nodes as u32;
        let max_e = self.planner.max_edges as u32;
        let max_l = self.district.max_logical as u32;

        match method {
            "controller" => {
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                Ok(controller::inspect(self, id))
            }
            "surfaceInfo" => Ok(self.planner.query_surface_info()),
            "edge" => {
                let id = arg_u32(args, "id", None, 1, max_e)? as usize;
                Ok(self.planner.query_edge(id))
            }
            "flowCell" => {
                let field = arg_u32(args, "field", None, 1, max_f)? as usize;
                let id = arg_u32(args, "id", None, 1, max_c)? as usize;
                Ok(self.planner.query_flow_cell(field, id))
            }
            "planner" => {
                let field = arg_u32(args, "field", None, 1, max_f)? as usize;
                Ok(self.planner.query_planner(field, &self.groups, self.tick))
            }
            "trace" => {
                let id = arg_u32(args, "id", None, 1, max_m)? as usize;
                Ok(inspect::trace(self, id))
            }
            "inspect" => {
                let gi = arg_u32(args, "group", None, 1, max_g)? as usize;
                Ok(inspect::group(self, gi))
            }
            "queue" => {
                let point = arg_u32(args, "point", None, 1, max_p)? as usize;
                let offset = arg_u32(args, "offset", Some(0), 0, max_m)?;
                Ok(service::inspect_queue(self, point, offset))
            }
            "events" => {
                let after = arg_u32(args, "after", Some(0), 0, u32::MAX)?;
                Ok(inspect::events(self, after))
            }
            "page" => {
                let first = arg_u32(args, "first", Some(1), 1, max_m)? as usize;
                Ok(inspect::page(self, first))
            }
            "density" => {
                let center = arg_vec(args, "center", None, -100_000.0, 100_000.0)?;
                let radii = arg_vec(args, "radii", Some([1.0, 1.0, 1.0]), 0.01, 10_000.0)?;
                let volume = arg_bool(args, "volume", false)?;
                let group = arg_u32(args, "group", Some(0), 0, max_g)?;
                Ok(inspect::density(self, center, radii, volume, group))
            }
            "crossing" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                Ok(self.district.query_crossing(stream, self.tick))
            }
            "population" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                Ok(self.district.query_population(stream, self.tick))
            }
            "pedestrians" => {
                let stream = arg_u32(args, "stream", Some(1), 1, max_s)? as usize;
                let offset = arg_u32(args, "offset", Some(0), 0, max_l.saturating_sub(1))?;
                Ok(self.district.query_pedestrians(stream, offset, self.tick))
            }
            _ => Err(format!("unknown plugin query crowds.{method}")),
        }
    }
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for CrowdsPlugin {
    fn id(&self) -> PluginId {
        "crowds"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["ocean", "atmosphere", "character-animation"]
    }

    fn is_active(&self, project: &Project) -> bool {
        CrowdsConfig::is_project_active(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        CrowdsConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = CrowdsConfig::from_value(ctx.config)?;
        let state = CrowdsState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<CrowdsState>()
            .ok_or_else(|| "invalid crowds state".to_string())?;
        if !s.config.active {
            return Ok(());
        }
        steer::step(s, ctx)
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<CrowdsState>()
            .ok_or_else(|| "invalid crowds state".to_string())?;
        if !s.config.active {
            return Ok(());
        }
        steer::commit(s, ctx)
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let crowds = state
            .as_any_mut()
            .downcast_mut::<CrowdsState>()
            .ok_or("invalid CrowdsState")?;
        crowds.shift(delta);
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(src), Some(dst)) = (
            prev.as_any().downcast_ref::<CrowdsState>(),
            next.as_any_mut().downcast_mut::<CrowdsState>(),
        ) else {
            return Ok(());
        };
        let carry_all = carry.extensions.contains("crowds");
        if carry_all {
            let shared_groups = src.groups.len().min(dst.max_groups.saturating_add(1));
            if dst.groups.len() < shared_groups {
                dst.groups.resize(shared_groups, Group::init());
            }
            for gi in 1..shared_groups {
                dst.groups[gi] = src.groups[gi];
                dst.groups[gi].field = 0;
                dst.groups[gi].crossings = 0;
            }
            dst.sequence = src.sequence;
            dst.token = src.token;
            dst.events = src.events.clone();
        }
        let src_by_entity: BTreeMap<&str, &Member> = src
            .ids
            .iter()
            .map(|&id| {
                let m = &src.members[id as usize];
                (m.entity_id.as_str(), m)
            })
            .collect();
        let dst_ids = dst.ids.clone();
        for id in dst_ids {
            let entity_id = dst.members[id as usize].entity_id.clone();
            if !carry_all && !carry.entities.contains(&entity_id) {
                continue;
            }
            if let Some(old) = src_by_entity.get(entity_id.as_str()) {
                if (old.group as usize) <= dst.max_groups {
                    dst.ensure_group(old.group as usize);
                    dst.members[id as usize].group = old.group;
                }
                let m = &mut dst.members[id as usize];
                if (old.slot as usize) <= dst.max_members {
                    m.slot = old.slot;
                }
                m.generation = old.generation;
                m.role = old.role;
                m.tags = old.tags;
                m.priority = old.priority;
                m.phase = old.phase;
                m.personal = old.personal;
                m.goal = old.goal;
            }
        }
        dst.recensus();
        formation::schedule(dst);
        steer::rebuild_derived(dst);
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let ack = json!({
            "type": "object",
            "properties": {
                "accepted": {"type": "boolean"},
                "code": {"type": "integer"},
                "detail": {"type": "integer"},
                "tick": {"type": "integer"}
            },
            "required": ["accepted", "code", "detail", "tick"]
        });
        let obj = |props: Value| json!({"type": "object", "properties": props});
        let num = json!({"type": "number"});
        let int = json!({"type": "integer"});
        let flag = json!({"type": "boolean"});
        let vec2 = json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let vec4 = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
        let int_arr = json!({"type": "array", "items": {"type": "integer"}});
        let vec3_arr = json!({"type": "array", "items": vec3});
        let vec4_arr = json!({"type": "array", "items": vec4});

        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: MemberComponent::COMPONENT_NAME,
                    summary: MemberComponent::COMPONENT_SUMMARY,
                    schema: MemberComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: ObstacleComponent::COMPONENT_NAME,
                    summary: ObstacleComponent::COMPONENT_SUMMARY,
                    schema: ObstacleComponent::component_schema(),
                },
            ],
            methods: vec![
                // --- Commands (26) ---
                ScriptMethodDesc::command(
                    "motor",
                    "Configure kinematic character-controller step height, snap distance, slope, slide count, and platform carry for a crowd group.",
                    obj(json!({"group": int, "stepHeight": num, "snapDistance": num, "slope": num, "slides": int, "carry": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "configure",
                    "Configure a crowd group's complete locomotion, steering, medium, stride, and procedural visual profile.",
                    obj(json!({"group": int, "volume": flag, "profile": int, "limits": vec4, "bounds": vec2, "weights": vec4, "radii": vec4, "current": vec3, "seed": int, "stride": int, "style": int, "tint": vec3, "scale": num})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "steering",
                    "Update steering influences (flee, follow, orbit, wander), distances, weights, and avoidance radii for a crowd group.",
                    obj(json!({"group": int, "seek": num, "follow": int, "interest": vec3, "influences": vec4, "distances": vec4, "weights": vec4, "radii": vec4})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "formation",
                    "Set formation shape (0..9), columns, spacing, heading, radius, arc, leader, quorum policy, and role-aware assignment cost.",
                    obj(json!({"group": int, "shape": int, "columns": int, "spacing": vec2, "facing": vec2, "radius": num, "arc": num, "leader": int, "policy": int, "quorum": num, "adaptive": flag, "switchCost": num})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "offsets",
                    "Upload a page of local XYZ custom formation offsets and optional role IDs for shapes 8 and 9.",
                    obj(json!({"group": int, "first": int, "count": int, "points": vec3_arr, "roles": int_arr})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "gate",
                    "Configure or toggle a narrow bottleneck gate with automatic lane scheduling and approach/passage/regroup guidance.",
                    obj(json!({"group": int, "id": int, "center": vec3, "width": num, "thickness": num, "approach": num, "clearance": num, "pitch": num, "open": flag, "enabled": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "move",
                    "Issue a persistent group destination order with optional flow-field handle and idempotent order stamp.",
                    obj(json!({"group": int, "destination": vec3, "field": int, "stamp": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "stop",
                    "Cancel active group travel while retaining formation slots and membership.",
                    obj(json!({"group": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "pause",
                    "Temporarily brake a group (1..N) or freeze all logical district streams (group 0) while preserving orders.",
                    obj(json!({"group": int, "paused": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "goal",
                    "Set or clear an individual member goal overriding group formation travel.",
                    obj(json!({"id": int, "generation": int, "destination": vec3, "enabled": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "join",
                    "Move an active member to another group/slot or detach it (group 0).",
                    obj(json!({"id": int, "generation": int, "group": int, "slot": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "replace",
                    "Respawn/reuse a member ID under a strictly newer generation, resetting travel, gait, and reservations.",
                    obj(json!({"id": int, "generation": int, "group": int, "slot": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "interactionPoint",
                    "Define or update a multi-seat interaction point with queue geometry, optional moving owner body, tags, and aging.",
                    obj(json!({"point": int, "capacity": int, "owner": {"type": ["string", "null"]}, "origin": vec3, "offsets": vec3_arr, "facing": vec2, "wait": vec3, "step": vec3, "tolerances": vec2, "closed": int, "tags": int, "aging": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "reserve",
                    "Request a fair priority/aging seat reservation at an interaction point.",
                    obj(json!({"id": int, "generation": int, "point": int, "slot": int, "priority": int, "ttl": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "release",
                    "Release an active seat reservation token or cancel a pending queue request (token 0).",
                    obj(json!({"id": int, "generation": int, "token": int})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "surface",
                    "Import a baked or live engine navigation walk surface profile into the flow-field planner.",
                    obj(json!({"index": int, "ignore": {"type": ["string", "null"]}, "baked": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "nodes",
                    "Upload a page of corridor navigation nodes with XYZ coordinates and floor IDs.",
                    obj(json!({"first": int, "count": int, "points": vec3_arr, "floors": int_arr})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "links",
                    "Upload a page of directed corridor edges [from, to, cost, width] with flag masks.",
                    obj(json!({"first": int, "count": int, "rows": vec4_arr, "flags": int_arr})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "link",
                    "Open or close an authored corridor edge and immediately invalidate affected flow fields.",
                    obj(json!({"id": int, "open": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "flowField",
                    "Configure or alias a shared reverse-Dijkstra flow field with congestion smoothing and hysteresis.",
                    obj(json!({"field": int, "goal": int, "profile": int, "radius": num, "region": int, "policy": int, "allow": int, "budget": int, "interval": int, "smoothing": num, "penalty": num, "threshold": num})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "stream",
                    "Create a certified one-way logical pedestrian strip with deterministic speed variation and lane staggering.",
                    obj(json!({"filmIds": flag, "stream": int, "count": int, "columns": int, "origin": vec3, "direction": vec3, "spacing": vec2, "distance": num, "speed": vec2, "acceleration": num, "radius": num, "stride": int, "seed": int, "tint": vec3})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "audience",
                    "Configure decorative audience rows rendered without physical bodies or gameplay identities.",
                    obj(json!({"filmIds": flag, "count": int, "columns": int, "origin": vec3, "step": vec3, "tint": vec3, "seated": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "junction",
                    "Pair two coplanar pedestrian streams in a protected two-way crossing with turn alternation and draining.",
                    obj(json!({"stream": int, "other": int, "quantum": int, "clearance": num})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "admission",
                    "Open or close new crossing admissions on a junction arm while draining existing occupants safely.",
                    obj(json!({"stream": int, "open": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "barrier",
                    "Close or reopen a cross-section barrier along a logical pedestrian stream.",
                    obj(json!({"stream": int, "distance": num, "closed": flag})),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "redirect",
                    "Update an individual logical pedestrian's destination distance while preserving lane spacing.",
                    obj(json!({"stream": int, "id": int, "distance": num})),
                    ack.clone(),
                ),
                // --- Queries (14) ---
                ScriptMethodDesc::query(
                    "controller",
                    "Inspect the latest kinematic controller report (flags, normal, support, blocker, requested/accepted displacement).",
                    obj(json!({"id": int})),
                    obj(json!({"id": int, "tick": int, "flags": int, "normal": vec3, "support": int, "blocker": int, "hits": int, "total": int, "requested": vec3, "accepted": vec3, "owner": int})),
                ),
                ScriptMethodDesc::query(
                    "surfaceInfo",
                    "Inspect the active imported walk surface profile, counts, revision, and static/live revision digests.",
                    obj(json!({})),
                    obj(json!({"tick": int, "profile": int, "cells": int, "edges": int, "links": int, "available": int, "blocked": int, "accepted": int, "revision": int, "radius": num, "height": num, "staticRevision": int_arr, "liveRevision": int_arr})),
                ),
                ScriptMethodDesc::query(
                    "edge",
                    "Inspect a directed navigation edge's endpoints, passability, cost, width, link, and blocker.",
                    obj(json!({"id": int})),
                    obj(json!({"source": int, "target": int, "open": flag, "cost": num, "width": num, "link": int, "blocker": int, "flags": int})),
                ),
                ScriptMethodDesc::query(
                    "flowCell",
                    "Inspect one node in a flow field (status, distance, successor, direction, floor, density).",
                    obj(json!({"field": int, "id": int})),
                    obj(json!({"status": int, "revision": int, "distance": num, "next": int, "link": int, "direction": vec3, "floor": int, "settled": flag, "density": num, "point": vec3})),
                ),
                ScriptMethodDesc::query(
                    "planner",
                    "Inspect flow-field convergence, cache hits, expansions, invalidations, work, and shared consumers.",
                    obj(json!({"field": int})),
                    obj(json!({"status": int, "revision": int, "field": int, "age": int, "hits": int, "expansions": int, "invalidations": int, "work": int, "goal": int, "waiting": int, "shared": int})),
                ),
                ScriptMethodDesc::query(
                    "trace",
                    "Inspect complete per-member pose, steering wish/correction, neighbours, stall/reversal, gate, flow, and reservation state.",
                    obj(json!({"id": int})),
                    obj(json!({"id": int, "generation": int, "group": int, "slot": int, "status": int, "since": int, "position": vec3, "velocity": vec3, "wish": vec3, "requested": vec3, "accepted": vec3, "facing": vec3, "phase": num, "target": vec3, "correction": vec3, "error": num, "remaining": num, "neighbours": int_arr, "truncated": int, "conflicts": int, "blockedBy": int, "progress": num, "reversals": int, "stalled": int, "crossed": int, "lane": int, "columns": int, "tier": int, "age": int, "field": int, "cell": int, "next": int, "order": int, "point": int, "rank": int, "seat": int, "token": int, "expiry": int, "occupied": flag, "tick": int})),
                ),
                ScriptMethodDesc::query(
                    "inspect",
                    "Inspect aggregate group status partition, cohesion, ETA, quorum completion, overlap, and steering diagnostics.",
                    obj(json!({"group": int})),
                    obj(json!({"tick": int, "members": int, "arrived": int, "waiting": int, "unreachable": int, "states": int_arr, "crossings": int, "columns": int, "restored": int, "blocking": int, "center": vec3, "heading": vec3, "spread": num, "meanError": num, "cohesion": num, "eta": vec2, "done": flag, "reassigned": int, "vacant": int, "leader": int, "order": int, "field": int, "neighbours": int, "checks": int, "truncated": int, "conflicts": int, "updates": int, "oldest": int, "overlap": num, "overlapTicks": int, "spacing": num, "events": int})),
                ),
                ScriptMethodDesc::query(
                    "queue",
                    "Inspect an interaction point's seat owners, tokens, occupancy/closed masks, and waiting queue page.",
                    obj(json!({"point": int, "offset": int})),
                    obj(json!({"owners": int_arr, "tokens": int_arr, "occupied": int, "blocked": int, "capacity": int, "closed": int, "oldest": int, "waiting": int, "invalidations": int, "ids": int_arr, "ages": int_arr})),
                ),
                ScriptMethodDesc::query(
                    "events",
                    "Read the next event after a sequence cursor from the crowd event ring.",
                    obj(json!({"after": int})),
                    obj(json!({"sequence": int, "tick": int, "id": int, "generation": int, "kind": int, "source": int, "value": int, "latest": int, "lost": int})),
                ),
                ScriptMethodDesc::query(
                    "page",
                    "Read a dense 32-member page of positions, velocities/statuses, poses, formation detail, and service states.",
                    obj(json!({"first": int})),
                    obj(json!({"ids": int_arr, "positions": vec3_arr, "motions": vec4_arr, "poses": vec4_arr, "detail": vec4_arr, "services": vec4_arr, "tick": int})),
                ),
                ScriptMethodDesc::query(
                    "density",
                    "Sample local crowd count, planar/volumetric density, mean velocity, speed, and waiting counts in an AABB.",
                    obj(json!({"center": vec3, "radii": vec3, "volume": flag, "group": int})),
                    obj(json!({"count": int, "density": num, "velocity": vec3, "speed": num, "waiting": int, "age": int})),
                ),
                ScriptMethodDesc::query(
                    "crossing",
                    "Inspect a junction arm's protected section, active owner, token, drain status, admissions, exits, and wait metrics.",
                    obj(json!({"stream": int})),
                    obj(json!({"integrated": int, "other": int, "owner": int, "token": int, "draining": flag, "quantum": int, "elapsed": int, "center": vec3, "section": vec2, "clearance": num, "open": flag, "grant": flag, "inside": int, "admitted": int, "exited": int, "grants": int, "demand": int, "waiting": int, "oldest": int, "peak": int, "checks": int, "tick": int})),
                ),
                ScriptMethodDesc::query(
                    "population",
                    "Inspect a logical pedestrian stream's size, stride tier, replans, checks, arrivals, backlog, and minimum gap.",
                    obj(json!({"stream": int})),
                    obj(json!({"integrated": int, "count": int, "first": int, "columns": int, "tier": int, "stride": int, "logical": int, "ambient": int, "revision": int, "replans": int, "checks": int, "updated": int, "age": int, "waiting": int, "arrived": int, "longest": int, "minimum": num, "tick": int})),
                ),
                ScriptMethodDesc::query(
                    "pedestrians",
                    "Page up to 32 logical pedestrians from a stream with world positions, destinations, state vectors, and wait ticks.",
                    obj(json!({"stream": int, "offset": int})),
                    obj(json!({"integrated": int, "ids": int_arr, "positions": vec3_arr, "goals": vec3_arr, "state": vec4_arr, "heldTicks": int_arr, "tick": int})),
                ),
            ],
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        _ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let s = state
            .as_any()
            .downcast_ref::<CrowdsState>()
            .ok_or_else(|| "invalid crowds state".to_string())?;
        s.execute_query(method, args)
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let s = state
            .as_any_mut()
            .downcast_mut::<CrowdsState>()
            .ok_or_else(|| "invalid crowds state".to_string())?;
        s.execute_command(method, args, ctx)
    }
}
