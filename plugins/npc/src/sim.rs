//! Runtime `SimPlugin` and deterministic `NpcPluginState` for `pe-npc`.
//!
//! Remains completely dormant on blank projects unless `"npc"` is explicitly enabled
//! in `project.game.plugin_configs`. When active alongside a sibling `"navigation"`
//! plugin providing [`world::plugin::services::NavProvider`], runs after `"navigation"`
//! via `optional_dependencies` and records deterministic per-actor walkability probe
//! hints and aggregate probe counters during `post_physics`.

use crate::NpcPlugin;
use glam::Vec3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use world::plugin::{InitCtx, PluginId, PluginState, QueryCtx, SimPlugin, TickCtx, shift_place};
use world::{Issue, Project, Result};

/// Stable plugin identifier used in `game.pluginConfigs["npc"]`.
pub const PLUGIN_ID: PluginId = "npc";

/// Maximum allowed tick interval for `probeEvery`.
pub const MAX_PROBE_EVERY: u32 = 3600;

const SNAPSHOT_MAGIC: &[u8; 4] = b"PNPC";
const SNAPSHOT_VERSION: u32 = 1;
const MAX_SNAPSHOT_ENTRIES: usize = world::budgets::SAFE_MAX_COUNT;
const MAX_ID_BYTES: usize = 1024;

/// Canonicalize `-0.0` and non-finite floats so binary snapshots are bit-identical across platforms.
#[inline]
fn canon_f32(v: f32) -> f32 {
    if v == 0.0 || !v.is_finite() { 0.0 } else { v }
}

#[inline]
fn canon_vec3(v: [f32; 3]) -> [f32; 3] {
    [canon_f32(v[0]), canon_f32(v[1]), canon_f32(v[2])]
}

/// Returns `true` when `"npc"` is explicitly enabled in `project.game.plugin_configs`.
pub fn is_project_active(project: &Project) -> bool {
    match project.game.plugin_configs.get(PLUGIN_ID) {
        None => false,
        Some(Value::Bool(false)) => false,
        Some(Value::Object(map)) if map.get("enabled") == Some(&Value::Bool(false)) => false,
        Some(_) => true,
    }
}

/// Optional configuration stored under `game.pluginConfigs["npc"]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NpcPluginConfig {
    pub enabled: bool,
    pub probe_every: u32,
}

impl Default for NpcPluginConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            probe_every: 1,
        }
    }
}

impl NpcPluginConfig {
    /// Parse plugin configuration from `game.pluginConfigs["npc"]`.
    pub fn from_value(value: &Value) -> Result<Self> {
        let cfg = match value {
            Value::Null => Self::default(),
            Value::Bool(enabled) => Self {
                enabled: *enabled,
                probe_every: 1,
            },
            Value::Object(_) => serde_json::from_value::<Self>(value.clone())
                .map_err(|e| format!("invalid npc plugin config: {e}"))?,
            _ => {
                return Err("game.pluginConfigs.npc must be a boolean or config object".into());
            }
        };
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<()> {
        if !(1..=MAX_PROBE_EVERY).contains(&self.probe_every) {
            return Err(format!(
                "game.pluginConfigs.npc.probeEvery must be between 1 and {MAX_PROBE_EVERY}"
            ));
        }
        Ok(())
    }
}

/// Deterministic walkability hint recorded for one actor during `post_physics`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NavProbeHint {
    pub last_probe_tick: u32,
    pub walkable: bool,
    pub probe_position: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_walkable_position: Option<[f32; 3]>,
    pub consecutive_blocked: u32,
}

/// Deterministic runtime state for [`NpcPlugin`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NpcPluginState {
    pub enabled: bool,
    pub seed: u32,
    pub tick: u32,
    pub probe_every: u32,
    pub nav_available: bool,
    pub ticks_processed: u64,
    pub total_probes: u64,
    pub walkable_probes: u64,
    pub blocked_probes: u64,
    pub last_walkable_count: u32,
    pub last_blocked_count: u32,
    pub agent_ids: Vec<String>,
    pub agent_hints: BTreeMap<String, NavProbeHint>,
}

impl Default for NpcPluginState {
    fn default() -> Self {
        Self {
            enabled: true,
            seed: 0,
            tick: 0,
            probe_every: 1,
            nav_available: false,
            ticks_processed: 0,
            total_probes: 0,
            walkable_probes: 0,
            blocked_probes: 0,
            last_walkable_count: 0,
            last_blocked_count: 0,
            agent_ids: Vec::new(),
            agent_hints: BTreeMap::new(),
        }
    }
}

