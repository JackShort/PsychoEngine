//! Native Tier-1 deterministic VFX simulation (`SimPlugin`, `PluginState`, `LightFeed`).
//!
//! Eliminates `#![no_std]`, `static mut`, and Wasm host ABI marshalling. Talks
//! directly to `world::Physics`, `world::Stage`, `AtmosphereField`, `WaterField`,
//! and `PoseProvider`, and publishes dynamic VFX emission point lights directly
//! into core clustered lighting via `LightFeed`.

use crate::VfxPlugin;
use crate::cook;
use crate::engine::{self, Anchor, Environment, Policy, Skin, Socket, Surface};
use crate::plan::{self, EMITTERS, LAMP_CAPACITY, Plan};
use crate::schema::{
    self, VfxBudgets, VfxDecalComponent, VfxEmitterComponent, VfxSourceComponent,
};
use glam::{Mat3, Quat, Vec3};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::levels::Carry;
use world::physics::{PhysicsQuery, QueryFilter, Shape};
use world::plugin::services::{AtmosphereField, LightFeed, PluginLight, PoseProvider, WaterField};
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx,
};
use world::{Issue, Project, Result, Stage};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEVX";
const SNAPSHOT_VERSION: u32 = 2;

/// Deterministic native runtime state for `pe-vfx`.
#[derive(Clone)]
pub struct VfxState {
    pub tick: u32,
    pub world_seed: u32,
    pub config_hash: [u8; 32],
    pub budgets: VfxBudgets,
    pub plan: Box<Plan>,
    pub previous_plan: Option<Box<Plan>>,
    pub presentation_code: Vec<u8>,
    pub surfaces_table: Vec<u8>,
    /// The mesh and the flipbook of the effect, for the renderer.
    pub bank: cook::graphics::Bank,
    pub emitter_names: Vec<String>,
    pub param_slots: BTreeMap<String, u32>,
    /// Maps FNV-1a entity key -> scene entity ID string.
    pub entity_keys: BTreeMap<u32, String>,
    pub runtime: Box<engine::State>,
    /// Previous tick's emitted native lamps `(particle_id, lumens)` for motion/flux continuity.
    pub prior_lamps: Vec<(u32, f32)>,
    /// Current tick's dynamic point lights exposed via `LightFeed`.
    pub active_lights: Vec<PluginLight>,
    /// Derived packed GPU staging buffers rebuilt on every step and restore.
    pub packed_rows: Vec<[u32; 16]>,
    pub packed_extras: Vec<[u32; 4]>,
    pub packed_veils: Vec<[f32; 24]>,
    pub packed_display: Vec<[[f32; 4]; 17]>,
}

impl VfxState {
    /// Effective slot capacity: at least the plan's total authored slots and the configured budget.
    pub fn effective_slots(&self) -> usize {
        self.plan.total_slots().max(self.budgets.max_slots).max(1) as usize
    }

    fn rebuild_derived_outputs(&mut self, prev_lamps: &[(u32, f32)]) {
        let slot_cap = self.effective_slots();
        let mut rows = vec![[0u32; 16]; slot_cap];
        let mut extras = vec![[0u32; 4]; slot_cap];
        let live_count = self.runtime.pack(&self.plan, &mut rows, &mut extras);
        rows.truncate(live_count);
        extras.truncate(live_count);

        let inst_cap = self.runtime.instance_len().max(1);
        let mut veils = vec![[0.0f32; 24]; inst_cap * EMITTERS];
        let veil_count = self.runtime.veils(&self.plan, &mut veils);
        veils.truncate(veil_count);

        let mut display = vec![[[0.0f32; 4]; 17]; inst_cap];
        let display_count = if self.plan.flags & plan::PRESENTATION != 0 {
            self.runtime.display(&self.plan, &mut display)
        } else {
            0
        };
        display.truncate(display_count);

        let max_lights = (self.budgets.max_lights as usize).min(LAMP_CAPACITY);
        let mut lights = Vec::new();
        let mut ranked_lamps: Vec<(usize, u32, f32)> = Vec::new();
        self.runtime.lamps(&self.plan, |rank, a, spec, row_idx| {
            let lumens = spec.lumens * a.tint[3];
            ranked_lamps.push((rank, a.id, lumens));
            if rank < max_lights && row_idx < rows.len() {
                let row = &rows[row_idx];
                let extra = &extras[row_idx];
                let pos = Vec3::new(
                    f32::from_bits(row[0]),
                    f32::from_bits(row[1]),
                    f32::from_bits(row[2]),
                );
                let prev = Vec3::new(
                    f32::from_bits(extra[0]),
                    f32::from_bits(extra[1]),
                    f32::from_bits(extra[2]),
                );
                let prev_lumens = prev_lamps
                    .iter()
                    .find(|&&(id, _)| id == a.id)
                    .map_or(0.0, |&(_, l)| l);
                lights.push(PluginLight {
                    id: a.id,
                    priority: spec.priority,
                    position: pos,
                    previous_position: prev,
                    radius: spec.radius,
                    color: Vec3::new(
                        a.tint[0].clamp(0.0, 1.0),
                        a.tint[1].clamp(0.0, 1.0),
                        a.tint[2].clamp(0.0, 1.0),
                    ),
                    lumens,
                    previous_lumens: prev_lumens,
                    scattering: spec.scattering,
                });
            }
        });
        ranked_lamps.sort_unstable_by_key(|&(rank, _, _)| rank);
        let current_lamps: Vec<(u32, f32)> = ranked_lamps
            .into_iter()
            .map(|(_, id, lumens)| (id, lumens))
            .collect();

        self.prior_lamps = current_lamps;
        self.active_lights = lights;
        self.packed_rows = rows;
        self.packed_extras = extras;
        self.packed_veils = veils;
        self.packed_display = display;
    }

    /// Move every place in the world, in the state and in what is made from it.
    fn shift(&mut self, delta: [f32; 3]) {
        self.runtime.shift(delta);
        let previous: Vec<(u32, f32)> = self
            .active_lights
            .iter()
            .map(|light| (light.id, light.previous_lumens))
            .collect();
        self.rebuild_derived_outputs(&previous);
    }

