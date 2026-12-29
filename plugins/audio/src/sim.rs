//! Unified deterministic audio simulation runtime (`AudioState` + `SimPlugin` +
//! Psychoscript query/command API + canonical `PEAU` binary snapshot/restore).

use crate::AudioPlugin;
use crate::acoustics::{
    CompiledRoom, DopplerState, EmitterRuntime, EmitterStepRequest, EnvironmentAudio, GateItem,
    ListenerState, ProbeContext, ProbeFacts, Routes, ZoneEvaluation, apply_doppler_commands,
    compile_rooms, compile_routes, detect_room_at, evaluate_environment, evaluate_zones,
    probe_emitter, step_emitter,
};
use crate::schema::{
    AcousticZoneConfig, AcousticsConfig, AudioPluginConfig, BarrierComponent, BarrierMaterial,
    DopplerConfig, EmitterComponent, ListenerComponent, MAX_BARRIERS, MAX_EMITTERS, MAX_LISTENERS,
    MAX_PORTALS, MAX_QUEUE_PER_EMITTER, MAX_SOUNDSCAPES, MAX_ZONES, PortalComponent, PortalConfig,
    RoomConfig, ZoneComponent, entity_has_audio_component, read_entity_component_raw, valid_bus,
    valid_point3,
};
use crate::score::{
    AudioCommand, CommandBus, CompletedTransition, PendingTransition, ScoreRuntime,
    ScoreStepRequest, TICK_SAMPLES, boundary as score_boundary, sample_at as score_sample_at,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{Issue, Project, Result, valid_id};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEAU";
const SNAPSHOT_VERSION: u32 = 1;

/// Tracked active cue/instance with unique monotonic start identity (ER-78 parity:
/// restarting a sustained sound while its previous release still rings assigns a
/// fresh `start_id` without losing track of the active instance).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveCueState {
    pub cue: String,
    pub bus: String,
    pub start_id: u64,
    pub started_sample: u64,
    pub at: Option<[f32; 3]>,
    pub gain: f32,
    pub pitch: f32,
    pub playing: bool,
    pub restarts: u32,
}

/// Complete deterministic simulation state for `pe-audio`.
#[derive(Clone, Debug)]
pub struct AudioState {
    // --- Authoritative state (serialized in canonical `PEAU` binary snapshot) ---
    pub tick: u32,
    pub world_seed: u32,
    pub next_start_id: u64,
    pub config: AudioPluginConfig,
    pub listener: ListenerState,
    pub listener_auto_room: bool,
    pub score: Option<ScoreRuntime>,
    pub rooms: BTreeMap<String, RoomConfig>,
    pub portals: BTreeMap<String, PortalConfig>,
    pub portal_open: BTreeMap<String, bool>,
    pub barriers: BTreeMap<String, BarrierMaterial>,
    pub emitters: BTreeMap<String, EmitterRuntime>,
    pub zones: Vec<AcousticZoneConfig>,
    pub zone_entities: BTreeMap<String, String>,
    pub portal_entities: BTreeMap<String, String>,
    pub parameters: BTreeMap<String, f32>,
    pub active_cues: BTreeMap<String, ActiveCueState>,
    pub last_zone_eval: ZoneEvaluation,
    pub environment: EnvironmentAudio,
    pub last_commands: Vec<AudioCommand>,
    pub tick_queries: u32,
    pub total_queries: u64,
    pub total_commands: u64,
    pub stepped_this_tick: bool,

    // --- Derived deterministic caches (rebuilt on init/restore/carry/configure) ---
    pub routes: Routes,
    pub compiled_rooms: BTreeMap<String, CompiledRoom>,
    pub ir_presets: Vec<String>,
    pub has_algo: bool,
}

