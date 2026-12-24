//! Native command handlers for all 15 Psychoscript fluid mutations.
//!
//! Validates inputs against exact `fields.json` ranges and returns canonical
//! `{accepted, code, field, limit}` acknowledgements as in
//! `METHODS.md`.

use crate::detail::{Detail, Nozzle};
use crate::math::{
    IDENTITY_Q, Q, V, ZERO, check_unit_quat, check_yaw_quat, dot, field_key, fnv1a_24, inv_quat,
    len, pack, rot, unit,
};
use crate::radiation::Thermal;
use crate::schema::{
    DEFAULT_DETAIL_BRICKS, DEFAULT_DETAIL_PARTICLES, DetailConfig, GPU_CELLS,
    GPU_FLOW_ROWS_PER_SLOT, GPU_PARCELS, MAX_CELLS, MAX_COLLIDERS, MAX_DETAIL_BRICKS,
    MAX_DETAIL_PARTICLES, MAX_FIELDS, MAX_NOZZLES, MAX_PARCELS, MAX_REGIONS, MAX_RESOLUTION_AXIS,
    MAX_SENSORS, MAX_SOURCES, MAX_TRANSFERS, MIN_DETAIL_BRICKS, MIN_DETAIL_PARTICLES, MODE_VISUAL,
    MaterialProps, RadiatorConfig, SOLVER_FLIP2D, SOLVER_FLIP3D, SOLVER_GAS3D, SOLVER_SHALLOW,
    solver_channels,
};
use crate::sim::FluidsState;
use crate::solve::{
    Boundary, Cell, Domain, Field, FluidRegion, Geom, GpuDisplaySlot, Parcel, ReleaseTerms, Sensor,
    Solid, Source, Transfer, WorldAccess,
};
use serde_json::{Value, json};

/// Rejection tuple `(code, fnv1a_24(field), limit)` matching `METHODS.md`.
///
/// Codes:
/// - `2`: invalid input
/// - `3`: missing ID or resource
/// - `4`: capacity exceeded
/// - `5`: incompatible solver/mode/support
/// - `6`: too few substeps for CFL limit
/// - `7`: excessive combined work
/// - `8`: ID or receipt conflict
pub type EditError = (u32, u32, u32);
pub type EditResult = Result<(), EditError>;

/// Overflow-safe aggregate work ceiling (2^53 - 1, exact in JSON/JS). Replaces the
/// legacy Wasm fuel cap so large native fluid grids and multi-region scenes run freely.
pub const NATIVE_WORK_CEILING: u64 = 9_007_199_254_740_991;

pub fn invalid(field: &str, max: u32) -> EditError {
    (2, field_key(field), max)
}

pub fn missing(field: &str) -> EditError {
    (3, field_key(field), 0)
}

pub fn capacity(field: &str, n: usize) -> EditError {
    (4, field_key(field), n as u32)
}

pub fn unsupported(field: &str, limit: u32) -> EditError {
    (5, field_key(field), limit)
}

pub fn conflict(field: &str, id: u32) -> EditError {
    (8, field_key(field), id)
}

pub fn ack_json(res: EditResult) -> Value {
    match res {
        Ok(()) => json!({
            "accepted": true,
            "code": 0,
            "field": 0,
            "limit": 0,
        }),
        Err((code, field, limit)) => json!({
            "accepted": false,
            "code": code,
            "field": field,
            "limit": limit,
        }),
    }
}

// ============================================================================
// Typed JSON argument extraction with `fields.json` defaults and bounds
// ============================================================================

pub fn arg_u32(args: &Value, key: &str, default: u32, min: u32, max: u32) -> Result<u32, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let n = if let Some(u) = val.as_u64() {
        u
    } else if let Some(i) = val.as_i64() {
        if i < 0 {
            return Err(invalid(key, max));
        }
        i as u64
    } else if let Some(f) = val.as_f64() {
        if !f.is_finite() || f < 0.0 || f.fract() != 0.0 || f > u32::MAX as f64 {
            return Err(invalid(key, max));
        }
        f as u64
    } else {
        return Err(invalid(key, max));
    };
    if n < u64::from(min) || n > u64::from(max) {
        return Err(invalid(key, max));
    }
    Ok(n as u32)
}

pub fn arg_id(args: &Value, key: &str, default: u32) -> Result<u32, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    if let Some(s) = val.as_str() {
        if s.is_empty() || s.len() > 64 {
            return Err(invalid(key, 16_777_215));
        }
        return Ok(fnv1a_24(s));
    }
    arg_u32(args, key, default, 1, 16_777_215)
}

pub fn arg_optional_id(args: &Value, key: &str) -> Result<u32, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(0);
    };
    if val.is_null() {
        return Ok(0);
    }
    if let Some(s) = val.as_str() {
        if s.is_empty() {
            return Ok(0);
        }
        if s.len() > 64 {
            return Err(invalid(key, 16_777_215));
        }
        return Ok(fnv1a_24(s));
    }
    arg_u32(args, key, 0, 0, 16_777_215)
}

pub fn arg_f32(args: &Value, key: &str, default: f32, min: f32, max: f32) -> Result<f32, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(f) = val.as_f64() else {
        return Err(invalid(key, max.max(0.0) as u32));
    };
    let f = f as f32;
    if !f.is_finite() || f < min || f > max {
        return Err(invalid(key, max.max(0.0) as u32));
    }
    Ok(f)
}