    fn refresh_entity_keys(
        &mut self,
        stage: &Stage,
        physics: &world::Physics,
        poses: &BTreeMap<String, Presentation>,
    ) {
        for id in stage.actors.keys() {
            self.entity_keys
                .entry(cook::key(id))
                .or_insert_with(|| id.clone());
        }
        for id in poses.keys() {
            self.entity_keys
                .entry(cook::key(id))
                .or_insert_with(|| id.clone());
        }
        for (id, _) in physics.poses() {
            self.entity_keys
                .entry(cook::key(id))
                .or_insert_with(|| id.to_string());
        }
    }

    /// Reconfigure the active plan dynamically (host/script hot-reload transaction).
    pub fn reconfigure_plan(
        &mut self,
        new: cook::CompiledEffect,
    ) -> engine::transition::Report {
        let hash = new.hash();
        let old_plan = std::mem::replace(&mut self.plan, new.plan);
        let report = self.runtime.reconfigure(&old_plan, &self.plan);
        if report.status == engine::ACCEPTED {
            self.previous_plan = Some(old_plan);
            self.budgets.max_slots = self.budgets.max_slots.max(self.plan.total_slots());
            self.runtime.ensure_slots(self.effective_slots());
            self.presentation_code = new.presentation;
            self.surfaces_table = new.surfaces;
            self.bank = new.bank;
            self.config_hash = hash;
            let prev = self.prior_lamps.clone();
            self.rebuild_derived_outputs(&prev);
        } else {
            self.plan = old_plan;
        }
        report
    }
}

impl LightFeed for VfxState {
    fn collect_lights(&self, out: &mut Vec<PluginLight>) {
        out.extend_from_slice(&self.active_lights);
    }
}

#[inline]
fn canon_f32(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

impl PluginState for VfxState {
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
        let mut out = Vec::with_capacity(8192);
        out.extend_from_slice(SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        out.extend_from_slice(&self.tick.to_le_bytes());
        out.extend_from_slice(&self.world_seed.to_le_bytes());
        out.extend_from_slice(&self.config_hash);
        out.extend_from_slice(&(self.prior_lamps.len() as u32).to_le_bytes());
        for &(id, lumens) in &self.prior_lamps {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&canon_f32(lumens).to_bits().to_le_bytes());
        }
        self.runtime.encode_canonical(&self.plan, &mut out);
        out
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.len() < 52 {
            return Err("VFX snapshot truncated".into());
        }
        if &bytes[0..4] != SNAPSHOT_MAGIC {
            return Err("VFX snapshot magic mismatch".into());
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported VFX snapshot version {version}"));
        }
        let tick = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let world_seed = u32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let hash: [u8; 32] = bytes[16..48].try_into().unwrap();
        if hash != self.config_hash {
            return Err("VFX snapshot config hash mismatch with active plan".into());
        }
        let lamp_count = u32::from_le_bytes(bytes[48..52].try_into().unwrap()) as usize;
        if lamp_count > LAMP_CAPACITY || bytes.len() < 52 + lamp_count * 8 {
            return Err("VFX snapshot prior_lamps truncated or out of range".into());
        }
        let mut off = 52usize;
        let mut prior_lamps = Vec::with_capacity(lamp_count);
        for _ in 0..lamp_count {
            let id = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
            let lum = canon_f32(f32::from_bits(u32::from_le_bytes(
                bytes[off + 4..off + 8].try_into().unwrap(),
            )));
            prior_lamps.push((id, lum));
            off += 8;
        }
        let mut restored = engine::State::decode_canonical(&self.plan, bytes, &mut off)?;
        if off != bytes.len() {
            return Err("VFX snapshot has trailing unexpected bytes".into());
        }
        if !engine::valid(&self.plan) {
            return Err("VFX snapshot plan failed invariant check".into());
        }
        restored.ensure_slots(self.effective_slots());
        self.tick = tick;
        self.world_seed = world_seed;
        self.runtime = restored;
        self.rebuild_derived_outputs(&prior_lamps);
        Ok(())
    }
}

// ============================================================================
// Native World Environment Adapter (`engine::Environment`)
// ============================================================================

struct WorldEnv<'a> {
    tick: u32,
    seconds: f32,
    stage: &'a Stage,
    physics: &'a world::Physics,
    poses: &'a BTreeMap<String, Presentation>,
    atmosphere: Option<&'a dyn AtmosphereField>,
    pose_provider: Option<&'a dyn PoseProvider>,
    entity_keys: &'a BTreeMap<u32, String>,
    max_casts: u32,
    casts_submitted: u32,
    casts_denied: u32,
}

impl<'a> WorldEnv<'a> {
    fn from_tick(
        ctx: &'a TickCtx<'_>,
        entity_keys: &'a BTreeMap<u32, String>,
        max_casts: u32,
    ) -> Self {
        Self {
            tick: ctx.tick,
            seconds: ctx.tick.saturating_sub(1) as f32 / world::HZ as f32,
            stage: ctx.stage,
            physics: ctx.physics,
            poses: ctx.poses,
            atmosphere: ctx.atmosphere(),
            pose_provider: ctx.pose(),
            entity_keys,
            max_casts,
            casts_submitted: 0,
            casts_denied: 0,
        }
    }

    fn resolve_transform(&self, owner: u32) -> Option<(&str, [f32; 3], [f32; 4], [f32; 3])> {
        let id = self.entity_keys.get(&owner)?;
        if let Some(p) = self.physics.pose(id) {
            return Some((id.as_str(), p.translation, p.rotation, [1.0, 1.0, 1.0]));
        }
        if let Some(p) = self.poses.get(id) {
            return Some((id.as_str(), p.translation, p.rotation, p.scale));
        }
        None
    }

    fn fallback_wind(&self, p: Vec3) -> Vec3 {
        let w = &self.stage.weather;
        let mut sum = 0.0f32;
        let mut drift = Vec3::ZERO;
        for vol in &self.stage.atmosphere.volumes {
            let d = vol.sample(p, self.seconds, w.wind);
            sum += d;
            drift += Vec3::from(vol.velocity) * d;
        }
        if sum > 0.0 {
            drift /= sum;
        }
        Vec3::new(w.wind * 5.0 + drift.x, drift.y, drift.z)
    }
}