impl AudioState {
    pub fn from_project(project: &Project, config: AudioPluginConfig, seed: u32) -> Result<Self> {
        config.validate()?;

        let mut rooms = config
            .acoustics
            .as_ref()
            .map(|a| a.rooms.clone())
            .unwrap_or_default();
        let mut portals = config
            .acoustics
            .as_ref()
            .map(|a| a.portals.clone())
            .unwrap_or_default();
        let mut barriers = config
            .acoustics
            .as_ref()
            .map(|a| a.barriers.clone())
            .unwrap_or_default();
        let mut zones = config.zones.clone();
        let mut zone_entities = BTreeMap::new();
        let mut portal_entities = BTreeMap::new();
        let mut emitters = BTreeMap::new();

        // Populate configured emitters from game.pluginConfigs["audio"].acoustics.emitters.
        if let Some(ac) = &config.acoustics {
            for (id, e) in &ac.emitters {
                let voice = e.voice.clone().unwrap_or_else(|| id.clone());
                let pulse = if e.pulse {
                    let tail_frames = (e.tail_ms.unwrap_or(1200.0) * 48.0).round().max(0.0) as u64;
                    Some(e.pulse_frames.unwrap_or(0).saturating_add(tail_frames))
                } else {
                    None
                };
                emitters.insert(
                    id.clone(),
                    EmitterRuntime {
                        id: id.clone(),
                        voice,
                        entity: None,
                        body: e.body.clone(),
                        room: e.room.clone(),
                        at: e.at,
                        bus: e.bus.clone(),
                        initial_enabled: e.enabled,
                        enabled: false,
                        playing: false,
                        pulse,
                        radius: e.radius,
                        range: e.range,
                        reference: e.reference,
                        gain: e.gain,
                        doppler_cfg: e.doppler,
                        next_probe: 0,
                        end_sample: None,
                        queue: Vec::new(),
                        last: None,
                        total: 0,
                        active_start_id: None,
                        controls: BTreeMap::new(),
                        facts: None,
                        doppler: None,
                    },
                );
            }
        }

        let mut listener = ListenerState::default();
        let mut listener_set = false;
        let mut listener_count = 0usize;

        // Scan entities for native PluginData["audio.*"] (with legacy Extensions["audio"] fallback).
        for entity in &project.scene.entities {
            let pos = project.position_on_ground(entity);
            if let Some(raw) = read_entity_component_raw(entity, "Zone") {
                if zones.len() >= MAX_ZONES {
                    return Err(format!("audio supports at most {MAX_ZONES} Zone volumes"));
                }
                let comp: ZoneComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} audio.Zone: {e}", entity.id))?;
                comp.validate()?;
                let room_id = comp.room_id.clone().unwrap_or_else(|| entity.id.clone());
                zones.push(AcousticZoneConfig {
                    id: room_id.clone(),
                    center: pos,
                    half_extents: comp.half_extents,
                    fade: comp.fade,
                    send: comp.send,
                    room: Some(comp.size),
                    damping: Some(comp.damping),
                    ir: comp.ir.clone(),
                    lowpass_hz: None,
                    soundscape: comp.soundscape.clone(),
                    priority: comp.priority,
                });
                zone_entities.insert(room_id.clone(), entity.id.clone());
                rooms.entry(room_id).or_insert_with(|| RoomConfig {
                    size: if comp.ir.is_some() { None } else { Some(comp.size) },
                    send: comp.send,
                    ir: comp.ir.clone(),
                    center: Some(pos),
                    half_extents: Some(comp.half_extents),
                    fade: comp.fade,
                });
            }
            if let Some(raw) = read_entity_component_raw(entity, "Barrier") {
                if barriers.len() >= MAX_BARRIERS {
                    return Err(format!("audio supports at most {MAX_BARRIERS} Barrier entries"));
                }
                let comp: BarrierComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} audio.Barrier: {e}", entity.id))?;
                comp.validate()?;
                barriers.insert(
                    entity.id.clone(),
                    BarrierMaterial {
                        loss_db: comp.loss_db,
                        cutoff_hz: comp.cutoff_hz,
                    },
                );
            }
            if let Some(raw) = read_entity_component_raw(entity, "Portal") {
                if portals.len() >= MAX_PORTALS {
                    return Err(format!("audio supports at most {MAX_PORTALS} Portal entries"));
                }
                let comp: PortalComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} audio.Portal: {e}", entity.id))?;
                comp.validate()?;
                portals.insert(
                    entity.id.clone(),
                    PortalConfig {
                        from: comp.from,
                        to: comp.to,
                        at: pos,
                        open: comp.open,
                        loss_db: comp.loss_db,
                        cutoff_hz: comp.cutoff_hz,
                    },
                );
                portal_entities.insert(entity.id.clone(), entity.id.clone());
            }
            if let Some(raw) = read_entity_component_raw(entity, "Listener") {
                listener_count += 1;
                if listener_count > MAX_LISTENERS {
                    return Err(format!(
                        "audio supports at most {MAX_LISTENERS} Listener entities"
                    ));
                }
                let comp: ListenerComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} audio.Listener: {e}", entity.id))?;
                comp.validate()?;
                if comp.active && !listener_set {
                    let ear = [
                        pos[0] + comp.offset[0],
                        pos[1] + comp.offset[1],
                        pos[2] + comp.offset[2],
                    ];
                    listener = ListenerState {
                        entity: Some(entity.id.clone()),
                        room: comp.room.unwrap_or_default(),
                        at: ear,
                        right: [1.0, 0.0, 0.0],
                        offset: comp.offset,
                        body: comp.ignore_self.then(|| entity.id.clone()),
                        cut: false,
                    };
                    listener_set = true;
                }
            }
        }

        // Second pass for entity emitters so rooms from Zone components exist.
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Emitter") {
                if emitters.len() >= MAX_EMITTERS {
                    return Err(format!("audio supports at most {MAX_EMITTERS} Emitter entries"));
                }
                let comp: EmitterComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} audio.Emitter: {e}", entity.id))?;
                comp.validate()?;
                let pos = project.position_on_ground(entity);
                let room = comp
                    .room
                    .clone()
                    .or_else(|| detect_room_at(&rooms, &zones, pos))
                    .or_else(|| rooms.keys().next().cloned())
                    .unwrap_or_default();
                let pulse = if comp.pulse {
                    let tail = (comp.tail_ms * 48.0).round().max(0.0) as u64;
                    Some(u64::from(comp.pulse_frames).saturating_add(tail))
                } else {
                    None
                };
                let doppler_cfg = comp.doppler.then_some(DopplerConfig {
                    max_ratio: f64::from(comp.doppler_max_ratio),
                    smooth_ms: comp.doppler_smooth_ms,
                });
                emitters.insert(
                    entity.id.clone(),
                    EmitterRuntime {
                        id: entity.id.clone(),
                        voice: comp.cue.clone(),
                        entity: Some(entity.id.clone()),
                        body: comp.ignore_self.then(|| entity.id.clone()),
                        room,
                        at: pos,
                        bus: comp.bus.clone(),
                        initial_enabled: comp.enabled,
                        enabled: false,
                        playing: false,
                        pulse,
                        radius: comp.radius,
                        range: comp.range,
                        reference: comp.reference,
                        gain: comp.gain,
                        doppler_cfg,
                        next_probe: 0,
                        end_sample: None,
                        queue: Vec::new(),
                        last: None,
                        total: 0,
                        active_start_id: None,
                        controls: BTreeMap::new(),
                        facts: None,
                        doppler: None,
                    },
                );
            }
        }

        let listener_auto_room = listener.room.is_empty();
        if listener.room.is_empty() {
            listener.room = detect_room_at(&rooms, &zones, listener.at)
                .or_else(|| rooms.keys().next().cloned())
                .unwrap_or_default();
        }

        let portal_open = portals
            .iter()
            .map(|(k, p)| (k.clone(), p.open))
            .collect();

        // Seed parameter map from declared defaults.
        let mut parameters = BTreeMap::new();
        for (name, spec) in &config.parameters {
            if let Some(def) = spec.get("default").and_then(Value::as_f64) {
                parameters.insert(name.clone(), def as f32);
            }
        }

        let score = config.music.as_ref().map(ScoreRuntime::from_config);
        let last_zone_eval = evaluate_zones(&zones, listener.at);

        let mut state = Self {
            tick: 0,
            world_seed: seed,
            next_start_id: 1,
            config,
            listener,
            listener_auto_room,
            score,
            rooms,
            portals,
            portal_open,
            barriers,
            emitters,
            zones,
            zone_entities,
            portal_entities,
            parameters,
            active_cues: BTreeMap::new(),
            last_zone_eval,
            environment: EnvironmentAudio {
                underwater_cutoff_hz: 20_000.0,
                underwater_gain: 1.0,
                ..Default::default()
            },
            last_commands: Vec::new(),
            tick_queries: 0,
            total_queries: 0,
            total_commands: 0,
            stepped_this_tick: false,
            routes: BTreeMap::new(),
            compiled_rooms: BTreeMap::new(),
            ir_presets: Vec::new(),
            has_algo: true,
        };
        state.rebuild_derived()?;
        Ok(state)
    }

    pub fn rebuild_derived(&mut self) -> Result<()> {
        let (compiled_rooms, ir_presets, has_algo) = compile_rooms(&self.rooms);
        let routes = compile_routes(&self.rooms, &self.portals)?;
        self.compiled_rooms = compiled_rooms;
        self.ir_presets = ir_presets;
        self.has_algo = has_algo;
        self.routes = routes;
        Ok(())
    }

    pub fn effective_acoustics(&self) -> AcousticsConfig {
        self.config.acoustics.clone().unwrap_or_default()
    }

    /// Move every place in the world. An attached one is read again in the next tick.
    fn shift(&mut self, delta: [f32; 3]) {
        shift_place(&mut self.listener.at, delta);
        for center in self.rooms.values_mut().filter_map(|r| r.center.as_mut()) {
            shift_place(center, delta);
        }
        for portal in self.portals.values_mut() {
            shift_place(&mut portal.at, delta);
        }
        for zone in &mut self.zones {
            shift_place(&mut zone.center, delta);
        }
        for emitter in self.emitters.values_mut() {
            shift_place(&mut emitter.at, delta);
            if let Some(doppler) = &mut emitter.doppler {
                shift_place(&mut doppler.at, delta);
                shift_place(&mut doppler.ear, delta);
            }
        }
        for at in self.active_cues.values_mut().filter_map(|c| c.at.as_mut()) {
            shift_place(at, delta);
        }
        for command in &mut self.last_commands {
            if let AudioCommand::Sound { at: Some(at), .. } = command {
                shift_place(at, delta);
            }
        }
    }

    fn refresh_entity_poses(&mut self, ctx: &TickCtx<'_>) {
        // 1. Entity-attached listener
        if let Some(ent_id) = self.listener.entity.clone() {
            if let Some(pose) = ctx.physics.pose(&ent_id) {
                let q = Quat::from_array(pose.rotation);
                let off = q * Vec3::from(self.listener.offset);
                self.listener.at = (Vec3::from(pose.translation) + off).to_array();
                let r = (q * Vec3::X).normalize_or_zero();
                if r.length_squared() > 0.5 {
                    self.listener.right = r.to_array();
                }
            } else if let Some(pres) = ctx.poses.get(&ent_id) {
                let q = Quat::from_array(pres.rotation);
                let off = q * Vec3::from(self.listener.offset);
                self.listener.at = (Vec3::from(pres.translation) + off).to_array();
                let r = (q * Vec3::X).normalize_or_zero();
                if r.length_squared() > 0.5 {
                    self.listener.right = r.to_array();
                }
            }
        }
        // 2. Entity-attached zones
        for z in &mut self.zones {
            if let Some(ent_id) = self.zone_entities.get(&z.id) {
                if let Some(pose) = ctx.physics.pose(ent_id) {
                    z.center = pose.translation;
                } else if let Some(pres) = ctx.poses.get(ent_id) {
                    z.center = pres.translation;
                }
                if let Some(room) = self.rooms.get_mut(&z.id) {
                    room.center = Some(z.center);
                }
            }
        }
        // 3. Entity-attached portals
        for (pid, ent_id) in &self.portal_entities {
            if let Some(portal) = self.portals.get_mut(pid) {
                if let Some(pose) = ctx.physics.pose(ent_id) {
                    portal.at = pose.translation;
                } else if let Some(pres) = ctx.poses.get(ent_id) {
                    portal.at = pres.translation;
                }
            }
        }
        // 4. Entity-attached emitters
        for em in self.emitters.values_mut() {
            if let Some(ent_id) = &em.entity {
                if let Some(pose) = ctx.physics.pose(ent_id) {
                    em.at = pose.translation;
                } else if let Some(pres) = ctx.poses.get(ent_id) {
                    em.at = pres.translation;
                }
            }
        }
    }

    fn update_zones_and_env(&mut self, ctx: &TickCtx<'_>, bus: &mut CommandBus) {
        self.last_zone_eval = evaluate_zones(&self.zones, self.listener.at);
        if self.listener_auto_room
            && let Some(detected) = detect_room_at(&self.rooms, &self.zones, self.listener.at)
        {
            self.listener.room = detected;
        }
        let seconds = ctx.tick as f32 / world::HZ as f32;
        let prev_gains = self.environment.soundscape_gains.clone();
        self.environment = evaluate_environment(
            &self.config.environment,
            &self.config.soundscapes,
            self.last_zone_eval.active_zone.as_deref(),
            self.listener.at,
            seconds,
            ctx.stage,
            ctx.atmosphere(),
            ctx.water(),
        );
        // Emit soundscape gain updates when changed.
        for (id, &gain) in &self.environment.soundscape_gains {
            let prev = prev_gains.get(id).copied();
            if prev.is_none_or(|p| (p - gain).abs() > 1e-6) {
                let param_id = format!("soundscape_{id}_gain");
                bus.emit_param(param_id.clone(), gain, 0);
                self.parameters.insert(param_id, gain);
            }
        }
    }

    /// Execute one deterministic controller tick (shared by automatic `post_physics`
    /// and explicit `f.plugin("audio").step(...)` Psychoscript calls).
    fn execute_step(
        &mut self,
        ctx: &TickCtx<'_>,
        score_req: &ScoreStepRequest,
        emitter_reqs: &BTreeMap<String, EmitterStepRequest>,
        room_or_portal_changed: bool,
        bus: &mut CommandBus,
    ) -> Result<()> {
        let now = u64::from(ctx.tick) * TICK_SAMPLES;

        // 1. Adaptive score step
        if let Some(music_cfg) = self.config.music.as_ref() {
            let score = self
                .score
                .get_or_insert_with(|| ScoreRuntime::from_config(music_cfg));
            score.step(music_cfg, score_req, now, bus)?;
        }

        // 2. Geometric room/portal/ray-fan/Doppler emitters
        if !self.emitters.is_empty() {
            let default_ac;
            let ac = match self.config.acoustics.as_ref() {
                Some(ac) => ac,
                None => {
                    default_ac = AcousticsConfig::default();
                    &default_ac
                }
            };
            let probe_ctx = ProbeContext {
                acoustics: ac,
                barriers: &self.barriers,
                portals: &self.portals,
                portal_open: &self.portal_open,
                routes: &self.routes,
                rooms: &self.compiled_rooms,
                ir_count: self.ir_presets.len(),
                physics: ctx.physics,
                terrain: &ctx.stage.terrain,
            };
            let listener = &self.listener;
            let has_algo = self.has_algo;
            let default_req = EmitterStepRequest::default();
            for (id, em) in &mut self.emitters {
                let req = emitter_reqs.get(id).unwrap_or(&default_req);
                let q = step_emitter(
                    &probe_ctx,
                    ctx.tick,
                    now,
                    em,
                    req,
                    listener,
                    room_or_portal_changed,
                    has_algo,
                    bus,
                )?;
                self.tick_queries = self.tick_queries.saturating_add(q);
                self.total_queries = self.total_queries.saturating_add(u64::from(q));
            }
            apply_doppler_commands(&mut self.emitters, bus);
        }

        Ok(())
    }

    fn commit_bus(&mut self, bus: CommandBus) {
        self.next_start_id = bus.next_start_id();
        self.total_commands = self.total_commands.saturating_add(u64::from(bus.count()));
        self.last_commands.extend(bus.commands);
    }

    fn status_json(&self) -> Value {
        json!({
            "tick": self.tick,
            "sampleClock": u64::from(self.tick) * TICK_SAMPLES,
            "revision": self.config.revision,
            "mix": self.config.mix,
            "listener": self.listener,
            "score": self.score,
            "room": self.listener.room,
            "rooms": self.rooms.len(),
            "portals": self.portal_open,
            "emitters": self.emitters.len(),
            "zones": self.last_zone_eval,
            "environment": self.environment,
            "activeCues": self.active_cues.len(),
            "queries": self.tick_queries,
            "totalQueries": self.total_queries,
            "commands": self.last_commands.len(),
            "totalCommands": self.total_commands,
        })
    }
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (`PEAU` v1)
// ============================================================================