pub fn arg_bool(args: &Value, key: &str, default: bool) -> Result<bool, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    if let Some(b) = val.as_bool() {
        return Ok(b);
    }
    if let Some(u) = val.as_u64() {
        return match u {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid(key, 1)),
        };
    }
    Err(invalid(key, 1))
}

pub fn arg_vec3(
    args: &Value,
    key: &str,
    default: V,
    min: f32,
    max: f32,
) -> Result<V, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(arr) = val.as_array() else {
        return Err(invalid(key, max.max(0.0) as u32));
    };
    if arr.len() != 3 {
        return Err(invalid(key, max.max(0.0) as u32));
    }
    let mut out = [0.0f32; 3];
    for i in 0..3 {
        let Some(f) = arr[i].as_f64() else {
            return Err(invalid(key, max.max(0.0) as u32));
        };
        let f = f as f32;
        if !f.is_finite() || f < min || f > max {
            return Err(invalid(key, max.max(0.0) as u32));
        }
        out[i] = f;
    }
    Ok(out)
}

pub fn arg_quat(args: &Value, key: &str) -> Result<Q, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(IDENTITY_Q);
    };
    if val.is_null() {
        return Ok(IDENTITY_Q);
    }
    let Some(arr) = val.as_array() else {
        return Err(invalid(key, 0));
    };
    if arr.len() != 4 {
        return Err(invalid(key, 0));
    }
    let mut out = [0.0f32; 4];
    for i in 0..4 {
        let Some(f) = arr[i].as_f64() else {
            return Err(invalid(key, 0));
        };
        let f = f as f32;
        if !f.is_finite() {
            return Err(invalid(key, 0));
        }
        out[i] = f;
    }
    Ok(out)
}

pub fn arg_entity(args: &Value, key: &str) -> Result<Option<String>, EditError> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    if let Some(s) = val.as_str() {
        if s.is_empty() {
            return Ok(None);
        }
        return Ok(Some(s.to_string()));
    }
    if val.as_u64() == Some(0) {
        return Ok(None);
    }
    Err(invalid(key, 0))
}

fn orient_yaw(args: &Value) -> Result<Q, EditError> {
    let q = arg_quat(args, "rotation")?;
    if !check_yaw_quat(q) {
        return Err(invalid("rotation", 0));
    }
    Ok(q)
}

pub fn parse_geometry(
    args: &Value,
    shape: u32,
    world: Option<&WorldAccess<'_>>,
) -> Result<Geom, EditError> {
    let center = arg_vec3(args, "center", ZERO, -10_000.0, 10_000.0)?;
    let half = arg_vec3(args, "half", [0.5, 0.5, 0.5], 0.001, 10_000.0)?;
    let q = arg_quat(args, "rotation")?;
    let velocity = arg_vec3(args, "velocity", ZERO, -120.0, 120.0)?;
    let target = arg_entity(args, "target")?;
    if !check_unit_quat(q) {
        return Err(invalid("rotation", 0));
    }
    if let Some(ref t) = target
        && let Some(w) = world
        && w.pose_of(t).is_none()
    {
        return Err(missing("target"));
    }
    Ok(Geom {
        center,
        offset: center,
        half,
        q,
        velocity,
        target,
        shape,
        missing: false,
    })
}

/// Insert, replace, or remove an entry in a sorted bounded `Vec`.
pub fn upsert_sorted<T, K: Ord>(
    list: &mut Vec<T>,
    cap: usize,
    item: T,
    remove: bool,
    id_of: impl Fn(&T) -> u32,
    key_of: impl Fn(&T) -> K,
) -> EditResult {
    let id = id_of(&item);
    if let Some(pos) = list.iter().position(|x| id_of(x) == id) {
        list.remove(pos);
        if remove {
            return Ok(());
        }
    } else if remove {
        return Err(missing("id"));
    }
    if list.len() >= cap {
        return Err(capacity("id", cap));
    }
    let item_key = key_of(&item);
    let idx = list
        .iter()
        .position(|x| key_of(x) >= item_key)
        .unwrap_or(list.len());
    list.insert(idx, item);
    Ok(())
}

// ============================================================================
// Domain validation + Command execution on FluidsState
// ============================================================================