impl Environment for WorldEnv<'_> {
    fn cast_counts(&self) -> [u32; 2] {
        [self.casts_submitted, self.casts_denied]
    }

    fn anchor(&mut self, owner: u32, socket: &Socket) -> std::result::Result<Anchor, u32> {
        let Some((id, translation, rotation, scale)) = self.resolve_transform(owner) else {
            return Err(engine::MISSING);
        };
        if socket.part != 0 || socket.node != 0 {
            if let Some(provider) = self.pose_provider {
                if let Some(m) = provider.joint_world_matrix(id, socket.node) {
                    let cols = m.to_cols_array_2d();
                    return Ok(Anchor {
                        position: [cols[3][0], cols[3][1], cols[3][2]],
                        axes: [
                            [cols[0][0], cols[0][1], cols[0][2]],
                            [cols[1][0], cols[1][1], cols[1][2]],
                            [cols[2][0], cols[2][1], cols[2][2]],
                        ],
                    });
                }
            }
            if socket.part != 0 {
                return Err(engine::UNAVAILABLE);
            }
        }
        let q = Quat::from_xyzw(rotation[0], rotation[1], rotation[2], rotation[3]).normalize();
        let rot = Mat3::from_quat(q);
        Ok(Anchor {
            position: translation,
            axes: [
                (rot.x_axis * scale[0]).to_array(),
                (rot.y_axis * scale[1]).to_array(),
                (rot.z_axis * scale[2]).to_array(),
            ],
        })
    }

    fn pose_tick(&self) -> Option<u32> {
        Some(self.tick)
    }

    fn terrain(&mut self, previous: [f32; 3], position: [f32; 3]) -> Option<Surface> {
        let x = position[0];
        let z = position[2];
        let (h, below) = self
            .stage
            .terrain
            .sheet(previous.into(), position.into())
            .filter(|(h, _)| h.is_finite())?;
        let eps = 0.25f32;
        let hx = self.stage.terrain.height(x + eps, z) - self.stage.terrain.height(x - eps, z);
        let hz = self.stage.terrain.height(x, z + eps) - self.stage.terrain.height(x, z - eps);
        let n = Vec3::new(-hx / (2.0 * eps), 1.0, -hz / (2.0 * eps)).normalize_or_zero();
        Some(Surface {
            tick: self.tick,
            wet: 1,
            point: [x, h, z],
            normal: if below {
                (-n).to_array()
            } else if n.length_squared() > 0.5 {
                n.to_array()
            } else {
                [0.0, 1.0, 0.0]
            },
            velocity: [0.0; 3],
        })
    }

    fn sweep(
        &mut self,
        previous: [f32; 3],
        current: [f32; 3],
        rule: &plan::Module,
        owner: u32,
    ) -> Option<Surface> {
        if self.casts_submitted >= self.max_casts {
            self.casts_denied = self.casts_denied.saturating_add(1);
            return None;
        }
        let disp = Vec3::from_array(current) - Vec3::from_array(previous);
        let dist = disp.length();
        if !dist.is_finite() || dist <= 1e-6 {
            return Some(Surface {
                tick: self.tick,
                wet: 0,
                ..Default::default()
            });
        }
        self.casts_submitted = self.casts_submitted.saturating_add(1);
        let radius = rule.a[1];
        let layer = rule.b[0].to_bits();
        let mask = rule.b[1].to_bits();
        let ignore_owner = (rule.mode & plan::IGNORE_OWNER) != 0;
        let sensors = (rule.mode & plan::SENSORS) != 0;
        let ignore = if ignore_owner && owner != 0 {
            self.entity_keys.get(&owner).cloned()
        } else {
            None
        };
        let filter = QueryFilter {
            layer: if layer == 0 { u32::MAX } else { layer },
            mask: if mask == 0 { u32::MAX } else { mask },
            ignore,
            sensors,
            terrain: false,
            limit: 1,
            hit_regions: false,
            subtick: None,
        };
        let query = if radius <= 0.0 {
            PhysicsQuery::Ray {
                origin: previous,
                direction: (disp / dist).to_array(),
                distance: dist,
                filter,
            }
        } else {
            PhysicsQuery::Sweep {
                shape: Shape::Sphere {
                    radius: radius.max(0.001),
                },
                translation: previous,
                rotation: [0.0, 0.0, 0.0, 1.0],
                displacement: disp.to_array(),
                filter,
            }
        };
        match self.physics.query(&self.stage.terrain, &query) {
            Ok(hits) => {
                if let Some(hit) = hits.first() {
                    Some(Surface {
                        tick: self.tick,
                        wet: 1,
                        point: hit.point,
                        normal: hit.normal,
                        velocity: [0.0; 3],
                    })
                } else {
                    Some(Surface {
                        tick: self.tick,
                        wet: 0,
                        ..Default::default()
                    })
                }
            }
            Err(_) => None,
        }
    }

    fn wind(&mut self, position: [f32; 3]) -> Option<[f32; 3]> {
        let p = Vec3::from_array(position);
        if let Some(atmo) = self.atmosphere {
            let sample = atmo.sample(p, self.seconds);
            if sample.wind.is_finite() {
                return Some(sample.wind.to_array());
            }
        }
        Some(self.fallback_wind(p).to_array())
    }
}

// ============================================================================
// Psychoscript Argument Helpers (accepts numeric u32 keys OR string names)
// ============================================================================

fn arg_u32(args: &Value, name: &str) -> u32 {
    match args.get(name) {
        Some(Value::Number(n)) => n
            .as_u64()
            .or_else(|| n.as_f64().map(|f| f as u64))
            .unwrap_or(0) as u32,
        Some(Value::Bool(b)) => u32::from(*b),
        Some(Value::String(s)) => cook::key(s),
        _ => 0,
    }
}

fn arg_key_or_choice(args: &Value, name: &str) -> u32 {
    match args.get(name) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
        Some(Value::String(s)) => {
            let digest = crate::sha256::digest(s.as_bytes());
            u32::from_le_bytes(digest[0..4].try_into().unwrap())
        }
        _ => 0,
    }
}

fn arg_f32(args: &Value, name: &str, default: f32) -> f32 {
    args.get(name)
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(default)
}

fn arg_vec3(args: &Value, name: &str) -> [f32; 3] {
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return [0.0; 3];
    };
    std::array::from_fn(|i| arr.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32)
}