struct Writer(Vec<u8>);

impl Writer {
    fn new() -> Self {
        Self(Vec::with_capacity(2048))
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
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f32(&mut self, v: f32) {
        let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
        self.u32(bits);
    }
    fn f64(&mut self, v: f64) {
        let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
        self.u64(bits);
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
    fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(x) => {
                self.bool(true);
                self.u64(x);
            }
            None => self.bool(false),
        }
    }
    fn opt_f32(&mut self, v: Option<f32>) {
        match v {
            Some(x) => {
                self.bool(true);
                self.f32(x);
            }
            None => self.bool(false),
        }
    }
    fn opt_f64(&mut self, v: Option<f64>) {
        match v {
            Some(x) => {
                self.bool(true);
                self.f64(x);
            }
            None => self.bool(false),
        }
    }
    fn json_blob<T: Serialize>(&mut self, value: &T) {
        let mut v = serde_json::to_value(value).unwrap_or(Value::Null);
        normalize_json_floats(&mut v);
        let bytes = serde_json::to_vec(&v).unwrap_or_default();
        self.u32(bytes.len() as u32);
        self.bytes(&bytes);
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
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "audio snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated audio snapshot".into());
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
            other => Err(format!("invalid bool byte {other} in audio snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn u64(&mut self) -> Result<u64> {
        let b: [u8; 8] = self.take(8)?.try_into().unwrap();
        Ok(u64::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite f32 in audio snapshot".into());
        }
        Ok(if v == 0.0 { 0.0 } else { v })
    }
    fn f64(&mut self) -> Result<f64> {
        let v = f64::from_bits(self.u64()?);
        if !v.is_finite() {
            return Err("non-finite f64 in audio snapshot".into());
        }
        Ok(if v == 0.0 { 0.0 } else { v })
    }
    fn f32_array<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in audio snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in audio snapshot: {e}"))
    }
    fn opt_str(&mut self, max_len: usize) -> Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.string(max_len)?))
        } else {
            Ok(None)
        }
    }
    fn opt_u64(&mut self) -> Result<Option<u64>> {
        if self.bool()? {
            Ok(Some(self.u64()?))
        } else {
            Ok(None)
        }
    }
    fn opt_f32(&mut self) -> Result<Option<f32>> {
        if self.bool()? {
            Ok(Some(self.f32()?))
        } else {
            Ok(None)
        }
    }
    fn opt_f64(&mut self) -> Result<Option<f64>> {
        if self.bool()? {
            Ok(Some(self.f64()?))
        } else {
            Ok(None)
        }
    }
    fn json_blob<T: serde::de::DeserializeOwned>(&mut self, max_len: usize) -> Result<T> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("json blob exceeds limit in audio snapshot".into());
        }
        let bytes = self.take(len)?;
        world::parse_json_slice(bytes).map_err(|e| format!("invalid json in audio snapshot: {e}"))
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

fn write_gate(w: &mut Writer, g: &GateItem) {
    w.bool(g.on);
    w.u64(g.sent);
    w.u64(g.sample);
    w.u64(g.adjustment);
    w.bool(g.natural);
}

fn read_gate(r: &mut Reader<'_>) -> Result<GateItem> {
    Ok(GateItem {
        on: r.bool()?,
        sent: r.u64()?,
        sample: r.u64()?,
        adjustment: r.u64()?,
        natural: r.bool()?,
    })
}

impl PluginState for AudioState {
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
        w.u32(self.world_seed);
        w.u64(self.next_start_id);
        w.u32(self.tick_queries);
        w.u64(self.total_queries);
        w.u64(self.total_commands);
        w.bool(self.stepped_this_tick);

        // Authoritative config and static/semi-static topology blobs
        w.json_blob(&self.config);
        w.json_blob(&self.rooms);
        w.json_blob(&self.portals);
        w.json_blob(&self.barriers);
        w.json_blob(&self.zones);
        w.json_blob(&self.zone_entities);
        w.json_blob(&self.portal_entities);

        // Listener
        w.bool(self.listener_auto_room);
        w.opt_str(&self.listener.entity);
        w.str(&self.listener.room);
        w.f32s(&self.listener.at);
        w.f32s(&self.listener.right);
        w.f32s(&self.listener.offset);
        w.opt_str(&self.listener.body);
        w.bool(self.listener.cut);

        // Score runtime
        match &self.score {
            None => w.bool(false),
            Some(s) => {
                w.bool(true);
                w.str(&s.current);
                w.bool(s.wanted);
                w.bool(s.playing);
                w.u64(s.anchor);
                match &s.pending {
                    None => w.bool(false),
                    Some(p) => {
                        w.bool(true);
                        w.str(&p.section);
                        w.u64(p.beat);
                        w.u64(p.sample);
                    }
                }
                match &s.last {
                    None => w.bool(false),
                    Some(l) => {
                        w.bool(true);
                        w.str(&l.from);
                        w.str(&l.to);
                        w.u64(l.beat);
                        w.u64(l.sample);
                        w.u64(l.end);
                    }
                }
                w.u32(s.changes);
                w.u32(s.starts);
                w.u32(s.active_voices);
                w.u64(s.beat);
                w.u64(s.bar);
                w.u32(s.beat_in_bar);
            }
        }

        // Portal open states (BTreeMap order)
        w.u32(self.portal_open.len() as u32);
        for (id, &open) in &self.portal_open {
            w.str(id);
            w.bool(open);
        }

