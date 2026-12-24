//! Ground wheel overrides, medium sampling (`AtmosphereField`, `WaterField`, and
//! `Stage` fallbacks), and per-wheel telemetry formatting.

use crate::math::{Q, V, norm_f32, norm_q, norm_v, sqrt_f32};
use crate::schema::{
    DEFAULT_SLOTS, GroundEntry, VehicleEntry, VehiclesConfig, medium_provider,
};
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::plugin::TickCtx;
use world::plugin::services::{TerrainWaterRef, WaterField, WaterSurfaceSample};

/// Per-tick scratch report produced during `pre_physics` and written back to
/// `VehicleEntry` at the end of the vehicle update.
#[derive(Clone, Debug)]
pub struct StepReport {
    pub assisted: Q,
    pub aids: Vec<[f32; 2]>,
    pub wet: Vec<f32>,
    pub contact_limit: Vec<u32>,
    pub wheels: Vec<Q>,
    pub forces: Vec<Q>,
    pub slip: Vec<Q>,
    pub torques: Vec<Q>,
    pub points: Vec<V>,
    pub normals: Vec<V>,
    pub support: Vec<u32>,
    pub material: Vec<u32>,
    pub road_speed: Vec<V>,
    pub contacts: u32,
    pub rack: f32,
    pub rpm: f32,
    pub kw: f32,
    pub speed: f32,
    pub lateral: f32,
    pub yaw: f32,
    pub drag: V,
    pub downforce: f32,
}

impl StepReport {
    pub fn for_count(count: usize) -> Self {
        let n = count.max(DEFAULT_SLOTS);
        Self {
            assisted: [0.0; 4],
            aids: vec![[0.0; 2]; n],
            wet: vec![0.0; n],
            contact_limit: vec![0; n],
            wheels: vec![[0.0; 4]; n],
            forces: vec![[0.0; 4]; n],
            slip: vec![[0.0; 4]; n],
            torques: vec![[0.0; 4]; n],
            points: vec![[0.0; 3]; n],
            normals: vec![[0.0; 3]; n],
            support: vec![0; n],
            material: vec![0; n],
            road_speed: vec![[0.0; 3]; n],
            contacts: 0,
            rack: 0.0,
            rpm: 0.0,
            kw: 0.0,
            speed: 0.0,
            lateral: 0.0,
            yaw: 0.0,
            drag: [0.0; 3],
            downforce: 0.0,
        }
    }
}

impl Default for StepReport {
    fn default() -> Self {
        Self::for_count(DEFAULT_SLOTS)
    }
}

impl StepReport {
    pub fn store_into(&self, entry: &mut VehicleEntry) {
        let rt = &mut entry.runtime;
        rt.ready = true;
        rt.wheels = self.wheels.iter().copied().map(norm_q).collect();
        rt.forces = self.forces.iter().copied().map(norm_q).collect();
        rt.slip = self.slip.iter().copied().map(norm_q).collect();
        rt.torques = self.torques.iter().copied().map(norm_q).collect();
        rt.points = self.points.iter().copied().map(norm_v).collect();
        rt.normals = self.normals.iter().copied().map(norm_v).collect();
        rt.support = self.support.clone();
        rt.material = self.material.clone();
        rt.contact_speed = self.road_speed.iter().copied().map(norm_v).collect();
        rt.contacts = self.contacts;
        rt.rack = norm_f32(self.rack);
        rt.motor_rpm = norm_f32(self.rpm);
        rt.drive_kw = norm_f32(self.kw);
        rt.speed = norm_f32(self.speed);
        rt.lateral_speed = norm_f32(self.lateral);
        rt.yaw_rate = norm_f32(self.yaw);
        rt.drag = norm_v(self.drag);
        rt.downforce = norm_f32(self.downforce);

        if let Some(g) = &mut entry.ground {
            g.runtime.assistance = self
                .aids
                .iter()
                .map(|&[a, b]| [norm_f32(a), norm_f32(b)])
                .collect();
            g.runtime.condition = self.wet.iter().copied().map(norm_f32).collect();
            g.runtime.contact_limit = self.contact_limit.clone();
        }
    }
}