fn arg_vec4(args: &Value, name: &str) -> [f32; 4] {
    if let Some(n) = args.get(name).and_then(Value::as_f64) {
        return [n as f32, 0.0, 0.0, 0.0];
    }
    if let Some(b) = args.get(name).and_then(Value::as_bool) {
        return [u32::from(b) as f32, 0.0, 0.0, 0.0];
    }
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return [0.0; 4];
    };
    std::array::from_fn(|i| arr.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32)
}

fn arg_u32_array<const N: usize>(args: &Value, name: &str) -> [u32; N] {
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return [0; N];
    };
    std::array::from_fn(|i| match arr.get(i) {
        Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
        Some(Value::String(s)) => cook::key(s),
        _ => 0,
    })
}

fn arg_mat4_array<const N: usize>(args: &Value, name: &str) -> [[f32; 16]; N] {
    let Some(arr) = args.get(name).and_then(Value::as_array) else {
        return [[0.0; 16]; N];
    };
    std::array::from_fn(|i| match arr.get(i) {
        Some(Value::Array(row)) => {
            std::array::from_fn(|j| row.get(j).and_then(Value::as_f64).unwrap_or(0.0) as f32)
        }
        _ => [0.0; 16],
    })
}

fn arg_param_overrides(args: &Value) -> Option<Vec<(u32, [f32; 4])>> {
    let count = arg_u32(args, "count") as usize;
    if count > 16 {
        return None;
    }
    let keys = args.get("params").and_then(Value::as_array);
    let vals = args.get("values").and_then(Value::as_array);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let k = match keys.and_then(|arr| arr.get(i)) {
            Some(Value::Number(n)) => n.as_u64().unwrap_or(0) as u32,
            Some(Value::String(s)) => cook::key(s),
            _ => 0,
        };
        let v = match vals.and_then(|arr| arr.get(i)) {
            Some(Value::Number(n)) => [n.as_f64().unwrap_or(0.0) as f32, 0.0, 0.0, 0.0],
            Some(Value::Bool(b)) => [u32::from(*b) as f32, 0.0, 0.0, 0.0],
            Some(Value::Array(row)) => {
                std::array::from_fn(|j| row.get(j).and_then(Value::as_f64).unwrap_or(0.0) as f32)
            }
            _ => [0.0; 4],
        };
        out.push((k, v));
    }
    Some(out)
}

fn reply_json(r: engine::Reply) -> Value {
    json!({"status": r.status, "handle": r.handle})
}