        // Emitters (BTreeMap order)
        w.u32(self.emitters.len() as u32);
        for (id, em) in &self.emitters {
            w.str(id);
            w.str(&em.voice);
            w.opt_str(&em.entity);
            w.opt_str(&em.body);
            w.str(&em.room);
            w.f32s(&em.at);
            w.str(&em.bus);
            w.bool(em.initial_enabled);
            w.bool(em.enabled);
            w.bool(em.playing);
            w.opt_u64(em.pulse);
            w.f32(em.radius);
            w.f32(em.range);
            w.f32(em.reference);
            w.f32(em.gain);
            match &em.doppler_cfg {
                None => w.bool(false),
                Some(dc) => {
                    w.bool(true);
                    w.f64(dc.max_ratio);
                    w.f32(dc.smooth_ms);
                }
            }
            w.u32(em.next_probe);
            w.opt_u64(em.end_sample);
            w.u32(em.queue.len() as u32);
            for g in &em.queue {
                write_gate(&mut w, g);
            }
            match &em.last {
                None => w.bool(false),
                Some(g) => {
                    w.bool(true);
                    write_gate(&mut w, g);
                }
            }
            w.u32(em.total);
            w.opt_u64(em.active_start_id);
            w.u32(em.controls.len() as u32);
            for (k, &v) in &em.controls {
                w.str(k);
                w.f32(v);
            }
            match &em.facts {
                None => w.bool(false),
                Some(f) => {
                    w.bool(true);
                    w.u32(f.hits.len() as u32);
                    for h in &f.hits {
                        w.str(h);
                    }
                    w.u32(f.queries);
                    w.bool(f.hit_limit);
                    w.f32(f.direct_metres);
                    w.f32(f.metres);
                    w.f32(f.obstruction);
                    w.u32(f.path.len() as u32);
                    for p in &f.path {
                        w.str(p);
                    }
                    w.u64(f.delay_samples);
                    w.u32(f.controls.len() as u32);
                    for (k, &v) in &f.controls {
                        w.str(k);
                        w.f32(v);
                    }
                }
            }
            match &em.doppler {
                None => w.bool(false),
                Some(d) => {
                    w.bool(true);
                    w.u32(d.tick);
                    w.f32s(&d.at);
                    w.f32s(&d.ear);
                    w.f64(d.ratio);
                    w.bool(d.limited);
                    w.bool(d.deferred);
                    w.str(&d.reason);
                    w.opt_f64(d.source_away_mps);
                    w.opt_f64(d.listener_toward_mps);
                    w.opt_f64(d.unclamped);
                }
            }
        }

        // Parameters
        w.u32(self.parameters.len() as u32);
        for (k, &v) in &self.parameters {
            w.str(k);
            w.f32(v);
        }

        // Active cues
        w.u32(self.active_cues.len() as u32);
        for (id, c) in &self.active_cues {
            w.str(id);
            w.str(&c.cue);
            w.str(&c.bus);
            w.u64(c.start_id);
            w.u64(c.started_sample);
            match c.at {
                None => w.bool(false),
                Some(p) => {
                    w.bool(true);
                    w.f32s(&p);
                }
            }
            w.f32(c.gain);
            w.f32(c.pitch);
            w.bool(c.playing);
            w.u32(c.restarts);
        }

        // Last zone eval
        w.opt_str(&self.last_zone_eval.active_zone);
        w.opt_str(&self.last_zone_eval.active_soundscape);
        w.f32(self.last_zone_eval.peak_send);
        w.opt_f32(self.last_zone_eval.lowpass_hz);
        w.u32(self.last_zone_eval.sends.len() as u32);
        for (k, &v) in &self.last_zone_eval.sends {
            w.str(k);
            w.f32(v);
        }

        // Environment
        let e = &self.environment;
        w.f32(e.wind_speed);
        w.f32(e.wind_norm);
        w.f32(e.rain);
        w.f32(e.snow);
        w.f32(e.wetness);
        w.f32(e.fog);
        w.bool(e.submerged);
        w.f32(e.submersion_depth);
        w.f32(e.water_proximity);
        w.f32(e.water_speed);
        w.f32(e.water_foam);
        w.f32(e.waterfall_proximity);
        w.f32(e.underwater_cutoff_hz);
        w.f32(e.underwater_gain);
        w.u32(e.soundscape_gains.len() as u32);
        for (k, &v) in &e.soundscape_gains {
            w.str(k);
            w.f32(v);
        }