/// Sample atmospheric wind velocity and surface wetness at `point` using the
/// native `AtmosphereField` service when available, falling back to
/// `Stage.weather` + `Stage.atmosphere.volumes`.
pub fn sample_atmosphere(
    ctx: &TickCtx<'_>,
    cfg: &VehiclesConfig,
    point: Vec3,
) -> (Vec3, f32) {
    let seconds = ctx.tick as f32 / world::HZ as f32;
    let scale = cfg.wind_coupling.wind_scale;
    if cfg.wind_coupling.auto_atmosphere
        && let Some(atmo) = ctx.atmosphere()
    {
        let s = atmo.sample(point, seconds);
        let wind = if s.wind.is_finite() {
            s.wind * scale
        } else {
            Vec3::ZERO
        };
        let wetness = if s.wetness.is_finite() {
            s.wetness.clamp(0.0, 1.0)
        } else {
            0.0
        };
        return (wind, wetness);
    }

    // Legacy Stage.weather + Atmosphere volumes fallback.
    let w = &ctx.stage.weather;
    let mut sum = 0.0f32;
    let mut drift = Vec3::ZERO;
    for vol in &ctx.stage.atmosphere.volumes {
        let density = vol.sample(point, seconds, w.wind);
        sum += density;
        drift += Vec3::from_array(vol.velocity) * density;
    }
    if sum > 0.0 {
        drift /= sum;
    }
    let wetness = w.wetness.unwrap_or(w.rain).clamp(0.0, 1.0);
    (drift * scale, wetness)
}

/// Sample native `WaterField` (or legacy `Terrain.water` fallback) at `point`.
/// Returns `(sample, provider_code)` where `provider_code` is `OCEAN` (4) for a
/// registered `WaterField` or `WATER` (3) for `Terrain.water`.
pub fn sample_water(ctx: &TickCtx<'_>, point: Vec3) -> Option<(WaterSurfaceSample, u32)> {
    let seconds = ctx.tick as f32 / world::HZ as f32;
    if let Some(wf) = ctx.water() {
        return wf.sample(point, seconds).map(|s| (s, medium_provider::OCEAN));
    }
    if ctx.stage.terrain.water != world::Water::Dry {
        let fallback = TerrainWaterRef {
            terrain: &ctx.stage.terrain,
            water_y: ctx.stage.water_y,
        };
        return fallback
            .sample(point, seconds)
            .map(|s| (s, medium_provider::WATER));
    }
    None
}

/// Resolved per-tick ground wheel settings (distinguishing an explicit `Ground`
/// component from the default absent-`Ground` geometry/slip curve).
#[derive(Clone, Debug)]
pub struct GroundView {
    pub present: bool,
    pub active: Vec<bool>,
    pub ids: Vec<u32>,
    pub width: Vec<f32>,
    pub axes: Vec<V>,
    pub groups: Vec<u32>,
    pub inputs: V,
    pub axle: Vec<u32>,
    pub curve: Vec<Q>,
    pub drive: Vec<f32>,
    pub wet: Vec<f32>,
    pub stamp: Vec<u32>,
    pub source: Vec<u32>,
    pub wind: V,
    pub ambient: V,
    pub point: V,
    pub area: V,
    pub air: u32,
}