impl FluidsState {
    /// Validate a candidate domain allocation (`validate` query & `create` command).
    pub fn validate_domain(&self, args: &Value) -> Result<Domain, EditError> {
        let mut a = Domain {
            id: arg_id(args, "region", 1)?,
            solver: arg_u32(args, "solver", SOLVER_SHALLOW, 1, 5)?,
            size: arg_vec3(args, "size", [4.0, 2.0, 5.0], 0.01, 1000.0)?,
            count: arg_u32(args, "particles", 0, 0, MAX_PARCELS as u32)? as usize,
            iterations: arg_u32(args, "iterations", 3, 1, 16)?,
            interval: arg_u32(args, "interval", 1, 1, 12)?,
            max_steps: arg_u32(args, "maxSubsteps", 1, 1, 8)?,
            limit: arg_f32(args, "maxSpeed", 8.0, 0.001, 1000.0)?,
            ..Domain::default()
        };
        let dims = arg_vec3(
            args,
            "resolution",
            [8.0, 1.0, 10.0],
            1.0,
            MAX_RESOLUTION_AXIS as f32,
        )?;
        let required = arg_u32(args, "required", 0, 0, 127)?;

        let mut min_dx = f32::MAX;
        a.cells = 1;
        for k in 0..3 {
            a.shape[k] = dims[k] as usize;
            let flat = (a.planar() && k == 2) || (a.solver == SOLVER_SHALLOW && k == 1);
            if dims[k] != a.shape[k] as f32
                || if flat {
                    a.shape[k] != 1
                } else {
                    a.shape[k] < 2
                }
            {
                return Err(invalid("resolution", if flat { 1 } else { 2 }));
            }
            a.stride[k] = a.cells;
            a.cells = a.cells.saturating_mul(a.shape[k]);
            a.dx[k] = a.size[k] / dims[k];
            if !flat {
                min_dx = min_dx.min(a.dx[k]);
            }
        }
        if a.cells > MAX_CELLS {
            return Err(capacity("resolution", MAX_CELLS));
        }
        if a.count > MAX_PARCELS {
            return Err(capacity("particles", MAX_PARCELS));
        }
        if (a.solver >= SOLVER_FLIP2D) != (a.count > 0) {
            return Err(invalid("particles", MAX_PARCELS as u32));
        }
        if required & !solver_channels(a.solver) != 0 {
            return Err(unsupported("required", solver_channels(a.solver)));
        }
        let ratio = a.limit * a.interval as f32 / (60.0 * min_dx * 0.8);
        a.substeps = (ratio as u32 + u32::from(ratio > (ratio as u32) as f32)).max(1);
        if a.substeps > a.max_steps {
            return Err((6, field_key("maxSubsteps"), a.substeps));
        }
        let unit: u64 = if a.solver == SOLVER_SHALLOW {
            12_600
        } else {
            let base = match a.solver {
                1 => 15_600,
                2 => 18_600,
                4 => 12_200,
                _ => 14_100,
            };
            base + u64::from(a.iterations) * 900
        };
        let work64 = 88_000u64
            + u64::from(a.substeps) * (unit * a.cells as u64 + 8_300u64 * a.count as u64);
        a.work = work64.min(u64::from(u32::MAX)) as u32;
        let mut aggregate: u64 = work64;
        for r in &self.regions {
            if r.domain.id != a.id {
                aggregate = aggregate.saturating_add(u64::from(r.domain.work));
            }
        }
        if aggregate > NATIVE_WORK_CEILING {
            return Err((7, field_key("work"), u32::MAX));
        }
        Ok(a)
    }

    /// Execute any of the 15 Psychoscript fluid commands.
    pub fn execute_command(
        &mut self,
        method: &str,
        args: &Value,
        tick: u32,
        world: Option<&WorldAccess<'_>>,
    ) -> EditResult {
        let res = match method {
            "create" => self.cmd_create(args, tick, world),
            "release" => self.cmd_release(args, tick),
            "detail" => self.cmd_detail(args, world),
            "nozzle" => self.cmd_nozzle(args, world),
            "cacheFrame" => self.cmd_cache_frame(args, tick),
            "radiator" => self.cmd_radiator(args),
            "move" => self.cmd_move(args, tick),
            "material" => self.cmd_material(args),
            "setFlow" => self.cmd_set_flow(args),
            "boundary" => self.cmd_boundary(args, tick),
            "collider" => self.cmd_collider(args, world),
            "watch" => self.cmd_watch(args, world),
            "field" => self.cmd_field(args),
            "emitter" => self.cmd_source(args, false, world),
            "drain" => self.cmd_source(args, true, world),
            _ => return Err(invalid(method, 0)),
        };
        if res.is_ok() {
            self.refresh_gpu_caches(world);
        }
        res
    }

