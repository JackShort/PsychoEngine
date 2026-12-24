//! Unified simulation runtime (`VehiclesState` + `SimPlugin` + deterministic
//! binary `PEVH` snapshot/restore + full Psychoscript query/command API).

use crate::VehiclesPlugin;
use crate::contact;
use crate::ground::{self, GroundView, StepReport, sample_atmosphere, sample_water};
use crate::mass;
use crate::math::{
    BodySnapshot, Motion, Q, StepFrame, V, approach, norm_q, norm_v, sqrt_f32,
};
use crate::parts;
use crate::power;
use crate::schema::{
    DriveComponent, DriveEntry, DriveRuntime, GroundComponent, GroundEntry, GroundRuntime,
    MAX_PARTS, MAX_WHEELS, MassComponent, MassEntry, MassRuntime, PartsComponent,
    PartsEntry, PartsRuntime, RoadComponent, VehicleComponent, VehicleEntry, VehicleRuntime,
    VehiclesConfig, medium_provider, read_entity_component_raw,
};
use crate::signals;
use crate::tires;
use glam::Vec3;
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{BodyAction, BodyKind, Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEVH";
const SNAPSHOT_VERSION: u32 = 2;
/// Also has the pull on every vehicle. Written only when one has any, so that
/// the others keep their bytes.
const SNAPSHOT_PULLED: u32 = 3;
/// A change of speed in one tick that no load on a joint makes, in metres and
/// in radians per second. It was a crash, and does not come again.
const CRASH: f32 = 1.5;
const MAX_SNAPSHOT_ENTITIES: usize = world::budgets::SAFE_MAX_COUNT;

/// Complete deterministic runtime state for `pe-vehicles`.
#[derive(Clone, Debug)]
pub struct VehiclesState {
    // --- Authoritative state (serialized in canonical PEVH snapshot) ---
    pub tick: u32,
    pub world_seed: u32,
    pub config: VehiclesConfig,
    pub roads: BTreeMap<String, RoadComponent>,
    pub vehicles: BTreeMap<String, VehicleEntry>,

    // --- Derived deterministic caches (rebuilt on init/tick/restore) ---
    pub cached_wheels: usize,
    pub cached_parts: usize,
    pub cached_probes: usize,
    pub cached_fuel: u64,
}

impl VehiclesState {
    pub fn from_project(project: &Project, config: VehiclesConfig, seed: u32) -> Result<Self> {
        config.validate()?;
        let mut roads = config.roads.clone();
        let mut vehicles: BTreeMap<String, VehicleEntry> = BTreeMap::new();

        // 1. Seed vehicles from project-level `game.pluginConfigs["vehicles"].vehicles`.
        for (id, def) in &config.vehicles {
            vehicles.insert(
                id.clone(),
                VehicleEntry::new(
                    def.vehicle.clone(),
                    def.ground.clone(),
                    def.drive.clone(),
                    def.parts.clone(),
                    def.mass.clone(),
                ),
            );
        }

        // 2. Scan scene entities for `PluginData["vehicles.*"]` (with legacy `Extensions["vehicles"]` fallback).
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Road") {
                let comp: RoadComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} vehicles.Road: {e}", entity.id))?;
                comp.validate()?;
                roads.insert(entity.id.clone(), comp);
            }

            let veh_raw = read_entity_component_raw(entity, "Vehicle");
            let gnd_raw = read_entity_component_raw(entity, "Ground");
            let drv_raw = read_entity_component_raw(entity, "Drive");
            let prt_raw = read_entity_component_raw(entity, "Parts");
            let mas_raw = read_entity_component_raw(entity, "Mass");

            if veh_raw.is_none()
                && gnd_raw.is_none()
                && drv_raw.is_none()
                && prt_raw.is_none()
                && mas_raw.is_none()
            {
                continue;
            }

            let Some(v_raw) = veh_raw else {
                // Entity has ancillary vehicle components without Vehicle; merge into config-seeded vehicle if present.
                if let Some(existing) = vehicles.get_mut(&entity.id) {
                    if let Some(raw) = gnd_raw {
                        let g: GroundComponent = world::parse_json_value(raw)
                            .map_err(|e| format!("entity {} vehicles.Ground: {e}", entity.id))?;
                        g.validate(existing.vehicle.count as usize)?;
                        existing.ground = Some(GroundEntry::new_for_wheels(
                            g,
                            existing.vehicle.count as usize,
                        ));
                    }
                    if let Some(raw) = drv_raw {
                        let d: DriveComponent = world::parse_json_value(raw)
                            .map_err(|e| format!("entity {} vehicles.Drive: {e}", entity.id))?;
                        d.validate()?;
                        existing.drive = Some(DriveEntry::new(d));
                    }
                    if let Some(raw) = prt_raw {
                        let p: PartsComponent = world::parse_json_value(raw)
                            .map_err(|e| format!("entity {} vehicles.Parts: {e}", entity.id))?;
                        p.validate()?;
                        existing.parts = Some(PartsEntry::new(p));
                    }
                    if let Some(raw) = mas_raw {
                        let m: MassComponent = world::parse_json_value(raw)
                            .map_err(|e| format!("entity {} vehicles.Mass: {e}", entity.id))?;
                        m.validate(&entity.id)?;
                        existing.mass = Some(MassEntry::new(m));
                    }
                }
                continue;
            };

            let vehicle: VehicleComponent = world::parse_json_value(v_raw)
                .map_err(|e| format!("entity {} vehicles.Vehicle: {e}", entity.id))?;
            vehicle.validate()?;

            let ground = match gnd_raw {
                Some(raw) => {
                    let g: GroundComponent = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} vehicles.Ground: {e}", entity.id))?;
                    g.validate(vehicle.count as usize)?;
                    Some(g)
                }
                None => None,
            };
            let drive = match drv_raw {
                Some(raw) => {
                    let d: DriveComponent = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} vehicles.Drive: {e}", entity.id))?;
                    d.validate()?;
                    Some(d)
                }
                None => None,
            };
            let parts = match prt_raw {
                Some(raw) => {
                    let p: PartsComponent = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} vehicles.Parts: {e}", entity.id))?;
                    p.validate()?;
                    Some(p)
                }
                None => None,
            };
            let mass = match mas_raw {
                Some(raw) => {
                    let m: MassComponent = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} vehicles.Mass: {e}", entity.id))?;
                    m.validate(&entity.id)?;
                    Some(m)
                }
                None => None,
            };

            vehicles.insert(
                entity.id.clone(),
                VehicleEntry::new(vehicle, ground, drive, parts, mass),
            );
        }

        let mut state = Self {
            tick: 0,
            world_seed: seed,
            config,
            roads,
            vehicles,
            cached_wheels: 0,
            cached_parts: 0,
            cached_probes: 0,
            cached_fuel: 0,
        };
        state.rebuild_derived();
        Ok(state)
    }

    pub fn rebuild_derived(&mut self) {
        let mut wheels = 0usize;
        let mut parts_n = 0usize;
        let mut probes = 0usize;
        for entry in self.vehicles.values() {
            let w = entry.vehicle.count as usize;
            let (p, h) = entry
                .parts
                .as_ref()
                .map_or((0, 0), |pr| (pr.config.count as usize, pr.config.hover_count()));
            wheels += w;
            parts_n += p;
            probes += w + h;
        }
        self.cached_wheels = wheels;
        self.cached_parts = parts_n;
        self.cached_probes = probes;
        self.cached_fuel = (self.vehicles.len() as u64) * 22_500
            + (wheels as u64) * 12_500
            + (parts_n as u64) * 4_200;
    }

    fn check_budgets(&self) -> Result<()> {
        let b = &self.config.budgets;
        if self.vehicles.len() > b.max_vehicles {
            return Err(format!(
                "vehicles(10): active vehicle count {} exceeds budget {}",
                self.vehicles.len(),
                b.max_vehicles
            ));
        }
        for (id, entry) in &self.vehicles {
            if entry.vehicle.count as usize > b.max_wheels {
                return Err(format!(
                    "vehicles(12): vehicle {id} wheel count {} exceeds budget {}",
                    entry.vehicle.count, b.max_wheels
                ));
            }
            if let Some(p) = &entry.parts
                && p.config.count as usize > b.max_parts
            {
                return Err(format!(
                    "vehicles(13): vehicle {id} part count {} exceeds budget {}",
                    p.config.count, b.max_parts
                ));
            }
        }
        if self.cached_probes > b.max_probes {
            return Err(format!(
                "vehicles(14): active probe count {} exceeds budget {}",
                self.cached_probes, b.max_probes
            ));
        }
        if self.cached_fuel > b.max_fuel {
            return Err(format!(
                "vehicles(15): estimated demand {} exceeds budget {}",
                self.cached_fuel, b.max_fuel
            ));
        }
        Ok(())
    }
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (`PEVH`, v1)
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
    fn i32(&mut self, v: i32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u32s(&mut self, slice: &[u32]) {
        for &v in slice {
            self.u32(v);
        }
    }
    fn u32_vec(&mut self, slice: &[u32]) {
        self.u32(slice.len() as u32);
        self.u32s(slice);
    }
    fn bool_vec(&mut self, slice: &[bool]) {
        self.u32(slice.len() as u32);
        for &v in slice {
            self.bool(v);
        }
    }
    fn f32(&mut self, v: f32) {
        let bits = if v == 0.0 { 0u32 } else { v.to_bits() };
        self.u32(bits);
    }
    fn f32s(&mut self, slice: &[f32]) {
        for &v in slice {
            self.f32(v);
        }
    }
    fn f32_vec(&mut self, slice: &[f32]) {
        self.u32(slice.len() as u32);
        self.f32s(slice);
    }
    fn arr_vec<const K: usize>(&mut self, slice: &[[f32; K]]) {
        self.u32(slice.len() as u32);
        for row in slice {
            self.f32s(row);
        }
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
    fn opt_str(&mut self, s: &Option<String>) {
        match s {
            Some(text) => {
                self.bool(true);
                self.str(text);
            }
            None => self.bool(false),
        }
    }
    fn opt_str_vec(&mut self, slice: &[Option<String>]) {
        self.u32(slice.len() as u32);
        for item in slice {
            self.opt_str(item);
        }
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
            .ok_or_else(|| "vehicles snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated vehicles snapshot".into());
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
            other => Err(format!("invalid bool byte {other} in vehicles snapshot")),
        }
    }
    fn i32(&mut self) -> Result<i32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(i32::from_le_bytes(b))
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn u32_vec(&mut self, max_len: usize) -> Result<Vec<u32>> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("u32 vec exceeds limit in vehicles snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.u32()?);
        }
        Ok(out)
    }
    fn bool_vec(&mut self, max_len: usize) -> Result<Vec<bool>> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("bool vec exceeds limit in vehicles snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.bool()?);
        }
        Ok(out)
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in vehicles snapshot".into());
        }
        Ok(if v == 0.0 { 0.0 } else { v })
    }
    fn f32_array<const K: usize>(&mut self) -> Result<[f32; K]> {
        let mut out = [0.0; K];
        for slot in &mut out {
            *slot = self.f32()?;
        }
        Ok(out)
    }
    fn f32_vec(&mut self, max_len: usize) -> Result<Vec<f32>> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("f32 vec exceeds limit in vehicles snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.f32()?);
        }
        Ok(out)
    }
    fn arr_vec<const K: usize>(&mut self, max_len: usize) -> Result<Vec<[f32; K]>> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("array vec exceeds limit in vehicles snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.f32_array::<K>()?);
        }
        Ok(out)
    }
    fn string(&mut self, max_len: usize) -> Result<String> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("string exceeds limit in vehicles snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in vehicles snapshot: {e}"))
    }
    fn opt_string(&mut self, max_len: usize) -> Result<Option<String>> {
        if self.bool()? {
            Ok(Some(self.string(max_len)?))
        } else {
            Ok(None)
        }
    }
    fn opt_str_vec(&mut self, max_len: usize, max_str: usize) -> Result<Vec<Option<String>>> {
        let len = self.u32()? as usize;
        if len > max_len {
            return Err("opt string vec exceeds limit in vehicles snapshot".into());
        }
        let mut out = Vec::with_capacity(len.min(4096));
        for _ in 0..len {
            out.push(self.opt_string(max_str)?);
        }
        Ok(out)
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

impl PluginState for VehiclesState {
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
        let pulled = self.vehicles.values().any(|e| e.runtime.pull != [[0.0; 3]; 2]);
        w.u32(if pulled { SNAPSHOT_PULLED } else { SNAPSHOT_VERSION });
        w.u32(self.tick);
        w.u32(self.world_seed);

        // Config as canonical JSON.
        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        normalize_json_floats(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        // Roads (BTreeMap canonical order).
        w.u32(self.roads.len() as u32);
        for (id, r) in &self.roads {
            w.str(id);
            w.f32(r.grip);
            w.f32(r.rolling);
            w.f32s(&r.belt);
            w.bool(r.reaction);
            w.u32(r.material);
        }

        // Vehicles (BTreeMap canonical order).
        w.u32(self.vehicles.len() as u32);
        for (id, entry) in &self.vehicles {
            w.str(id);
            let vc = &entry.vehicle;
            w.u32(vc.count);
            w.bool(vc.sweep);
            w.u32(vc.mask);
            w.arr_vec(&vc.mounts);
            w.arr_vec(&vc.struts);
            w.arr_vec(&vc.rubber);
            w.arr_vec(&vc.roles);
            w.f32_vec(&vc.anti_roll);
            w.f32(vc.rebound);
            w.f32(vc.bump_stop);
            w.f32(vc.steer_limit);
            w.f32(vc.steer_rate);
            w.f32(vc.speed_fade);
            w.f32(vc.ackermann);
            w.f32(vc.motor_torque);
            w.f32(vc.power_kw);
            w.f32(vc.reduction);
            w.f32(vc.efficiency);
            w.f32(vc.rpm_limit);
            w.f32(vc.coupling);
            w.f32(vc.brake_torque);
            w.f32(vc.park_torque);
            w.f32(vc.traction);
            w.f32(vc.abs);
            w.f32(vc.stability);
            w.f32s(&vc.terrain);
            w.f32(vc.wet_loss);
            w.f32s(&vc.aero);
            w.u32(vc.owner);
            w.u32(vc.hold);
            w.f32s(&vc.controls);

            let rt = &entry.runtime;
            w.bool(rt.ready);
            w.f32(rt.rack);
            w.u32(rt.contacts);
            w.f32(rt.speed);
            w.f32(rt.lateral_speed);
            w.f32(rt.yaw_rate);
            w.f32(rt.motor_rpm);
            w.f32(rt.drive_kw);
            w.f32(rt.downforce);
            w.f32s(&rt.drag);
            w.arr_vec(&rt.wheels);
            w.arr_vec(&rt.forces);
            w.arr_vec(&rt.slip);
            w.arr_vec(&rt.torques);
            w.arr_vec(&rt.points);
            w.arr_vec(&rt.normals);
            w.u32_vec(&rt.support);
            w.u32_vec(&rt.material);
            w.arr_vec(&rt.contact_speed);
            w.u32(rt.pending_owner);
            w.u32(rt.handover_tick);
            w.u32(rt.input_tick);
            w.u32(rt.tick);
            w.u32(rt.result_tick);
            w.f32s(&rt.previous);
            w.f32s(&rt.acceleration);
            w.f32s(&rt.proper_g);
            w.f32s(&rt.rates);
            w.f32s(&rt.kinematics);
            w.f32s(&rt.landing);
            w.arr_vec(&rt.events);
            w.u32(rt.sequence);
            w.f32s(&rt.assisted);
            if pulled {
                w.f32s(&rt.pull[0]);
                w.f32s(&rt.pull[1]);
            }

            // Optional Ground
            match &entry.ground {
                None => w.bool(false),
                Some(g) => {
                    w.bool(true);
                    w.u32_vec(&g.config.ids);
                    w.u32(g.config.active);
                    w.bool_vec(&g.config.active_slots);
                    w.arr_vec(&g.config.axes);
                    w.f32_vec(&g.config.widths);
                    w.u32_vec(&g.config.groups);
                    w.f32s(&g.config.group_inputs);
                    w.u32_vec(&g.config.axle);
                    w.arr_vec(&g.config.curve);
                    w.f32_vec(&g.config.drive_scale);
                    w.f32_vec(&g.config.surface_wet);
                    w.f32s(&g.config.wind);
                    w.f32s(&g.config.ambient);
                    w.f32s(&g.config.aero_point);
                    w.f32s(&g.config.normal_area);

                    w.u32_vec(&g.runtime.detached);
                    w.arr_vec(&g.runtime.assistance);
                    w.f32_vec(&g.runtime.condition);
                    w.u32_vec(&g.runtime.contact_limit);
                    w.u32_vec(&g.runtime.wet_stamp);
                    w.u32_vec(&g.runtime.wet_source);
                    w.u32(g.runtime.wind_stamp);
                    w.u32(g.runtime.wind_source);
                }
            }

            // Optional Drive
            match &entry.drive {
                None => w.bool(false),
                Some(d) => {
                    w.bool(true);
                    w.u32(d.config.model);
                    w.bool(d.config.automatic);
                    w.arr_vec(&d.config.curve);
                    w.f32(d.config.idle_rpm);
                    w.f32(d.config.redline);
                    w.f32(d.config.inertia);
                    w.f32(d.config.engine_brake);
                    w.f32(d.config.clutch);
                    w.f32(d.config.capacity);
                    w.u32(d.config.gear_count);
                    w.i32(d.config.gear);
                    w.i32(d.config.pending_gear);
                    w.f32_vec(&d.config.ratios);
                    w.f32(d.config.reverse);
                    w.f32(d.config.final_drive);
                    w.f32(d.config.up_rpm);
                    w.f32(d.config.down_rpm);
                    w.u32(d.config.shift_ticks);
                    w.u32(d.config.lockout);
                    w.u32(d.config.differential);
                    w.f32(d.config.bias);
                    w.f32(d.config.top_speed);
                    w.f32(d.config.lateral_aid);
                    w.f32(d.config.yaw_aid);

                    w.f32(d.runtime.crank);
                    w.u32(d.runtime.remaining);
                    w.u32(d.runtime.next_shift);
                    w.f32(d.runtime.shaft);
                    w.f32(d.runtime.slip);
                    w.f32(d.runtime.engagement);
                    w.f32(d.runtime.engine_torque);
                    w.f32(d.runtime.axle_torque);
                    w.f32(d.runtime.phase);
                    w.arr_vec(&d.runtime.axles);
                }
            }

            // Optional Parts
            match &entry.parts {
                None => w.bool(false),
                Some(p) => {
                    w.bool(true);
                    w.u32(p.config.count);
                    w.u32_vec(&p.config.ids);
                    w.u32_vec(&p.config.kind);
                    w.arr_vec(&p.config.mounts);
                    w.arr_vec(&p.config.axes);
                    w.arr_vec(&p.config.up);
                    w.arr_vec(&p.config.tuning);
                    w.arr_vec(&p.config.extra);
                    w.arr_vec(&p.config.lift);
                    w.arr_vec(&p.config.drag);
                    w.arr_vec(&p.config.controls);
                    w.u32(p.config.owner);
                    w.f32s(&p.config.wind);
                    w.u32(p.config.mask);
                    w.u32(p.config.active);
                    w.bool_vec(&p.config.active_slots);
                    w.u32(p.config.hold);

                    w.u32_vec(&p.runtime.provider);
                    w.u32_vec(&p.runtime.stamp);
                    w.f32_vec(&p.runtime.height);
                    w.arr_vec(&p.runtime.flow);
                    w.f32_vec(&p.runtime.wetness);
                    w.arr_vec(&p.runtime.applied);
                    w.arr_vec(&p.runtime.force);
                    w.arr_vec(&p.runtime.moment);
                    w.arr_vec(&p.runtime.point);
                    w.arr_vec(&p.runtime.velocity);
                    w.arr_vec(&p.runtime.relative);
                    w.arr_vec(&p.runtime.motion);
                    w.arr_vec(&p.runtime.state);
                    w.u32_vec(&p.runtime.limit);
                    w.u32_vec(&p.runtime.source);
                    w.u32_vec(&p.runtime.source_tick);
                    w.u32_vec(&p.runtime.available);
                    w.u32_vec(&p.runtime.body);
                    w.u32(p.runtime.tick);
                    w.u32_vec(&p.runtime.detached);
                    w.u32_vec(&p.runtime.input_tick);
                }
            }

            // Optional Mass
            match &entry.mass {
                None => w.bool(false),
                Some(m) => {
                    w.bool(true);
                    w.u32(m.config.count);
                    w.f32s(&m.config.base);
                    w.f32s(&m.config.inertia);
                    w.u32(m.config.wheel_slot_offset);
                    w.u32_vec(&m.config.slots);
                    w.opt_str_vec(&m.config.free);
                    w.arr_vec(&m.config.solids);
                    w.arr_vec(&m.config.moments);
                    w.f32s(&m.config.fixed_products);
                    w.arr_vec(&m.config.products);

                    w.f32s(&m.runtime.current);
                    w.f32s(&m.runtime.current_inertia);
                    w.f32s(&m.runtime.current_principal);
                    w.f32s(&m.runtime.current_orientation);
                    w.f32s(&m.runtime.handoff_energy);
                    w.u32(m.runtime.handoff_tick);
                    w.u32(m.runtime.mask);
                    w.bool_vec(&m.runtime.attached);
                    w.u32(m.runtime.updated);
                }
            }
        }

        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-vehicles snapshot magic".into());
        }
        let ver = r.u32()?;
        if ver != SNAPSHOT_VERSION && ver != SNAPSHOT_PULLED {
            return Err(format!("unsupported pe-vehicles snapshot version {ver}"));
        }
        let tick = r.u32()?;
        let world_seed = r.u32()?;

        let cfg_len = r.u32()? as usize;
        if cfg_len > 64 * 1024 * 1024 {
            return Err("pe-vehicles snapshot config exceeds 64 MiB".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: VehiclesConfig = world::parse_json_slice(cfg_bytes)?;
        config.validate()?;

        let road_len = r.u32()? as usize;
        if road_len > MAX_SNAPSHOT_ENTITIES {
            return Err("pe-vehicles snapshot road count out of bounds".into());
        }
        let mut roads = BTreeMap::new();
        for _ in 0..road_len {
            let id = r.string(128)?;
            let road = RoadComponent {
                grip: r.f32()?,
                rolling: r.f32()?,
                belt: r.f32_array()?,
                reaction: r.bool()?,
                material: r.u32()?,
            };
            roads.insert(id, road);
        }

        let veh_len = r.u32()? as usize;
        if veh_len > MAX_SNAPSHOT_ENTITIES {
            return Err("pe-vehicles snapshot vehicle count out of bounds".into());
        }
        let mut vehicles = BTreeMap::new();
        for _ in 0..veh_len {
            let id = r.string(128)?;
            let vehicle = VehicleComponent {
                count: r.u32()?,
                sweep: r.bool()?,
                mask: r.u32()?,
                mounts: r.arr_vec::<4>(MAX_WHEELS)?,
                struts: r.arr_vec::<4>(MAX_WHEELS)?,
                rubber: r.arr_vec::<4>(MAX_WHEELS)?,
                roles: r.arr_vec::<4>(MAX_WHEELS)?,
                anti_roll: r.f32_vec(MAX_WHEELS)?,
                rebound: r.f32()?,
                bump_stop: r.f32()?,
                steer_limit: r.f32()?,
                steer_rate: r.f32()?,
                speed_fade: r.f32()?,
                ackermann: r.f32()?,
                motor_torque: r.f32()?,
                power_kw: r.f32()?,
                reduction: r.f32()?,
                efficiency: r.f32()?,
                rpm_limit: r.f32()?,
                coupling: r.f32()?,
                brake_torque: r.f32()?,
                park_torque: r.f32()?,
                traction: r.f32()?,
                abs: r.f32()?,
                stability: r.f32()?,
                terrain: r.f32_array::<2>()?,
                wet_loss: r.f32()?,
                aero: r.f32_array::<2>()?,
                owner: r.u32()?,
                hold: r.u32()?,
                controls: r.f32_array::<4>()?,
            };

            let runtime = VehicleRuntime {
                ready: r.bool()?,
                rack: r.f32()?,
                contacts: r.u32()?,
                speed: r.f32()?,
                lateral_speed: r.f32()?,
                yaw_rate: r.f32()?,
                motor_rpm: r.f32()?,
                drive_kw: r.f32()?,
                downforce: r.f32()?,
                drag: r.f32_array::<3>()?,
                wheels: r.arr_vec::<4>(MAX_WHEELS)?,
                forces: r.arr_vec::<4>(MAX_WHEELS)?,
                slip: r.arr_vec::<4>(MAX_WHEELS)?,
                torques: r.arr_vec::<4>(MAX_WHEELS)?,
                points: r.arr_vec::<3>(MAX_WHEELS)?,
                normals: r.arr_vec::<3>(MAX_WHEELS)?,
                support: r.u32_vec(MAX_WHEELS)?,
                material: r.u32_vec(MAX_WHEELS)?,
                contact_speed: r.arr_vec::<3>(MAX_WHEELS)?,
                pending_owner: r.u32()?,
                handover_tick: r.u32()?,
                input_tick: r.u32()?,
                tick: r.u32()?,
                result_tick: r.u32()?,
                previous: r.f32_array::<4>()?,
                acceleration: r.f32_array::<3>()?,
                proper_g: r.f32_array::<3>()?,
                rates: r.f32_array::<3>()?,
                kinematics: r.f32_array::<4>()?,
                landing: r.f32_array::<4>()?,
                events: r.arr_vec::<4>(MAX_WHEELS)?,
                sequence: r.u32()?,
                assisted: r.f32_array::<4>()?,
                pull: if ver == SNAPSHOT_PULLED {
                    [r.f32_array::<3>()?, r.f32_array::<3>()?]
                } else {
                    [[0.0; 3]; 2]
                },
                foreseen: None,
            };

            let ground = if r.bool()? {
                Some(GroundEntry {
                    config: GroundComponent {
                        ids: r.u32_vec(MAX_WHEELS)?,
                        active: r.u32()?,
                        active_slots: r.bool_vec(MAX_WHEELS)?,
                        axes: r.arr_vec::<3>(MAX_WHEELS)?,
                        widths: r.f32_vec(MAX_WHEELS)?,
                        groups: r.u32_vec(MAX_WHEELS)?,
                        group_inputs: r.f32_array::<3>()?,
                        axle: r.u32_vec(MAX_WHEELS)?,
                        curve: r.arr_vec::<4>(MAX_WHEELS)?,
                        drive_scale: r.f32_vec(MAX_WHEELS)?,
                        surface_wet: r.f32_vec(MAX_WHEELS)?,
                        wind: r.f32_array::<3>()?,
                        ambient: r.f32_array::<3>()?,
                        aero_point: r.f32_array::<3>()?,
                        normal_area: r.f32_array::<3>()?,
                    },
                    runtime: GroundRuntime {
                        detached: r.u32_vec(MAX_WHEELS)?,
                        assistance: r.arr_vec::<2>(MAX_WHEELS)?,
                        condition: r.f32_vec(MAX_WHEELS)?,
                        contact_limit: r.u32_vec(MAX_WHEELS)?,
                        wet_stamp: r.u32_vec(MAX_WHEELS)?,
                        wet_source: r.u32_vec(MAX_WHEELS)?,
                        wind_stamp: r.u32()?,
                        wind_source: r.u32()?,
                    },
                })
            } else {
                None
            };

            let drive = if r.bool()? {
                Some(DriveEntry {
                    config: DriveComponent {
                        model: r.u32()?,
                        automatic: r.bool()?,
                        curve: r.arr_vec::<2>(MAX_PARTS)?,
                        idle_rpm: r.f32()?,
                        redline: r.f32()?,
                        inertia: r.f32()?,
                        engine_brake: r.f32()?,
                        clutch: r.f32()?,
                        capacity: r.f32()?,
                        gear_count: r.u32()?,
                        gear: r.i32()?,
                        pending_gear: r.i32()?,
                        ratios: r.f32_vec(MAX_PARTS)?,
                        reverse: r.f32()?,
                        final_drive: r.f32()?,
                        up_rpm: r.f32()?,
                        down_rpm: r.f32()?,
                        shift_ticks: r.u32()?,
                        lockout: r.u32()?,
                        differential: r.u32()?,
                        bias: r.f32()?,
                        top_speed: r.f32()?,
                        lateral_aid: r.f32()?,
                        yaw_aid: r.f32()?,
                    },
                    runtime: DriveRuntime {
                        crank: r.f32()?,
                        remaining: r.u32()?,
                        next_shift: r.u32()?,
                        shaft: r.f32()?,
                        slip: r.f32()?,
                        engagement: r.f32()?,
                        engine_torque: r.f32()?,
                        axle_torque: r.f32()?,
                        phase: r.f32()?,
                        axles: r.arr_vec::<4>(MAX_WHEELS)?,
                    },
                })
            } else {
                None
            };

            let parts = if r.bool()? {
                Some(PartsEntry {
                    config: PartsComponent {
                        count: r.u32()?,
                        ids: r.u32_vec(MAX_PARTS)?,
                        kind: r.u32_vec(MAX_PARTS)?,
                        mounts: r.arr_vec::<3>(MAX_PARTS)?,
                        axes: r.arr_vec::<3>(MAX_PARTS)?,
                        up: r.arr_vec::<3>(MAX_PARTS)?,
                        tuning: r.arr_vec::<4>(MAX_PARTS)?,
                        extra: r.arr_vec::<4>(MAX_PARTS)?,
                        lift: r.arr_vec::<4>(MAX_PARTS)?,
                        drag: r.arr_vec::<4>(MAX_PARTS)?,
                        controls: r.arr_vec::<2>(MAX_PARTS)?,
                        owner: r.u32()?,
                        wind: r.f32_array::<3>()?,
                        mask: r.u32()?,
                        active: r.u32()?,
                        active_slots: r.bool_vec(MAX_PARTS)?,
                        hold: r.u32()?,
                    },
                    runtime: PartsRuntime {
                        provider: r.u32_vec(MAX_PARTS)?,
                        stamp: r.u32_vec(MAX_PARTS)?,
                        height: r.f32_vec(MAX_PARTS)?,
                        flow: r.arr_vec::<3>(MAX_PARTS)?,
                        wetness: r.f32_vec(MAX_PARTS)?,
                        applied: r.arr_vec::<2>(MAX_PARTS)?,
                        force: r.arr_vec::<3>(MAX_PARTS)?,
                        moment: r.arr_vec::<3>(MAX_PARTS)?,
                        point: r.arr_vec::<3>(MAX_PARTS)?,
                        velocity: r.arr_vec::<3>(MAX_PARTS)?,
                        relative: r.arr_vec::<3>(MAX_PARTS)?,
                        motion: r.arr_vec::<4>(MAX_PARTS)?,
                        state: r.arr_vec::<4>(MAX_PARTS)?,
                        limit: r.u32_vec(MAX_PARTS)?,
                        source: r.u32_vec(MAX_PARTS)?,
                        source_tick: r.u32_vec(MAX_PARTS)?,
                        available: r.u32_vec(MAX_PARTS)?,
                        body: r.u32_vec(MAX_PARTS)?,
                        tick: r.u32()?,
                        detached: r.u32_vec(MAX_PARTS)?,
                        input_tick: r.u32_vec(MAX_PARTS)?,
                    },
                })
            } else {
                None
            };

            let mass = if r.bool()? {
                let count = r.u32()?;
                let base = r.f32_array::<4>()?;
                let inertia = r.f32_array::<3>()?;
                let wheel_slot_offset = r.u32()?;
                let slots = r.u32_vec(MAX_PARTS)?;
                let free = r.opt_str_vec(MAX_PARTS, 128)?;
                let solids = r.arr_vec::<4>(MAX_PARTS)?;
                let moments = r.arr_vec::<3>(MAX_PARTS)?;
                let fixed_products = r.f32_array::<3>()?;
                let products = r.arr_vec::<3>(MAX_PARTS)?;
                Some(MassEntry {
                    config: MassComponent {
                        count,
                        base,
                        inertia,
                        wheel_slot_offset,
                        slots,
                        free,
                        solids,
                        moments,
                        fixed_products,
                        products,
                    },
                    runtime: MassRuntime {
                        current: r.f32_array::<4>()?,
                        current_inertia: r.f32_array::<3>()?,
                        current_principal: r.f32_array::<3>()?,
                        current_orientation: r.f32_array::<4>()?,
                        handoff_energy: r.f32_array::<4>()?,
                        handoff_tick: r.u32()?,
                        mask: r.u32()?,
                        attached: r.bool_vec(MAX_PARTS)?,
                        updated: r.u32()?,
                    },
                })
            } else {
                None
            };

            let mut entry = VehicleEntry {
                vehicle,
                runtime,
                ground,
                drive,
                parts,
                mass,
            };
            entry.ensure_len();
            vehicles.insert(id, entry);
        }

        if r.pos != r.data.len() {
            return Err("trailing bytes in pe-vehicles snapshot".into());
        }

        self.tick = tick;
        self.world_seed = world_seed;
        self.config = config;
        self.roads = roads;
        self.vehicles = vehicles;
        self.rebuild_derived();
        Ok(())
    }
}

// ============================================================================
// Per-Vehicle Pre-Physics Step
// ============================================================================

fn step_vehicle_pre(
    ctx: &mut TickCtx<'_>,
    cfg: &VehiclesConfig,
    road_components: &BTreeMap<String, RoadComponent>,
    entry: &mut VehicleEntry,
    mut body: BodySnapshot,
    frame: &StepFrame,
) -> Result<()> {
    entry.ensure_len();
    signals::advance_owner(entry, frame.tick);
    let count = entry.vehicle.count as usize;
    let ground = GroundView::from_entry(entry.ground.as_ref(), count, frame.tick);

    let mut roles = entry.vehicle.roles[..count].to_vec();
    for i in 0..count {
        if !ground.active[i] {
            roles[i] = [0.0; 4];
        }
    }

    if !ground.valid(count) || entry.vehicle.validate().is_err() {
        return Err(format!("vehicles(11): invalid vehicle or ground configuration on {}", body.id));
    }

    let distribution = mass::prepare(entry, &mut body, frame.tick, ctx.physics)?;
    let mut car = Motion::at_frame(&body, true, &distribution);

    parts::update(ctx, cfg, road_components, &body, &car, entry, frame)?;

    let mut out = StepReport::for_count(count);
    out.speed = -car.v.dot(car.axes.z_axis());
    out.lateral = car.v.dot(car.axes.x_axis());
    out.yaw = car.w.dot(car.axes.y_axis());

    let prior_rack = entry.runtime.rack;
    let fade = entry.vehicle.speed_fade;
    let scale = if fade > 0.0 {
        let ratio = out.speed / fade;
        1.0 / sqrt_f32(1.0 + ratio * ratio)
    } else {
        1.0
    };
    out.rack = approach(
        prior_rack,
        entry.vehicle.controls[1] * entry.vehicle.steer_limit * scale,
        entry.vehicle.steer_rate * frame.dt,
    );

    let aero_point = body.translation + car.axes.world(Vec3::from_array(ground.point));
    let (atmo_wind, body_wet) = sample_atmosphere(ctx, cfg, aero_point);

    let (mut wheels, mut roads, water_drags) = contact::probe(
        ctx,
        cfg,
        road_components,
        &body,
        &car,
        entry,
        &ground,
        &roles,
        frame,
        &mut out,
        body_wet,
    );

    // Aerodynamic drag + downforce with AtmosphereField / ambient / explicit wind.
    let wind = if ground.air != 0 {
        Vec3::from_array(ground.wind)
    } else {
        Vec3::from_array(ground.ambient) + atmo_wind
    };
    let velocity = if ground.air == medium_provider::VACUUM {
        Vec3::ZERO
    } else {
        car.at(aero_point) - wind
    };
    let air_speed = sqrt_f32(velocity.length_squared());
    let drag_k = (0.6125 * entry.vehicle.aero[0] * air_speed).min(0.9 * body.mass / frame.dt);
    let mut drag = -velocity * drag_k;
    let local = car.axes.local(velocity);
    let directional = Vec3::new(
        -0.6125 * ground.area[0] * local.x * local.x.abs(),
        -0.6125 * ground.area[1] * local.y * local.y.abs(),
        -0.6125 * ground.area[2] * local.z * local.z.abs(),
    );
    drag += car.axes.world(directional);
    let max_drag = (0.9 * body.mass * air_speed / frame.dt).min(5e7);
    let drag_mag = sqrt_f32(drag.length_squared());
    if drag_mag > max_drag && drag_mag > 0.0 {
        drag *= max_drag / drag_mag;
    }
    out.drag = drag.to_array();
    out.downforce = (0.6125 * entry.vehicle.aero[1] * local.z * local.z).min(20.0 * body.mass);
    let aero = drag - car.axes.y_axis() * out.downforce;

    if ground.present {
        ctx.physics.apply(
            &body.id,
            BodyAction::ForceAt {
                force: aero.to_array(),
                point: aero_point.to_array(),
            },
        )?;
    } else {
        ctx.physics
            .apply(&body.id, BodyAction::Force(aero.to_array()))?;
    }

    // Optional chassis-level WaterField hydrodynamic drag.
    let mut extra_force = Vec3::ZERO;
    if cfg.water_coupling.chassis_water_drag > 0.0
        && let Some((ws, _)) = sample_water(ctx, car.x)
        && ws.height > car.x.y
    {
        let v_rel = car.v - ws.velocity;
        let v_mag = sqrt_f32(v_rel.length_squared());
        if v_mag > 1e-4 {
            let rho = (ws.density * 1000.0).max(1.0);
            let raw = -v_rel * (0.5 * rho * cfg.water_coupling.chassis_water_drag * v_mag);
            let cap = (0.5 * body.mass * v_mag / frame.dt).min(5e7);
            let mag = sqrt_f32(raw.length_squared());
            let wf = if mag > cap { raw * (cap / mag) } else { raw };
            ctx.physics
                .apply(&body.id, BodyAction::Force(wf.to_array()))?;
            extra_force += wf;
        }
    }

    // Apply wading wheel hydrodynamic drag forces.
    for (pt, wf) in &water_drags {
        ctx.physics.apply(
            &body.id,
            BodyAction::ForceAt {
                force: wf.to_array(),
                point: pt.to_array(),
            },
        )?;
        car.impulse(*wf * frame.dt, *pt);
    }

    // Predict pre-contact velocity change from gravity + aero + chassis water drag.
    car.v += (frame.gravity * body.gravity_scale + (aero + extra_force) * car.inv_mass) * frame.dt;
    // Without the pull of a heavy load on a joint, the car seems to tip over it
    // in every tick. The tires would push against that, and it would roll away.
    let [push, turn] = entry.runtime.pull.map(Vec3::from_array);
    car.v += push;
    car.w += turn;

    if count > 0 {
        if !power::valid(entry) {
            return Err(format!("vehicles(31): invalid Drive configuration on {}", body.id));
        }
        let arcade = tires::solve(
            &mut car,
            &mut wheels,
            &mut roads,
            entry,
            &ground,
            &roles,
            frame,
            &mut out,
        );
        if let Some(f) = arcade.force {
            ctx.physics
                .apply(&body.id, BodyAction::Force(f.to_array()))?;
        }
        if let Some(t) = arcade.torque {
            ctx.physics
                .apply(&body.id, BodyAction::Torque(t.to_array()))?;
        }
    }

    for wheel in &wheels[..count] {
        if wheel.load <= 0.0 {
            continue;
        }
        let tangent = wheel.fwd * (wheel.jx / frame.dt) + wheel.right * (wheel.jy / frame.dt);
        let force = wheel.normal * wheel.load + tangent;
        ctx.physics.apply(
            &body.id,
            BodyAction::ForceAt {
                force: force.to_array(),
                point: wheel.point.to_array(),
            },
        )?;
        let road = &roads[wheel.road];
        if road.motion.inv_mass > 0.0
            && let Some(road_id) = road.entity_id.as_deref()
        {
            ctx.physics.apply(
                road_id,
                BodyAction::ForceAt {
                    force: (-force).to_array(),
                    point: wheel.point.to_array(),
                },
            )?;
        }
    }

    signals::pre(entry, &body, frame, &out, &ground.ids);
    out.store_into(entry);
    entry.runtime.foreseen = Some([(car.v - push).to_array(), (car.w - turn).to_array()]);
    Ok(())
}

// ============================================================================
// Command Helpers
// ============================================================================

fn ack_json(code: u32, tick: u32) -> Value {
    json!({
        "accepted": code == 0,
        "code": code,
        "tick": tick,
    })
}

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_u32(args: &Value, key: &str, default: u32) -> Result<u32> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("expected u32 for {key}")),
    }
}