impl GroundView {
    pub fn from_entry(ground: Option<&GroundEntry>, wheel_count: usize, tick: u32) -> Self {
        let n = wheel_count.max(DEFAULT_SLOTS);
        let Some(g) = ground else {
            return Self {
                present: false,
                active: vec![true; n],
                ids: (0..n).map(|j| j as u32 + 1).collect(),
                width: vec![0.0; n],
                axes: vec![[0.0, -1.0, 0.0]; n],
                groups: vec![0; n],
                inputs: [0.0; 3],
                axle: (0..n).map(|j| (j as u32) / 2 + 1).collect(),
                curve: vec![[0.1, 0.75, 1.0, 0.1]; n],
                drive: vec![1.0; n],
                wet: vec![0.0; n],
                stamp: vec![0; n],
                source: vec![0; n],
                wind: [0.0; 3],
                ambient: [0.0; 3],
                point: [0.0; 3],
                area: [0.0; 3],
                air: 0,
            };
        };
        let fresh = tick.saturating_sub(g.runtime.wind_stamp) <= 3;
        Self {
            present: true,
            active: (0..n).map(|i| g.is_slot_active(i)).collect(),
            ids: (0..n)
                .map(|i| g.config.ids.get(i).copied().unwrap_or(i as u32 + 1))
                .collect(),
            width: (0..n)
                .map(|i| g.config.widths.get(i).copied().unwrap_or(0.22))
                .collect(),
            axes: (0..n)
                .map(|i| g.config.axes.get(i).copied().unwrap_or([0.0, -1.0, 0.0]))
                .collect(),
            groups: (0..n)
                .map(|i| g.config.groups.get(i).copied().unwrap_or(0))
                .collect(),
            inputs: g.config.group_inputs,
            axle: (0..n)
                .map(|i| g.config.axle.get(i).copied().unwrap_or((i as u32) / 2 + 1))
                .collect(),
            curve: (0..n)
                .map(|i| {
                    g.config
                        .curve
                        .get(i)
                        .copied()
                        .unwrap_or([0.11, 0.75, 0.88, 0.1])
                })
                .collect(),
            drive: (0..n)
                .map(|i| g.config.drive_scale.get(i).copied().unwrap_or(1.0))
                .collect(),
            wet: (0..n)
                .map(|i| g.config.surface_wet.get(i).copied().unwrap_or(0.0))
                .collect(),
            stamp: (0..n)
                .map(|i| g.runtime.wet_stamp.get(i).copied().unwrap_or(0))
                .collect(),
            source: (0..n)
                .map(|i| g.runtime.wet_source.get(i).copied().unwrap_or(0))
                .collect(),
            wind: g.config.wind,
            ambient: g.config.ambient,
            point: g.config.aero_point,
            area: g.config.normal_area,
            air: if fresh { g.runtime.wind_source } else { 0 },
        }
    }

    pub fn valid(&self, count: usize) -> bool {
        let mut seen = BTreeSet::new();
        for i in 0..count {
            let ax = self.axes[i];
            let len = sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if self.ids[i] == 0
                || !seen.insert(self.ids[i])
                || len < 0.01
                || ax[1] >= -0.1
                || self.curve[i][1] <= self.curve[i][0]
                || self.curve[i][2] > 1.0
            {
                return false;
            }
        }
        true
    }
}

/// Apply `setMedium` when `wheel == true` (returns command status code).
pub fn apply_wheel_medium(
    entry: &mut VehicleEntry,
    tick: u32,
    part_id: u32,
    provider: u32,
    stamp: u32,
    velocity: V,
    wetness: f32,
) -> u32 {
    let count = entry.vehicle.count as usize;
    let Some(g) = &mut entry.ground else {
        return 1;
    };
    if stamp > tick
        || provider == medium_provider::WATER
        || provider == medium_provider::OCEAN
        || provider > medium_provider::VACUUM
    {
        return 4;
    }
    g.config.ensure_len(count);
    g.runtime.ensure_len(count);
    let mut wet = g.config.surface_wet.clone();
    let mut stamps = g.runtime.wet_stamp.clone();
    let mut source = g.runtime.wet_source.clone();
    let mut changed = false;
    for i in 0..count {
        if part_id == 0 || part_id == g.config.ids[i] {
            if stamp < stamps[i] && source[i] != 0 {
                return 4;
            }
            source[i] = provider;
            stamps[i] = stamp;
            wet[i] = wetness;
            changed = true;
        }
    }
    if !changed && part_id != 0 {
        return 1;
    }
    g.config.surface_wet = wet;
    g.runtime.wet_source = source;
    g.runtime.wet_stamp = stamps;
    if part_id == 0 {
        g.config.wind = velocity;
        g.runtime.wind_stamp = stamp;
        g.runtime.wind_source = provider;
    }
    0
}