impl NpcPluginState {
    /// Collect deterministic sorted NPC agent IDs from `play.npc.agents` and entity `Policy` components.
    pub fn collect_agent_ids(project: &Project) -> Vec<String> {
        let mut ids = BTreeSet::new();
        if let Some(cfg) = project.game.play.as_ref().and_then(|p| p.npc.as_ref()) {
            for agent_id in cfg.agents.keys() {
                ids.insert(agent_id.clone());
            }
        }
        for entity in &project.scene.entities {
            if entity.components.policy.is_some() {
                ids.insert(entity.id.clone());
            }
        }
        ids.into_iter().collect()
    }

    /// Return aggregate walkability probe statistics as JSON.
    pub fn stats_json(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "seed": self.seed,
            "tick": self.tick,
            "probeEvery": self.probe_every,
            "navAvailable": self.nav_available,
            "ticksProcessed": self.ticks_processed,
            "totalProbes": self.total_probes,
            "walkableProbes": self.walkable_probes,
            "blockedProbes": self.blocked_probes,
            "lastWalkableCount": self.last_walkable_count,
            "lastBlockedCount": self.last_blocked_count,
            "trackedAgents": self.agent_ids.len(),
            "hintCount": self.agent_hints.len(),
        })
    }

    /// Return the latest walkability probe hint for `actor_id`, if recorded.
    pub fn hint(&self, actor_id: &str) -> Option<&NavProbeHint> {
        self.agent_hints.get(actor_id)
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    fn read_exact(&mut self, len: usize) -> Result<&'a [u8]> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| "npc snapshot length overflow".to_string())?;
        if end > self.bytes.len() {
            return Err("unexpected end of npc snapshot".into());
        }
        let slice = &self.bytes[self.offset..end];
        self.offset = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8> {
        Ok(self.read_exact(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid boolean byte {other} in npc snapshot")),
        }
    }

    fn read_u32(&mut self) -> Result<u32> {
        let raw = self.read_exact(4)?;
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    }

    fn read_u64(&mut self) -> Result<u64> {
        let raw = self.read_exact(8)?;
        Ok(u64::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32> {
        let raw = self.read_exact(4)?;
        let val = f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
        if !val.is_finite() {
            return Err("non-finite float in npc snapshot".into());
        }
        Ok(canon_f32(val))
    }

    fn read_vec3(&mut self) -> Result<[f32; 3]> {
        Ok([self.read_f32()?, self.read_f32()?, self.read_f32()?])
    }

    fn read_string(&mut self) -> Result<String> {
        let len = self.read_u32()? as usize;
        if len > MAX_ID_BYTES {
            return Err(format!("npc snapshot string length {len} exceeds limit"));
        }
        let raw = self.read_exact(len)?;
        let s = std::str::from_utf8(raw).map_err(|_| "invalid utf-8 in npc snapshot".to_string())?;
        Ok(s.to_owned())
    }

    fn finish(&self) -> Result<()> {
        if self.offset != self.bytes.len() {
            return Err(format!(
                "trailing {} bytes in npc snapshot",
                self.bytes.len() - self.offset
            ));
        }
        Ok(())
    }
}

fn write_string(out: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn write_vec3(out: &mut Vec<u8>, v: [f32; 3]) {
    let c = canon_vec3(v);
    out.extend_from_slice(&c[0].to_le_bytes());
    out.extend_from_slice(&c[1].to_le_bytes());
    out.extend_from_slice(&c[2].to_le_bytes());
}

impl PluginState for NpcPluginState {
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
        let mut out = Vec::with_capacity(
            64 + self.agent_ids.len() * 16 + self.agent_hints.len() * 48,
        );
        out.extend_from_slice(SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        out.push(u8::from(self.enabled));
        out.extend_from_slice(&self.seed.to_le_bytes());
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.probe_every.to_le_bytes());
        out.push(u8::from(self.nav_available));
        out.extend_from_slice(&self.ticks_processed.to_le_bytes());
        out.extend_from_slice(&self.total_probes.to_le_bytes());
        out.extend_from_slice(&self.walkable_probes.to_le_bytes());
        out.extend_from_slice(&self.blocked_probes.to_le_bytes());
        out.extend_from_slice(&self.last_walkable_count.to_le_bytes());
        out.extend_from_slice(&self.last_blocked_count.to_le_bytes());

        out.extend_from_slice(&(self.agent_ids.len() as u32).to_le_bytes());
        for id in &self.agent_ids {
            write_string(&mut out, id);
        }

        out.extend_from_slice(&(self.agent_hints.len() as u32).to_le_bytes());
        for (id, hint) in &self.agent_hints {
            write_string(&mut out, id);
            out.extend_from_slice(&hint.last_probe_tick.to_le_bytes());
            out.push(u8::from(hint.walkable));
            write_vec3(&mut out, hint.probe_position);
            match hint.last_walkable_position {
                Some(pos) => {
                    out.push(1);
                    write_vec3(&mut out, pos);
                }
                None => out.push(0),
            }
            out.extend_from_slice(&hint.consecutive_blocked.to_le_bytes());
        }
        out
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut c = Cursor::new(bytes);
        let magic = c.read_exact(4)?;
        if magic != SNAPSHOT_MAGIC {
            return Err("invalid npc snapshot magic".into());
        }
        let version = c.read_u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported npc snapshot version {version}"));
        }
        let enabled = c.read_bool()?;
        let seed = c.read_u32()?;
        let tick = c.read_u32()?;
        let probe_every = c.read_u32()?;
        if !(1..=MAX_PROBE_EVERY).contains(&probe_every) {
            return Err(format!(
                "invalid probe_every {probe_every} in npc snapshot"
            ));
        }
        let nav_available = c.read_bool()?;
        let ticks_processed = c.read_u64()?;
        let total_probes = c.read_u64()?;
        let walkable_probes = c.read_u64()?;
        let blocked_probes = c.read_u64()?;
        let last_walkable_count = c.read_u32()?;
        let last_blocked_count = c.read_u32()?;

        let agent_count = c.read_u32()? as usize;
        if agent_count > MAX_SNAPSHOT_ENTRIES {
            return Err(format!(
                "npc snapshot agent count {agent_count} exceeds limit"
            ));
        }
        let mut agent_ids = Vec::with_capacity(agent_count.min(c.bytes.len().saturating_sub(c.offset)));
        for _ in 0..agent_count {
            agent_ids.push(c.read_string()?);
        }

        let hint_count = c.read_u32()? as usize;
        if hint_count > MAX_SNAPSHOT_ENTRIES {
            return Err(format!(
                "npc snapshot hint count {hint_count} exceeds limit"
            ));
        }
        let mut agent_hints = BTreeMap::new();
        for _ in 0..hint_count {
            let id = c.read_string()?;
            let last_probe_tick = c.read_u32()?;
            let walkable = c.read_bool()?;
            let probe_position = c.read_vec3()?;
            let has_last_walkable = c.read_bool()?;
            let last_walkable_position = if has_last_walkable {
                Some(c.read_vec3()?)
            } else {
                None
            };
            let consecutive_blocked = c.read_u32()?;
            agent_hints.insert(
                id,
                NavProbeHint {
                    last_probe_tick,
                    walkable,
                    probe_position,
                    last_walkable_position,
                    consecutive_blocked,
                },
            );
        }

        c.finish()?;
        *self = NpcPluginState {
            enabled,
            seed,
            tick,
            probe_every,
            nav_available,
            ticks_processed,
            total_probes,
            walkable_probes,
            blocked_probes,
            last_walkable_count,
            last_blocked_count,
            agent_ids,
            agent_hints,
        };
        Ok(())
    }
}

/// Where an actor at `pos` stands. The lowest point of its body, or `pos` without one.
fn feet(physics: &world::Physics, id: &str, pos: [f32; 3]) -> Vec3 {
    let y = physics.bounds(id).map_or(pos[1], |(min, _)| min[1]);
    Vec3::new(pos[0], y, pos[2])
}

fn record_probe(
    state: &mut NpcPluginState,
    actor_id: &str,
    tick: u32,
    pos: [f32; 3],
    walkable: bool,
    tick_walkable: &mut u32,
    tick_blocked: &mut u32,
) {
    state.total_probes = state.total_probes.saturating_add(1);
    let hint = state.agent_hints.entry(actor_id.to_owned()).or_default();
    hint.last_probe_tick = tick;
    hint.walkable = walkable;
    hint.probe_position = pos;
    if walkable {
        state.walkable_probes = state.walkable_probes.saturating_add(1);
        *tick_walkable = tick_walkable.saturating_add(1);
        hint.last_walkable_position = Some(pos);
        hint.consecutive_blocked = 0;
    } else {
        state.blocked_probes = state.blocked_probes.saturating_add(1);
        *tick_blocked = tick_blocked.saturating_add(1);
        hint.consecutive_blocked = hint.consecutive_blocked.saturating_add(1);
    }
}

impl SimPlugin for NpcPlugin {
    fn id(&self) -> PluginId {
        PLUGIN_ID
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["navigation"]
    }

    fn is_active(&self, project: &Project) -> bool {
        is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        self.is_active(project) || world::npc::is_configured(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        let Some(raw) = project.game.plugin_configs.get(PLUGIN_ID) else {
            return Vec::new();
        };
        match NpcPluginConfig::from_value(raw) {
            Ok(_) => Vec::new(),
            Err(message) => vec![Issue {
                rule: "npc.plugin_config".into(),
                path: "game.pluginConfigs.npc".into(),
                message,
            }],
        }
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let cfg = NpcPluginConfig::from_value(ctx.config)?;
        let agent_ids = NpcPluginState::collect_agent_ids(ctx.project);
        Ok(Box::new(NpcPluginState {
            enabled: cfg.enabled,
            seed: ctx.seed,
            tick: 0,
            probe_every: cfg.probe_every,
            nav_available: false,
            ticks_processed: 0,
            total_probes: 0,
            walkable_probes: 0,
            blocked_probes: 0,
            last_walkable_count: 0,
            last_blocked_count: 0,
            agent_ids,
            agent_hints: BTreeMap::new(),
        }))
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<NpcPluginState>()
            .ok_or_else(|| "invalid npc plugin state".to_string())?;
        if !s.enabled {
            return Ok(());
        }
        s.tick = ctx.tick;
        s.ticks_processed = s.ticks_processed.saturating_add(1);

        let Some(nav) = ctx.nav() else {
            s.nav_available = false;
            s.last_walkable_count = 0;
            s.last_blocked_count = 0;
            return Ok(());
        };

        s.nav_available = true;
        if s.probe_every > 1 && ctx.tick != 0 && !ctx.tick.is_multiple_of(s.probe_every) {
            return Ok(());
        }

        let mut tick_walkable = 0u32;
        let mut tick_blocked = 0u32;

        if !s.agent_ids.is_empty() {
            let ids = s.agent_ids.clone();
            for id in &ids {
                let Some(pose) = ctx.poses.get(id) else {
                    continue;
                };
                if ctx.physics.pose(id).is_some_and(|b| !b.enabled) {
                    continue;
                }
                let pos = canon_vec3(pose.translation);
                let walkable = nav.is_walkable(feet(ctx.physics, id, pos));
                record_probe(
                    s,
                    id,
                    ctx.tick,
                    pos,
                    walkable,
                    &mut tick_walkable,
                    &mut tick_blocked,
                );
            }
        } else {
            for (id, pose) in ctx.poses.iter() {
                if ctx.physics.pose(id).is_some_and(|b| !b.enabled) {
                    continue;
                }
                let pos = canon_vec3(pose.translation);
                let walkable = nav.is_walkable(feet(ctx.physics, id, pos));
                record_probe(
                    s,
                    id,
                    ctx.tick,
                    pos,
                    walkable,
                    &mut tick_walkable,
                    &mut tick_blocked,
                );
            }
        }

        s.last_walkable_count = tick_walkable;
        s.last_blocked_count = tick_blocked;
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<NpcPluginState>()
            .ok_or_else(|| "invalid npc plugin state".to_string())?;
        for hint in s.agent_hints.values_mut() {
            shift_place(&mut hint.probe_position, delta);
            if let Some(place) = &mut hint.last_walkable_position {
                shift_place(place, delta);
            }
        }
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(src), Some(dst)) = (
            prev.as_any().downcast_ref::<NpcPluginState>(),
            next.as_any_mut().downcast_mut::<NpcPluginState>(),
        ) else {
            return Ok(());
        };
        let carry_all = carry.extensions.contains(PLUGIN_ID);
        if carry_all {
            dst.ticks_processed = src.ticks_processed;
            dst.total_probes = src.total_probes;
            dst.walkable_probes = src.walkable_probes;
            dst.blocked_probes = src.blocked_probes;
        }
        for (id, hint) in &src.agent_hints {
            if carry_all || carry.entities.contains(id) {
                dst.agent_hints.insert(id.clone(), *hint);
            }
        }
        Ok(())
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
            .downcast_ref::<NpcPluginState>()
            .ok_or_else(|| "invalid npc plugin state".to_string())?;
        match method {
            "stats" => Ok(s.stats_json()),
            "hint" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "npc.hint requires string id".to_string())?;
                match s.hint(id) {
                    Some(h) => serde_json::to_value(h).map_err(|e| e.to_string()),
                    None => Ok(Value::Null),
                }
            }
            _ => Err(format!("unknown plugin query npc.{method}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use world::plugin::services::NavProvider;
    use world::plugin::{PluginRegistry, PluginStates};
    use world::{
        Body, BodyKind, Driver, Entity, Physics, PhysicsConfig, Play, Presentation, Run, Shape,
        Stage,
    };

    struct MockNavPlugin;

    #[derive(Clone, Default)]
    struct MockNavState {
        max_z: f32,
    }

    impl PluginState for MockNavState {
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
            self.max_z.to_le_bytes().to_vec()
        }
        fn restore(&mut self, bytes: &[u8]) -> Result<()> {
            if bytes.len() != 4 {
                return Err("expected 4 bytes".into());
            }
            self.max_z = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Ok(())
        }
    }

    impl NavProvider for MockNavState {
        fn is_walkable(&self, point: Vec3) -> bool {
            point.z <= self.max_z && point.y.abs() < 0.75
        }
    }

    impl SimPlugin for MockNavPlugin {
        fn id(&self) -> PluginId {
            "navigation"
        }
        fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
            let max_z = ctx
                .config
                .get("maxZ")
                .and_then(Value::as_f64)
                .unwrap_or(2.0) as f32;
            Ok(Box::new(MockNavState { max_z }))
        }
        fn nav_provider<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn NavProvider> {
            state
                .as_any()
                .downcast_ref::<MockNavState>()
                .map(|s| s as &dyn NavProvider)
        }
    }

    fn base_project() -> Project {
        let mut p = world::fixtures::example();
        p.kits.clear();
        p.game.requirements.clear();
        p.game.play = Some(Play::default());
        p
    }

    fn add_actor(p: &mut Project, id: &str, pos: [f32; 3], with_policy: bool) {
        let mut e = Entity {
            id: id.into(),
            name: id.into(),
            parent: None,
            tags: vec![],
            components: Default::default(),
        };
        e.components.transform.translation = pos;
        e.components.driver = Some(Driver::default());
        e.components.body = Some(Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            },
            ..Body::default()
        });
        if with_policy {
            e.components.policy = Some(serde_json::from_value(json!({
                "inline": {
                    "entry": "idle",
                    "modes": { "idle": {} },
                    "transitions": []
                }
            }))
            .unwrap());
        }
        p.scene.entities.push(e);
    }

    #[test]
    fn dormant_on_blank_and_explicit_plugin_config_activation() {
        let mut p = base_project();
        assert!(!NpcPlugin.is_active(&p));
        assert!(NpcPlugin.validate_project(&p).is_empty());

        p.game.plugin_configs.insert("npc".into(), json!(false));
        assert!(!NpcPlugin.is_active(&p));

        p.game
            .plugin_configs
            .insert("npc".into(), json!({"enabled": false}));
        assert!(!NpcPlugin.is_active(&p));

        p.game.plugin_configs.insert("npc".into(), json!({}));
        assert!(NpcPlugin.is_active(&p));
        assert!(NpcPlugin.validate_project(&p).is_empty());

        p.game
            .plugin_configs
            .insert("npc".into(), json!({"probeEvery": 0}));
        assert!(!NpcPlugin.validate_project(&p).is_empty());
        let bad_init = NpcPlugin.init(&InitCtx {
            project: &p,
            config: &json!({"probeEvery": 0}),
            seed: 7,
        });
        assert!(bad_init.is_err());

        // Blank project run with NpcPlugin registered keeps native_states completely empty!
        let blank = base_project();
        let mut reg = PluginRegistry::new();
        reg.register(NpcPlugin).unwrap();
        let code = world::cook_rules("return { step() { return {} } }").unwrap();
        let run = Run::new_with_plugins(&blank, &code, 1, 0, Arc::new(reg)).unwrap();
        assert!(run.state.play.as_ref().unwrap().native_states.is_empty());
    }

    #[test]
    fn optional_navigation_dependency_orders_navigation_before_npc() {
        assert!(NpcPlugin.dependencies().is_empty());
        assert_eq!(NpcPlugin.optional_dependencies(), &["navigation"]);

        // Register npc BEFORE navigation: topological ordering still places navigation first.
        let mut reg = PluginRegistry::new();
        reg.register(NpcPlugin).unwrap();
        reg.register(MockNavPlugin).unwrap();

        // Enabling only "npc" without "navigation" is valid because the dependency is optional.
        reg.validate_enabled(["npc"]).unwrap();
        reg.validate_enabled(["npc", "navigation"]).unwrap();

        let ids = reg.ids();
        let nav_idx = ids.iter().position(|&id| id == "navigation").unwrap();
        let npc_idx = ids.iter().position(|&id| id == "npc").unwrap();
        assert!(
            nav_idx < npc_idx,
            "expected navigation before npc in {ids:?}"
        );
    }

    #[test]
    fn post_physics_consumes_nav_provider_and_records_hints() {
        let mut p = base_project();
        p.game.plugin_configs.insert("npc".into(), json!({}));
        add_actor(&mut p, "guard", [0.0, 0.9, 0.5], true);
        add_actor(&mut p, "scout", [1.0, 0.9, 4.5], true);
        add_actor(&mut p, "civilian", [0.0, 0.9, 0.0], false);

        let mut reg = PluginRegistry::new();
        reg.register(NpcPlugin).unwrap();
        reg.register(MockNavPlugin).unwrap();

        let stage = Stage::from_project(&p);
        // The floor counts at the feet of a body and not at its centre, 0.9 m higher.
        let mut physics = Physics::new(PhysicsConfig::default()).unwrap();
        for e in &p.scene.entities {
            let t = &e.components.transform;
            if let Some(body) = &e.components.body {
                physics.insert(&e.id, body, t.translation, t.rotation).unwrap();
            }
        }
        let mut poses = BTreeMap::new();
        poses.insert(
            "guard".into(),
            Presentation {
                translation: [0.0, 0.9, 0.5],
                ..Presentation::default()
            },
        );
        poses.insert(
            "scout".into(),
            Presentation {
                translation: [1.0, 0.9, 4.5],
                ..Presentation::default()
            },
        );
        poses.insert(
            "civilian".into(),
            Presentation {
                translation: [0.0, 0.9, 0.0],
                ..Presentation::default()
            },
        );

        let mut state = NpcPlugin
            .init(&InitCtx {
                project: &p,
                config: &json!({}),
                seed: 42,
            })
            .unwrap();

        // Tick 1: without navigation state present -> graceful no-nav record.
        let empty_other: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
        {
            let mut ctx = TickCtx {
                tick: 1,
                dt: 1.0 / 60.0,
                seed: 42,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &empty_other,
                registry: &reg,
            };
            NpcPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
        }
        let s = state.as_any().downcast_ref::<NpcPluginState>().unwrap();
        assert!(!s.nav_available);
        assert_eq!(s.ticks_processed, 1);
        assert_eq!(s.total_probes, 0);
        assert_eq!(s.agent_ids, vec!["guard".to_string(), "scout".to_string()]);

        // Tick 2: with navigation NavProvider present -> probes authored NPC agents only!
        let mut with_nav: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
        with_nav.insert("navigation", Box::new(MockNavState { max_z: 2.0 }));
        {
            let mut ctx = TickCtx {
                tick: 2,
                dt: 1.0 / 60.0,
                seed: 42,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &with_nav,
                registry: &reg,
            };
            NpcPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
        }
        let s = state.as_any().downcast_ref::<NpcPluginState>().unwrap();
        assert!(s.nav_available);
        assert_eq!(s.total_probes, 2);
        assert_eq!(s.walkable_probes, 1);
        assert_eq!(s.blocked_probes, 1);
        assert_eq!(s.last_walkable_count, 1);
        assert_eq!(s.last_blocked_count, 1);
        assert!(s.hint("civilian").is_none());
        let guard = s.hint("guard").unwrap();
        assert!(guard.walkable);
        assert_eq!(guard.last_walkable_position, Some([0.0, 0.9, 0.5]));
        assert_eq!(guard.consecutive_blocked, 0);
        let scout = s.hint("scout").unwrap();
        assert!(!scout.walkable);
        assert_eq!(scout.last_walkable_position, None);
        assert_eq!(scout.consecutive_blocked, 1);

        // Tick 3: guard walks past z=2.0 (retains last_walkable_position), scout returns to walkable zone!
        poses.get_mut("guard").unwrap().translation = [0.0, 0.9, 3.5];
        poses.get_mut("scout").unwrap().translation = [1.0, 0.9, 1.0];
        {
            let mut ctx = TickCtx {
                tick: 3,
                dt: 1.0 / 60.0,
                seed: 42,
                stage: &stage,
                physics: &mut physics,
                poses: &mut poses,
                other_states: &with_nav,
                registry: &reg,
            };
            NpcPlugin.post_physics(state.as_mut(), &mut ctx).unwrap();
        }
        let s = state.as_any().downcast_ref::<NpcPluginState>().unwrap();
        assert_eq!(s.total_probes, 4);
        assert_eq!(s.walkable_probes, 2);
        assert_eq!(s.blocked_probes, 2);
        let guard = s.hint("guard").unwrap();
        assert!(!guard.walkable);
        assert_eq!(guard.last_walkable_position, Some([0.0, 0.9, 0.5]));
        assert_eq!(guard.consecutive_blocked, 1);
        let scout = s.hint("scout").unwrap();
        assert!(scout.walkable);
        assert_eq!(scout.last_walkable_position, Some([1.0, 0.9, 1.0]));
        assert_eq!(scout.consecutive_blocked, 0);

        // QueryCtx stats and hint lookup
        let mut states_map: BTreeMap<PluginId, Box<dyn PluginState>> = BTreeMap::new();
        states_map.insert("npc", state.clone_box());
        let qctx = QueryCtx {
            tick: 3,
            seed: 42,
            stage: &stage,
            physics: &physics,
            poses: &poses,
            states: &states_map,
            registry: &reg,
        };
        let stats = NpcPlugin
            .script_query(state.as_ref(), "stats", &json!({}), &qctx)
            .unwrap();
        assert_eq!(stats["totalProbes"], 4);
        assert_eq!(stats["navAvailable"], true);
        let hint_val = NpcPlugin
            .script_query(state.as_ref(), "hint", &json!({"id": "guard"}), &qctx)
            .unwrap();
        assert_eq!(hint_val["walkable"], false);
        assert_eq!(hint_val["consecutiveBlocked"], 1);
    }

    #[test]
    fn canonical_snapshot_restore_is_deterministic_and_atomic() {
        let mut state = NpcPluginState {
            enabled: true,
            seed: 99,
            tick: 12,
            probe_every: 3,
            nav_available: true,
            ticks_processed: 12,
            total_probes: 8,
            walkable_probes: 5,
            blocked_probes: 3,
            last_walkable_count: 1,
            last_blocked_count: 1,
            agent_ids: vec!["alpha".into(), "beta".into()],
            agent_hints: BTreeMap::from([
                (
                    "alpha".into(),
                    NavProbeHint {
                        last_probe_tick: 12,
                        walkable: true,
                        probe_position: [-0.0, 1.5, 2.25],
                        last_walkable_position: Some([-0.0, 1.5, 2.25]),
                        consecutive_blocked: 0,
                    },
                ),
                (
                    "beta".into(),
                    NavProbeHint {
                        last_probe_tick: 12,
                        walkable: false,
                        probe_position: [4.0, 0.0, -3.5],
                        last_walkable_position: None,
                        consecutive_blocked: 3,
                    },
                ),
            ]),
        };

        let bytes1 = state.snapshot();
        let digest1 = state.digest();

        // Canonicalization normalizes -0.0 to +0.0 cleanly.
        let mut restored = NpcPluginState::default();
        restored.restore(&bytes1).unwrap();
        assert_eq!(restored.snapshot(), bytes1);
        assert_eq!(restored.digest(), digest1);
        assert_eq!(
            restored.agent_hints["alpha"].probe_position[0].to_bits(),
            0.0f32.to_bits()
        );
        assert_eq!(restored.agent_hints["beta"].consecutive_blocked, 3);

        // Corrupt snapshots fail atomically without mutating state.
        let before = restored.clone();
        assert!(restored.restore(b"BAD!").is_err());
        assert_eq!(restored, before);

        let mut bad_ver = bytes1.clone();
        bad_ver[4] = 99;
        assert!(restored.restore(&bad_ver).is_err());
        assert_eq!(restored, before);

        let truncated = &bytes1[..bytes1.len() - 1];
        assert!(restored.restore(truncated).is_err());
        assert_eq!(restored, before);

        let mut trailing = bytes1.clone();
        trailing.push(0);
        assert!(restored.restore(&trailing).is_err());
        assert_eq!(restored, before);

        let mut bad_bool = bytes1.clone();
        bad_bool[8] = 2;
        assert!(restored.restore(&bad_bool).is_err());
        assert_eq!(restored, before);

        // Verify PluginStates round-trip snapshot map & restore.
        let mut ps = PluginStates::new();
        ps.insert("npc".into(), Box::new(state.clone()));
        let map = ps.snapshot_map();
        state.ticks_processed = 999;
        let mut ps2 = PluginStates::new();
        ps2.insert("npc".into(), Box::new(state));
        ps2.restore_from_snapshots(&map).unwrap();
        assert_eq!(
            ps2.get::<NpcPluginState>("npc").unwrap().ticks_processed,
            12
        );
    }

    #[test]
    fn world_run_executes_npc_after_navigation_deterministically() {
        let mut p = base_project();
        p.game
            .plugin_configs
            .insert("navigation".into(), json!({"maxZ": 2.0}));
        p.game
            .plugin_configs
            .insert("npc".into(), json!({"probeEvery": 2}));
        add_actor(&mut p, "guard", [0.0, 0.9, 1.0], false);
        add_actor(&mut p, "raider", [0.0, 0.9, 5.0], false);

        let mut reg = PluginRegistry::new();
        reg.register(NpcPlugin).unwrap();
        reg.register(MockNavPlugin).unwrap();
        let reg = Arc::new(reg);

        let code = world::cook_rules("return { step() { return {} } }").unwrap();
        let mut run_a = Run::new_with_plugins(&p, &code, 17, 0, reg.clone()).unwrap();
        let mut run_b = Run::new_with_plugins(&p, &code, 17, 0, reg).unwrap();

        for _ in 0..4 {
            run_a.step().unwrap();
            run_b.step().unwrap();
        }
        assert_eq!(run_a.state.digest(), run_b.state.digest());

        let npc_state = run_a
            .state
            .play
            .as_ref()
            .unwrap()
            .native_states
            .get::<NpcPluginState>("npc")
            .unwrap();
        assert!(npc_state.nav_available);
        assert_eq!(npc_state.ticks_processed, 4);
        // probeEvery=2 samples ticks 2 and 4 (2 ticks * 2 actors = 4 probes).
        assert_eq!(npc_state.last_walkable_count, 1);
        assert_eq!(npc_state.last_blocked_count, 1);
        assert!(npc_state.hint("guard").unwrap().walkable);
        assert!(!npc_state.hint("raider").unwrap().walkable);
    }

    #[test]
    fn snapshot_roundtrips_more_than_16384_agents_and_long_ids() {
        let mut state = NpcPluginState {
            enabled: true,
            seed: 7,
            tick: 10,
            probe_every: 1,
            nav_available: true,
            ticks_processed: 10,
            total_probes: 16_500,
            walkable_probes: 16_500,
            blocked_probes: 0,
            last_walkable_count: 16_500,
            last_blocked_count: 0,
            agent_ids: Vec::with_capacity(16_501),
            agent_hints: BTreeMap::new(),
        };
        for i in 0..16_500 {
            state.agent_ids.push(format!("npc_{i:05}"));
        }
        let long_id = format!("actor_{}", "z".repeat(400));
        state.agent_ids.push(long_id.clone());
        state.agent_hints.insert(
            long_id,
            NavProbeHint {
                last_probe_tick: 10,
                walkable: true,
                probe_position: [1.0, 0.0, 2.0],
                last_walkable_position: Some([1.0, 0.0, 2.0]),
                consecutive_blocked: 0,
            },
        );
        let bytes = state.snapshot();
        let mut restored = NpcPluginState::default();
        restored.restore(&bytes).unwrap();
        assert_eq!(restored, state);
    }
}