    fn cmd_create(
        &mut self,
        args: &Value,
        tick: u32,
        world: Option<&WorldAccess<'_>>,
    ) -> EditResult {
        let mut a = self.validate_domain(args)?;
        if self.slot(a.id).is_some() {
            return Err(conflict("region", a.id));
        }
        if self.regions.len() >= MAX_REGIONS {
            return Err(capacity("region", MAX_REGIONS));
        }
        a.q = orient_yaw(args)?;
        a.center = arg_vec3(args, "center", ZERO, -10_000.0, 10_000.0)?;
        a.material = arg_id(args, "material", 1)?;
        a.seed = arg_u32(args, "seed", 0, 0, u32::MAX)?;
        a.mode = arg_u32(args, "mode", 3, 1, 3)?;
        a.open = arg_u32(args, "openFaces", 0, 0, 63)?;
        a.terrain = arg_bool(args, "terrain", false)?;
        a.slope = arg_vec3(args, "slope", ZERO, -4.0, 4.0)?;
        let grav = arg_vec3(args, "gravity", [0.0, -9.81, 0.0], -30.0, 30.0)?;
        a.gravity = rot(inv_quat(a.q), grav);
        a.delay = arg_u32(args, "returnTicks", 0, 0, 1_000_000)?;
        a.start = tick;
        a.time = tick;

        let required = arg_u32(args, "required", 0, 0, 127)?;
        if a.mode == MODE_VISUAL && required != 0 {
            return Err(unsupported("required", 0));
        }
        if a.terrain && a.solver != SOLVER_SHALLOW {
            return Err(unsupported("terrain", SOLVER_SHALLOW));
        }
        if (a.planar() && (a.open & 48) != 0) || (a.solver == SOLVER_SHALLOW && (a.open & 12) != 0)
        {
            return Err(invalid("openFaces", 0));
        }

        let initial = arg_f32(args, "initialVolume", 0.0, 0.0, 100_000_000.0)?;
        let area = a.size[0] * a.size[2];
        if a.delay > 0 && (a.solver < SOLVER_FLIP2D || a.interval != 1 || a.delay > a.count as u32)
        {
            return Err(invalid("returnTicks", a.count as u32));
        }
        if initial > 0.0 && (a.solver < SOLVER_SHALLOW || (a.solver >= SOLVER_FLIP2D && a.delay == 0))
        {
            return Err(invalid("initialVolume", 0));
        }
        let h = initial / area;
        if h > a.size[1] {
            return Err(invalid("initialVolume", (area * a.size[1]) as u32));
        }

        let concentration = arg_f32(args, "initialConcentration", 0.0, 0.0, 1.0)?;
        let heat = arg_f32(args, "initialHeat", 0.0, 0.0, 1.0)?;
        let mut cells = vec![Cell::default(); a.cells];
        for (i, cell) in cells.iter_mut().enumerate() {
            let x = a.point(i);
            let bed = if a.terrain {
                let Some(bed) = world.and_then(|w| a.ground_bed(&w.stage.terrain, x)) else {
                    return Err(missing("terrain"));
                };
                bed
            } else {
                x[0] * a.slope[0] + x[2] * a.slope[2]
                    - a.size[0] * a.slope[0].min(0.0)
                    - a.size[2] * a.slope[2].min(0.0)
            };
            if bed + h > a.size[1] || bed < -a.size[1] {
                return Err(invalid("slope", 0));
            }
            *cell = Cell {
                d: if a.solver < SOLVER_SHALLOW {
                    concentration
                } else if a.solver == SOLVER_SHALLOW {
                    h
                } else {
                    0.0
                },
                h: heat,
                bed,
                ..Cell::default()
            };
        }

        let mut region = FluidRegion {
            domain: a,
            cells,
            parcels: vec![Parcel::default(); a.count],
            mat: MaterialProps::default(),
            ..FluidRegion::default()
        };
        region.ledger.initial = f64::from(initial);
        region.ledger.contained = f64::from(initial);
        if a.solver >= SOLVER_FLIP2D {
            region.ledger.reservoir = f64::from(initial);
        }
        self.regions.push(region);
        Ok(())
    }

    fn cmd_detail(&mut self, args: &Value, world: Option<&WorldAccess<'_>>) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let a = self.regions[idx].domain;
        if a.mode == 2 {
            return Err(unsupported("mode", 3));
        }
        if !matches!(a.solver, SOLVER_GAS3D | SOLVER_SHALLOW | SOLVER_FLIP3D) {
            return Err(unsupported("solver", SOLVER_GAS3D));
        }
        if a.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let enabled = arg_bool(args, "enabled", true)?;
        let share = arg_u32(args, "share", 1, 1, 2)?;
        if enabled {
            let other_shares: Vec<u32> = self
                .regions
                .iter()
                .enumerate()
                .filter(|(i, r)| *i != idx && r.detail.on())
                .map(|(_, r)| r.detail.share)
                .collect();
            if other_shares.len() >= 2 {
                return Err(capacity("detail", 2));
            }
            if !other_shares.is_empty() && (share != 2 || other_shares.contains(&1)) {
                return Err(capacity("share", 2));
            }
        }
        let bricks = if args.get("bricks").is_some_and(|v| !v.is_null()) {
            Some(arg_u32(
                args,
                "bricks",
                DEFAULT_DETAIL_BRICKS,
                MIN_DETAIL_BRICKS,
                MAX_DETAIL_BRICKS,
            )?)
        } else {
            None
        };
        let particles = if args.get("particles").is_some_and(|v| !v.is_null()) {
            Some(arg_u32(
                args,
                "particles",
                DEFAULT_DETAIL_PARTICLES,
                MIN_DETAIL_PARTICLES,
                MAX_DETAIL_PARTICLES,
            )?)
        } else {
            None
        };
        let cfg = DetailConfig {
            enabled,
            share,
            follow: arg_f32(args, "follow", 0.6, 0.0, 20.0)?,
            shadow: arg_f32(args, "shadow", 1.0, 0.0, 1.0)?,
            turbulence: arg_f32(args, "turbulence", 0.0, 0.0, 40.0)?,
            fuel_ratio: arg_f32(args, "fuelRatio", 0.0, 0.0, 20.0)?,
            ignition: arg_f32(args, "ignition", 0.15, 0.0, 1.0)?,
            burn_rate: arg_f32(args, "burnRate", 3.0, 0.0, 60.0)?,
            cooling_gain: arg_f32(args, "coolingGain", 1.0, 0.0, 50.0)?,
            buoyancy_gain: arg_f32(args, "buoyancyGain", 1.0, 0.0, 10.0)?,
            heat_release: arg_f32(args, "heatRelease", 1.6, 0.0, 20.0)?,
            expansion: arg_f32(args, "expansion", 0.8, 0.0, 10.0)?,
            soot: arg_f32(args, "soot", 0.6, 0.0, 10.0)?,
            flame_k: arg_f32(args, "flameK", 1900.0, 800.0, 6000.0)?,
            cohesion: arg_f32(args, "cohesion", 0.0, 0.0, 50.0)?,
            yield_stress: arg_f32(args, "yieldStress", 0.0, 0.0, 5000.0)?,
            splash: arg_f32(args, "splash", 0.95, 0.0, 1.0)?,
            foam: arg_f32(args, "foam", 0.6, 0.0, 4.0)?,
            capacity: arg_f32(args, "capacity", 0.0, 0.0, 1_000_000.0)?,
            bricks,
            particles,
        };
        let pool_bricks = self.detail_bricks();
        let pool_particles = self.detail_particles();
        let region = &mut self.regions[idx];
        let prev = region.detail.clone();
        region.detail = Detail::from_config(
            &cfg,
            &region.domain,
            region.ledger.contained,
            Some(&prev),
            pool_bricks,
            pool_particles,
        );
        if region.detail.on() {
            self.detailed = true;
            if let Some(w) = world {
                for z in &mut region.detail.nozzles {
                    z.geo.update(false, 0.0, Some(w));
                }
            }
        }
        Ok(())
    }