/// Build the full 21-field `wheel` / `wheelById` query JSON response.
pub fn wheel_query_json(entry: &VehicleEntry, by_id: bool, index_or_id: u32) -> Value {
    let count = entry.vehicle.count as usize;
    let slot = if by_id {
        match &entry.ground {
            Some(g) => (0..count)
                .find(|&i| g.config.ids.get(i).copied().unwrap_or(i as u32 + 1) == index_or_id)
                .unwrap_or(count),
            None => (0..count)
                .find(|&i| i as u32 + 1 == index_or_id)
                .unwrap_or(count),
        }
    } else {
        index_or_id as usize
    };

    let tick = entry.runtime.tick;
    if slot >= count {
        return json!({
            "found": false,
            "id": if by_id { index_or_id } else { 0u32 },
            "tick": tick,
            "active": false,
            "airborne": true,
            "wetness": 0.0f32,
            "assist": [0.0f32, 0.0f32],
            "contactLimit": 0u32,
            "support": 0u32,
            "material": 0u32,
            "provider": 0u32,
            "stamp": 0u32,
            "grip": 0.0f32,
            "loaded": false,
            "state": [0.0, 0.0, 0.0, 0.0],
            "force": [0.0, 0.0, 0.0, 0.0],
            "slip": [0.0, 0.0, 0.0, 0.0],
            "torque": [0.0, 0.0, 0.0, 0.0],
            "point": [0.0, 0.0, 0.0],
            "normal": [0.0, 0.0, 0.0],
            "contactSpeed": [0.0, 0.0, 0.0],
        });
    }

    let i = slot;
    let name = match &entry.ground {
        Some(g) => g.config.ids.get(i).copied().unwrap_or(i as u32 + 1),
        None => i as u32 + 1,
    };
    let active = entry
        .ground
        .as_ref()
        .is_none_or(|g| g.is_slot_active(i));
    let support_val = entry.runtime.support.get(i).copied().unwrap_or(0);
    let contact = support_val != 0;
    let wet = match &entry.ground {
        Some(g) => g.runtime.condition.get(i).copied().unwrap_or(0.0),
        None => entry.runtime.previous[3],
    };
    let (provider, stamp, assist, contact_limit) = match &entry.ground {
        Some(g) => {
            let st = g.runtime.wet_stamp.get(i).copied().unwrap_or(0);
            let src = g.runtime.wet_source.get(i).copied().unwrap_or(0);
            let fresh = src != 0 && st <= tick && tick.saturating_sub(st) <= 3;
            (
                if fresh { src } else { 0 },
                if fresh { st } else { tick },
                g.runtime.assistance.get(i).copied().unwrap_or([0.0, 0.0]),
                g.runtime.contact_limit.get(i).copied().unwrap_or(0),
            )
        }
        None => (0, tick, [0.0, 0.0], 0),
    };
    let forces_i = entry.runtime.forces.get(i).copied().unwrap_or([0.0; 4]);
    let [_, _, load, limit] = forces_i;

    json!({
        "found": true,
        "id": name,
        "tick": tick,
        "active": active,
        "airborne": !contact,
        "wetness": wet,
        "assist": assist,
        "contactLimit": contact_limit,
        "support": support_val,
        "material": entry.runtime.material.get(i).copied().unwrap_or(0),
        "provider": provider,
        "stamp": stamp,
        "loaded": load > 0.0,
        "grip": if load > 0.0 { limit / load } else { 0.0 },
        "state": entry.runtime.wheels.get(i).copied().unwrap_or([0.0; 4]),
        "force": forces_i,
        "slip": entry.runtime.slip.get(i).copied().unwrap_or([0.0; 4]),
        "torque": entry.runtime.torques.get(i).copied().unwrap_or([0.0; 4]),
        "point": entry.runtime.points.get(i).copied().unwrap_or([0.0; 3]),
        "normal": entry.runtime.normals.get(i).copied().unwrap_or([0.0; 3]),
        "contactSpeed": entry.runtime.contact_speed.get(i).copied().unwrap_or([0.0; 3]),
    })
}
