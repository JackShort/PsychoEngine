//! Ground wheel overrides, medium sampling (`AtmosphereField`, `WaterField`, and
//! `Stage` fallbacks), and per-wheel telemetry formatting.

use crate::math::{Q, V, norm_f32, norm_q, norm_v, sqrt_f32};
use crate::schema::{
    GroundEntry, N, VehicleEntry, VehiclesConfig, medium_provider,
};
use glam::Vec3;
use serde_json::{Value, json};
use world::plugin::TickCtx;
use world::plugin::services::{TerrainWaterRef, WaterField, WaterSurfaceSample};

/// Per-tick scratch report produced during `pre_physics` and written back to
/// `VehicleEntry` at the end of the vehicle update.
#[derive(Clone, Debug)]
pub struct StepReport {
    pub assisted: Q,
    pub aids: [[f32; 2]; N],
    pub wet: [f32; N],
    pub contact_limit: [u32; N],
    pub wheels: [Q; N],
    pub forces: [Q; N],
    pub slip: [Q; N],
    pub torques: [Q; N],
    pub points: [V; N],
    pub normals: [V; N],
    pub support: [u32; N],
    pub material: [u32; N],
    pub road_speed: [V; N],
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

impl Default for StepReport {
    fn default() -> Self {
        Self {
            assisted: [0.0; 4],
            aids: [[0.0; 2]; N],
            wet: [0.0; N],
            contact_limit: [0; N],
            wheels: [[0.0; 4]; N],
            forces: [[0.0; 4]; N],
            slip: [[0.0; 4]; N],
            torques: [[0.0; 4]; N],
            points: [[0.0; 3]; N],
            normals: [[0.0; 3]; N],
            support: [0; N],
            material: [0; N],
            road_speed: [[0.0; 3]; N],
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

impl StepReport {
    pub fn store_into(&self, entry: &mut VehicleEntry) {
        let rt = &mut entry.runtime;
        rt.ready = true;
        rt.wheels = self.wheels.map(norm_q);
        rt.forces = self.forces.map(norm_q);
        rt.slip = self.slip.map(norm_q);
        rt.torques = self.torques.map(norm_q);
        rt.points = self.points.map(norm_v);
        rt.normals = self.normals.map(norm_v);
        rt.support = self.support;
        rt.material = self.material;
        rt.contact_speed = self.road_speed.map(norm_v);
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
            g.runtime.assistance = self.aids.map(|[a, b]| [norm_f32(a), norm_f32(b)]);
            g.runtime.condition = self.wet.map(norm_f32);
            g.runtime.contact_limit = self.contact_limit;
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
    pub active: u32,
    pub ids: [u32; N],
    pub width: [f32; N],
    pub axes: [V; N],
    pub groups: [u32; N],
    pub inputs: V,
    pub axle: [u32; N],
    pub curve: [Q; N],
    pub drive: [f32; N],
    pub wet: [f32; N],
    pub stamp: [u32; N],
    pub source: [u32; N],
    pub wind: V,
    pub ambient: V,
    pub point: V,
    pub area: V,
    pub air: u32,
}

impl GroundView {
    pub fn from_entry(ground: Option<&GroundEntry>, tick: u32) -> Self {
        let Some(g) = ground else {
            return Self {
                present: false,
                active: u32::MAX,
                ids: core::array::from_fn(|j| j as u32 + 1),
                width: [0.0; N],
                axes: [[0.0, -1.0, 0.0]; N],
                groups: [0; N],
                inputs: [0.0; 3],
                axle: core::array::from_fn(|j| (j as u32) / 2 + 1),
                curve: [[0.1, 0.75, 1.0, 0.1]; N],
                drive: [1.0; N],
                wet: [0.0; N],
                stamp: [0; N],
                source: [0; N],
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
            active: g.config.active,
            ids: g.config.ids,
            width: g.config.widths,
            axes: g.config.axes,
            groups: g.config.groups,
            inputs: g.config.group_inputs,
            axle: g.config.axle,
            curve: g.config.curve,
            drive: g.config.drive_scale,
            wet: g.config.surface_wet,
            stamp: g.runtime.wet_stamp,
            source: g.runtime.wet_source,
            wind: g.config.wind,
            ambient: g.config.ambient,
            point: g.config.aero_point,
            area: g.config.normal_area,
            air: if fresh { g.runtime.wind_source } else { 0 },
        }
    }

    pub fn valid(&self, count: usize) -> bool {
        let n = count.min(N);
        for i in 0..n {
            let ax = self.axes[i];
            let len = sqrt_f32(ax[0] * ax[0] + ax[1] * ax[1] + ax[2] * ax[2]);
            if self.ids[i] == 0
                || self.ids[..i].contains(&self.ids[i])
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
    let mut wet = g.config.surface_wet;
    let mut stamps = g.runtime.wet_stamp;
    let mut source = g.runtime.wet_source;
    let mut changed = false;
    for i in 0..count.min(N) {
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
        let ids = match &entry.ground {
            Some(g) => g.config.ids,
            None => core::array::from_fn(|i| i as u32 + 1),
        };
        ids[..count.min(N)]
            .iter()
            .position(|&v| v == index_or_id)
            .unwrap_or(N)
    } else {
        index_or_id as usize
    };

    let tick = entry.runtime.tick;
    if slot >= count.min(N) {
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
        Some(g) => g.config.ids[i],
        None => i as u32 + 1,
    };
    let active = entry
        .ground
        .as_ref()
        .is_none_or(|g| g.config.active & (1 << i) != 0);
    let contact = entry.runtime.support[i] != 0;
    let wet = match &entry.ground {
        Some(g) => g.runtime.condition[i],
        None => entry.runtime.previous[3],
    };
    let (provider, stamp, assist, contact_limit) = match &entry.ground {
        Some(g) => {
            let st = g.runtime.wet_stamp[i];
            let src = g.runtime.wet_source[i];
            let fresh = src != 0 && st <= tick && tick.saturating_sub(st) <= 3;
            (
                if fresh { src } else { 0 },
                if fresh { st } else { tick },
                g.runtime.assistance[i],
                g.runtime.contact_limit[i],
            )
        }
        None => (0, tick, [0.0, 0.0], 0),
    };
    let [_, _, load, limit] = entry.runtime.forces[i];

    json!({
        "found": true,
        "id": name,
        "tick": tick,
        "active": active,
        "airborne": !contact,
        "wetness": wet,
        "assist": assist,
        "contactLimit": contact_limit,
        "support": entry.runtime.support[i],
        "material": entry.runtime.material[i],
        "provider": provider,
        "stamp": stamp,
        "loaded": load > 0.0,
        "grip": if load > 0.0 { limit / load } else { 0.0 },
        "state": entry.runtime.wheels[i],
        "force": entry.runtime.forces[i],
        "slip": entry.runtime.slip[i],
        "torque": entry.runtime.torques[i],
        "point": entry.runtime.points[i],
        "normal": entry.runtime.normals[i],
        "contactSpeed": entry.runtime.contact_speed[i],
    })
}