        // Last commands
        w.json_blob(&self.last_commands);

        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-audio snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported pe-audio snapshot version {version}"));
        }
        let tick = r.u32()?;
        let world_seed = r.u32()?;
        let next_start_id = r.u64()?;
        let tick_queries = r.u32()?;
        let total_queries = r.u64()?;
        let total_commands = r.u64()?;
        let stepped_this_tick = r.bool()?;

        let config: AudioPluginConfig = r.json_blob(16 * 1024 * 1024)?;
        config.validate()?;
        let rooms: BTreeMap<String, RoomConfig> = r.json_blob(16 * 1024 * 1024)?;
        let portals: BTreeMap<String, PortalConfig> = r.json_blob(16 * 1024 * 1024)?;
        let barriers: BTreeMap<String, BarrierMaterial> = r.json_blob(16 * 1024 * 1024)?;
        let zones: Vec<AcousticZoneConfig> = r.json_blob(16 * 1024 * 1024)?;
        let zone_entities: BTreeMap<String, String> = r.json_blob(4 * 1024 * 1024)?;
        let portal_entities: BTreeMap<String, String> = r.json_blob(4 * 1024 * 1024)?;

        let listener_auto_room = r.bool()?;
        let listener = ListenerState {
            entity: r.opt_str(128)?,
            room: r.string(128)?,
            at: r.f32_array::<3>()?,
            right: r.f32_array::<3>()?,
            offset: r.f32_array::<3>()?,
            body: r.opt_str(128)?,
            cut: r.bool()?,
        };

        let score = if r.bool()? {
            let current = r.string(128)?;
            let wanted = r.bool()?;
            let playing = r.bool()?;
            let anchor = r.u64()?;
            let pending = if r.bool()? {
                Some(PendingTransition {
                    section: r.string(128)?,
                    beat: r.u64()?,
                    sample: r.u64()?,
                })
            } else {
                None
            };
            let last = if r.bool()? {
                Some(CompletedTransition {
                    from: r.string(128)?,
                    to: r.string(128)?,
                    beat: r.u64()?,
                    sample: r.u64()?,
                    end: r.u64()?,
                })
            } else {
                None
            };
            Some(ScoreRuntime {
                current,
                wanted,
                playing,
                anchor,
                pending,
                last,
                changes: r.u32()?,
                starts: r.u32()?,
                active_voices: r.u32()?,
                beat: r.u64()?,
                bar: r.u64()?,
                beat_in_bar: r.u32()?,
            })
        } else {
            None
        };

        let portal_count = r.u32()? as usize;
        if portal_count > MAX_PORTALS {
            return Err("portal_open count exceeds limit in audio snapshot".into());
        }
        let mut portal_open = BTreeMap::new();
        for _ in 0..portal_count {
            let k = r.string(128)?;
            let v = r.bool()?;
            portal_open.insert(k, v);
        }

        let emitter_count = r.u32()? as usize;
        if emitter_count > MAX_EMITTERS {
            return Err("emitter count exceeds limit in audio snapshot".into());
        }
        let mut emitters = BTreeMap::new();
        for _ in 0..emitter_count {
            let id = r.string(128)?;
            let voice = r.string(128)?;
            let entity = r.opt_str(128)?;
            let body = r.opt_str(128)?;
            let room = r.string(128)?;
            let at = r.f32_array::<3>()?;
            let bus = r.string(32)?;
            let initial_enabled = r.bool()?;
            let enabled = r.bool()?;
            let playing = r.bool()?;
            let pulse = r.opt_u64()?;
            let radius = r.f32()?;
            let range = r.f32()?;
            let reference = r.f32()?;
            let gain = r.f32()?;
            let doppler_cfg = if r.bool()? {
                Some(DopplerConfig {
                    max_ratio: r.f64()?,
                    smooth_ms: r.f32()?,
                })
            } else {
                None
            };
            let next_probe = r.u32()?;
            let end_sample = r.opt_u64()?;
            let q_len = r.u32()? as usize;
            if q_len > MAX_QUEUE_PER_EMITTER {
                return Err("emitter queue exceeds limit in audio snapshot".into());
            }
            let mut queue = Vec::with_capacity(q_len.min(512));
            for _ in 0..q_len {
                queue.push(read_gate(&mut r)?);
            }
            let last = if r.bool()? {
                Some(read_gate(&mut r)?)
            } else {
                None
            };
            let total = r.u32()?;
            let active_start_id = r.opt_u64()?;
            let ctrl_len = r.u32()? as usize;
            if ctrl_len > 1024 {
                return Err("emitter controls exceed limit in audio snapshot".into());
            }
            let mut controls = BTreeMap::new();
            for _ in 0..ctrl_len {
                controls.insert(r.string(64)?, r.f32()?);
            }
            let facts = if r.bool()? {
                let h_len = r.u32()? as usize;
                if h_len > 1024 {
                    return Err("probe hits exceed limit in audio snapshot".into());
                }
                let mut hits = Vec::with_capacity(h_len.min(1024));
                for _ in 0..h_len {
                    hits.push(r.string(128)?);
                }
                let queries = r.u32()?;
                let hit_limit = r.bool()?;
                let direct_metres = r.f32()?;
                let metres = r.f32()?;
                let obstruction = r.f32()?;
                let p_len = r.u32()? as usize;
                if p_len > 64 {
                    return Err("probe path exceeds limit in audio snapshot".into());
                }
                let mut path = Vec::with_capacity(p_len);
                for _ in 0..p_len {
                    path.push(r.string(128)?);
                }
                let delay_samples = r.u64()?;
                let fc_len = r.u32()? as usize;
                if fc_len > 1024 {
                    return Err("probe controls exceed limit in audio snapshot".into());
                }
                let mut f_controls = BTreeMap::new();
                for _ in 0..fc_len {
                    f_controls.insert(r.string(64)?, r.f32()?);
                }
                Some(ProbeFacts {
                    hits,
                    queries,
                    hit_limit,
                    direct_metres,
                    metres,
                    obstruction,
                    path,
                    delay_samples,
                    controls: f_controls,
                })
            } else {
                None
            };
            let doppler = if r.bool()? {
                Some(DopplerState {
                    tick: r.u32()?,
                    at: r.f32_array::<3>()?,
                    ear: r.f32_array::<3>()?,
                    ratio: r.f64()?,
                    limited: r.bool()?,
                    deferred: r.bool()?,
                    reason: r.string(32)?,
                    source_away_mps: r.opt_f64()?,
                    listener_toward_mps: r.opt_f64()?,
                    unclamped: r.opt_f64()?,
                })
            } else {
                None
            };
            emitters.insert(
                id.clone(),
                EmitterRuntime {
                    id,
                    voice,
                    entity,
                    body,
                    room,
                    at,
                    bus,
                    initial_enabled,
                    enabled,
                    playing,
                    pulse,
                    radius,
                    range,
                    reference,
                    gain,
                    doppler_cfg,
                    next_probe,
                    end_sample,
                    queue,
                    last,
                    total,
                    active_start_id,
                    controls,
                    facts,
                    doppler,
                },
            );
        }

        let param_len = r.u32()? as usize;
        if param_len > 65_536 {
            return Err("parameters exceed limit in audio snapshot".into());
        }
        let mut parameters = BTreeMap::new();
        for _ in 0..param_len {
            parameters.insert(r.string(128)?, r.f32()?);
        }

        let cue_len = r.u32()? as usize;
        if cue_len > 65_536 {
            return Err("active cues exceed limit in audio snapshot".into());
        }
        let mut active_cues = BTreeMap::new();
        for _ in 0..cue_len {
            let id = r.string(128)?;
            let cue = r.string(128)?;
            let bus = r.string(32)?;
            let start_id = r.u64()?;
            let started_sample = r.u64()?;
            let at = if r.bool()? {
                Some(r.f32_array::<3>()?)
            } else {
                None
            };
            let gain = r.f32()?;
            let pitch = r.f32()?;
            let playing = r.bool()?;
            let restarts = r.u32()?;
            active_cues.insert(
                id,
                ActiveCueState {
                    cue,
                    bus,
                    start_id,
                    started_sample,
                    at,
                    gain,
                    pitch,
                    playing,
                    restarts,
                },
            );
        }

        let active_zone = r.opt_str(128)?;
        let active_soundscape = r.opt_str(128)?;
        let peak_send = r.f32()?;
        let lowpass_hz = r.opt_f32()?;
        let send_len = r.u32()? as usize;
        if send_len > MAX_ZONES * 2 {
            return Err("zone sends exceed limit in audio snapshot".into());
        }
        let mut sends = BTreeMap::new();
        for _ in 0..send_len {
            sends.insert(r.string(128)?, r.f32()?);
        }
        let last_zone_eval = ZoneEvaluation {
            active_zone,
            active_soundscape,
            peak_send,
            lowpass_hz,
            sends,
        };

        let wind_speed = r.f32()?;
        let wind_norm = r.f32()?;
        let rain = r.f32()?;
        let snow = r.f32()?;
        let wetness = r.f32()?;
        let fog = r.f32()?;
        let submerged = r.bool()?;
        let submersion_depth = r.f32()?;
        let water_proximity = r.f32()?;
        let water_speed = r.f32()?;
        let water_foam = r.f32()?;
        let waterfall_proximity = r.f32()?;
        let underwater_cutoff_hz = r.f32()?;
        let underwater_gain = r.f32()?;
        let sc_len = r.u32()? as usize;
        if sc_len > MAX_SOUNDSCAPES {
            return Err("soundscape gains exceed limit in audio snapshot".into());
        }
        let mut soundscape_gains = BTreeMap::new();
        for _ in 0..sc_len {
            soundscape_gains.insert(r.string(128)?, r.f32()?);
        }
        let environment = EnvironmentAudio {
            wind_speed,
            wind_norm,
            rain,
            snow,
            wetness,
            fog,
            submerged,
            submersion_depth,
            water_proximity,
            water_speed,
            water_foam,
            waterfall_proximity,
            underwater_cutoff_hz,
            underwater_gain,
            soundscape_gains,
        };

        let last_commands: Vec<AudioCommand> = r.json_blob(16 * 1024 * 1024)?;
        if r.pos != r.data.len() {
            return Err("trailing bytes in pe-audio snapshot".into());
        }

        self.tick = tick;
        self.world_seed = world_seed;
        self.next_start_id = next_start_id;
        self.tick_queries = tick_queries;
        self.total_queries = total_queries;
        self.total_commands = total_commands;
        self.stepped_this_tick = stepped_this_tick;
        self.config = config;
        self.rooms = rooms;
        self.portals = portals;
        self.barriers = barriers;
        self.zones = zones;
        self.zone_entities = zone_entities;
        self.portal_entities = portal_entities;
        self.listener_auto_room = listener_auto_room;
        self.listener = listener;
        self.score = score;
        self.portal_open = portal_open;
        self.emitters = emitters;
        self.parameters = parameters;
        self.active_cues = active_cues;
        self.last_zone_eval = last_zone_eval;
        self.environment = environment;
        self.last_commands = last_commands;
        self.rebuild_derived()?;
        Ok(())
    }
}

// ============================================================================
// SimPlugin Implementation for AudioPlugin
// ============================================================================

impl SimPlugin for AudioPlugin {
    fn id(&self) -> PluginId {
        "audio"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        let configured = match project.game.plugin_configs.get("audio") {
            None => false,
            Some(Value::Bool(false)) => false,
            Some(Value::Object(map)) if map.get("enabled") == Some(&Value::Bool(false)) => false,
            Some(_) => true,
        };
        configured || project.scene.entities.iter().any(entity_has_audio_component)
    }

    fn is_used(&self, project: &Project) -> bool {
        let play = project.game.play.as_ref();
        self.is_active(project) || play.is_some_and(|play| world::audio::dsp_plugins(&play.audio).contains("audio"))
    }

    fn dsp_library(&self) -> Option<Value> {
        Some(crate::dsp_library())
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        AudioPluginConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            AudioPluginConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            AudioPluginConfig::from_value(ctx.config)?
        };
        let state = AudioState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let audio = state
            .as_any_mut()
            .downcast_mut::<AudioState>()
            .ok_or("invalid AudioState")?;
        audio.tick = ctx.tick;
        audio.tick_queries = 0;
        audio.last_commands.clear();
        audio.stepped_this_tick = false;
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let audio = state
            .as_any_mut()
            .downcast_mut::<AudioState>()
            .ok_or("invalid AudioState")?;
        audio.tick = ctx.tick;
        audio.refresh_entity_poses(ctx);