fn arg_i32(args: &Value, key: &str, default: i32) -> Result<i32> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| format!("expected i32 for {key}")),
    }
}

fn arg_f32(args: &Value, key: &str, default: f32) -> Result<f32> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let f = v
                .as_f64()
                .ok_or_else(|| format!("expected number for {key}"))? as f32;
            if !f.is_finite() {
                return Err(format!("non-finite number for {key}"));
            }
            Ok(f)
        }
    }
}

fn arg_bool(args: &Value, key: &str, default: bool) -> Result<bool> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        _ => Err(format!("expected boolean for {key}")),
    }
}

fn arg_vec2(args: &Value, key: &str, default: [f32; 2]) -> Result<[f32; 2]> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => world::parse_json_value(v).map_err(|e| format!("invalid vec2 {key}: {e}")),
    }
}

fn arg_vec3(args: &Value, key: &str, default: V) -> Result<V> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => world::parse_json_value(v).map_err(|e| format!("invalid vec3 {key}: {e}")),
    }
}

fn arg_vec4(args: &Value, key: &str, default: Q) -> Result<Q> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => world::parse_json_value(v).map_err(|e| format!("invalid vec4 {key}: {e}")),
    }
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for VehiclesPlugin {
    fn id(&self) -> PluginId {
        "vehicles"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        match project.game.plugin_configs.get("vehicles") {
            Some(Value::Bool(false)) => return false,
            Some(Value::Object(map)) if map.get("enabled") == Some(&Value::Bool(false)) => {
                return false;
            }
            Some(_) => return true,
            None => {}
        }
        project.scene.entities.iter().any(|e| {
            e.components
                .plugin_data
                .keys()
                .any(|k| k.starts_with("vehicles."))
        })
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        VehiclesConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = if ctx.config.is_null() {
            VehiclesConfig::from_project(ctx.project)?.unwrap_or_default()
        } else {
            VehiclesConfig::from_value(ctx.config)?
        };
        let state = VehiclesState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let vs = state
            .as_any_mut()
            .downcast_mut::<VehiclesState>()
            .ok_or("invalid VehiclesState")?;
        vs.tick = ctx.tick;
        vs.rebuild_derived();
        vs.check_budgets()?;

        let frame = StepFrame {
            tick: ctx.tick,
            dt: ctx.dt,
            gravity: Vec3::from_array(ctx.physics.config().effective_gravity()),
        };

        let cfg = vs.config.clone();
        let roads = vs.roads.clone();
        let ids: Vec<String> = vs.vehicles.keys().cloned().collect();

        for id in ids {
            let Some(body) = BodySnapshot::from_physics(ctx.physics, &id) else {
                continue;
            };
            if !body.enabled || body.kind != BodyKind::Dynamic {
                continue;
            }
            let Some(entry) = vs.vehicles.get_mut(&id) else {
                continue;
            };
            step_vehicle_pre(ctx, &cfg, &roads, entry, body, &frame)?;
        }
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let vs = state
            .as_any_mut()
            .downcast_mut::<VehiclesState>()
            .ok_or("invalid VehiclesState")?;
        vs.tick = ctx.tick;

        let frame = StepFrame {
            tick: ctx.tick,
            dt: ctx.dt,
            gravity: Vec3::from_array(ctx.physics.config().effective_gravity()),
        };

        // Only a joint pulls all the time. What a car runs into does not.
        let joints = ctx.physics.config().joints.iter().filter(|j| j.enabled && !vs.vehicles.is_empty());
        let tied: BTreeSet<&str> = joints.flat_map(|j| [j.a.as_str(), j.b.as_str()]).collect();
        let ids: Vec<String> = vs.vehicles.keys().cloned().collect();
        for id in ids {
            let foreseen = vs.vehicles.get_mut(&id).and_then(|e| {
                e.runtime.pull = [[0.0; 3]; 2];
                e.runtime.foreseen.take()
            });
            let Some(body) = BodySnapshot::from_physics(ctx.physics, &id) else {
                continue;
            };
            if !body.enabled || body.kind != BodyKind::Dynamic {
                continue;
            }
            if let Some(entry) = vs.vehicles.get_mut(&id) {
                if let Some([v, w]) = foreseen.filter(|_| tied.contains(id.as_str())) {
                    let pull = [body.velocity - Vec3::from_array(v), body.angular_velocity - Vec3::from_array(w)];
                    if pull.iter().all(|p| p.length_squared() < CRASH * CRASH) {
                        entry.runtime.pull = pull.map(|p| norm_v(p.to_array()));
                    }
                }
                signals::post(entry, &body, &frame);
            }
        }
        Ok(())
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let vehicles = state
            .as_any_mut()
            .downcast_mut::<VehiclesState>()
            .ok_or("invalid VehiclesState")?;
        for entry in vehicles.vehicles.values_mut() {
            let wheels = &mut entry.runtime;
            for (point, normal) in wheels.points.iter_mut().zip(&wheels.normals) {
                // A wheel in the air has neither.
                if *normal != [0.0; 3] {
                    shift_place(point, delta);
                }
            }
            let Some(parts) = &mut entry.parts else {
                continue;
            };
            let count = (parts.config.count as usize).min(parts.runtime.point.len());
            if parts.runtime.tick != 0 {
                for point in &mut parts.runtime.point[..count] {
                    shift_place(point, delta);
                }
            }
            for (height, &provider) in parts.runtime.height.iter_mut().zip(&parts.runtime.provider) {
                if provider != 0 {
                    *height += delta[1];
                }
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
        let (Some(old), Some(new)) = (
            prev.as_any().downcast_ref::<VehiclesState>(),
            next.as_any_mut().downcast_mut::<VehiclesState>(),
        ) else {
            return Ok(());
        };
        if carry.extensions.contains("vehicles") {
            new.config = old.config.clone();
        }
        for id in &carry.entities {
            if let Some(v) = old.vehicles.get(id) {
                new.vehicles.insert(id.clone(), v.clone());
            }
            if let Some(r) = old.roads.get(id) {
                new.roads.insert(id.clone(), *r);
            }
        }
        new.rebuild_derived();
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let vec2 = json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
        let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let vec4 = json!({"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4});
        let entity = json!({"type": "string"});
        let owner = json!({"type": "integer", "minimum": 1, "maximum": 16777215});
        let part_id = json!({"type": "integer", "minimum": 1, "maximum": 16777215});
        let ack = json!({
            "type": "object",
            "required": ["accepted", "code", "tick"],
            "properties": {
                "accepted": {"type": "boolean"},
                "code": {"type": "integer"},
                "tick": {"type": "integer"}
            }
        });
        let wheel_result = json!({
            "type": "object",
            "properties": {
                "state": vec4,
                "force": vec4,
                "slip": vec4,
                "torque": vec4,
                "point": vec3,
                "normal": vec3,
                "support": {"type": "integer"},
                "material": {"type": "integer"},
                "contactSpeed": vec3,
                "id": {"type": "integer"},
                "tick": {"type": "integer"},
                "airborne": {"type": "boolean"},
                "wetness": {"type": "number"},
                "assist": vec2,
                "contactLimit": {"type": "integer"},
                "active": {"type": "boolean"},
                "found": {"type": "boolean"},
                "loaded": {"type": "boolean"},
                "grip": {"type": "number"},
                "provider": {"type": "integer"},
                "stamp": {"type": "integer"}
            }
        });

        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: VehicleComponent::COMPONENT_NAME,
                    summary: VehicleComponent::COMPONENT_SUMMARY,
                    schema: VehicleComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: GroundComponent::COMPONENT_NAME,
                    summary: GroundComponent::COMPONENT_SUMMARY,
                    schema: GroundComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: DriveComponent::COMPONENT_NAME,
                    summary: DriveComponent::COMPONENT_SUMMARY,
                    schema: DriveComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: PartsComponent::COMPONENT_NAME,
                    summary: PartsComponent::COMPONENT_SUMMARY,
                    schema: PartsComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: RoadComponent::COMPONENT_NAME,
                    summary: RoadComponent::COMPONENT_SUMMARY,
                    schema: RoadComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: MassComponent::COMPONENT_NAME,
                    summary: MassComponent::COMPONENT_SUMMARY,
                    schema: MassComponent::component_schema(),
                },
            ],
            methods: vec![
                ScriptMethodDesc::command(
                    "drive",
                    "Set throttle, steering, service brake, and parking brake inputs on a vehicle.",
                    json!({
                        "type": "object",
                        "required": ["target"],
                        "properties": {
                            "target": entity,
                            "throttle": {"type": "number", "minimum": -1, "maximum": 1},
                            "steer": {"type": "number", "minimum": -1, "maximum": 1},
                            "brake": {"type": "number", "minimum": 0, "maximum": 1},
                            "park": {"type": "number", "minimum": 0, "maximum": 1},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "reset",
                    "Clear controls, steering rack, powertrain timers, and actuator histories on a vehicle.",
                    json!({
                        "type": "object",
                        "required": ["target"],
                        "properties": {
                            "target": entity,
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "fleet",
                    "Atomically preflight and submit driving inputs for a batch of unique vehicles.",
                    json!({
                        "type": "object",
                        "required": ["count", "targets", "inputs"],
                        "properties": {
                            "count": {"type": "integer", "minimum": 1},
                            "targets": {"type": "array", "items": {"type": ["string", "null"]}},
                            "inputs": {"type": "array", "items": vec4},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "shift",
                    "Request a gear change (-1 reverse, 0 neutral, 1..=gearCount forward).",
                    json!({
                        "type": "object",
                        "required": ["target", "gear"],
                        "properties": {
                            "target": entity,
                            "gear": {"type": "integer", "minimum": -1},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setAssists",
                    "Update ABS, traction control, and stability control strengths (negative leaves unchanged).",
                    json!({
                        "type": "object",
                        "required": ["target"],
                        "properties": {
                            "target": entity,
                            "abs": {"type": "number", "minimum": -1, "maximum": 1},
                            "traction": {"type": "number", "minimum": -1, "maximum": 1},
                            "stability": {"type": "number", "minimum": -1, "maximum": 1},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setGroup",
                    "Set steering input for an independent wheel steering group (1..=3).",
                    json!({
                        "type": "object",
                        "required": ["target", "group"],
                        "properties": {
                            "target": entity,
                            "group": {"type": "integer", "minimum": 1, "maximum": 3},
                            "steer": {"type": "number", "minimum": -1, "maximum": 1},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "handover",
                    "Schedule control authority transfer to a new owner ID at an absolute tick.",
                    json!({
                        "type": "object",
                        "required": ["target", "to", "at"],
                        "properties": {
                            "target": entity,
                            "owner": owner,
                            "to": owner,
                            "at": {"type": "integer", "minimum": 0}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setInputs",
                    "Set [primary, vector] control inputs for a single modular part by numeric ID.",
                    json!({
                        "type": "object",
                        "required": ["target", "id", "value"],
                        "properties": {
                            "target": entity,
                            "id": part_id,
                            "value": vec2,
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setChannels",
                    "Batch-update modular part control channels selected by a bitmask.",
                    json!({
                        "type": "object",
                        "required": ["target", "mask", "values"],
                        "properties": {
                            "target": entity,
                            "mask": {"type": "integer", "minimum": 1},
                            "values": {"type": "array", "items": vec2},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setMedium",
                    "Supply an explicit air, water, or vacuum medium sample for wheels or modular parts.",
                    json!({
                        "type": "object",
                        "required": ["target", "stamp"],
                        "properties": {
                            "target": entity,
                            "id": {"type": "integer", "minimum": 0, "maximum": 16777215},
                            "provider": {"type": "integer", "minimum": 0, "maximum": 5},
                            "stamp": {"type": "integer", "minimum": 0},
                            "height": {"type": "number", "minimum": -100000, "maximum": 100000},
                            "velocity": vec3,
                            "wetness": {"type": "number", "minimum": 0, "maximum": 1},
                            "water": {"type": "boolean"},
                            "wheel": {"type": "boolean"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "activate",
                    "Re-activate a previously detached or inactive wheel or modular part by ID.",
                    json!({
                        "type": "object",
                        "required": ["target", "id"],
                        "properties": {
                            "target": entity,
                            "id": part_id,
                            "wheel": {"type": "boolean"},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "detach",
                    "Detach an active wheel or modular part by numeric ID.",
                    json!({
                        "type": "object",
                        "required": ["target", "id"],
                        "properties": {
                            "target": entity,
                            "id": part_id,
                            "wheel": {"type": "boolean"},
                            "owner": owner
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "tune",
                    "Live-retune a mutable 4-vector parameter (field 1..=3) on an active wheel or part.",
                    json!({
                        "type": "object",
                        "required": ["target", "id", "field", "value"],
                        "properties": {
                            "target": entity,
                            "id": part_id,
                            "wheel": {"type": "boolean"},
                            "field": {"type": "integer", "minimum": 1, "maximum": 3},
                            "value": vec4,
                            "owner": owner
                        }
                    }),
                    ack,
                ),
                ScriptMethodDesc::query(
                    "telemetry",
                    "Read chassis speed, kinematics, proper-G, steering rack, powertrain, and assist telemetry.",
                    json!({
                        "type": "object",
                        "required": ["target"],
                        "properties": { "target": entity }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "speed": {"type": "number"},
                            "lateralSpeed": {"type": "number"},
                            "yawRate": {"type": "number"},
                            "rack": {"type": "number"},
                            "contacts": {"type": "integer"},
                            "motorRPM": {"type": "number"},
                            "driveKW": {"type": "number"},
                            "downforce": {"type": "number"},
                            "drag": vec3,
                            "tick": {"type": "integer"},
                            "resultTick": {"type": "integer"},
                            "magnitude": {"type": "number"},
                            "signedSpeed": {"type": "number"},
                            "acceleration": vec3,
                            "properG": vec3,
                            "rates": vec3,
                            "radius": {"type": "number"},
                            "turning": {"type": "boolean"},
                            "airtime": {"type": "number"},
                            "landingImpulse": {"type": "number"},
                            "owner": {"type": "integer"},
                            "requested": vec4,
                            "assisted": vec4,
                            "rpmAvailable": {"type": "boolean"},
                            "gear": {"type": "integer"},
                            "pendingGear": {"type": "integer"},
                            "shiftPhase": {"type": "number"},
                            "clutchSlip": {"type": "number"},
                            "shaft": {"type": "number"},
                            "engagement": {"type": "number"},
                            "engineTorque": {"type": "number"},
                            "axleTorque": {"type": "number"},
                            "model": {"type": "integer"},
                            "automatic": {"type": "boolean"},
                            "sequence": {"type": "integer"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "wheel",
                    "Inspect one wheel slot by index on a vehicle.",
                    json!({
                        "type": "object",
                        "required": ["target", "index"],
                        "properties": {
                            "target": entity,
                            "index": {"type": "integer", "minimum": 0}
                        }
                    }),
                    wheel_result.clone(),
                ),
                ScriptMethodDesc::query(
                    "wheelById",
                    "Inspect one wheel on a vehicle by its stable numeric ID.",
                    json!({
                        "type": "object",
                        "required": ["target", "id"],
                        "properties": {
                            "target": entity,
                            "id": part_id
                        }
                    }),
                    wheel_result,
                ),
                ScriptMethodDesc::query(
                    "part",
                    "Inspect one modular thruster, aerofoil, propeller, rudder, or hover cushion by numeric ID.",
                    json!({
                        "type": "object",
                        "required": ["target", "id"],
                        "properties": {
                            "target": entity,
                            "id": part_id
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "found": {"type": "boolean"},
                            "id": {"type": "integer"},
                            "kind": {"type": "integer"},
                            "active": {"type": "boolean"},
                            "available": {"type": "boolean"},
                            "provider": {"type": "integer"},
                            "stamp": {"type": "integer"},
                            "tick": {"type": "integer"},
                            "force": vec3,
                            "point": vec3,
                            "moment": vec3,
                            "velocity": vec3,
                            "relative": vec3,
                            "control": vec2,
                            "requested": vec2,
                            "angle": {"type": "number"},
                            "speed": {"type": "number"},
                            "immersion": {"type": "number"},
                            "attack": {"type": "number"},
                            "stall": {"type": "boolean"},
                            "thrust": {"type": "number"},
                            "spin": {"type": "number"},
                            "limit": {"type": "integer"},
                            "support": {"type": "integer"},
                            "clearance": {"type": "number"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "events",
                    "Page one event after a sequence cursor from the vehicle's event ring buffer.",
                    json!({
                        "type": "object",
                        "required": ["target"],
                        "properties": {
                            "target": entity,
                            "after": {"type": "integer", "minimum": 0}
                        }
                    }),
                    json!({
                        "type": "object",
                        "properties": {
                            "found": {"type": "boolean"},
                            "sequence": {"type": "integer"},
                            "id": {"type": "integer"},
                            "kind": {"type": "integer"},
                            "tick": {"type": "integer"},
                            "more": {"type": "boolean"},
                            "truncated": {"type": "boolean"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "budget",
                    "Inspect active vehicle, wheel, part, and probe counts against configured budgets.",
                    json!({"type": "object"}),
                    json!({
                        "type": "object",
                        "properties": {
                            "tick": {"type": "integer"},
                            "vehicles": {"type": "integer"},
                            "parts": {"type": "integer"},
                            "wheels": {"type": "integer"},
                            "probes": {"type": "integer"},
                            "maxVehicles": {"type": "integer"},
                            "maxParts": {"type": "integer"},
                            "maxWheels": {"type": "integer"},
                            "maxProbes": {"type": "integer"},
                            "estimatedFuel": {"type": "integer"},
                            "withinBounds": {"type": "boolean"}
                        }
                    }),
                ),
                ScriptMethodDesc::query(
                    "component",
                    "Read a full typed vehicle component snapshot (Vehicle, Ground, Drive, Parts, Road, or Mass).",
                    json!({
                        "type": "object",
                        "required": ["target", "component"],
                        "properties": {
                            "target": entity,
                            "component": {
                                "type": "string",
                                "enum": ["Vehicle", "Ground", "Drive", "Parts", "Road", "Mass"]
                            }
                        }
                    }),
                    json!({"type": ["object", "null"]}),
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
        let vs = state
            .as_any()
            .downcast_ref::<VehiclesState>()
            .ok_or("invalid VehiclesState")?;
        match method {
            "budget" => Ok(signals::budget_query_json(&vs.vehicles, &vs.config, ctx.tick)),
            "telemetry" => {
                let target = arg_str(args, "target").ok_or("vehicles.telemetry requires target")?;
                let entry = vs
                    .vehicles
                    .get(target)
                    .ok_or_else(|| format!("unknown vehicle {target}"))?;
                Ok(signals::telemetry_query_json(entry))
            }
            "wheel" => {
                let target = arg_str(args, "target").ok_or("vehicles.wheel requires target")?;
                let index = arg_u32(args, "index", 0)?;
                let entry = vs
                    .vehicles
                    .get(target)
                    .ok_or_else(|| format!("unknown vehicle {target}"))?;
                Ok(ground::wheel_query_json(entry, false, index))
            }
            "wheelById" => {
                let target = arg_str(args, "target").ok_or("vehicles.wheelById requires target")?;
                let id = arg_u32(args, "id", 0)?;
                let entry = vs
                    .vehicles
                    .get(target)
                    .ok_or_else(|| format!("unknown vehicle {target}"))?;
                Ok(ground::wheel_query_json(entry, true, id))
            }
            "part" => {
                let target = arg_str(args, "target").ok_or("vehicles.part requires target")?;
                let id = arg_u32(args, "id", 0)?;
                let entry = vs
                    .vehicles
                    .get(target)
                    .ok_or_else(|| format!("unknown vehicle {target}"))?;
                Ok(parts::part_query_json(entry, id))
            }
            "events" => {
                let target = arg_str(args, "target").ok_or("vehicles.events requires target")?;
                let after = arg_u32(args, "after", 0)?;
                let entry = vs
                    .vehicles
                    .get(target)
                    .ok_or_else(|| format!("unknown vehicle {target}"))?;
                Ok(signals::events_query_json(entry, after))
            }
            "component" => {
                let target = arg_str(args, "target").ok_or("vehicles.component requires target")?;
                let comp =
                    arg_str(args, "component").ok_or("vehicles.component requires component")?;
                match comp {
                    "Road" => Ok(vs
                        .roads
                        .get(target)
                        .map(|r| serde_json::to_value(r).unwrap_or(Value::Null))
                        .unwrap_or(Value::Null)),
                    other => {
                        let Some(entry) = vs.vehicles.get(target) else {
                            return Ok(Value::Null);
                        };
                        Ok(match other {
                            "Vehicle" => entry.to_vehicle_json(),
                            "Ground" => entry
                                .ground
                                .as_ref()
                                .map_or(Value::Null, GroundEntry::to_component_json),
                            "Drive" => entry
                                .drive
                                .as_ref()
                                .map_or(Value::Null, DriveEntry::to_component_json),
                            "Parts" => entry
                                .parts
                                .as_ref()
                                .map_or(Value::Null, PartsEntry::to_component_json),
                            "Mass" => entry
                                .mass
                                .as_ref()
                                .map_or(Value::Null, MassEntry::to_component_json),
                            _ => return Err(format!("unknown vehicle component {other}")),
                        })
                    }
                }
            }
            _ => Err(format!("unknown vehicles query vehicles.{method}")),
        }
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let vs = state
            .as_any_mut()
            .downcast_mut::<VehiclesState>()
            .ok_or("invalid VehiclesState")?;
        let tick = ctx.tick;

        if method == "fleet" {
            let count = arg_u32(args, "count", 0)? as usize;
            let owner = arg_u32(args, "owner", 1)?;
            let targets: Vec<Option<String>> = match args.get("targets") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("vehicles.fleet.targets: {e}"))?,
                None => Vec::new(),
            };
            let inputs: Vec<Q> = match args.get("inputs") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("vehicles.fleet.inputs: {e}"))?,
                None => Vec::new(),
            };
            let code = signals::cmd_fleet(&mut vs.vehicles, tick, count, &targets, &inputs, owner);
            return Ok(ack_json(code, tick));
        }

        let Some(target) = arg_str(args, "target") else {
            return Ok(ack_json(1, tick));
        };
        let Some(entry) = vs.vehicles.get_mut(target) else {
            return Ok(ack_json(1, tick));
        };

        if method == "setMedium" {
            let wheel = arg_bool(args, "wheel", false)?;
            let part_id = arg_u32(args, "id", 0)?;
            let provider = arg_u32(args, "provider", 0)?;
            let stamp = arg_u32(args, "stamp", tick)?;
            let velocity = arg_vec3(args, "velocity", [0.0; 3])?;
            let wetness = arg_f32(args, "wetness", 0.0)?;
            let code = if wheel {
                if !velocity.iter().all(|v| v.is_finite() && (-1000.0..=1000.0).contains(v))
                    || !(0.0..=1.0).contains(&wetness)
                {
                    6
                } else {
                    ground::apply_wheel_medium(
                        entry, tick, part_id, provider, stamp, velocity, wetness,
                    )
                }
            } else {
                let height = arg_f32(args, "height", 0.0)?;
                let water = arg_bool(args, "water", false)?;
                parts::cmd_set_medium(
                    entry, tick, part_id, provider, stamp, height, velocity, wetness, water,
                )
            };
            return Ok(ack_json(code, tick));
        }

        signals::advance_owner(entry, tick);
        let owner = arg_u32(args, "owner", 1)?;

        if method == "setInputs" {
            let id = arg_u32(args, "id", 0)?;
            let value = arg_vec2(args, "value", [0.0; 2])?;
            let code = parts::cmd_set_inputs(entry, tick, id, owner, value);
            return Ok(ack_json(code, tick));
        }
        if method == "setChannels" {
            let mask = arg_u32(args, "mask", 0)?;
            let values: Vec<[f32; 2]> = match args.get("values") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("vehicles.setChannels.values: {e}"))?,
                None => Vec::new(),
            };
            let code = parts::cmd_set_channels(entry, tick, owner, mask, &values);
            return Ok(ack_json(code, tick));
        }

        if owner != entry.vehicle.owner {
            return Ok(ack_json(2, tick));
        }

        let code = match method {
            "drive" => {
                let throttle = arg_f32(args, "throttle", 0.0)?;
                let steer = arg_f32(args, "steer", 0.0)?;
                let brake = arg_f32(args, "brake", 0.0)?;
                let park = arg_f32(args, "park", 0.0)?;
                if !(-1.0..=1.0).contains(&throttle)
                    || !(-1.0..=1.0).contains(&steer)
                    || !(0.0..=1.0).contains(&brake)
                    || !(0.0..=1.0).contains(&park)
                {
                    6
                } else if throttle < 0.0 && entry.drive.is_some() {
                    7
                } else {
                    entry.runtime.input_tick = tick;
                    entry.vehicle.controls = norm_q([throttle, steer, brake, park]);
                    0
                }
            }
            "reset" => {
                entry.vehicle.controls = [0.0; 4];
                entry.runtime.rack = 0.0;
                entry.runtime.ready = false;
                parts::reset(entry);
                power::reset(entry);
                if let Some(g) = &mut entry.ground {
                    g.config.group_inputs = [0.0; 3];
                }
                0
            }
            "shift" => {
                let gear = arg_i32(args, "gear", 0)?;
                power::shift(entry, tick, gear)
            }
            "setAssists" => {
                let abs = arg_f32(args, "abs", -1.0)?;
                let traction = arg_f32(args, "traction", -1.0)?;
                let stability = arg_f32(args, "stability", -1.0)?;
                signals::cmd_set_assists(entry, abs, traction, stability)
            }
            "setGroup" => {
                let group = arg_u32(args, "group", 0)?;
                let steer = arg_f32(args, "steer", 0.0)?;
                signals::cmd_set_group(entry, tick, group, steer)
            }
            "handover" => {
                let to = arg_u32(args, "to", 0)?;
                let at = arg_u32(args, "at", 0)?;
                signals::cmd_handover(entry, tick, to, at)
            }
            "detach" => {
                let id = arg_u32(args, "id", 0)?;
                let wheel = arg_bool(args, "wheel", false)?;
                signals::cmd_toggle_part(entry, tick, id, wheel, true)
            }
            "activate" => {
                let id = arg_u32(args, "id", 0)?;
                let wheel = arg_bool(args, "wheel", false)?;
                signals::cmd_toggle_part(entry, tick, id, wheel, false)
            }
            "tune" => {
                let id = arg_u32(args, "id", 0)?;
                let wheel = arg_bool(args, "wheel", false)?;
                let field = arg_u32(args, "field", 0)?;
                let value = arg_vec4(args, "value", [0.0; 4])?;
                signals::cmd_tune(entry, id, wheel, field, value)
            }
            _ => return Err(format!("unknown vehicles command vehicles.{method}")),
        };

        Ok(ack_json(code, tick))
    }
}