fn reconfigure_report_json(r: engine::transition::Report) -> Value {
    json!({
        "status": r.status,
        "reason": r.reason,
        "tick": r.tick,
        "failedHandle": r.failed_handle,
        "failedKey": r.failed_key,
        "keptInstances": r.kept_instances,
        "pausedInstances": r.paused_instances,
        "keptParameters": r.kept_parameters,
        "initializedParameters": r.initialized_parameters,
        "snappedParameters": r.snapped_parameters,
        "clearedParticles": r.cleared_particles,
        "clearedGroups": r.cleared_groups,
        "clearedChildRequests": r.cleared_child_requests,
        "cancelledBursts": r.cancelled_bursts,
        "cancelledBirths": r.cancelled_births
    })
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for VfxPlugin {
    fn id(&self) -> PluginId {
        "vfx"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        schema::is_project_active(project)
    }

    fn is_used(&self, project: &Project) -> bool {
        self.is_active(project) || schema::uses_engine_particles(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        schema::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let bundle = schema::compile_project_vfx(ctx.project)?;
        let mut entity_keys = BTreeMap::new();
        for e in &ctx.project.scene.entities {
            entity_keys.insert(cook::key(&e.id), e.id.clone());
        }

        let effective_slots = bundle
            .compiled
            .plan
            .total_slots()
            .max(bundle.config.budgets.max_slots);
        let mut budgets = bundle.config.budgets;
        budgets.max_slots = effective_slots;

        let mut runtime = engine::State::boxed_empty();
        runtime.ensure_slots(effective_slots as usize);
        for (idx, inst) in bundle.auto_instances.iter().enumerate() {
            let effect_key = inst.effect.as_deref().map(cook::key).unwrap_or(0);
            let owner_key = inst.owner.as_deref().map(cook::key).unwrap_or(0);
            let req = (idx as u32) + 1;
            let overrides: Vec<(u32, [f32; 4])> = inst
                .params
                .iter()
                .map(|(k, v)| {
                    let val = if let Some(n) = v.as_f64() {
                        [n as f32, 0.0, 0.0, 0.0]
                    } else if let Some(b) = v.as_bool() {
                        [u32::from(b) as f32, 0.0, 0.0, 0.0]
                    } else if let Some(arr) = v.as_array() {
                        std::array::from_fn(|j| {
                            arr.get(j).and_then(Value::as_f64).unwrap_or(0.0) as f32
                        })
                    } else {
                        [0.0; 4]
                    };
                    (cook::key(k), val)
                })
                .collect();
            let r = if inst.priority > 0 || !overrides.is_empty() {
                runtime.start_priority_slice(
                    &bundle.compiled.plan,
                    effect_key,
                    req,
                    inst.seed,
                    inst.position,
                    owner_key,
                    inst.priority,
                    &overrides,
                )
            } else {
                runtime.start(
                    &bundle.compiled.plan,
                    effect_key,
                    req,
                    inst.seed,
                    inst.position,
                    owner_key,
                )
            };
            if r.status == engine::ACCEPTED && (inst.reduced_flash || bundle.config.reduced_flash) {
                runtime.comfort(r.handle, true);
            }
        }

        let mut state = VfxState {
            tick: 0,
            world_seed: ctx.seed,
            config_hash: bundle.config_hash,
            budgets,
            plan: bundle.compiled.plan,
            previous_plan: None,
            presentation_code: bundle.compiled.presentation,
            surfaces_table: bundle.compiled.surfaces,
            bank: bundle.compiled.bank,
            emitter_names: bundle.compiled.emitter_names,
            param_slots: bundle.compiled.param_slots,
            entity_keys,
            runtime,
            prior_lamps: Vec::new(),
            active_lights: Vec::new(),
            packed_rows: Vec::new(),
            packed_extras: Vec::new(),
            packed_veils: Vec::new(),
            packed_display: Vec::new(),
        };
        state.rebuild_derived_outputs(&[]);
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VfxState>()
            .ok_or("pe-vfx state type mismatch")?;
        s.refresh_entity_keys(ctx.stage, ctx.physics, ctx.poses);

        let seconds = ctx.tick.saturating_sub(1) as f32 / world::HZ as f32;
        let terrain_fallback = world::plugin::services::TerrainWaterRef {
            terrain: &ctx.stage.terrain,
            water_y: ctx.stage.water_y,
        };
        let water_field: Option<&dyn WaterField> = ctx.water().or_else(|| {
            (ctx.stage.terrain.water != world::Water::Dry)
                .then_some(&terrain_fallback as &dyn WaterField)
        });
        if let Some(wf) = water_field {
            let handles: Vec<(u32, [f32; 3])> = s
                .runtime
                .active_instances()
                .map(|inst| (inst.handle, inst.position()))
                .collect();
            for (handle, pos) in handles {
                if let Some(sample) = wf.sample(Vec3::from_array(pos), seconds) {
                    let n = sample.normal.normalize_or_zero();
                    let surf = Surface {
                        tick: ctx.tick,
                        wet: 1,
                        point: [pos[0], sample.height, pos[2]],
                        normal: if n.length_squared() > 0.5 {
                            n.to_array()
                        } else {
                            [0.0, 1.0, 0.0]
                        },
                        velocity: sample.velocity.to_array(),
                    };
                    s.runtime.surface(handle, surf);
                }
            }
        }
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VfxState>()
            .ok_or("pe-vfx state type mismatch")?;
        s.refresh_entity_keys(ctx.stage, ctx.physics, ctx.poses);

        let mut ranked_prior: Vec<(usize, u32, f32)> = Vec::new();
        s.runtime.lamps(&s.plan, |rank, a, spec, _| {
            ranked_prior.push((rank, a.id, spec.lumens * a.tint[3]));
        });
        ranked_prior.sort_unstable_by_key(|&(rank, _, _)| rank);
        let prior_lamps: Vec<(u32, f32)> = ranked_prior
            .into_iter()
            .map(|(_, id, lumens)| (id, lumens))
            .collect();

        let mut env = WorldEnv::from_tick(ctx, &s.entity_keys, s.budgets.max_casts);
        s.runtime.step(&s.plan, ctx.tick, &mut env);
        if s.runtime.fault != 0 {
            return Err(format!("pe-vfx runtime fault code {}", s.runtime.fault));
        }
        s.tick = ctx.tick;
        s.rebuild_derived_outputs(&prior_lamps);
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VfxState>()
            .ok_or("pe-vfx state type mismatch")?;
        s.shift(delta);
        Ok(())
    }

    fn light_feed<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn LightFeed> {
        state
            .as_any()
            .downcast_ref::<VfxState>()
            .map(|s| s as &dyn LightFeed)
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &Carry,
    ) -> Result<()> {
        if !carry.extensions.contains("vfx") {
            return Ok(());
        }
        let src = prev
            .as_any()
            .downcast_ref::<VfxState>()
            .ok_or("pe-vfx carry source mismatch")?;
        let dst = next
            .as_any_mut()
            .downcast_mut::<VfxState>()
            .ok_or("pe-vfx carry destination mismatch")?;
        if src.config_hash == dst.config_hash {
            let frame = dst.runtime.frame;
            dst.restore(&src.snapshot())?;
            dst.runtime.frame = frame;
        }
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let reply_ret = json!({"type": "object", "properties": {"status": {"type": "integer"}, "handle": {"type": "integer"}}});
        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: VfxEmitterComponent::COMPONENT_NAME,
                    summary: VfxEmitterComponent::COMPONENT_SUMMARY,
                    schema: VfxEmitterComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: VfxSourceComponent::COMPONENT_NAME,
                    summary: VfxSourceComponent::COMPONENT_SUMMARY,
                    schema: VfxSourceComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: VfxDecalComponent::COMPONENT_NAME,
                    summary: VfxDecalComponent::COMPONENT_SUMMARY,
                    schema: VfxDecalComponent::component_schema(),
                },
            ],
            methods: vec![
                // 21 runtime commands (100% parity with manifest.json)
                ScriptMethodDesc::command("reconfigure", "Migrate live VFX instances cleanly across a compiled plan replacement.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::command("play", "Start a standalone VFX instance at a world position or entity owner.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("playSet", "Start a standalone VFX instance with initial parameter overrides.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("start", "Start a member effect instance from a composed library.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("startSet", "Start a member effect instance with initial parameter overrides.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("startPriority", "Start an effect instance with explicit priority (0..255) and initial parameter overrides.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("priority", "Update admission priority (0..255) for an active VFX instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("set", "Set a manual VFX parameter value on an active instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("choose", "Select a named enum/curve/gradient/asset choice on an active instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("burst", "Queue an explicit particle burst on a specific emitter.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("place", "Move a free VFX instance to a world position.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("attach", "Attach a VFX instance to an entity transform with a local offset.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("socket", "Attach a VFX instance to an animated entity bone/socket.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("skin", "Attach a VFX instance to a 4-bone weighted skinned surface point.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("detach", "Detach a VFX instance from its entity/socket/skin anchor.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("pause", "Pause simulation ticks for a VFX instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("resume", "Resume simulation ticks for a paused VFX instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("stop", "Stop a VFX instance (0=drain, 1=fade, 2=clear).", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("comfort", "Toggle reduced-flash comfort mode for an active VFX instance.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("quality", "Supply a deterministic reference-view quality score observation.", json!({"type": "object"}), reply_ret.clone()),
                ScriptMethodDesc::command("surface", "Submit a local water/contact tangent plane for an active instance.", json!({"type": "object"}), reply_ret),
                // 8 runtime queries (100% parity with manifest.json)
                ScriptMethodDesc::query("inspect", "Read lifecycle, transform, binding, quality, and priority state for an instance.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("value", "Read current/target parameter vector and selected choice key for an instance.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("receipt", "Read admission receipt for a play/start/burst request ID.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("queuedEvent", "Read a pending inter-emitter child event group on the committed tick.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("lightStats", "Read native VFX dynamic point light submission and suppression counts.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("stats", "Read cumulative and live emitter counters and bounding box metrics.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("particle", "Inspect a single live particle slot by emitter and live ring index.", json!({"type": "object"}), json!({"type": "object"})),
                ScriptMethodDesc::query("sample", "Evaluate closed-form analytic particle motion at a given age without stepping.", json!({"type": "object"}), json!({"type": "object"})),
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
            .downcast_ref::<VfxState>()
            .ok_or("pe-vfx state type mismatch")?;
        let p = &s.plan;
        let rt = &s.runtime;

        match method {
            "inspect" => {
                let h = arg_u32(args, "handle");
                let Some(v) = rt.inspect(h) else {
                    return Ok(json!({"status": engine::EXPIRED, "tick": rt.tick}));
                };
                let binding: u32 = if v.owner == 0 {
                    0
                } else if v.skin.attached() {
                    3
                } else if v.socket.part != 0 {
                    2
                } else {
                    1
                };
                Ok(json!({
                    "status": engine::ACCEPTED,
                    "tick": rt.tick,
                    "state": v.lifecycle(),
                    "effect": v.effect,
                    "ageTicks": v.ticks,
                    "live": v.live,
                    "pending": v.pending,
                    "position": v.current.position,
                    "speed": v.speed,
                    "distance": v.distance,
                    "attachmentStatus": v.attachment_status,
                    "surfaceTick": v.surface.tick,
                    "request": v.request,
                    "attachmentTick": v.attachment_tick,
                    "ownerKey": v.owner,
                    "binding": binding,
                    "tier": v.quality.tier,
                    "priority": v.quality.priority(),
                    "reducedFlash": u32::from(v.quality.reduced()),
                    "qualityScale": v.quality.multiplier,
                    "score": v.quality.score,
                    "qualityDropped": v.quality.denied,
                    "qualityChanges": v.quality.changes,
                }))
            }
            "value" => {
                let h = arg_u32(args, "handle");
                let Some(v) = rt.inspect(h) else {
                    return Ok(json!({"status": engine::EXPIRED, "tick": rt.tick}));
                };
                let Some(k) = engine::param(p, arg_u32(args, "param")) else {
                    return Ok(json!({"status": engine::REJECTED, "tick": rt.tick}));
                };
                if p.param_members[k] != v.effect {
                    return Ok(json!({"status": engine::REJECTED, "tick": rt.tick}));
                }
                let mut out = json!({
                    "status": engine::ACCEPTED,
                    "tick": rt.tick,
                    "value": v.params[k],
                    "target": v.targets[k],
                });
                if let Some(identity) = p.names(k).get(v.params[k][0] as usize) {
                    out["choice"] = json!(identity[0]);
                }
                Ok(out)
            }
            "receipt" => {
                let r = rt.receipt(arg_u32(args, "request"));
                Ok(json!({
                    "status": r.status,
                    "tick": rt.tick,
                    "handle": r.handle,
                    "kind": r.kind,
                    "emitter": r.emitter,
                    "requested": r.requested,
                    "admitted": r.admitted,
                    "dropped": r.dropped,
                    "appliedTick": r.applied_tick,
                }))
            }
            "queuedEvent" => {
                let groups = rt.queued();
                let Some(row) = rt.event(p, arg_u32(args, "index") as usize) else {
                    return Ok(json!({
                        "status": engine::MISSING,
                        "tick": rt.tick,
                        "version": 1u32,
                        "groups": groups,
                    }));
                };
                Ok(json!({
                    "status": engine::ACCEPTED,
                    "tick": rt.tick,
                    "version": 1u32,
                    "groups": groups,
                    "kind": row.kind,
                    "name": row.name,
                    "emittedTick": row.emitted,
                    "ordinal": row.ordinal,
                    "handle": row.handle,
                    "emitter": row.source,
                    "target": row.target,
                    "count": row.count,
                    "parent": row.parent,
                    "position": row.position,
                    "normal": row.normal,
                    "velocity": row.velocity,
                    "tint": row.tint,
                    "attributes": row.attributes,
                }))
            }
            "lightStats" => {
                let x = rt.lamps(p, |_, _, _, _| {});
                Ok(json!({
                    "status": engine::ACCEPTED,
                    "tick": rt.tick,
                    "submitted": x.submitted,
                    "suppressed": x.capacity + x.policy + x.dark + x.outside,
                    "overCapacity": x.capacity,
                    "policy": x.policy,
                    "dark": x.dark,
                    "outside": x.outside,
                }))
            }
            "stats" => {
                let Some(e) = engine::emitter(p, arg_u32(args, "emitter")) else {
                    return Ok(json!({"status": engine::REJECTED, "tick": rt.tick}));
                };
                let a = rt.stats(e);
                let mut m = serde_json::Map::new();
                m.insert("status".into(), json!(engine::ACCEPTED));
                m.insert("tick".into(), json!(rt.tick));
                m.insert("requested".into(), json!(a.requested));
                m.insert("admitted".into(), json!(a.admitted));
                m.insert("dropped".into(), json!(a.dropped));
                m.insert("queueDropped".into(), json!(a.queue_dropped));
                m.insert("birthLimited".into(), json!(a.birth_limited));
                m.insert("deaths".into(), json!(a.deaths));
                m.insert("contacts".into(), json!(a.contacts));
                m.insert("firstContacts".into(), json!(a.first_contacts));
                m.insert("childBirths".into(), json!(a.child_births));
                m.insert("live".into(), json!(a.live));
                m.insert("peak".into(), json!(a.peak));
                m.insert("boundsMin".into(), json!(a.bounds_min));
                m.insert("boundsMax".into(), json!(a.bounds_max));
                m.insert("minLife".into(), json!(a.min_life));
                m.insert("maxLife".into(), json!(a.max_life));
                m.insert("opacity".into(), json!(a.opacity));
                m.insert("rise".into(), json!(a.rise));
                m.insert("spread".into(), json!(a.spread));
                m.insert("minWidth".into(), json!(a.min_width));
                m.insert("maxWidth".into(), json!(a.max_width));
                m.insert("recycled".into(), json!(a.recycled));
                m.insert("queued".into(), json!(a.queued));
                m.insert("delivered".into(), json!(a.delivered));
                m.insert("missingAttachments".into(), json!(a.missing_attachments));
                m.insert("surfaceMisses".into(), json!(a.surface_misses));
                m.insert("sceneCasts".into(), json!(rt.scene_casts[e][0]));
                m.insert("castLimited".into(), json!(rt.scene_casts[e][1]));
                m.insert("qualityDropped".into(), json!(a.quality_dropped));
                m.insert("fieldMisses".into(), json!(a.field_misses));
                m.insert("customErrors".into(), json!(a.custom_errors));
                m.insert("invalidParticles".into(), json!(a.invalid_particles));
                m.insert("zeroOpacity".into(), json!(a.zero_opacity));
                m.insert("lastEventTick".into(), json!(a.last_event_tick));
                m.insert("lastDeliveryTick".into(), json!(a.last_delivery_tick));
                m.insert("lastContactTick".into(), json!(a.last_contact_tick));
                m.insert("lastChildTick".into(), json!(a.last_child_tick));
                m.insert("lastParent".into(), json!(a.last_parent));
                m.insert("lastContact".into(), json!(a.last_contact));
                m.insert("lastNormal".into(), json!(a.last_normal));
                m.insert("lastChild".into(), json!(a.last_child));
                Ok(Value::Object(m))
            }
            "particle" => {
                let Some(e) = engine::emitter(p, arg_u32(args, "emitter")) else {
                    return Ok(json!({"status": engine::REJECTED, "tick": rt.tick}));
                };
                let Some(a) = rt.particle(p, e, arg_u32(args, "index") as usize) else {
                    return Ok(json!({"status": engine::MISSING, "tick": rt.tick}));
                };
                let mut out = json!({
                    "status": engine::ACCEPTED,
                    "tick": rt.tick,
                    "id": a.id,
                    "ordinal": a.ordinal,
                    "handle": a.handle,
                    "parent": a.parent,
                    "born": a.born,
                    "position": a.body.position,
                    "previous": a.body.previous,
                    "velocity": a.body.velocity,
                    "origin": a.origin,
                    "age": a.body.age,
                    "life": a.body.life,
                    "width": a.width,
                    "stretch": a.stretch,
                    "rotation": a.body.rotation,
                    "tint": a.tint,
                    "attributes": a.body.attrs,
                    "flags": a.flags,
                });
                if let Some(v) = rt.inspect(a.handle) {
                    let em = &p.emitters[e];
                    out["fallback"] = json!(u32::from(v.quality.fallback(em)));
                    out["renderFlags"] = json!(v.quality.render(em));
                    out["drawOpacity"] = json!(v.quality.opacity(em, a));
                    out["drawTint"] = json!(v.quality.tint(em, a));
                    out["rateScale"] = json!(v.quality.rate(em));
                }
                Ok(out)
            }
            "sample" => {
                let Some(ei) = engine::emitter(p, arg_u32(args, "emitter")) else {
                    return Ok(json!({"status": engine::MISSING}));
                };
                match engine::sample_motion(
                    p,
                    ei,
                    arg_u32(args, "seed"),
                    arg_u32(args, "ordinal"),
                    arg_vec3(args, "position"),
                    arg_u32(args, "ageTicks"),
                ) {
                    Ok(a) => Ok(json!({
                        "status": engine::ACCEPTED,
                        "age": a.body.age,
                        "life": a.body.life,
                        "origin": a.origin,
                        "position": a.body.position,
                        "previous": a.body.previous,
                        "velocity": a.body.velocity,
                        "width": a.width,
                        "stretch": a.stretch,
                        "rotation": a.body.rotation,
                        "tint": a.tint,
                    })),
                    Err(engine::SampleError::Expired) => Ok(json!({"status": engine::EXPIRED})),
                    Err(fault) => {
                        let mut out = json!({"status": engine::REJECTED});
                        if let engine::SampleError::Module(i) = fault {
                            out["unsupportedAt"] = json!(i as u32 + 1);
                        }
                        Ok(out)
                    }
                }
            }
            _ => Err(format!("pe-vfx: unknown script query '{method}'")),
        }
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
            .downcast_mut::<VfxState>()
            .ok_or("pe-vfx state type mismatch")?;
        s.refresh_entity_keys(ctx.stage, ctx.physics, ctx.poses);

        match method {
            "reconfigure" => {
                let doc = if let Some(eff) = args.get("effect") {
                    eff.clone()
                } else if let Some(preset) = args.get("preset").and_then(Value::as_str) {
                    cook::preset_doc(preset)?
                } else if let Some(prev) = &s.previous_plan {
                    let report = s.runtime.reconfigure(prev, &s.plan);
                    return Ok(reconfigure_report_json(report));
                } else {
                    let report = engine::transition::Report::rejected(
                        s.runtime.tick,
                        engine::transition::NO_PREVIOUS_INPUT,
                        0,
                        0,
                    );
                    return Ok(reconfigure_report_json(report));
                };
                let compiled = cook::compile_doc(&doc, &cook::Files::new())?;
                let report = s.reconfigure_plan(compiled);
                Ok(reconfigure_report_json(report))
            }
            "startPriority" => {
                let owner = arg_u32(args, "owner");
                if owner != 0 {
                    let env = WorldEnv::from_tick(ctx, &s.entity_keys, s.budgets.max_casts);
                    if env.resolve_transform(owner).is_none() {
                        return Ok(json!({"status": engine::MISSING, "handle": 0}));
                    }
                }
                let Some(overrides) = arg_param_overrides(args) else {
                    return Ok(json!({"status": engine::REJECTED, "handle": 0}));
                };
                let r = s.runtime.start_priority_slice(
                    &s.plan,
                    arg_u32(args, "effect"),
                    arg_u32(args, "request"),
                    arg_u32(args, "seed"),
                    arg_vec3(args, "position"),
                    owner,
                    arg_u32(args, "priority"),
                    &overrides,
                );
                Ok(reply_json(r))
            }
            "play" | "playSet" | "start" | "startSet" => {
                let effect = if matches!(method, "start" | "startSet") {
                    arg_u32(args, "effect")
                } else {
                    0
                };
                let owner = arg_u32(args, "owner");
                if owner != 0 {
                    let env = WorldEnv::from_tick(ctx, &s.entity_keys, s.budgets.max_casts);
                    if env.resolve_transform(owner).is_none() {
                        return Ok(json!({"status": engine::MISSING, "handle": 0}));
                    }
                }
                let r = if matches!(method, "playSet" | "startSet") {
                    let Some(overrides) = arg_param_overrides(args) else {
                        return Ok(json!({"status": engine::REJECTED, "handle": 0}));
                    };
                    s.runtime.start_set_slice(
                        &s.plan,
                        effect,
                        arg_u32(args, "request"),
                        arg_u32(args, "seed"),
                        arg_vec3(args, "position"),
                        owner,
                        &overrides,
                    )
                } else {
                    s.runtime.start(
                        &s.plan,
                        effect,
                        arg_u32(args, "request"),
                        arg_u32(args, "seed"),
                        arg_vec3(args, "position"),
                        owner,
                    )
                };
                Ok(reply_json(r))
            }
            "choose" => {
                let r = s.runtime.choose(
                    &s.plan,
                    arg_u32(args, "handle"),
                    arg_u32(args, "param"),
                    arg_key_or_choice(args, "choice"),
                );
                Ok(reply_json(r))
            }
            "set" => {
                let r = s.runtime.set(
                    &s.plan,
                    arg_u32(args, "handle"),
                    arg_u32(args, "param"),
                    arg_vec4(args, "value"),
                );
                Ok(reply_json(r))
            }
            "burst" => {
                let r = s.runtime.burst(
                    &s.plan,
                    arg_u32(args, "handle"),
                    arg_u32(args, "request"),
                    arg_u32(args, "emitter"),
                    arg_u32(args, "count"),
                );
                Ok(reply_json(r))
            }
            "comfort" => {
                let r = s
                    .runtime
                    .comfort(arg_u32(args, "handle"), arg_u32(args, "reducedFlash") != 0);
                Ok(reply_json(r))
            }
            "priority" => {
                let r = s
                    .runtime
                    .priority(arg_u32(args, "handle"), arg_u32(args, "priority"));
                Ok(reply_json(r))
            }
            "quality" => {
                let def = Policy::default();
                let thresholds = if args.get("thresholds").is_some_and(|v| !v.is_null()) {
                    arg_vec3(args, "thresholds")
                } else {
                    def.thresholds
                };
                let rates = if args.get("rates").is_some_and(|v| !v.is_null()) {
                    arg_vec4(args, "rates")
                } else {
                    def.rates
                };
                let r = s.runtime.quality(
                    arg_u32(args, "handle"),
                    Policy {
                        pixels: arg_f32(args, "pixels", def.pixels),
                        distance: arg_f32(args, "distance", def.distance),
                        importance: arg_f32(args, "importance", def.importance),
                        cost: arg_f32(args, "cost", def.cost),
                        reference_distance: arg_f32(
                            args,
                            "referenceDistance",
                            def.reference_distance,
                        ),
                        thresholds,
                        hysteresis: arg_f32(args, "hysteresis", def.hysteresis),
                        rates,
                    },
                );
                Ok(reply_json(r))
            }
            "skin" => {
                let h = arg_u32(args, "handle");
                let owner = arg_u32(args, "owner");
                let skin = Skin {
                    nodes: arg_u32_array(args, "nodes"),
                    weights: arg_vec4(args, "weights"),
                    inverse_bind: arg_mat4_array(args, "inverseBind"),
                };
                let socket = Socket {
                    part: arg_u32(args, "part"),
                    asset: arg_u32(args, "asset"),
                    node: 0,
                    mesh_id: arg_u32_array(args, "meshId"),
                };
                if owner == 0 || socket.part == 0 || !skin.valid() {
                    return Ok(json!({"status": engine::REJECTED, "handle": 0}));
                }
                let mut env = WorldEnv::from_tick(ctx, &s.entity_keys, s.budgets.max_casts);
                if let Err(code) = engine::attachment(&mut env, owner, &socket, &skin) {
                    return Ok(json!({
                        "status": engine::MISSING,
                        "handle": h,
                        "attachmentStatus": code,
                    }));
                }
                let r = s
                    .runtime
                    .skin(h, owner, socket, skin, arg_vec3(args, "position"));
                Ok(reply_json(r))
            }
            "attach" | "socket" => {
                let h = arg_u32(args, "handle");
                let owner = arg_u32(args, "owner");
                let socket = if method == "socket" {
                    Socket {
                        part: arg_u32(args, "part"),
                        asset: arg_u32(args, "asset"),
                        node: arg_u32(args, "node"),
                        mesh_id: arg_u32_array(args, "meshId"),
                    }
                } else {
                    Socket::default()
                };
                if owner == 0 || (method == "socket" && socket.part == 0) {
                    return Ok(json!({"status": engine::REJECTED, "handle": 0}));
                }
                let mut env = WorldEnv::from_tick(ctx, &s.entity_keys, s.budgets.max_casts);
                if let Err(code) = env.anchor(owner, &socket) {
                    return Ok(json!({
                        "status": engine::MISSING,
                        "handle": h,
                        "attachmentStatus": code,
                    }));
                }
                let r = s.runtime.socket(h, owner, socket, arg_vec3(args, "offset"));
                Ok(reply_json(r))
            }
            "detach" => Ok(reply_json(s.runtime.detach(arg_u32(args, "handle")))),
            "place" => Ok(reply_json(
                s.runtime
                    .place(arg_u32(args, "handle"), arg_vec3(args, "position")),
            )),
            "pause" => Ok(reply_json(s.runtime.pause(arg_u32(args, "handle")))),
            "resume" => Ok(reply_json(s.runtime.resume(arg_u32(args, "handle")))),
            "stop" => Ok(reply_json(s.runtime.stop(
                &s.plan,
                arg_u32(args, "handle"),
                arg_u32(args, "mode"),
                arg_u32(args, "fadeTicks"),
            ))),
            "surface" => Ok(reply_json(s.runtime.surface(
                arg_u32(args, "handle"),
                Surface {
                    tick: arg_u32(args, "tick"),
                    wet: arg_u32(args, "wet"),
                    point: arg_vec3(args, "point"),
                    normal: arg_vec3(args, "normal"),
                    velocity: arg_vec3(args, "velocity"),
                },
            ))),
            _ => Err(format!("pe-vfx: unknown script command '{method}'")),
        }
    }
}