    fn cmd_nozzle(&mut self, args: &Value, world: Option<&WorldAccess<'_>>) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let source_id = arg_id(args, "source", 1)?;
        let remove = arg_bool(args, "remove", false)?;
        let shape = arg_u32(args, "shape", 2, 1, 4)?;
        let g = parse_geometry(args, shape, world)?;

        let region = &mut self.regions[idx];
        if !remove && !region.sources.iter().any(|s| s.id == source_id && !s.drain) {
            return Err(missing("source"));
        }
        if !remove && len(g.velocity) > region.domain.limit {
            return Err(invalid("velocity", region.domain.limit as u32));
        }
        upsert_sorted(
            &mut region.detail.nozzles,
            MAX_NOZZLES,
            Nozzle {
                id: source_id,
                geo: g,
            },
            remove,
            |z| z.id,
            |z| z.id,
        )
    }

    fn cmd_cache_frame(&mut self, args: &Value, tick: u32) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        let a = region.domain;
        if a.mode != MODE_VISUAL {
            return Err(unsupported("mode", MODE_VISUAL));
        }
        if region.detail.on() {
            return Err(unsupported("detail", 0));
        }
        let mut rows = [[0.0f32; 4]; GPU_FLOW_ROWS_PER_SLOT];
        for (block_idx, key) in ["first", "second", "third", "fourth"].iter().enumerate() {
            let Some(arr) = args.get(*key).and_then(Value::as_array) else {
                return Err(invalid("cacheFrame", 1));
            };
            if arr.len() != 212 {
                return Err(invalid("cacheFrame", 1));
            }
            for (j, item) in arr.iter().enumerate() {
                let Some(v) = item.as_array() else {
                    return Err(invalid("cacheFrame", 1));
                };
                if v.len() != 4 {
                    return Err(invalid("cacheFrame", 1));
                }
                for c in 0..4 {
                    let Some(f) = v[c].as_f64() else {
                        return Err(invalid("cacheFrame", 1));
                    };
                    let f = f as f32;
                    if !f.is_finite() || f.abs() > 1.0e10 {
                        return Err(invalid("cacheFrame", 1));
                    }
                    rows[block_idx * 212 + j][c] = f;
                }
            }
        }
        let h = rows[0];
        if h[0] != a.id as f32
            || h[1] != a.solver as f32
            || h[3] < 1.0
            || rows[1][3] != a.material as f32
            || rows[2] != pack(a.size, a.seed as f32)
            || rows[3] != pack(a.shape.map(|k| k as f32), a.count as f32)
            || rows[5][3] < 0.0
            || rows[5][3] > 200.0
            || !(1.0..=3.0).contains(&rows[7][0])
            || !(0.0..=1.0).contains(&rows[7][1])
            || rows[11][3] < 0.0
            || (rows[12][3] > 0.5 && rows[11][..3].iter().any(|v| *v < 0.001))
            || !check_yaw_quat(rows[4])
        {
            return Err(invalid("cacheFrame", 1));
        }
        rows[0][2] = 1.0;