        let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);
        audio.update_zones_and_env(ctx, &mut bus);

        if !audio.stepped_this_tick {
            let empty_score = ScoreStepRequest::default();
            let empty_emitters = BTreeMap::new();
            audio.execute_step(ctx, &empty_score, &empty_emitters, false, &mut bus)?;
        }

        audio.commit_bus(bus);
        audio.listener.cut = false;
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let audio = state
            .as_any_mut()
            .downcast_mut::<AudioState>()
            .ok_or("invalid AudioState")?;
        audio.shift(delta);
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<AudioState>(),
            next.as_any_mut().downcast_mut::<AudioState>(),
        ) else {
            return Ok(());
        };
        new.next_start_id = old.next_start_id.max(new.next_start_id);
        if carry.extensions.contains("audio") {
            if old.config.music == new.config.music {
                new.score = old.score.clone();
            }
            new.parameters = old.parameters.clone();
        }
        for id in &carry.entities {
            if let Some(em) = old.emitters.get(id)
                && (new.emitters.len() < MAX_EMITTERS || new.emitters.contains_key(id))
            {
                let mut cloned = em.clone();
                cloned.queue.clear();
                cloned.facts = None;
                cloned.doppler = None;
                new.emitters.insert(id.clone(), cloned);
            }
        }
        new.last_commands.clear();
        new.tick_queries = 0;
        new.rebuild_derived()?;
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let accepted = json!({
            "type": "object",
            "required": ["accepted"],
            "properties": {"accepted": {"type": "boolean"}}
        });

        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: EmitterComponent::COMPONENT_NAME,
                    summary: EmitterComponent::COMPONENT_SUMMARY,
                    schema: EmitterComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: ZoneComponent::COMPONENT_NAME,
                    summary: ZoneComponent::COMPONENT_SUMMARY,
                    schema: ZoneComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: PortalComponent::COMPONENT_NAME,
                    summary: PortalComponent::COMPONENT_SUMMARY,
                    schema: PortalComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: BarrierComponent::COMPONENT_NAME,
                    summary: BarrierComponent::COMPONENT_SUMMARY,
                    schema: BarrierComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: ListenerComponent::COMPONENT_NAME,
                    summary: ListenerComponent::COMPONENT_SUMMARY,
                    schema: ListenerComponent::component_schema(),
                },
            ],
            methods: vec![
                ScriptMethodDesc::command(
                    "step",
                    "Advance the adaptive score and acoustic routing controller for this tick (100% parity with arranged audio controllers).",
                    json!({
                        "type": "object",
                        "properties": {
                            "music": {"type": "boolean"},
                            "section": {"type": "string"},
                            "quantizeBeats": {"type": "integer", "minimum": 1, "maximum": 64},
                            "listener": {
                                "type": "object",
                                "properties": {
                                    "at": vec3,
                                    "right": vec3,
                                    "room": {"type": "string"},
                                    "body": {"type": "string"},
                                    "cut": {"type": "boolean"}
                                }
                            },
                            "portals": {"type": "object"},
                            "sources": {"type": "object"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::command(
                    "configure",
                    "Update runtime mix bus gains, speed of sound, or environment coupling parameters.",
                    json!({
                        "type": "object",
                        "properties": {
                            "master": {"type": "number", "minimum": 0, "maximum": 4},
                            "music": {"type": "number", "minimum": 0, "maximum": 4},
                            "ambient": {"type": "number", "minimum": 0, "maximum": 4},
                            "effects": {"type": "number", "minimum": 0, "maximum": 4},
                            "dialogue": {"type": "number", "minimum": 0, "maximum": 4},
                            "ui": {"type": "number", "minimum": 0, "maximum": 4},
                            "duck": {"type": "number", "minimum": 0, "maximum": 1},
                            "speedMps": {"type": "number", "minimum": 50, "maximum": 3000},
                            "environmentEnabled": {"type": "boolean"}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "setListener",
                    "Update the active acoustic listener pose, right vector, room, and teleport cut flag.",
                    json!({
                        "type": "object",
                        "required": ["at"],
                        "properties": {
                            "at": vec3,
                            "right": vec3,
                            "room": {"type": "string"},
                            "body": {"type": "string"},
                            "cut": {"type": "boolean"}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "setPortal",
                    "Open or close a named acoustic portal between rooms.",
                    json!({
                        "type": "object",
                        "required": ["id", "open"],
                        "properties": {
                            "id": {"type": "string"},
                            "open": {"type": "boolean"}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "setSection",
                    "Schedule a quantized adaptive music section transition or enable/disable music.",
                    json!({
                        "type": "object",
                        "properties": {
                            "section": {"type": "string"},
                            "quantizeBeats": {"type": "integer", "minimum": 1, "maximum": 64},
                            "music": {"type": "boolean"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::command(
                    "setEmitter",
                    "Update an acoustic emitter's position, room, enabled gate, gain, or teleport cut flag.",
                    json!({
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": {"type": "string"},
                            "at": vec3,
                            "room": {"type": "string"},
                            "enabled": {"type": "boolean"},
                            "gain": {"type": "number", "minimum": 0, "maximum": 2},
                            "cut": {"type": "boolean"}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "trigger",
                    "Trigger a pulse emitter or start a named sound cue with unique per-start identity (ER-78).",
                    json!({
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": {"type": "string"},
                            "instance": {"type": "string"},
                            "bus": {"type": "string"},
                            "at": vec3,
                            "gain": {"type": "number", "minimum": 0, "maximum": 4},
                            "pitch": {"type": "number", "minimum": 0.0625, "maximum": 4},
                            "offsetSamples": {"type": "integer", "minimum": 0, "maximum": 799}
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "accepted": {"type": "boolean"},
                            "startId": {"type": "integer"}
                        }
                    }),
                ),
                ScriptMethodDesc::command(
                    "stop",
                    "Stop an active emitter or sound instance at an optional sample offset.",
                    json!({
                        "type": "object",
                        "required": ["id"],
                        "properties": {
                            "id": {"type": "string"},
                            "offsetSamples": {"type": "integer", "minimum": 0, "maximum": 799}
                        }
                    }),
                    accepted.clone(),
                ),
                ScriptMethodDesc::command(
                    "setParameter",
                    "Set a named audio parameter at an optional 48 kHz sample offset.",
                    json!({
                        "type": "object",
                        "required": ["id", "value"],
                        "properties": {
                            "id": {"type": "string"},
                            "value": {"type": "number"},
                            "offsetSamples": {"type": "integer", "minimum": 0, "maximum": 799}
                        }
                    }),
                    accepted,
                ),
                ScriptMethodDesc::query(
                    "status",
                    "Inspect current audio tick, sample clock, score, listener, rooms, zones, environment coupling, and totals.",
                    json!({"type": "object"}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "sampleAt",
                    "Compute the exact 48 kHz sample index for a beat and anchor under the configured score BPM.",
                    json!({
                        "type": "object",
                        "required": ["beat"],
                        "properties": {
                            "beat": {"type": "integer", "minimum": 0},
                            "anchor": {"type": "integer", "minimum": 0}
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "beat": {"type": "integer"},
                            "anchor": {"type": "integer"},
                            "sample": {"type": "integer"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "boundary",
                    "Compute the next quantized beat boundary at or after `now`.",
                    json!({
                        "type": "object",
                        "properties": {
                            "now": {"type": "integer", "minimum": 0},
                            "anchor": {"type": "integer", "minimum": 0},
                            "quantizeBeats": {"type": "integer", "minimum": 1, "maximum": 64}
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "beat": {"type": "integer"},
                            "sample": {"type": "integer"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "emitter",
                    "Inspect live probe facts, selected portal path, controls, gate queue, and Doppler state for one emitter.",
                    json!({
                        "type": "object",
                        "required": ["id"],
                        "properties": {"id": {"type": "string"}}
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "zone",
                    "Evaluate equal-power spatial acoustic zone sends and active room at a world point.",
                    json!({
                        "type": "object",
                        "required": ["point"],
                        "properties": {"point": vec3}
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "environment",
                    "Inspect live AtmosphereField and WaterField acoustic coupling and ambient soundscape gains.",
                    json!({"type": "object"}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "probe",
                    "Run a non-mutating multi-ray acoustic obstruction and portal-routing probe to a world point or emitter.",
                    json!({
                        "type": "object",
                        "properties": {
                            "point": vec3,
                            "room": {"type": "string"},
                            "from": vec3,
                            "fromRoom": {"type": "string"},
                            "radius": {"type": "number", "minimum": 0, "maximum": 50},
                            "range": {"type": "number", "minimum": 0.1, "maximum": 10000},
                            "reference": {"type": "number", "minimum": 0.05, "maximum": 10000}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "commands",
                    "Read the deterministic audio mixer commands emitted during the current simulation tick.",
                    json!({"type": "object"}),
                    json!({
                        "type": "object",
                        "properties": {
                            "tick": {"type": "integer"},
                            "commands": {"type": "array"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "dspLibrary",
                    "Inspect the compiled-in version 1 Audio DSP library nodes and control ranges.",
                    json!({"type": "object"}),
                    json!({"type": "object"}),
                ),
            ],
        }
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let audio = state
            .as_any()
            .downcast_ref::<AudioState>()
            .ok_or("invalid AudioState")?;
        match method {
            "status" => Ok(audio.status_json()),
            "sampleAt" => {
                let music = audio
                    .config
                    .music
                    .as_ref()
                    .ok_or("audio.sampleAt requires configured music score")?;
                let beat = args
                    .get("beat")
                    .and_then(Value::as_u64)
                    .ok_or("audio.sampleAt requires non-negative integer beat")?;
                let anchor = args
                    .get("anchor")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| audio.score.as_ref().map_or(0, |s| s.anchor));
                let sample = score_sample_at(music.milli_bpm(), beat, anchor)?;
                Ok(json!({"beat": beat, "anchor": anchor, "sample": sample}))
            }
            "boundary" => {
                let music = audio
                    .config
                    .music
                    .as_ref()
                    .ok_or("audio.boundary requires configured music score")?;
                let now = args
                    .get("now")
                    .and_then(Value::as_u64)
                    .unwrap_or(u64::from(ctx.tick) * TICK_SAMPLES);
                let anchor = args
                    .get("anchor")
                    .and_then(Value::as_u64)
                    .unwrap_or_else(|| audio.score.as_ref().map_or(0, |s| s.anchor));
                let q = args
                    .get("quantizeBeats")
                    .and_then(Value::as_u64)
                    .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
                    .unwrap_or(music.quantize_beats);
                let (beat, sample) = score_boundary(music.milli_bpm(), now, anchor, q)?;
                Ok(json!({"beat": beat, "sample": sample}))
            }
            "emitter" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.emitter requires string id")?;
                let em = audio
                    .emitters
                    .get(id)
                    .ok_or_else(|| format!("unknown audio emitter {id}"))?;
                serde_json::to_value(em).map_err(|e| e.to_string())
            }
            "zone" => {
                let pt: [f32; 3] = world::parse_json_value(
                    args.get("point")
                        .ok_or("audio.zone requires point: [x, y, z]")?,
                )
                .map_err(|e| format!("audio.zone.point: {e}"))?;
                if !valid_point3(pt) {
                    return Err("audio.zone.point must be finite within ±100000 m".into());
                }
                let eval = evaluate_zones(&audio.zones, pt);
                let room = detect_room_at(&audio.rooms, &audio.zones, pt);
                Ok(json!({
                    "room": room,
                    "activeZone": eval.active_zone,
                    "activeSoundscape": eval.active_soundscape,
                    "peakSend": eval.peak_send,
                    "lowpassHz": eval.lowpass_hz,
                    "sends": eval.sends,
                }))
            }
            "environment" => serde_json::to_value(&audio.environment).map_err(|e| e.to_string()),
            "probe" => {
                let pt: [f32; 3] = world::parse_json_value(
                    args.get("point")
                        .ok_or("audio.probe requires point: [x, y, z]")?,
                )
                .map_err(|e| format!("audio.probe.point: {e}"))?;
                if !valid_point3(pt) {
                    return Err("audio.probe.point must be finite within ±100000 m".into());
                }
                let mut listener = audio.listener.clone();
                if let Some(from) = args.get("from") {
                    let f: [f32; 3] = world::parse_json_value(from)
                        .map_err(|e| format!("audio.probe.from: {e}"))?;
                    if !valid_point3(f) {
                        return Err("audio.probe.from out of bounds".into());
                    }
                    listener.at = f;
                }
                if let Some(fr) = args.get("fromRoom").and_then(Value::as_str) {
                    listener.room = fr.to_owned();
                }
                let room = args
                    .get("room")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .or_else(|| detect_room_at(&audio.rooms, &audio.zones, pt))
                    .unwrap_or_else(|| listener.room.clone());
                let radius = args.get("radius").and_then(Value::as_f64).unwrap_or(0.32) as f32;
                let range = args.get("range").and_then(Value::as_f64).unwrap_or(90.0) as f32;
                let reference = args.get("reference").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                if !radius.is_finite()
                    || !(0.0..=50.0).contains(&radius)
                    || !range.is_finite()
                    || !(0.1..=10_000.0).contains(&range)
                    || !reference.is_finite()
                    || !(0.05..=range).contains(&reference)
                {
                    return Err("audio.probe invalid radius, range, or reference".into());
                }
                let default_ac;
                let ac = match audio.config.acoustics.as_ref() {
                    Some(ac) => ac,
                    None => {
                        default_ac = AcousticsConfig::default();
                        &default_ac
                    }
                };
                let probe_ctx = ProbeContext {
                    acoustics: ac,
                    barriers: &audio.barriers,
                    portals: &audio.portals,
                    portal_open: &audio.portal_open,
                    routes: &audio.routes,
                    rooms: &audio.compiled_rooms,
                    ir_count: audio.ir_presets.len(),
                    physics: ctx.physics,
                    terrain: &ctx.stage.terrain,
                };
                let facts =
                    probe_emitter(&probe_ctx, pt, &room, None, radius, range, reference, 1.0, &listener);
                serde_json::to_value(facts).map_err(|e| e.to_string())
            }
            "commands" => Ok(json!({
                "tick": audio.tick,
                "commands": audio.last_commands,
            })),
            "dspLibrary" => Ok(crate::dsp_library()),
            _ => Err(format!("unknown audio query audio.{method}")),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let audio = state
            .as_any_mut()
            .downcast_mut::<AudioState>()
            .ok_or("invalid AudioState")?;
        audio.tick = ctx.tick;

        match method {
            "configure" => {
                let mut mix = audio.config.mix;
                if let Some(v) = args.get("master").and_then(Value::as_f64) {
                    mix.master = v as f32;
                }
                if let Some(v) = args.get("music").and_then(Value::as_f64) {
                    mix.music = v as f32;
                }
                if let Some(v) = args.get("ambient").and_then(Value::as_f64) {
                    mix.ambient = v as f32;
                }
                if let Some(v) = args.get("effects").and_then(Value::as_f64) {
                    mix.effects = v as f32;
                }
                if let Some(v) = args.get("dialogue").and_then(Value::as_f64) {
                    mix.dialogue = v as f32;
                }
                if let Some(v) = args.get("ui").and_then(Value::as_f64) {
                    mix.ui = v as f32;
                }
                if let Some(v) = args.get("duck").and_then(Value::as_f64) {
                    mix.duck = v as f32;
                }
                mix.validate()?;
                audio.config.mix = mix;

                if let Some(speed) = args.get("speedMps").and_then(Value::as_f64) {
                    let s = speed as f32;
                    if !s.is_finite() || !(50.0..=3000.0).contains(&s) {
                        return Err("audio.configure.speedMps must be within 50..=3000".into());
                    }
                    let ac = audio
                        .config
                        .acoustics
                        .get_or_insert_with(AcousticsConfig::default);
                    ac.speed_mps = s;
                }
                if let Some(en) = args.get("environmentEnabled").and_then(Value::as_bool) {
                    audio.config.environment.enabled = en;
                }
                Ok(json!({"accepted": true}))
            }
            "setListener" => {
                let at: [f32; 3] = world::parse_json_value(
                    args.get("at")
                        .ok_or("audio.setListener requires at: [x, y, z]")?,
                )
                .map_err(|e| format!("audio.setListener.at: {e}"))?;
                if !valid_point3(at) {
                    return Err("audio.setListener.at out of bounds".into());
                }
                audio.listener.at = at;
                if let Some(right_val) = args.get("right") {
                    let r: [f32; 3] = world::parse_json_value(right_val)
                        .map_err(|e| format!("audio.setListener.right: {e}"))?;
                    let v = Vec3::from(r);
                    if !v.is_finite() || v.length() <= 1e-6 {
                        return Err("audio.setListener.right requires non-zero direction".into());
                    }
                    audio.listener.right = v.normalize().to_array();
                }
                if let Some(room) = args.get("room").and_then(Value::as_str) {
                    if !audio.rooms.is_empty() && !audio.rooms.contains_key(room) {
                        return Err(format!("unknown listener room {room}"));
                    }
                    audio.listener.room = room.to_owned();
                    audio.listener_auto_room = false;
                }
                if let Some(body) = args.get("body").and_then(Value::as_str) {
                    audio.listener.body = Some(body.to_owned());
                }
                if let Some(cut) = args.get("cut").and_then(Value::as_bool) {
                    audio.listener.cut = cut;
                }
                Ok(json!({"accepted": true}))
            }
            "setPortal" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.setPortal requires string id")?;
                let open = args
                    .get("open")
                    .and_then(Value::as_bool)
                    .ok_or("audio.setPortal requires boolean open")?;
                if !audio.portals.contains_key(id) {
                    return Err(format!("unknown audio portal {id}"));
                }
                audio.portal_open.insert(id.to_owned(), open);
                if let Some(p) = audio.portals.get_mut(id) {
                    p.open = open;
                }
                Ok(json!({"accepted": true}))
            }
            "setSection" => {
                let music_cfg = audio
                    .config
                    .music
                    .clone()
                    .ok_or("audio.setSection requires configured music score")?;
                let req = ScoreStepRequest {
                    music: args.get("music").and_then(Value::as_bool),
                    section: args
                        .get("section")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    quantize_beats: args
                        .get("quantizeBeats")
                        .and_then(Value::as_u64)
                        .map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
                };
                let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);
                let now = u64::from(ctx.tick) * TICK_SAMPLES;
                let score = audio
                    .score
                    .get_or_insert_with(|| ScoreRuntime::from_config(&music_cfg));
                score.step(&music_cfg, &req, now, &mut bus)?;
                let snapshot = serde_json::to_value(score).map_err(|e| e.to_string())?;
                audio.commit_bus(bus);
                Ok(snapshot)
            }
            "setEmitter" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.setEmitter requires string id")?;
                if let Some(room) = args.get("room").and_then(Value::as_str)
                    && !audio.rooms.is_empty()
                    && !audio.rooms.contains_key(room)
                {
                    return Err(format!("unknown emitter room {room}"));
                }
                let em = audio
                    .emitters
                    .get_mut(id)
                    .ok_or_else(|| format!("unknown audio emitter {id}"))?;
                if let Some(at_val) = args.get("at") {
                    let at: [f32; 3] = world::parse_json_value(at_val)
                        .map_err(|e| format!("audio.setEmitter.at: {e}"))?;
                    if !valid_point3(at) {
                        return Err("audio.setEmitter.at out of bounds".into());
                    }
                    em.at = at;
                }
                if let Some(room) = args.get("room").and_then(Value::as_str) {
                    em.room = room.to_owned();
                    em.next_probe = 0;
                }
                if let Some(en) = args.get("enabled").and_then(Value::as_bool) {
                    if em.pulse.is_some() {
                        return Err("pulse emitters use trigger instead of enabled".into());
                    }
                    em.initial_enabled = en;
                }
                if let Some(gain) = args.get("gain").and_then(Value::as_f64) {
                    let g = gain as f32;
                    if !g.is_finite() || !(0.0..=2.0).contains(&g) {
                        return Err("audio.setEmitter.gain must be within 0..=2".into());
                    }
                    em.gain = g;
                    em.next_probe = 0;
                }
                if args.get("cut").and_then(Value::as_bool) == Some(true) {
                    em.next_probe = 0;
                }
                Ok(json!({"accepted": true}))
            }
            "trigger" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.trigger requires string id")?;
                let offset = args
                    .get("offsetSamples")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if offset >= u64::from(world::audio::TICK) {
                    return Err("audio.trigger.offsetSamples outside 0..=799".into());
                }
                let offset = offset as u32;
                let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);

                // If `id` is a registered pulse emitter, route through its propagation queue.
                if audio.emitters.get(id).is_some_and(|e| e.pulse.is_some()) {
                    let reqs = BTreeMap::from([(
                        id.to_owned(),
                        EmitterStepRequest {
                            trigger: Some(true),
                            offset_samples: Some(offset),
                            ..Default::default()
                        },
                    )]);
                    let empty_score = ScoreStepRequest::default();
                    audio.execute_step(ctx, &empty_score, &reqs, false, &mut bus)?;
                    let sid = audio
                        .emitters
                        .get(id)
                        .and_then(|e| e.active_start_id)
                        .unwrap_or(bus.next_start_id().saturating_sub(1));
                    audio.commit_bus(bus);
                    return Ok(json!({"accepted": true, "startId": sid}));
                }

                // Otherwise trigger a named cue/graph with monotonic ER-78 start identity.
                if !valid_id(id) {
                    return Err(format!("invalid cue id {id}"));
                }
                let instance = args
                    .get("instance")
                    .and_then(Value::as_str)
                    .unwrap_or(id)
                    .to_owned();
                let bus_name = args
                    .get("bus")
                    .and_then(Value::as_str)
                    .unwrap_or("effects")
                    .to_owned();
                if !valid_bus(&bus_name) {
                    return Err(format!("audio.trigger unknown bus {bus_name}"));
                }
                let at = match args.get("at") {
                    Some(v) => {
                        let p: [f32; 3] = world::parse_json_value(v)
                            .map_err(|e| format!("audio.trigger.at: {e}"))?;
                        if !valid_point3(p) {
                            return Err("audio.trigger.at out of bounds".into());
                        }
                        Some(p)
                    }
                    None => None,
                };
                let gain = args.get("gain").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                let pitch = args.get("pitch").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                if !gain.is_finite()
                    || !(0.0..=4.0).contains(&gain)
                    || !pitch.is_finite()
                    || !(0.0625..=4.0).contains(&pitch)
                {
                    return Err("audio.trigger gain [0..4] or pitch [0.0625..4] out of range".into());
                }
                let start_id = bus.emit_sound(
                    id,
                    instance.clone(),
                    bus_name.clone(),
                    2,
                    offset,
                    at,
                    Some(gain),
                    Some(pitch),
                );
                let started_sample = u64::from(ctx.tick) * TICK_SAMPLES + u64::from(offset);
                let restarts = audio
                    .active_cues
                    .get(&instance)
                    .map_or(0, |prev| prev.restarts.saturating_add(1));
                audio.active_cues.insert(
                    instance,
                    ActiveCueState {
                        cue: id.to_owned(),
                        bus: bus_name,
                        start_id,
                        started_sample,
                        at,
                        gain,
                        pitch,
                        playing: true,
                        restarts,
                    },
                );
                audio.commit_bus(bus);
                Ok(json!({"accepted": true, "startId": start_id}))
            }
            "stop" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.stop requires string id")?;
                let offset = args
                    .get("offsetSamples")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if offset >= u64::from(world::audio::TICK) {
                    return Err("audio.stop.offsetSamples outside 0..=799".into());
                }
                let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);
                bus.emit_stop(id, offset as u32);
                if let Some(cue) = audio.active_cues.get_mut(id) {
                    cue.playing = false;
                }
                if let Some(em) = audio.emitters.get_mut(id) {
                    em.enabled = false;
                    em.playing = false;
                    em.active_start_id = None;
                }
                audio.commit_bus(bus);
                Ok(json!({"accepted": true}))
            }
            "setParameter" => {
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .ok_or("audio.setParameter requires string id")?;
                if !valid_id(id) {
                    return Err(format!("invalid parameter id {id}"));
                }
                let value = args
                    .get("value")
                    .and_then(Value::as_f64)
                    .ok_or("audio.setParameter requires numeric value")?
                    as f32;
                if !value.is_finite() {
                    return Err("audio.setParameter value must be finite".into());
                }
                let offset = args
                    .get("offsetSamples")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if offset >= u64::from(world::audio::TICK) {
                    return Err("audio.setParameter.offsetSamples outside 0..=799".into());
                }
                let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);
                bus.emit_param(id, value, offset as u32);
                audio.parameters.insert(id.to_owned(), value);
                audio.commit_bus(bus);
                Ok(json!({"accepted": true}))
            }
            "step" => {
                let score_req = ScoreStepRequest {
                    music: args.get("music").and_then(Value::as_bool),
                    section: args
                        .get("section")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    quantize_beats: args
                        .get("quantizeBeats")
                        .and_then(Value::as_u64)
                        .map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
                };
                let mut changed = false;
                if let Some(l) = args.get("listener").and_then(Value::as_object) {
                    if let Some(room) = l.get("room").and_then(Value::as_str) {
                        if !audio.rooms.is_empty() && !audio.rooms.contains_key(room) {
                            return Err(format!("listener needs a declared room, got {room}"));
                        }
                        if audio.listener.room != room {
                            changed = true;
                            audio.listener.room = room.to_owned();
                        }
                        audio.listener_auto_room = false;
                    }
                    if let Some(at_val) = l.get("at") {
                        let at: [f32; 3] = world::parse_json_value(at_val)
                            .map_err(|e| format!("audio.step.listener.at: {e}"))?;
                        if !valid_point3(at) {
                            return Err("audio.step.listener.at out of bounds".into());
                        }
                        audio.listener.at = at;
                    }
                    if let Some(right_val) = l.get("right") {
                        let r: [f32; 3] = world::parse_json_value(right_val)
                            .map_err(|e| format!("audio.step.listener.right: {e}"))?;
                        let v = Vec3::from(r);
                        if !v.is_finite() || v.length() <= 1e-6 {
                            return Err("audio.step.listener.right requires non-zero vector".into());
                        }
                        audio.listener.right = v.normalize().to_array();
                    }
                    if let Some(body) = l.get("body").and_then(Value::as_str) {
                        audio.listener.body = Some(body.to_owned());
                    }
                    if let Some(cut) = l.get("cut").and_then(Value::as_bool) {
                        audio.listener.cut = cut;
                    }
                }
                if let Some(switches) = args.get("portals").and_then(Value::as_object) {
                    for (id, val) in switches {
                        let open = val
                            .as_bool()
                            .ok_or_else(|| format!("invalid portal update for {id}"))?;
                        if !audio.portals.contains_key(id) {
                            return Err(format!("unknown portal {id}"));
                        }
                        if audio.portal_open.get(id).copied() != Some(open) {
                            changed = true;
                        }
                        audio.portal_open.insert(id.clone(), open);
                        if let Some(p) = audio.portals.get_mut(id) {
                            p.open = open;
                        }
                    }
                }
                let mut emitter_reqs = BTreeMap::new();
                if let Some(sources) = args.get("sources").and_then(Value::as_object) {
                    for (id, val) in sources {
                        if !audio.emitters.contains_key(id) {
                            return Err(format!("unknown source {id}"));
                        }
                        let obj = val
                            .as_object()
                            .ok_or_else(|| format!("source {id} update must be an object"))?;
                        let at = match obj.get("at") {
                            Some(v) => {
                                let p: [f32; 3] = world::parse_json_value(v)
                                    .map_err(|e| format!("source {id}.at: {e}"))?;
                                if !valid_point3(p) {
                                    return Err(format!("source {id}.at out of bounds"));
                                }
                                Some(p)
                            }
                            None => None,
                        };
                        emitter_reqs.insert(
                            id.clone(),
                            EmitterStepRequest {
                                at,
                                room: obj.get("room").and_then(Value::as_str).map(str::to_owned),
                                enabled: obj.get("enabled").and_then(Value::as_bool),
                                trigger: obj.get("trigger").and_then(Value::as_bool),
                                offset_samples: obj
                                    .get("offsetSamples")
                                    .and_then(Value::as_u64)
                                    .map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
                                cut: obj.get("cut").and_then(Value::as_bool),
                            },
                        );
                    }
                }
                let mut bus = CommandBus::new(audio.config.mix.command_budget, audio.next_start_id);
                audio.execute_step(ctx, &score_req, &emitter_reqs, changed, &mut bus)?;
                audio.update_zones_and_env(ctx, &mut bus);
                audio.stepped_this_tick = true;
                audio.commit_bus(bus);
                Ok(audio.status_json())
            }
            _ => Err(format!("unknown audio command audio.{method}")),
        }
    }
}