        let mut active = 0u32;
        let mut solids = 0u32;
        let mut occupied = 0u32;
        let cell_count = a.cells.min(GPU_CELLS);
        for i in 0..cell_count {
            active += u32::from(rows[16 + 2 * i][3] > 1e-6);
            solids += u32::from(rows[17 + 2 * i][3] != 0.0);
            let [x, y, z, d] = rows[16 + 2 * i];
            let [heat, p, bed, solid] = rows[17 + 2 * i];
            region.cells[i] = Cell {
                v: [x, y, z],
                d,
                h: heat,
                p,
                bed,
                solid,
            };
        }
        let parcel_count = a.count.min(GPU_PARCELS);
        for i in 0..parcel_count {
            occupied += u32::from(rows[656 + 2 * i][3] > 0.0);
            let [x, y, z, m] = rows[656 + 2 * i];
            let [u, v, w, age] = rows[657 + 2 * i];
            region.parcels[i] = Parcel {
                x: [x, y, z],
                m,
                v: [u, v, w],
                age,
            };
        }
        region.stats.active = active;
        region.stats.solids = solids;
        region.stats.particles = occupied;
        region.domain.center = [rows[1][0], rows[1][1], rows[1][2]];
        region.domain.q = rows[4];
        region.domain.cache_tick = h[3] as u32;
        region.domain.time = tick;
        region.cached_display = Some(Box::new(GpuDisplaySlot { rows }));
        Ok(())
    }

    fn cmd_radiator(&mut self, args: &Value) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        Thermal::validate_domain(&region.domain)?;
        let cfg = RadiatorConfig {
            enabled: arg_bool(args, "enabled", false)?,
            ambient_k: arg_f32(args, "ambientK", 293.15, 150.0, 500.0)?,
            full_heat_k: arg_f32(args, "fullHeatK", 2100.0, 600.0, 3200.0)?,
            emissivity: arg_f32(args, "emissivity", 0.75, 0.0, 1.0)?,
            area_per_m3: arg_f32(args, "areaPerM3", 0.01, 0.0, 100.0)?,
            cutoff_lux: arg_f32(args, "cutoffLux", 1.0, 0.01, 500.0)?,
            max_radius: arg_f32(args, "maxRadius", 12.0, 0.1, 100.0)?,
            scattering: arg_f32(args, "scattering", 0.35, 0.0, 4.0)?,
            priority: arg_u32(args, "priority", 5, 0, 65_535)?,
        };
        if cfg.full_heat_k <= cfg.ambient_k {
            return Err(invalid("fullHeatK", 3200));
        }
        region.thermal = Thermal::from_config(&cfg);
        if !region.thermal.enabled {
            region.emission.light = None;
        }
        Ok(())
    }

    fn cmd_move(&mut self, args: &Value, tick: u32) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        if region.domain.terrain {
            return Err(invalid("terrain", 0));
        }
        let q = orient_yaw(args)?;
        let c = arg_vec3(args, "center", ZERO, -10_000.0, 10_000.0)?;
        let old_q = region.domain.q;
        let old_c = region.domain.center;
        region.domain.frame = [
            (c[0] - old_c[0]) * 60.0,
            (c[1] - old_c[1]) * 60.0,
            (c[2] - old_c[2]) * 60.0,
        ];
        region.domain.moved = tick;
        region.domain.gravity = rot(inv_quat(q), rot(old_q, region.domain.gravity));
        region.domain.q = q;
        region.domain.center = c;
        Ok(())
    }

    fn cmd_material(&mut self, args: &Value) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let d = MaterialProps::default();
        region.mat = MaterialProps {
            density: arg_f32(args, "density", d.density, 0.01, 30_000.0)?,
            viscosity: arg_f32(args, "viscosity", d.viscosity, 0.0, 100.0)?,
            drag: arg_f32(args, "drag", d.drag, 0.0, 50.0)?,
            dissipation: arg_f32(args, "dissipation", d.dissipation, 0.0, 100.0)?,
            cooling: arg_f32(args, "cooling", d.cooling, 0.0, 100.0)?,
            buoyancy: arg_f32(args, "buoyancy", d.buoyancy, -50.0, 50.0)?,
            vorticity: arg_f32(args, "vorticity", d.vorticity, 0.0, 10.0)?,
            extinction: arg_f32(args, "extinction", d.extinction, 0.0, 200.0)?,
            absorption: arg_vec3(args, "absorption", d.absorption, 0.0, 100.0)?,
            tint: arg_vec3(args, "tint", d.tint, 0.0, 30.0)?,
            scattering: arg_f32(args, "scattering", d.scattering, 0.0, 1.0)?,
            roughness: arg_f32(args, "roughness", d.roughness, 0.0, 1.0)?,
            ior: arg_f32(args, "ior", d.ior, 1.0, 3.0)?,
            emission: arg_f32(args, "emission", d.emission, 0.0, 100.0)?,
        };
        Ok(())
    }

    fn cmd_set_flow(&mut self, args: &Value) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let source_id = arg_id(args, "source", 1)?;
        let rate = arg_f32(args, "flowM3s", 0.0, 0.0, 10_000.0)?;
        let s = region
            .sources
            .iter_mut()
            .find(|s| s.id == source_id)
            .ok_or_else(|| missing("source"))?;
        s.rate = rate;
        Ok(())
    }

    fn cmd_boundary(&mut self, args: &Value, tick: u32) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let face = arg_u32(args, "face", 0, 0, 5)?;
        let provider = arg_u32(args, "provider", 0, 0, 4)?;
        let stamp = arg_u32(args, "stamp", 0, 0, u32::MAX)?;
        if provider > 2 && (region.domain.solver != SOLVER_SHALLOW || (region.domain.open & (1 << face)) == 0) {
            return Err(invalid("face", region.domain.open));
        }
        if stamp > tick {
            return Err(invalid("stamp", tick));
        }
        region.boundary = Boundary {
            face,
            height: arg_f32(args, "height", 0.0, -10_000.0, 10_000.0)?,
            velocity: arg_vec3(args, "velocity", ZERO, -120.0, 120.0)?,
            provider,
            wind: arg_vec3(args, "wind", ZERO, -120.0, 120.0)?,
            stamp,
        };
        Ok(())
    }

    fn cmd_collider(&mut self, args: &Value, world: Option<&WorldAccess<'_>>) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let id = arg_id(args, "id", 1)?;
        let remove = arg_bool(args, "remove", false)?;
        let shape = arg_u32(args, "shape", 1, 1, 3)?;
        let mut g = parse_geometry(args, shape, world)?;
        if !remove {
            if g.shape == 3 {
                let target = g.target.as_deref().ok_or_else(|| missing("target"))?;
                let body = world
                    .and_then(|w| w.body_of(target))
                    .ok_or_else(|| missing("target"))?;
                if body.shape_kind != 1 && body.shape_kind != 2 {
                    return Err(invalid("shape", 2));
                }
                g.half = body.dimensions;
                g.shape = body.shape_kind;
            }
            let a = region.domain;
            for k in 0..3 {
                if a.shape[k] > 1 && 2.0 * g.half[k] < a.dx[k] {
                    return Err(invalid("half", k as u32));
                }
            }
        }
        upsert_sorted(
            &mut region.colliders,
            MAX_COLLIDERS,
            Solid { id, geo: g },
            remove,
            |x| x.id,
            |x| (0u32, x.id),
        )
    }

    fn cmd_watch(&mut self, args: &Value, world: Option<&WorldAccess<'_>>) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        if region.domain.solver < SOLVER_SHALLOW {
            return Err(unsupported("solver", SOLVER_SHALLOW));
        }
        let id = arg_id(args, "id", 1)?;
        let remove = arg_bool(args, "remove", false)?;
        let enter = arg_f32(args, "enter", 0.6, 0.0, 1.0)?;
        let exit = arg_f32(args, "exit", 0.4, 0.0, 1.0)?;
        if enter <= exit {
            return Err(invalid("enter", 0));
        }
        let s = Sensor {
            id,
            geo: parse_geometry(args, 1, world)?,
            enter,
            exit,
            ..Sensor::default()
        };
        upsert_sorted(
            &mut region.sensors,
            MAX_SENSORS,
            s,
            remove,
            |x| x.id,
            |x| (0u32, x.id),
        )
    }

    fn cmd_field(&mut self, args: &Value) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let id = arg_id(args, "id", 1)?;
        let remove = arg_bool(args, "remove", false)?;
        let start = arg_u32(args, "start", 0, 0, u32::MAX)?;
        let end = arg_u32(args, "end", 0, 0, u32::MAX)?;
        if end != 0 && end < start {
            return Err(invalid("end", start));
        }
        let axis = arg_vec3(args, "axis", [0.0, 1.0, 0.0], -1.0, 1.0)?;
        if dot(axis, axis) < 1e-8 {
            return Err(invalid("axis", 0));
        }
        let item = Field {
            id,
            kind: arg_u32(args, "kind", 1, 1, 9)?,
            oper: arg_u32(args, "operation", 1, 1, 2)?,
            priority: arg_u32(args, "priority", 0, 0, 65_535)?,
            start,
            end,
            axis: unit(axis),
            center: arg_vec3(args, "center", ZERO, -10_000.0, 10_000.0)?,
            half: arg_vec3(args, "half", [0.5, 0.5, 0.5], 0.001, 10_000.0)?,
            vector: arg_vec3(args, "vector", ZERO, -120.0, 120.0)?,
            k: arg_f32(args, "strength", 0.0, -120.0, 120.0)?,
            fall: arg_f32(args, "falloff", 1.0, 0.0, 12.0)?,
        };
        if !remove && item.kind == 9 && region.fields.iter().any(|x| x.kind == 9 && x.id != id) {
            return Err(capacity("kind", 1));
        }
        if (7..=8).contains(&item.kind) && region.domain.solver >= SOLVER_SHALLOW {
            return Err(unsupported("kind", 6));
        }
        upsert_sorted(
            &mut region.fields,
            MAX_FIELDS,
            item,
            remove,
            |x| x.id,
            |x| (x.priority, x.id),
        )
    }

    fn cmd_source(
        &mut self,
        args: &Value,
        drain: bool,
        world: Option<&WorldAccess<'_>>,
    ) -> EditResult {
        let region_id = arg_id(args, "region", 1)?;
        let idx = self.slot(region_id).ok_or_else(|| missing("region"))?;
        let region = &mut self.regions[idx];
        if region.domain.cache_tick != 0 {
            return Err(unsupported("cacheFrame", 1));
        }
        let id = arg_id(args, "id", 1)?;
        let remove = arg_bool(args, "remove", false)?;
        let start = arg_u32(args, "start", 0, 0, u32::MAX)?;
        let end = arg_u32(args, "end", 0, 0, u32::MAX)?;
        if end != 0 && end < start {
            return Err(invalid("end", start));
        }
        let shape = arg_u32(args, "shape", 1, 1, 4)?;
        let geo = parse_geometry(args, shape, world)?;
        let mut item = Source {
            id,
            geo,
            drain,
            rate: arg_f32(args, "flowM3s", 0.0, 0.0, 10_000.0)?,
            heat: arg_f32(args, "heat", 0.0, 0.0, 1.0)?,
            concentration: arg_f32(args, "concentration", 1.0, 0.0, 1.0)?,
            seed: arg_u32(args, "seed", 0, 0, u32::MAX)?,
            start,
            end,
            ramp: arg_u32(args, "rampTicks", 0, 0, u32::MAX)?,
            pulse: arg_u32(args, "pulseTicks", 0, 0, u32::MAX)?,
            duty: arg_f32(args, "duty", 1.0, 0.0, 1.0)?,
            supply: arg_u32(args, "supply", 0, 0, 1)?,
            ..Source::default()
        };
        let a = region.domain;
        if item.supply != 0 && (drain || a.delay == 0) {
            return Err(invalid("supply", 0));
        }
        if !remove && a.delay != 0 && !drain && item.supply == 0 {
            return Err(invalid("supply", 1));
        }
        if !remove
            && a.delay != 0
            && !drain
            && region.sources.iter().any(|s| s.id != id && s.supply != 0)
        {
            return Err(capacity("supply", 1));
        }
        if len(item.geo.velocity) > a.limit {
            return Err(invalid("velocity", a.limit as u32));
        }
        if let Some(old) = region.sources.iter().find(|x| x.id == id) {
            item.requested = old.requested;
            item.admitted = old.admitted;
            item.removed = old.removed;
            item.overflow = old.overflow;
        }
        upsert_sorted(
            &mut region.sources,
            MAX_SOURCES,
            item,
            remove,
            |x| x.id,
            |x| (0u32, x.id),
        )
    }

    fn cmd_release(&mut self, args: &Value, tick: u32) -> EditResult {
        let source = arg_id(args, "source", 1)?;
        let destination = arg_id(args, "destination", 2)?;
        let event = arg_u32(args, "event", 0, 0, 16_777_215)?;
        let stamp = arg_u32(args, "stamp", 0, 0, u32::MAX)?;
        if event == 0 {
            return Err(invalid("event", 0));
        }
        let terms = ReleaseTerms {
            gate: arg_id(args, "gate", 1)?,
            requested: arg_f32(args, "volume", 0.0, 0.0, 100_000_000.0)?,
            spill_allowed: arg_bool(args, "spill", false)?,
        };
        // Idempotent receipt verification at public f32 precision.
        if let Some((r, prev_terms)) = self.transfers.iter_mut().find(|(r, _)| r.event == event) {
            if r.source != source
                || r.destination != destination
                || r.stamp != stamp
                || *prev_terms != terms
            {
                return Err(conflict("event", event));
            }
            r.duplicates = r.duplicates.saturating_add(1);
            return Ok(());
        }
        if source == destination || stamp > tick {
            return Err(invalid("event", 0));
        }
        if self.transfers.len() >= MAX_TRANSFERS {
            return Err(capacity("event", MAX_TRANSFERS));
        }
        let i = self.slot(source).ok_or_else(|| missing("source"))?;
        let j = self.slot(destination).ok_or_else(|| missing("destination"))?;
        let a = self.regions[i].domain;
        let b = self.regions[j].domain;
        if a.solver != SOLVER_SHALLOW || b.solver != SOLVER_SHALLOW || a.material != b.material {
            return Err(unsupported("solver", SOLVER_SHALLOW));
        }
        if a.interval != 1 || b.interval != 1 || a.mode == MODE_VISUAL || b.mode == MODE_VISUAL {
            return Err(unsupported("interval", 1));
        }
        let gate = terms.gate;
        if !self.regions[i].colliders.iter().any(|g| g.id == gate) {
            return Err(missing("gate"));
        }

        let mut available = 0.0f64;
        for c in &self.regions[i].cells[..a.cells] {
            available += f64::from(c.d) * f64::from(a.area());
        }
        let mut capacity_vol = 0.0f64;
        for c in &self.regions[j].cells[..b.cells] {
            if c.solid == 0.0 {
                capacity_vol += f64::from((b.size[1] - c.bed - c.d).max(0.0)) * f64::from(b.area());
            }
        }
        let requested = f64::from(terms.requested);
        let amt = if requested == 0.0 {
            available
        } else {
            requested.min(available)
        };
        let gain = amt.min(capacity_vol);
        let debit = if terms.spill_allowed { amt } else { gain };

        for c in &mut self.regions[i].cells[..a.cells] {
            c.d *= 1.0 - (debit / available.max(1e-12)) as f32;
        }
        for c in &mut self.regions[j].cells[..b.cells] {
            if c.solid == 0.0 {
                c.d +=
                    (b.size[1] - c.bed - c.d).max(0.0) * (gain / capacity_vol.max(1e-12)) as f32;
            }
        }
        self.regions[i].ledger.transfer_out += debit;
        self.regions[j].ledger.transfer_in += gain;
        self.transfers.push((
            Transfer {
                event,
                source,
                destination,
                stamp,
                tick,
                credited: gain as f32,
                debited: debit as f32,
                spill: (debit - gain) as f32,
                duplicates: 0,
            },
            terms,
        ));
        upsert_sorted(
            &mut self.regions[i].colliders,
            MAX_COLLIDERS,
            Solid {
                id: gate,
                geo: Geom::default(),
            },
            true,
            |x| x.id,
            |x| (0u32, x.id),
        )
    }
}
