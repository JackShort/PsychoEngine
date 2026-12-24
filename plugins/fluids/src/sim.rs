//! Unified native `pe-fluids` simulation runtime (`FluidsState` + `SimPlugin` +
//! `LightFeed` + canonical binary `snapshot`/`restore` + full Psychoscript API).

use crate::FluidsPlugin;
use crate::detail::{self, Detail, DetailPackets, Nozzle};
use crate::edit::{ack_json, upsert_sorted};
use crate::math::{IDENTITY_Q, canon_f32, canon_f64, fnv1a_24, inv_quat, rot, unit};
use crate::radiation::{Emission, Thermal};
use crate::schema::{
    FluidColliderComponent, FluidDomainComponent, FluidEmitterComponent, FluidFieldComponent,
    FluidWatcherComponent, FluidsConfig, GPU_FLOW_ROWS_PER_SLOT, GPU_SLOTS, MAX_CELLS,
    MAX_COLLIDERS, MAX_DETAIL_SLOTS, MAX_FIELDS, MAX_NOZZLES, MAX_PARCELS, MAX_REGIONS,
    MAX_SENSORS, MAX_SOURCES, MAX_TRANSFERS, MODE_GAMEPLAY, MaterialProps, RegionConfig,
    SOLVER_FLIP2D, SOLVER_SHALLOW, project_uses_fluids, read_entity_component_raw, stock_materials,
    validate_project_issues,
};
use crate::solve::{
    Boundary, Cell, Diagnostics, Domain, Field, FluidRegion, Geom, GpuDisplaySlot, Ledger, Parcel,
    ReleaseTerms, Sensor, Solid, Source, Transfer, Work, WorldAccess,
};
use glam::Vec3;
use serde_json::{Value, json};
use std::any::Any;
use world::plugin::services::{LightFeed, PluginLight};
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{Issue, Project, Result};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEFL";
const SNAPSHOT_VERSION: u32 = 2;

/// Complete deterministic runtime state for `pe-fluids`.
#[derive(Clone, Debug)]
pub struct FluidsState {
    // --- Authoritative state (serialized in canonical binary snapshot) ---
    pub tick: u32,
    pub seq: u32,
    pub world_seed: u32,
    pub detailed: bool,
    pub config: FluidsConfig,
    pub regions: Vec<FluidRegion>,
    pub transfers: Vec<(Transfer, ReleaseTerms)>,

    // --- Derived deterministic caches (rebuilt on init/tick/command/restore) ---
    pub gpu_flow: Vec<GpuDisplaySlot>,
    pub gpu_detail: Option<DetailPackets>,
    pub has_coarse_visible: bool,
    pub has_detail_active: bool,
    pub gpu_slot_region_ids: Vec<u32>,
}

impl Default for FluidsState {
    fn default() -> Self {
        Self {
            tick: 0,
            seq: 0,
            world_seed: 0,
            detailed: false,
            config: FluidsConfig::default(),
            regions: Vec::new(),
            transfers: Vec::new(),
            gpu_flow: vec![GpuDisplaySlot::default(); GPU_SLOTS],
            gpu_detail: None,
            has_coarse_visible: false,
            has_detail_active: false,
            gpu_slot_region_ids: vec![0; GPU_SLOTS],
        }
    }
}

impl FluidsState {
    pub fn slot(&self, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        self.regions.iter().position(|r| r.domain.id == id)
    }

    pub fn has_detail(&self) -> bool {
        self.regions.iter().any(|r| r.detail.on())
    }

    /// Resolved detailed 3D GPU brick pool capacity (defaults to 512 when omitted).
    pub fn detail_bricks(&self) -> u32 {
        let mut raw = self.config.resolved_detail_bricks();
        for r in &self.regions {
            if r.detail.on() {
                raw = raw.max(r.detail.bricks_for(0));
            }
        }
        detail::normalize_bricks(raw)
    }

    /// Resolved detailed 3D GPU liquid particle pool capacity (defaults to 131_072 when omitted).
    pub fn detail_particles(&self) -> u32 {
        let mut raw = self.config.resolved_detail_particles();
        for r in &self.regions {
            if r.detail.on() {
                raw = raw.max(r.detail.particles_for(0));
            }
        }
        detail::normalize_particles(raw)
    }

    /// Required `vec4f` stride per coarse GPU `flow` slot across all active slots (minimum 848).
    pub fn gpu_flow_stride(&self) -> u32 {
        self.gpu_flow
            .iter()
            .map(|s| s.rows.len())
            .max()
            .unwrap_or(GPU_FLOW_ROWS_PER_SLOT)
            .max(GPU_FLOW_ROWS_PER_SLOT) as u32
    }

    /// Construct a fresh `FluidsState` from `project`, `config`, and deterministic `seed`.
    pub fn from_project(project: &Project, config: FluidsConfig, seed: u32) -> Result<Self> {
        config.validate()?;
        let mut materials = stock_materials();
        for (name, ov) in &config.materials {
            let mut m = materials.get(name).copied().unwrap_or_default();
            m.apply_override(ov);
            m.validate()?;
            materials.insert(name.clone(), m);
        }

        let mut state = Self {
            tick: 0,
            seq: 0,
            world_seed: seed,
            detailed: false,
            config: config.clone(),
            regions: Vec::new(),
            transfers: Vec::new(),
            ..Self::default()
        };

        let terrain = project.game.terrain();

        // 1. Instantiate declarative regions from `game.pluginConfigs["fluids"].regions`.
        for rc in &config.regions {
            state.add_region_from_config(rc, &materials, &config.shared_fields, Some(terrain))?;
        }

        // 2. Instantiate entity-attached `fluids.Domain` components.
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Domain") {
                let comp: FluidDomainComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} fluids.Domain: {e}", entity.id))?;
                comp.validate()?;
                let pos = project.position_on_ground(entity);
                let rot_q = entity.components.transform.rotation;
                let rc = comp.to_region_config(&entity.id, pos, rot_q);
                state.add_region_from_config(&rc, &materials, &config.shared_fields, Some(terrain))?;
            }
        }

        // 3. Instantiate entity-attached `fluids.Emitter`, `Collider`, `Field`, `Watcher` components.
        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Emitter") {
                let comp: FluidEmitterComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} fluids.Emitter: {e}", entity.id))?;
                comp.validate()?;
                let Some(idx) = state.slot(comp.region) else {
                    return Err(format!(
                        "entity {} fluids.Emitter references missing region {}",
                        entity.id, comp.region
                    ));
                };
                let id = if comp.id != 0 {
                    comp.id
                } else {
                    fnv1a_24(&entity.id)
                };
                let pos = project.position_on_ground(entity);
                let rq = entity.components.transform.rotation;
                let geo = Geom {
                    center: crate::math::add(pos, rot(rq, comp.center)),
                    offset: comp.center,
                    half: comp.half,
                    q: rq,
                    velocity: comp.velocity,
                    target: Some(entity.id.clone()),
                    shape: comp.shape,
                    missing: false,
                };
                let src = Source {
                    id,
                    geo,
                    drain: comp.drain,
                    rate: comp.flow_m3s,
                    heat: comp.heat,
                    concentration: comp.concentration,
                    seed: comp.seed,
                    start: comp.start,
                    end: comp.end,
                    ramp: comp.ramp_ticks,
                    pulse: comp.pulse_ticks,
                    duty: comp.duty,
                    supply: comp.supply,
                    ..Source::default()
                };
                upsert_sorted(
                    &mut state.regions[idx].sources,
                    MAX_SOURCES,
                    src,
                    false,
                    |x| x.id,
                    |x| (0u32, x.id),
                )
                .map_err(|e| format!("entity {} fluids.Emitter rejected: {e:?}", entity.id))?;

                if let Some(n) = &comp.nozzle {
                    let n_geo = Geom {
                        center: crate::math::add(pos, rot(rq, n.center)),
                        offset: n.center,
                        half: n.half,
                        q: n.rotation,
                        velocity: n.velocity,
                        target: n.target.clone().or_else(|| Some(entity.id.clone())),
                        shape: n.shape,
                        missing: false,
                    };
                    upsert_sorted(
                        &mut state.regions[idx].detail.nozzles,
                        MAX_NOZZLES,
                        Nozzle { id, geo: n_geo },
                        false,
                        |z| z.id,
                        |z| z.id,
                    )
                    .map_err(|e| format!("entity {} fluids.Emitter nozzle: {e:?}", entity.id))?;
                }
            }

            if let Some(raw) = read_entity_component_raw(entity, "Collider") {
                let comp: FluidColliderComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} fluids.Collider: {e}", entity.id))?;
                comp.validate()?;
                let Some(idx) = state.slot(comp.region) else {
                    return Err(format!(
                        "entity {} fluids.Collider references missing region {}",
                        entity.id, comp.region
                    ));
                };
                let id = if comp.id != 0 {
                    comp.id
                } else {
                    fnv1a_24(&entity.id)
                };
                let pos = project.position_on_ground(entity);
                let rq = entity.components.transform.rotation;
                let (shape, half) = if comp.shape == 3 {
                    if let Some(body) = &entity.components.body {
                        match &body.shape {
                            world::physics::Shape::Box { half_extents } => (1, *half_extents),
                            world::physics::Shape::Sphere { radius } => (2, [*radius; 3]),
                            _ => (1, comp.half),
                        }
                    } else {
                        (1, comp.half)
                    }
                } else {
                    (comp.shape, comp.half)
                };
                let solid = Solid {
                    id,
                    geo: Geom {
                        center: crate::math::add(pos, rot(rq, comp.center)),
                        offset: comp.center,
                        half,
                        q: rq,
                        velocity: comp.velocity,
                        target: Some(entity.id.clone()),
                        shape,
                        missing: false,
                    },
                };
                upsert_sorted(
                    &mut state.regions[idx].colliders,
                    MAX_COLLIDERS,
                    solid,
                    false,
                    |x| x.id,
                    |x| (0u32, x.id),
                )
                .map_err(|e| format!("entity {} fluids.Collider rejected: {e:?}", entity.id))?;
            }

            if let Some(raw) = read_entity_component_raw(entity, "Field") {
                let comp: FluidFieldComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} fluids.Field: {e}", entity.id))?;
                comp.validate()?;
                let Some(idx) = state.slot(comp.region) else {
                    return Err(format!(
                        "entity {} fluids.Field references missing region {}",
                        entity.id, comp.region
                    ));
                };
                let id = if comp.id != 0 {
                    comp.id
                } else {
                    fnv1a_24(&entity.id)
                };
                let pos = project.position_on_ground(entity);
                let rq = entity.components.transform.rotation;
                let field = Field {
                    id,
                    kind: comp.kind,
                    oper: comp.operation,
                    priority: comp.priority,
                    start: comp.start,
                    end: comp.end,
                    center: crate::math::add(pos, rot(rq, comp.center)),
                    half: comp.half,
                    axis: unit(rot(rq, comp.axis)),
                    vector: comp.vector,
                    k: comp.strength,
                    fall: comp.falloff,
                };
                upsert_sorted(
                    &mut state.regions[idx].fields,
                    MAX_FIELDS,
                    field,
                    false,
                    |x| x.id,
                    |x| (x.priority, x.id),
                )
                .map_err(|e| format!("entity {} fluids.Field rejected: {e:?}", entity.id))?;
            }

            if let Some(raw) = read_entity_component_raw(entity, "Watcher") {
                let comp: FluidWatcherComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} fluids.Watcher: {e}", entity.id))?;
                comp.validate()?;
                let Some(idx) = state.slot(comp.region) else {
                    return Err(format!(
                        "entity {} fluids.Watcher references missing region {}",
                        entity.id, comp.region
                    ));
                };
                let id = if comp.id != 0 {
                    comp.id
                } else {
                    fnv1a_24(&entity.id)
                };
                let pos = project.position_on_ground(entity);
                let rq = entity.components.transform.rotation;
                let sensor = Sensor {
                    id,
                    geo: Geom {
                        center: crate::math::add(pos, rot(rq, comp.center)),
                        offset: comp.center,
                        half: comp.half,
                        q: rq,
                        velocity: [0.0; 3],
                        target: Some(entity.id.clone()),
                        shape: 1,
                        missing: false,
                    },
                    enter: comp.enter,
                    exit: comp.exit,
                    ..Sensor::default()
                };
                upsert_sorted(
                    &mut state.regions[idx].sensors,
                    MAX_SENSORS,
                    sensor,
                    false,
                    |x| x.id,
                    |x| (0u32, x.id),
                )
                .map_err(|e| format!("entity {} fluids.Watcher rejected: {e:?}", entity.id))?;
            }
        }

        state.refresh_gpu_caches(None);
        // Sample initial ground heights for all active shallow detailed regions if terrain is available.
        if let Some(packets) = &mut state.gpu_detail {
            for (slot_idx, &reg_id) in packets.region_ids.iter().enumerate() {
                if let Some(r) = state.regions.iter_mut().find(|r| r.domain.id == reg_id)
                    && r.detail.on()
                    && r.domain.solver == SOLVER_SHALLOW
                {
                    packets.ground[slot_idx] = detail::sample_ground(&r.domain, Some(terrain));
                    r.detail.ground = 2;
                    packets.ground_generation = packets.ground_generation.wrapping_add(1);
                }
            }
        }
        Ok(state)
    }

    fn add_region_from_config(
        &mut self,
        rc: &RegionConfig,
        materials: &std::collections::BTreeMap<String, MaterialProps>,
        shared_fields: &[crate::schema::FieldConfig],
        terrain: Option<&world::Terrain>,
    ) -> Result<()> {
        if self.regions.len() >= MAX_REGIONS {
            return Err(format!("fluids supports at most {MAX_REGIONS} regions"));
        }
        let id = rc.id.to_handle()?;
        if self.slot(id).is_some() {
            return Err(format!("duplicate fluid region handle {id}"));
        }
        let solver = rc.solver.to_code()?;
        let mode = rc.mode.to_code()?;
        let mat_handle = rc.material.to_handle()?;

        let mut mat = match rc.material.name() {
            Some(name) => materials.get(name).copied().unwrap_or_default(),
            None => MaterialProps::default(),
        };
        if let Some(ov) = &rc.response {
            mat.apply_override(ov);
        }

        let mut a = Domain {
            id,
            solver,
            mode,
            material: mat_handle,
            size: rc.size,
            count: rc.particles as usize,
            iterations: rc.iterations,
            interval: rc.interval,
            max_steps: rc.max_substeps,
            limit: rc.max_speed,
            center: rc.center,
            q: rc.rotation,
            seed: if rc.seed != 0 {
                rc.seed
            } else {
                self.world_seed
            },
            open: rc.open_faces,
            terrain: rc.terrain,
            slope: rc.slope,
            gravity: rot(inv_quat(rc.rotation), rc.gravity),
            delay: rc.return_ticks,
            start: 1,
            time: 0,
            ..Domain::default()
        };

        let mut min_dx = f32::MAX;
        a.cells = 1;
        for k in 0..3 {
            a.shape[k] = rc.resolution[k] as usize;
            a.stride[k] = a.cells;
            a.cells *= a.shape[k];
            a.dx[k] = a.size[k] / a.shape[k] as f32;
            let flat = (a.planar() && k == 2) || (a.solver == SOLVER_SHALLOW && k == 1);
            if !flat {
                min_dx = min_dx.min(a.dx[k]);
            }
        }
        let ratio = a.limit * a.interval as f32 / (60.0 * min_dx * 0.8);
        a.substeps = (ratio as u32 + u32::from(ratio > (ratio as u32) as f32)).max(1);
        let unit_work: u64 = if a.solver == SOLVER_SHALLOW {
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
        a.work = (88_000u64
            + u64::from(a.substeps) * (unit_work * a.cells as u64 + 8_300u64 * a.count as u64))
            .min(u64::from(u32::MAX)) as u32;

        let area = a.size[0] * a.size[2];
        let h = rc.initial_volume / area;
        let mut cells = vec![Cell::default(); a.cells];
        for (i, cell) in cells.iter_mut().enumerate() {
            let x = a.point(i);
            let bed = if a.terrain {
                match terrain.and_then(|t| a.ground_bed(t, x)) {
                    Some(bed) => bed,
                    None => return Err(format!("fluid region {id} requires terrain ground")),
                }
            } else {
                x[0] * a.slope[0] + x[2] * a.slope[2]
                    - a.size[0] * a.slope[0].min(0.0)
                    - a.size[2] * a.slope[2].min(0.0)
            };
            *cell = Cell {
                d: if a.solver < SOLVER_SHALLOW {
                    rc.initial_concentration
                } else if a.solver == SOLVER_SHALLOW {
                    h
                } else {
                    0.0
                },
                h: rc.initial_heat,
                bed,
                ..Cell::default()
            };
        }

        let thermal = rc.radiator.map(|r| Thermal::from_config(&r)).unwrap_or_default();
        let pool_bricks = self.detail_bricks();
        let pool_particles = self.detail_particles();
        let detail = rc
            .detail
            .map(|d| {
                Detail::from_config(
                    &d,
                    &a,
                    f64::from(rc.initial_volume),
                    None,
                    pool_bricks,
                    pool_particles,
                )
            })
            .unwrap_or_default();
        if detail.on() {
            self.detailed = true;
        }

        let mut region = FluidRegion {
            domain: a,
            cells,
            parcels: vec![Parcel::default(); a.count],
            mat,
            thermal,
            detail,
            ..FluidRegion::default()
        };
        region.ledger.initial = f64::from(rc.initial_volume);
        region.ledger.contained = f64::from(rc.initial_volume);
        if a.solver >= SOLVER_FLIP2D {
            region.ledger.reservoir = f64::from(rc.initial_volume);
        }

        for sc in &rc.emitters {
            let sid = sc.id.to_handle()?;
            let s = Source {
                id: sid,
                geo: Geom {
                    center: sc.center,
                    offset: sc.center,
                    half: sc.half,
                    q: sc.rotation,
                    velocity: sc.velocity,
                    target: sc.target.clone(),
                    shape: sc.shape,
                    missing: false,
                },
                drain: false,
                rate: sc.flow_m3s,
                heat: sc.heat,
                concentration: sc.concentration,
                seed: sc.seed,
                start: sc.start,
                end: sc.end,
                ramp: sc.ramp_ticks,
                pulse: sc.pulse_ticks,
                duty: sc.duty,
                supply: sc.supply,
                ..Source::default()
            };
            upsert_sorted(&mut region.sources, MAX_SOURCES, s, false, |x| x.id, |x| (0u32, x.id))
                .map_err(|e| format!("region {id} emitter {sid}: {e:?}"))?;
            if let Some(n) = &sc.nozzle {
                let nozzle = Nozzle {
                    id: sid,
                    geo: Geom {
                        center: n.center,
                        offset: n.center,
                        half: n.half,
                        q: n.rotation,
                        velocity: n.velocity,
                        target: n.target.clone(),
                        shape: n.shape,
                        missing: false,
                    },
                };
                upsert_sorted(
                    &mut region.detail.nozzles,
                    MAX_NOZZLES,
                    nozzle,
                    false,
                    |z| z.id,
                    |z| z.id,
                )
                .map_err(|e| format!("region {id} nozzle {sid}: {e:?}"))?;
            }
        }

        for sc in &rc.drains {
            let sid = sc.id.to_handle()?;
            let s = Source {
                id: sid,
                geo: Geom {
                    center: sc.center,
                    offset: sc.center,
                    half: sc.half,
                    q: sc.rotation,
                    velocity: sc.velocity,
                    target: sc.target.clone(),
                    shape: sc.shape,
                    missing: false,
                },
                drain: true,
                rate: sc.flow_m3s,
                heat: sc.heat,
                concentration: sc.concentration,
                seed: sc.seed,
                start: sc.start,
                end: sc.end,
                ramp: sc.ramp_ticks,
                pulse: sc.pulse_ticks,
                duty: sc.duty,
                supply: 0,
                ..Source::default()
            };
            upsert_sorted(&mut region.sources, MAX_SOURCES, s, false, |x| x.id, |x| (0u32, x.id))
                .map_err(|e| format!("region {id} drain {sid}: {e:?}"))?;
        }

        for cc in &rc.colliders {
            let cid = cc.id.to_handle()?;
            let solid = Solid {
                id: cid,
                geo: Geom {
                    center: cc.center,
                    offset: cc.center,
                    half: cc.half,
                    q: cc.rotation,
                    velocity: cc.velocity,
                    target: cc.target.clone(),
                    shape: cc.shape,
                    missing: false,
                },
            };
            upsert_sorted(
                &mut region.colliders,
                MAX_COLLIDERS,
                solid,
                false,
                |x| x.id,
                |x| (0u32, x.id),
            )
            .map_err(|e| format!("region {id} collider {cid}: {e:?}"))?;
        }

        for fc in rc.fields.iter().chain(shared_fields.iter()) {
            let fid = fc.id.to_handle()?;
            if (7..=8).contains(&fc.kind) && a.solver >= SOLVER_SHALLOW {
                continue;
            }
            let field = Field {
                id: fid,
                kind: fc.kind,
                oper: fc.operation,
                priority: fc.priority,
                start: fc.start,
                end: fc.end,
                center: fc.center,
                half: fc.half,
                axis: unit(fc.axis),
                vector: fc.vector,
                k: fc.strength,
                fall: fc.falloff,
            };
            upsert_sorted(
                &mut region.fields,
                MAX_FIELDS,
                field,
                false,
                |x| x.id,
                |x| (x.priority, x.id),
            )
            .map_err(|e| format!("region {id} field {fid}: {e:?}"))?;
        }

        for wc in &rc.watchers {
            let wid = wc.id.to_handle()?;
            let sensor = Sensor {
                id: wid,
                geo: Geom {
                    center: wc.center,
                    offset: wc.center,
                    half: wc.half,
                    q: wc.rotation,
                    velocity: wc.velocity,
                    target: wc.target.clone(),
                    shape: 1,
                    missing: false,
                },
                enter: wc.enter,
                exit: wc.exit,
                ..Sensor::default()
            };
            upsert_sorted(
                &mut region.sensors,
                MAX_SENSORS,
                sensor,
                false,
                |x| x.id,
                |x| (0u32, x.id),
            )
            .map_err(|e| format!("region {id} watcher {wid}: {e:?}"))?;
        }

        self.regions.push(region);
        Ok(())
    }

    /// Advance all fluid regions during `post_physics`.
    pub fn step_post_physics(&mut self, ctx: &mut TickCtx<'_>) {
        let t = ctx.tick;
        self.tick = t;
        let seconds = t.saturating_sub(1) as f32 / world::HZ as f32;
        let atmosphere = ctx.atmosphere();
        let water = ctx.water();
        let world = WorldAccess {
            stage: ctx.stage,
            physics: ctx.physics,
            poses: ctx.poses,
            atmosphere,
            water,
        };

        let mut work = Work::default();
        for region in &mut self.regions {
            if region.domain.id == 0 {
                continue;
            }
            if region.domain.cache_tick != 0 {
                continue;
            }
            if region.domain.moved != t {
                region.domain.frame = [0.0; 3];
            }

            // Optional Atmosphere wind coupling when boundary is unset (provider == 0)
            // or explicitly bound to Atmosphere (provider == 2 && stamp == 0).
            if let Some(atmo) = world.atmosphere
                && (region.boundary.provider == 0
                    || (region.boundary.provider == 2 && region.boundary.stamp == 0))
            {
                let sample = atmo.sample(Vec3::from_array(region.domain.center), seconds);
                if sample.wind.length_squared() > 1e-8 {
                    region.boundary.provider = 2;
                    region.boundary.wind = sample.wind.to_array();
                    region.boundary.stamp = 0;
                }
            }

            // Optional Ocean water coupling when boundary provider == 4 && stamp == 0.
            if region.domain.solver == SOLVER_SHALLOW
                && region.boundary.provider == 4
                && region.boundary.stamp == 0
                && let Some(wf) = world.water
            {
                let face = region.boundary.face;
                let mut local = [
                    0.5 * region.domain.size[0],
                    0.5 * region.domain.size[1],
                    0.5 * region.domain.size[2],
                ];
                match face {
                    0 => local[0] = 0.0,
                    1 => local[0] = region.domain.size[0],
                    4 => local[2] = 0.0,
                    5 => local[2] = region.domain.size[2],
                    _ => {}
                }
                let wp = region.domain.world(local);
                if let Some(sample) = wf.sample(Vec3::from_array(wp), seconds) {
                    region.boundary.height = sample.height;
                    region.boundary.velocity = sample.velocity.to_array();
                }
            }

            // Keep detailed emitter nozzles synced with live poses.
            if region.detail.on() {
                for z in &mut region.detail.nozzles {
                    z.geo.update(false, 0.0, Some(&world));
                }
            }

            let should_step = t >= region.domain.start
                && (t - region.domain.start + 1) % region.domain.interval.max(1) == 0;
            if should_step {
                let dt = region.domain.interval as f32 / (world::HZ as f32 * region.domain.substeps as f32);
                let mut seq = self.seq;
                for step in 0..region.domain.substeps {
                    region.prepare(&mut work, t, dt, Some(&world));
                    region.inject(t, dt, Some(&world));
                    region.transport(&mut work, t, dt, step);
                    region.finish(t, &mut seq, Some(&world));
                }
                self.seq = seq;
                region.domain.time = t;
                region.stats.steps = region.stats.steps.wrapping_add(1);
            }

            // Thermal blackbody reduction (updates centroid even when region moves between intervals).
            if region.thermal.enabled {
                region.emission = region.thermal.integrate(
                    &region.domain,
                    &region.cells,
                    region.emission.light,
                    t,
                );
            } else {
                region.emission.light = None;
            }
        }

        self.refresh_gpu_caches(Some(&world));
    }

    /// Rebuild the GPU coarse (`gpu_flow`) and optional detailed (`gpu_detail`) packets.
    ///
    /// Guarantees that every region with `detail.on()` (up to `MAX_DETAIL_SLOTS = 64`)
    /// occupies the exact same slot index (`0..detail_count`) in both `gpu_flow` and
    /// `gpu_detail` so detailed shaders follow the matching coarse field, while dynamically
    /// growing `gpu_flow` to hold all visible coarse fluid regions beyond `GPU_SLOTS`.
    pub fn refresh_gpu_caches(&mut self, world: Option<&WorldAccess<'_>>) {
        self.has_coarse_visible = false;
        self.has_detail_active = false;

        // Place detailed regions in the first slots (0..MAX_DETAIL_SLOTS) so detailed shaders
        // match `flow` slots 1:1, then append ALL remaining visible coarse regions.
        let mut chosen_indices: Vec<usize> = Vec::with_capacity(self.regions.len().max(GPU_SLOTS));
        let mut detail_count = 0usize;
        for (i, r) in self.regions.iter().enumerate() {
            if r.domain.mode != MODE_GAMEPLAY && r.detail.on() && detail_count < MAX_DETAIL_SLOTS {
                chosen_indices.push(i);
                detail_count += 1;
            }
        }
        for (i, r) in self.regions.iter().enumerate() {
            if r.domain.mode != MODE_GAMEPLAY && !chosen_indices.contains(&i) {
                chosen_indices.push(i);
            }
        }

        let slot_count = chosen_indices.len().max(GPU_SLOTS);
        self.gpu_flow.clear();
        self.gpu_flow.resize(slot_count, GpuDisplaySlot::default());
        self.gpu_slot_region_ids.clear();
        self.gpu_slot_region_ids.resize(slot_count, 0);

        self.has_detail_active = detail_count > 0;
        let pool_bricks = self.detail_bricks();
        let pool_particles = self.detail_particles();
        let detail_slot_cap = detail_count.max(GPU_SLOTS);
        let atlas_h =
            detail::atlas_height_for_bricks_and_slots(pool_bricks, detail_slot_cap as u32);
        let glow_h = detail::glow_height_for_bricks_and_slots(pool_bricks, detail_slot_cap as u32);

        let prev_packets = self.gpu_detail.take();
        let mut packets = if detail_count > 0 {
            let mut p = DetailPackets {
                spec: vec![[[0.0; 4]; detail::ROWS]; detail_slot_cap],
                ground: vec![[0.0; detail::GRID * detail::GRID]; detail_slot_cap],
                region_ids: vec![0; detail_slot_cap],
                ground_generation: prev_packets.as_ref().map_or(0, |prev| prev.ground_generation),
            };
            // Preserve previously sampled shallow terrain ground grids by region ID across slot shifts.
            if let Some(prev) = &prev_packets {
                for (slot, &reg_idx) in chosen_indices.iter().take(detail_count).enumerate() {
                    let reg_id = self.regions[reg_idx].domain.id;
                    if let Some(old_slot) = prev.region_ids.iter().position(|&id| id == reg_id)
                        && old_slot < prev.ground.len()
                    {
                        p.ground[slot] = prev.ground[old_slot];
                    }
                }
            }
            Some(p)
        } else {
            None
        };

        for (slot, &reg_idx) in chosen_indices.iter().enumerate() {
            let r = &mut self.regions[reg_idx];
            self.gpu_slot_region_ids[slot] = r.domain.id;
            self.gpu_flow[slot] = r.pack_gpu_slot(self.tick);
            if !r.detail.on() || slot >= detail_count {
                self.has_coarse_visible = true;
            }
            if slot < detail_count
                && let Some(ref mut p) = packets
                && r.detail.on()
            {
                p.region_ids[slot] = r.domain.id;
                if r.detail.ground == 1 && r.domain.solver == SOLVER_SHALLOW {
                    let terrain = world.map(|w| &w.stage.terrain);
                    p.ground[slot] = detail::sample_ground(&r.domain, terrain);
                    r.detail.ground = 2;
                    p.ground_generation = p.ground_generation.wrapping_add(1);
                }
                detail::describe_region(
                    &mut p.spec[slot],
                    r,
                    slot,
                    detail_count,
                    pool_bricks,
                    pool_particles,
                    atlas_h,
                    glow_h,
                    self.tick,
                    world,
                );
            }
        }

        self.gpu_detail = packets;
    }

    /// Move every place in the world, in the regions and in the packets made from them.
    fn shift(&mut self, delta: [f32; 3]) {
        for r in &mut self.regions {
            shift_place(&mut r.domain.center, delta);
            let geos = (r.sources.iter_mut().map(|x| &mut x.geo))
                .chain(r.colliders.iter_mut().map(|x| &mut x.geo))
                .chain(r.sensors.iter_mut().map(|x| &mut x.geo))
                .chain(r.detail.nozzles.iter_mut().map(|x| &mut x.geo));
            for geo in geos {
                shift_place(&mut geo.center, delta);
            }
            for field in &mut r.fields {
                shift_place(&mut field.center, delta);
            }
            r.boundary.height += delta[1];
            if let Some(light) = &mut r.emission.light {
                light.position += Vec3::from_array(delta);
                light.previous_position += Vec3::from_array(delta);
            }
            if let Some(display) = &mut r.cached_display {
                display.shift(delta);
            }
        }
        for (slot, id) in self.gpu_slot_region_ids.iter().enumerate() {
            let Some(region) = self.regions.iter().find(|r| *id != 0 && r.domain.id == *id) else {
                continue;
            };
            self.gpu_flow[slot].shift(delta);
            if region.detail.on()
                && let Some(packets) = &mut self.gpu_detail
                && slot < packets.spec.len()
            {
                detail::shift_region(&mut packets.spec[slot], region.fields.len(), delta);
            }
        }
    }
}

// ============================================================================
// LightFeed (exposes dynamic fire/thermal fluid lights to core clustered lighting)
// ============================================================================

impl LightFeed for FluidsState {
    fn collect_lights(&self, out: &mut Vec<PluginLight>) {
        let mut lights: Vec<PluginLight> = self
            .regions
            .iter()
            .filter_map(|r| r.emission.light)
            .collect();
        lights.sort_by_key(|l| (std::cmp::Reverse(l.priority), l.id));
        out.extend(lights);
    }
}

// ============================================================================
// Canonical Deterministic Binary Snapshot / Restore (`b"PEFL"`, v1)
// ============================================================================

fn put_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}
fn put_bool(out: &mut Vec<u8>, v: bool) {
    out.push(u8::from(v));
}
fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&canon_f32(v).to_le_bytes());
}
fn put_f64(out: &mut Vec<u8>, v: f64) {
    out.extend_from_slice(&canon_f64(v).to_le_bytes());
}
fn put_v3(out: &mut Vec<u8>, v: [f32; 3]) {
    for c in v {
        put_f32(out, c);
    }
}
fn put_q4(out: &mut Vec<u8>, q: [f32; 4]) {
    for c in q {
        put_f32(out, c);
    }
}
fn put_opt_str(out: &mut Vec<u8>, s: &Option<String>) {
    match s {
        Some(text) => {
            put_u8(out, 1);
            let bytes = text.as_bytes();
            put_u32(out, bytes.len() as u32);
            out.extend_from_slice(bytes);
        }
        None => put_u8(out, 0),
    }
}
fn put_geom(out: &mut Vec<u8>, g: &Geom) {
    put_v3(out, g.center);
    put_v3(out, g.offset);
    put_v3(out, g.half);
    put_q4(out, g.q);
    put_v3(out, g.velocity);
    put_opt_str(out, &g.target);
    put_u32(out, g.shape);
    put_bool(out, g.missing);
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.pos.saturating_add(n) > self.bytes.len() {
            return Err("truncated pe-fluids snapshot".into());
        }
        let s = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn bool(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!("invalid bool byte {other} in pe-fluids snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let mut b = [0u8; 4];
        b.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        let mut b = [0u8; 4];
        b.copy_from_slice(self.take(4)?);
        let v = f32::from_le_bytes(b);
        if !v.is_finite() {
            return Err("non-finite f32 in pe-fluids snapshot".into());
        }
        Ok(canon_f32(v))
    }
    fn f64(&mut self) -> Result<f64> {
        let mut b = [0u8; 8];
        b.copy_from_slice(self.take(8)?);
        let v = f64::from_le_bytes(b);
        if !v.is_finite() {
            return Err("non-finite f64 in pe-fluids snapshot".into());
        }
        Ok(canon_f64(v))
    }
    fn v3(&mut self) -> Result<[f32; 3]> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
    fn q4(&mut self) -> Result<[f32; 4]> {
        Ok([self.f32()?, self.f32()?, self.f32()?, self.f32()?])
    }
    fn opt_str(&mut self) -> Result<Option<String>> {
        match self.u8()? {
            0 => Ok(None),
            1 => {
                let len = self.u32()? as usize;
                if len > 4096 {
                    return Err("oversized string in pe-fluids snapshot".into());
                }
                let slice = self.take(len)?;
                let s = std::str::from_utf8(slice)
                    .map_err(|_| "invalid utf-8 in pe-fluids snapshot")?;
                Ok(Some(s.to_string()))
            }
            _ => Err("invalid optional string tag in pe-fluids snapshot".into()),
        }
    }
    fn geom(&mut self) -> Result<Geom> {
        Ok(Geom {
            center: self.v3()?,
            offset: self.v3()?,
            half: self.v3()?,
            q: self.q4()?,
            velocity: self.v3()?,
            target: self.opt_str()?,
            shape: self.u32()?,
            missing: self.bool()?,
        })
    }
}

impl PluginState for FluidsState {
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
        let mut out = Vec::with_capacity(4096);
        out.extend_from_slice(SNAPSHOT_MAGIC);
        put_u32(&mut out, SNAPSHOT_VERSION);
        put_u32(&mut out, self.tick);
        put_u32(&mut out, self.seq);
        put_u32(&mut out, self.world_seed);
        put_bool(&mut out, self.detailed);
        put_u32(&mut out, self.config.detail_bricks.unwrap_or(0));
        put_u32(&mut out, self.config.detail_particles.unwrap_or(0));

        put_u32(&mut out, self.regions.len() as u32);
        for r in &self.regions {
            let a = &r.domain;
            put_u32(&mut out, a.id);
            put_u32(&mut out, a.solver);
            put_u32(&mut out, a.mode);
            put_u32(&mut out, a.material);
            for k in 0..3 {
                put_u32(&mut out, a.shape[k] as u32);
            }
            put_u32(&mut out, a.count as u32);
            put_v3(&mut out, a.size);
            put_v3(&mut out, a.center);
            put_q4(&mut out, a.q);
            put_v3(&mut out, a.frame);
            put_u32(&mut out, a.work);
            put_u32(&mut out, a.iterations);
            put_u32(&mut out, a.interval);
            put_u32(&mut out, a.substeps);
            put_u32(&mut out, a.max_steps);
            put_f32(&mut out, a.limit);
            put_u32(&mut out, a.seed);
            put_u32(&mut out, a.open);
            put_bool(&mut out, a.terrain);
            put_v3(&mut out, a.slope);
            put_v3(&mut out, a.gravity);
            put_u32(&mut out, a.delay);
            put_u32(&mut out, a.start);
            put_u32(&mut out, a.time);
            put_u32(&mut out, a.moved);
            put_u32(&mut out, a.cache_tick);

            // Cells
            put_u32(&mut out, r.cells.len() as u32);
            for c in &r.cells {
                put_v3(&mut out, c.v);
                put_f32(&mut out, c.d);
                put_f32(&mut out, c.h);
                put_f32(&mut out, c.p);
                put_f32(&mut out, c.bed);
                put_f32(&mut out, c.solid);
            }
            // Parcels
            put_u32(&mut out, r.parcels.len() as u32);
            for p in &r.parcels {
                put_v3(&mut out, p.x);
                put_f32(&mut out, p.m);
                put_v3(&mut out, p.v);
                put_f32(&mut out, p.age);
            }
            // Material
            let m = &r.mat;
            put_f32(&mut out, m.density);
            put_f32(&mut out, m.viscosity);
            put_f32(&mut out, m.drag);
            put_f32(&mut out, m.dissipation);
            put_f32(&mut out, m.cooling);
            put_f32(&mut out, m.buoyancy);
            put_f32(&mut out, m.vorticity);
            put_f32(&mut out, m.extinction);
            put_v3(&mut out, m.absorption);
            put_v3(&mut out, m.tint);
            put_f32(&mut out, m.scattering);
            put_f32(&mut out, m.roughness);
            put_f32(&mut out, m.ior);
            put_f32(&mut out, m.emission);

            // Boundary
            let b = &r.boundary;
            put_u32(&mut out, b.face);
            put_f32(&mut out, b.height);
            put_v3(&mut out, b.velocity);
            put_u32(&mut out, b.stamp);
            put_u32(&mut out, b.provider);
            put_v3(&mut out, b.wind);

            // Ledger
            let l = &r.ledger;
            put_f64(&mut out, l.initial);
            put_f64(&mut out, l.reservoir);
            put_f64(&mut out, l.requested);
            put_f64(&mut out, l.admitted);
            put_f64(&mut out, l.removed);
            put_f64(&mut out, l.overflow);
            put_f64(&mut out, l.escaped);
            put_f64(&mut out, l.transfer_in);
            put_f64(&mut out, l.transfer_out);
            put_f64(&mut out, l.emitted);
            put_f64(&mut out, l.returned);
            put_f64(&mut out, l.contained);
            put_f64(&mut out, l.displaced);
            put_f64(&mut out, l.loss);

            // Diagnostics
            let st = &r.stats;
            put_u32(&mut out, st.active);
            put_u32(&mut out, st.solids);
            put_u32(&mut out, st.particles);
            put_u32(&mut out, st.reseeded);
            put_u32(&mut out, st.rejected);
            put_u32(&mut out, st.clipped);
            put_u32(&mut out, st.saturated);
            put_f32(&mut out, st.residual);
            put_f32(&mut out, st.divergence);
            put_f32(&mut out, st.peak);
            put_u32(&mut out, st.steps);
            put_u32(&mut out, st.missing);

            // Sources
            put_u32(&mut out, r.sources.len() as u32);
            for s in &r.sources {
                put_u32(&mut out, s.id);
                put_geom(&mut out, &s.geo);
                put_bool(&mut out, s.drain);
                put_f32(&mut out, s.rate);
                put_f32(&mut out, s.heat);
                put_f32(&mut out, s.concentration);
                put_u32(&mut out, s.seed);
                put_u32(&mut out, s.start);
                put_u32(&mut out, s.end);
                put_u32(&mut out, s.ramp);
                put_u32(&mut out, s.pulse);
                put_f32(&mut out, s.duty);
                put_u32(&mut out, s.supply);
                put_f64(&mut out, s.requested);
                put_f64(&mut out, s.admitted);
                put_f64(&mut out, s.removed);
                put_f64(&mut out, s.overflow);
                put_bool(&mut out, s.active);
            }

            // Colliders
            put_u32(&mut out, r.colliders.len() as u32);
            for c in &r.colliders {
                put_u32(&mut out, c.id);
                put_geom(&mut out, &c.geo);
            }

            // Fields
            put_u32(&mut out, r.fields.len() as u32);
            for f in &r.fields {
                put_u32(&mut out, f.id);
                put_u32(&mut out, f.kind);
                put_u32(&mut out, f.oper);
                put_u32(&mut out, f.priority);
                put_u32(&mut out, f.start);
                put_u32(&mut out, f.end);
                put_v3(&mut out, f.center);
                put_v3(&mut out, f.half);
                put_v3(&mut out, f.axis);
                put_v3(&mut out, f.vector);
                put_f32(&mut out, f.k);
                put_f32(&mut out, f.fall);
            }

            // Sensors
            put_u32(&mut out, r.sensors.len() as u32);
            for s in &r.sensors {
                put_u32(&mut out, s.id);
                put_geom(&mut out, &s.geo);
                put_f32(&mut out, s.enter);
                put_f32(&mut out, s.exit);
                put_f32(&mut out, s.fraction);
                put_bool(&mut out, s.active);
                put_u32(&mut out, s.event);
                put_u32(&mut out, s.stamp);
                put_u32(&mut out, s.enters);
                put_u32(&mut out, s.exits);
            }

            // Thermal + Emission
            let th = &r.thermal;
            put_bool(&mut out, th.enabled);
            put_u32(&mut out, th.priority);
            put_f32(&mut out, th.ambient);
            put_f32(&mut out, th.peak);
            put_f32(&mut out, th.emissivity);
            put_f32(&mut out, th.area_density);
            put_f32(&mut out, th.cutoff);
            put_f32(&mut out, th.range);
            put_f32(&mut out, th.scattering);

            let em = &r.emission;
            put_u32(&mut out, em.tick);
            put_u32(&mut out, em.contributing);
            put_f32(&mut out, em.watts);
            put_f32(&mut out, em.kelvin);
            put_f32(&mut out, em.area);
            put_f32(&mut out, em.flux);
            put_bool(&mut out, em.rejected);
            match em.light {
                Some(pl) => {
                    put_u8(&mut out, 1);
                    put_u32(&mut out, pl.id);
                    put_u32(&mut out, pl.priority);
                    put_v3(&mut out, pl.position.to_array());
                    put_v3(&mut out, pl.previous_position.to_array());
                    put_f32(&mut out, pl.radius);
                    put_v3(&mut out, pl.color.to_array());
                    put_f32(&mut out, pl.lumens);
                    put_f32(&mut out, pl.previous_lumens);
                    put_f32(&mut out, pl.scattering);
                }
                None => put_u8(&mut out, 0),
            }

            // Detail config & nozzles
            let d = &r.detail;
            put_bool(&mut out, d.enabled);
            put_u32(&mut out, d.share);
            put_u32(&mut out, d.generation);
            put_u32(&mut out, d.ground);
            put_f32(&mut out, d.follow);
            put_f32(&mut out, d.shadow);
            put_f32(&mut out, d.turbulence);
            put_f32(&mut out, d.fuel);
            put_f32(&mut out, d.ignition);
            put_f32(&mut out, d.burn);
            put_f32(&mut out, d.chill);
            put_f32(&mut out, d.lift);
            put_f32(&mut out, d.release);
            put_f32(&mut out, d.expansion);
            put_f32(&mut out, d.soot);
            put_f32(&mut out, d.kelvin);
            put_f32(&mut out, d.cohesion);
            put_f32(&mut out, d.yields);
            put_f32(&mut out, d.splash);
            put_f32(&mut out, d.foam);
            put_f32(&mut out, d.capacity);
            put_u32(&mut out, d.bricks);
            put_u32(&mut out, d.particles);
            put_u32(&mut out, d.atlas_height);
            put_u32(&mut out, d.glow_height);
            for q in 0..2 {
                for k in 0..3 {
                    put_u32(&mut out, d.dims[q][k]);
                }
            }
            put_u32(&mut out, d.nozzles.len() as u32);
            for z in &d.nozzles {
                put_u32(&mut out, z.id);
                put_geom(&mut out, &z.geo);
            }

            put_q4(&mut out, r.impact);
            match &r.cached_display {
                Some(disp) => {
                    put_u8(&mut out, 2);
                    put_u32(&mut out, disp.rows.len() as u32);
                    for row in &disp.rows {
                        put_q4(&mut out, *row);
                    }
                }
                None => put_u8(&mut out, 0),
            }
        }

        // Transfers
        put_u32(&mut out, self.transfers.len() as u32);
        for (tr, terms) in &self.transfers {
            put_u32(&mut out, tr.event);
            put_u32(&mut out, tr.source);
            put_u32(&mut out, tr.destination);
            put_u32(&mut out, tr.stamp);
            put_u32(&mut out, tr.tick);
            put_f32(&mut out, tr.debited);
            put_f32(&mut out, tr.credited);
            put_f32(&mut out, tr.spill);
            put_u32(&mut out, tr.duplicates);
            put_u32(&mut out, terms.gate);
            put_f32(&mut out, terms.requested);
            put_bool(&mut out, terms.spill_allowed);
        }

        out
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        if r.take(4)? != SNAPSHOT_MAGIC {
            return Err("invalid pe-fluids snapshot magic".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported pe-fluids snapshot version {version}"));
        }
        let tick = r.u32()?;
        let seq = r.u32()?;
        let world_seed = r.u32()?;
        let detailed = r.bool()?;
        let cfg_detail_bricks = match r.u32()? {
            0 => None,
            v => Some(v),
        };
        let cfg_detail_particles = match r.u32()? {
            0 => None,
            v => Some(v),
        };

        let region_count = r.u32()? as usize;
        if region_count > MAX_REGIONS {
            return Err("pe-fluids snapshot exceeds MAX_REGIONS".into());
        }
        let mut regions = Vec::with_capacity(region_count);
        for _ in 0..region_count {
            let id = r.u32()?;
            let solver = r.u32()?;
            let mode = r.u32()?;
            let material = r.u32()?;
            let shape = [r.u32()? as usize, r.u32()? as usize, r.u32()? as usize];
            let count = r.u32()? as usize;
            let size = r.v3()?;
            let center = r.v3()?;
            let q = r.q4()?;
            let frame = r.v3()?;
            let work = r.u32()?;
            let iterations = r.u32()?;
            let interval = r.u32()?.max(1);
            let substeps = r.u32()?.max(1);
            let max_steps = r.u32()?.max(1);
            let limit = r.f32()?;
            let seed = r.u32()?;
            let open = r.u32()?;
            let terrain = r.bool()?;
            let slope = r.v3()?;
            let gravity = r.v3()?;
            let delay = r.u32()?;
            let start = r.u32()?;
            let time = r.u32()?;
            let moved = r.u32()?;
            let cache_tick = r.u32()?;

            let mut stride = [1usize; 3];
            let mut total_cells = 1usize;
            let mut dx = [0.0f32; 3];
            for k in 0..3 {
                if shape[k] == 0 {
                    return Err("zero axis dimension in pe-fluids snapshot".into());
                }
                stride[k] = total_cells;
                total_cells = total_cells
                    .checked_mul(shape[k])
                    .ok_or("cell count overflow in pe-fluids snapshot")?;
                dx[k] = size[k] / shape[k] as f32;
            }
            if total_cells > MAX_CELLS || count > MAX_PARCELS {
                return Err("grid or parcel count exceeds bounds in pe-fluids snapshot".into());
            }

            let cell_len = r.u32()? as usize;
            if cell_len != total_cells {
                return Err("cell count mismatch in pe-fluids snapshot".into());
            }
            let mut cells = Vec::with_capacity(cell_len);
            for _ in 0..cell_len {
                cells.push(Cell {
                    v: r.v3()?,
                    d: r.f32()?,
                    h: r.f32()?,
                    p: r.f32()?,
                    bed: r.f32()?,
                    solid: r.f32()?,
                });
            }

            let parcel_len = r.u32()? as usize;
            if parcel_len != count {
                return Err("parcel count mismatch in pe-fluids snapshot".into());
            }
            let mut parcels = Vec::with_capacity(parcel_len);
            for _ in 0..parcel_len {
                parcels.push(Parcel {
                    x: r.v3()?,
                    m: r.f32()?,
                    v: r.v3()?,
                    age: r.f32()?,
                });
            }

            let mat = MaterialProps {
                density: r.f32()?,
                viscosity: r.f32()?,
                drag: r.f32()?,
                dissipation: r.f32()?,
                cooling: r.f32()?,
                buoyancy: r.f32()?,
                vorticity: r.f32()?,
                extinction: r.f32()?,
                absorption: r.v3()?,
                tint: r.v3()?,
                scattering: r.f32()?,
                roughness: r.f32()?,
                ior: r.f32()?,
                emission: r.f32()?,
            };
            let boundary = Boundary {
                face: r.u32()?,
                height: r.f32()?,
                velocity: r.v3()?,
                stamp: r.u32()?,
                provider: r.u32()?,
                wind: r.v3()?,
            };
            let ledger = Ledger {
                initial: r.f64()?,
                reservoir: r.f64()?,
                requested: r.f64()?,
                admitted: r.f64()?,
                removed: r.f64()?,
                overflow: r.f64()?,
                escaped: r.f64()?,
                transfer_in: r.f64()?,
                transfer_out: r.f64()?,
                emitted: r.f64()?,
                returned: r.f64()?,
                contained: r.f64()?,
                displaced: r.f64()?,
                loss: r.f64()?,
            };
            let stats = Diagnostics {
                active: r.u32()?,
                solids: r.u32()?,
                particles: r.u32()?,
                reseeded: r.u32()?,
                rejected: r.u32()?,
                clipped: r.u32()?,
                saturated: r.u32()?,
                residual: r.f32()?,
                divergence: r.f32()?,
                peak: r.f32()?,
                steps: r.u32()?,
                missing: r.u32()?,
            };

            let src_len = r.u32()? as usize;
            if src_len > MAX_SOURCES {
                return Err("source count exceeds MAX_SOURCES in pe-fluids snapshot".into());
            }
            let mut sources = Vec::with_capacity(src_len);
            for _ in 0..src_len {
                sources.push(Source {
                    id: r.u32()?,
                    geo: r.geom()?,
                    drain: r.bool()?,
                    rate: r.f32()?,
                    heat: r.f32()?,
                    concentration: r.f32()?,
                    seed: r.u32()?,
                    start: r.u32()?,
                    end: r.u32()?,
                    ramp: r.u32()?,
                    pulse: r.u32()?,
                    duty: r.f32()?,
                    supply: r.u32()?,
                    requested: r.f64()?,
                    admitted: r.f64()?,
                    removed: r.f64()?,
                    overflow: r.f64()?,
                    active: r.bool()?,
                });
            }

            let col_len = r.u32()? as usize;
            if col_len > MAX_COLLIDERS {
                return Err("collider count exceeds MAX_COLLIDERS in pe-fluids snapshot".into());
            }
            let mut colliders = Vec::with_capacity(col_len);
            for _ in 0..col_len {
                colliders.push(Solid {
                    id: r.u32()?,
                    geo: r.geom()?,
                });
            }

            let fld_len = r.u32()? as usize;
            if fld_len > MAX_FIELDS {
                return Err("field count exceeds MAX_FIELDS in pe-fluids snapshot".into());
            }
            let mut fields = Vec::with_capacity(fld_len);
            for _ in 0..fld_len {
                fields.push(Field {
                    id: r.u32()?,
                    kind: r.u32()?,
                    oper: r.u32()?,
                    priority: r.u32()?,
                    start: r.u32()?,
                    end: r.u32()?,
                    center: r.v3()?,
                    half: r.v3()?,
                    axis: r.v3()?,
                    vector: r.v3()?,
                    k: r.f32()?,
                    fall: r.f32()?,
                });
            }

            let sns_len = r.u32()? as usize;
            if sns_len > MAX_SENSORS {
                return Err("sensor count exceeds MAX_SENSORS in pe-fluids snapshot".into());
            }
            let mut sensors = Vec::with_capacity(sns_len);
            for _ in 0..sns_len {
                sensors.push(Sensor {
                    id: r.u32()?,
                    geo: r.geom()?,
                    enter: r.f32()?,
                    exit: r.f32()?,
                    fraction: r.f32()?,
                    active: r.bool()?,
                    event: r.u32()?,
                    stamp: r.u32()?,
                    enters: r.u32()?,
                    exits: r.u32()?,
                });
            }

            let thermal = Thermal {
                enabled: r.bool()?,
                priority: r.u32()?,
                ambient: r.f32()?,
                peak: r.f32()?,
                emissivity: r.f32()?,
                area_density: r.f32()?,
                cutoff: r.f32()?,
                range: r.f32()?,
                scattering: r.f32()?,
            };
            let emission = Emission {
                tick: r.u32()?,
                contributing: r.u32()?,
                watts: r.f32()?,
                kelvin: r.f32()?,
                area: r.f32()?,
                flux: r.f32()?,
                rejected: r.bool()?,
                light: match r.u8()? {
                    0 => None,
                    1 => Some(PluginLight {
                        id: r.u32()?,
                        priority: r.u32()?,
                        position: Vec3::from_array(r.v3()?),
                        previous_position: Vec3::from_array(r.v3()?),
                        radius: r.f32()?,
                        color: Vec3::from_array(r.v3()?),
                        lumens: r.f32()?,
                        previous_lumens: r.f32()?,
                        scattering: r.f32()?,
                    }),
                    _ => return Err("invalid light tag in pe-fluids snapshot".into()),
                },
            };

            let mut det = Detail {
                enabled: r.bool()?,
                share: r.u32()?,
                generation: r.u32()?,
                ground: r.u32()?,
                follow: r.f32()?,
                shadow: r.f32()?,
                turbulence: r.f32()?,
                fuel: r.f32()?,
                ignition: r.f32()?,
                burn: r.f32()?,
                chill: r.f32()?,
                lift: r.f32()?,
                release: r.f32()?,
                expansion: r.f32()?,
                soot: r.f32()?,
                kelvin: r.f32()?,
                cohesion: r.f32()?,
                yields: r.f32()?,
                splash: r.f32()?,
                foam: r.f32()?,
                capacity: r.f32()?,
                bricks: r.u32()?,
                particles: r.u32()?,
                atlas_height: r.u32()?,
                glow_height: r.u32()?,
                dims: [[0; 3]; 2],
                nozzles: Vec::new(),
            };
            for q_idx in 0..2 {
                for k in 0..3 {
                    det.dims[q_idx][k] = r.u32()?;
                }
            }
            let noz_len = r.u32()? as usize;
            if noz_len > MAX_NOZZLES {
                return Err("nozzle count exceeds MAX_NOZZLES in pe-fluids snapshot".into());
            }
            for _ in 0..noz_len {
                det.nozzles.push(Nozzle {
                    id: r.u32()?,
                    geo: r.geom()?,
                });
            }
            // Mark shallow ground dirty so it re-samples cleanly on first tick after restore.
            if det.enabled && solver == SOLVER_SHALLOW {
                det.ground = 1;
            }

            let impact = r.q4()?;
            let cached_display = match r.u8()? {
                0 => None,
                1 => {
                    let mut rows = vec![[0.0f32; 4]; GPU_FLOW_ROWS_PER_SLOT];
                    for row in &mut rows {
                        *row = r.q4()?;
                    }
                    Some(Box::new(GpuDisplaySlot { rows }))
                }
                2 => {
                    let len = r.u32()? as usize;
                    if len > 256_000 {
                        return Err("cached_display row count exceeds bound in pe-fluids snapshot".into());
                    }
                    let mut rows = Vec::with_capacity(len);
                    for _ in 0..len {
                        rows.push(r.q4()?);
                    }
                    Some(Box::new(GpuDisplaySlot { rows }))
                }
                _ => return Err("invalid cached_display tag in pe-fluids snapshot".into()),
            };

            regions.push(FluidRegion {
                domain: Domain {
                    id,
                    solver,
                    mode,
                    material,
                    shape,
                    stride,
                    cells: total_cells,
                    count,
                    size,
                    dx,
                    center,
                    q,
                    frame,
                    work,
                    iterations,
                    interval,
                    substeps,
                    max_steps,
                    limit,
                    seed,
                    open,
                    terrain,
                    slope,
                    gravity,
                    delay,
                    start,
                    time,
                    moved,
                    cache_tick,
                },
                cells,
                parcels,
                mat,
                boundary,
                ledger,
                stats,
                sources,
                colliders,
                fields,
                sensors,
                thermal,
                emission,
                detail: det,
                impact,
                cached_display,
            });
        }

        let tr_len = r.u32()? as usize;
        if tr_len > MAX_TRANSFERS {
            return Err("transfer count exceeds MAX_TRANSFERS in pe-fluids snapshot".into());
        }
        let mut transfers = Vec::with_capacity(tr_len);
        for _ in 0..tr_len {
            let tr = Transfer {
                event: r.u32()?,
                source: r.u32()?,
                destination: r.u32()?,
                stamp: r.u32()?,
                tick: r.u32()?,
                debited: r.f32()?,
                credited: r.f32()?,
                spill: r.f32()?,
                duplicates: r.u32()?,
            };
            let terms = ReleaseTerms {
                gate: r.u32()?,
                requested: r.f32()?,
                spill_allowed: r.bool()?,
            };
            transfers.push((tr, terms));
        }

        if r.pos != bytes.len() {
            return Err("trailing bytes in pe-fluids snapshot".into());
        }

        self.tick = tick;
        self.seq = seq;
        self.world_seed = world_seed;
        self.detailed = detailed;
        self.config.detail_bricks = cfg_detail_bricks;
        self.config.detail_particles = cfg_detail_particles;
        self.regions = regions;
        self.transfers = transfers;
        self.refresh_gpu_caches(None);
        Ok(())
    }
}

// ============================================================================
// SimPlugin implementation for FluidsPlugin
// ============================================================================

fn ack_result_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "accepted": {"type": "boolean"},
            "code": {"type": "integer"},
            "field": {"type": "integer"},
            "limit": {"type": "integer"}
        },
        "required": ["accepted", "code", "field", "limit"]
    })
}

fn vec3_schema() -> Value {
    json!({
        "type": "array",
        "items": {"type": "number"},
        "minItems": 3,
        "maxItems": 3
    })
}

fn quat_schema() -> Value {
    json!({
        "type": "array",
        "items": {"type": "number"},
        "minItems": 4,
        "maxItems": 4
    })
}

impl SimPlugin for FluidsPlugin {
    fn id(&self) -> PluginId {
        "fluids"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        project_uses_fluids(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = match FluidsConfig::from_project(ctx.project)? {
            Some(c) => c,
            None => FluidsConfig::from_value(ctx.config)?,
        };
        let state = FluidsState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let fluids = state
            .as_any_mut()
            .downcast_mut::<FluidsState>()
            .ok_or("invalid FluidsState")?;
        // Sync target-bound colliders/sensors/sources against pre-physics presentations if needed.
        let world = WorldAccess {
            stage: ctx.stage,
            physics: ctx.physics,
            poses: ctx.poses,
            atmosphere: None,
            water: None,
        };
        for r in &mut fluids.regions {
            if r.domain.cache_tick != 0 {
                continue;
            }
            for s in &mut r.sources {
                if s.geo.target.is_some() {
                    s.geo.update(false, 0.0, Some(&world));
                }
            }
        }
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let fluids = state
            .as_any_mut()
            .downcast_mut::<FluidsState>()
            .ok_or("invalid FluidsState")?;
        fluids.step_post_physics(ctx);
        Ok(())
    }

    fn light_feed<'a>(&self, state: &'a dyn PluginState) -> Option<&'a dyn LightFeed> {
        let fluids = state.as_any().downcast_ref::<FluidsState>()?;
        Some(fluids)
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let fluids = state
            .as_any_mut()
            .downcast_mut::<FluidsState>()
            .ok_or("invalid FluidsState")?;
        fluids.shift(delta);
        Ok(())
    }

    fn carry(
        &self,
        _prev: &dyn PluginState,
        _next: &mut dyn PluginState,
        _carry: &world::levels::Carry,
    ) -> Result<()> {
        // Local fluid volumes are stage-scoped; fresh levels begin from their authored fluid state.
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        let v3 = vec3_schema();
        let q4 = quat_schema();
        let ack = ack_result_schema();
        PluginScriptSchema {
            components: vec![
                ComponentSchemaDesc {
                    name: FluidDomainComponent::COMPONENT_NAME,
                    summary: FluidDomainComponent::COMPONENT_SUMMARY,
                    schema: FluidDomainComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: FluidEmitterComponent::COMPONENT_NAME,
                    summary: FluidEmitterComponent::COMPONENT_SUMMARY,
                    schema: FluidEmitterComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: FluidColliderComponent::COMPONENT_NAME,
                    summary: FluidColliderComponent::COMPONENT_SUMMARY,
                    schema: FluidColliderComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: FluidFieldComponent::COMPONENT_NAME,
                    summary: FluidFieldComponent::COMPONENT_SUMMARY,
                    schema: FluidFieldComponent::component_schema(),
                },
                ComponentSchemaDesc {
                    name: FluidWatcherComponent::COMPONENT_NAME,
                    summary: FluidWatcherComponent::COMPONENT_SUMMARY,
                    schema: FluidWatcherComponent::component_schema(),
                },
            ],
            methods: vec![
                // --- 15 Commands ---
                ScriptMethodDesc::command(
                    "create",
                    "Create a local coarse fluid region (gas2d, gas3d, shallow, flip2d, flip3d).",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "solver": {"type": "integer"},
                            "mode": {"type": "integer"},
                            "material": {"type": "integer"},
                            "size": v3,
                            "resolution": v3,
                            "center": v3,
                            "rotation": q4,
                            "particles": {"type": "integer"},
                            "iterations": {"type": "integer"},
                            "interval": {"type": "integer"},
                            "maxSubsteps": {"type": "integer"},
                            "maxSpeed": {"type": "number"},
                            "required": {"type": "integer"},
                            "seed": {"type": "integer"},
                            "openFaces": {"type": "integer"},
                            "terrain": {"type": "boolean"},
                            "slope": v3,
                            "initialVolume": {"type": "number"},
                            "returnTicks": {"type": "integer"},
                            "initialConcentration": {"type": "number"},
                            "initialHeat": {"type": "number"},
                            "gravity": v3
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "move",
                    "Translate or yaw-rotate a non-terrain fluid region.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "center": v3,
                            "rotation": q4
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "cacheFrame",
                    "Load a held 848-row visual cache frame into a visual-only region.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "first": {"type": "array", "items": q4},
                            "second": {"type": "array", "items": q4},
                            "third": {"type": "array", "items": q4},
                            "fourth": {"type": "array", "items": q4}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "material",
                    "Update physical and optical material properties of a fluid region.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "density": {"type": "number"},
                            "viscosity": {"type": "number"},
                            "drag": {"type": "number"},
                            "dissipation": {"type": "number"},
                            "cooling": {"type": "number"},
                            "buoyancy": {"type": "number"},
                            "vorticity": {"type": "number"},
                            "extinction": {"type": "number"},
                            "absorption": v3,
                            "tint": v3,
                            "scattering": {"type": "number"},
                            "roughness": {"type": "number"},
                            "ior": {"type": "number"},
                            "emission": {"type": "number"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "radiator",
                    "Configure optional blackbody thermal light publication (LightFeed) on a gas region.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "enabled": {"type": "boolean"},
                            "ambientK": {"type": "number"},
                            "fullHeatK": {"type": "number"},
                            "emissivity": {"type": "number"},
                            "areaPerM3": {"type": "number"},
                            "cutoffLux": {"type": "number"},
                            "maxRadius": {"type": "number"},
                            "scattering": {"type": "number"},
                            "priority": {"type": "integer"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "detail",
                    "Enable or configure the presentation-only detailed 3D GPU fire/smoke/water/mud layer.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "enabled": {"type": "boolean"},
                            "share": {"type": "integer"},
                            "follow": {"type": "number"},
                            "shadow": {"type": "number"},
                            "turbulence": {"type": "number"},
                            "fuelRatio": {"type": "number"},
                            "ignition": {"type": "number"},
                            "burnRate": {"type": "number"},
                            "coolingGain": {"type": "number"},
                            "buoyancyGain": {"type": "number"},
                            "heatRelease": {"type": "number"},
                            "expansion": {"type": "number"},
                            "soot": {"type": "number"},
                            "flameK": {"type": "number"},
                            "cohesion": {"type": "number"},
                            "yieldStress": {"type": "number"},
                            "splash": {"type": "number"},
                            "foam": {"type": "number"},
                            "capacity": {"type": "number"},
                            "bricks": {"type": "integer"},
                            "particles": {"type": "integer"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "nozzle",
                    "Override the detailed-layer opening geometry of one emitter.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "source": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "shape": {"type": "integer"},
                            "center": v3,
                            "half": v3,
                            "rotation": q4,
                            "velocity": v3,
                            "target": {"type": ["string", "null"]}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "emitter",
                    "Create, replace, or remove a fluid emitter source.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "shape": {"type": "integer"},
                            "center": v3,
                            "half": v3,
                            "rotation": q4,
                            "velocity": v3,
                            "target": {"type": ["string", "null"]},
                            "flowM3s": {"type": "number"},
                            "heat": {"type": "number"},
                            "concentration": {"type": "number"},
                            "start": {"type": "integer"},
                            "end": {"type": "integer"},
                            "rampTicks": {"type": "integer"},
                            "pulseTicks": {"type": "integer"},
                            "duty": {"type": "number"},
                            "seed": {"type": "integer"},
                            "supply": {"type": "integer"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "drain",
                    "Create, replace, or remove a fluid drain sink.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "shape": {"type": "integer"},
                            "center": v3,
                            "half": v3,
                            "rotation": q4,
                            "velocity": v3,
                            "target": {"type": ["string", "null"]},
                            "flowM3s": {"type": "number"},
                            "heat": {"type": "number"},
                            "concentration": {"type": "number"},
                            "start": {"type": "integer"},
                            "end": {"type": "integer"},
                            "rampTicks": {"type": "integer"},
                            "pulseTicks": {"type": "integer"},
                            "duty": {"type": "number"},
                            "seed": {"type": "integer"},
                            "supply": {"type": "integer"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "setFlow",
                    "Update only the flow rate (m³/s) of an existing emitter or drain.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "source": {"type": "integer"},
                            "flowM3s": {"type": "number"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "collider",
                    "Create, replace, or remove a fluid solid collider proxy.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "shape": {"type": "integer"},
                            "center": v3,
                            "half": v3,
                            "rotation": q4,
                            "velocity": v3,
                            "target": {"type": ["string", "null"]}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "field",
                    "Create, replace, or remove an ellipsoidal force, thermal, or density field.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "kind": {"type": "integer"},
                            "operation": {"type": "integer"},
                            "priority": {"type": "integer"},
                            "start": {"type": "integer"},
                            "end": {"type": "integer"},
                            "center": v3,
                            "half": v3,
                            "axis": v3,
                            "vector": v3,
                            "strength": {"type": "number"},
                            "falloff": {"type": "number"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "watch",
                    "Create, replace, or remove a 3x3x3 liquid immersion contact watcher.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"},
                            "remove": {"type": "boolean"},
                            "center": v3,
                            "half": v3,
                            "rotation": q4,
                            "velocity": v3,
                            "target": {"type": ["string", "null"]},
                            "enter": {"type": "number"},
                            "exit": {"type": "number"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "boundary",
                    "Bind wind or external water height/velocity boundary conditions.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "face": {"type": "integer"},
                            "provider": {"type": "integer"},
                            "height": {"type": "number"},
                            "velocity": v3,
                            "wind": v3,
                            "stamp": {"type": "integer"}
                        }
                    }),
                    ack.clone(),
                ),
                ScriptMethodDesc::command(
                    "release",
                    "Atomically remove a gate collider and transfer shallow water between two regions.",
                    json!({
                        "type": "object",
                        "properties": {
                            "source": {"type": "integer"},
                            "destination": {"type": "integer"},
                            "gate": {"type": "integer"},
                            "event": {"type": "integer"},
                            "stamp": {"type": "integer"},
                            "volume": {"type": "number"},
                            "spill": {"type": "boolean"}
                        }
                    }),
                    ack,
                ),
                // --- 14 Queries ---
                ScriptMethodDesc::query(
                    "validate",
                    "Dry-run validate a candidate fluid region allocation and return cost estimates.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "solver": {"type": "integer"},
                            "size": v3,
                            "resolution": v3,
                            "particles": {"type": "integer"},
                            "iterations": {"type": "integer"},
                            "interval": {"type": "integer"},
                            "maxSubsteps": {"type": "integer"},
                            "maxSpeed": {"type": "number"},
                            "required": {"type": "integer"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "detailInfo",
                    "Inspect the fitted detailed 3D GPU grid, cell size, particles, and capacity.",
                    json!({"type": "object", "properties": {"region": {"type": "integer"}}}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "radiation",
                    "Inspect the last committed thermal blackbody light publication decision.",
                    json!({"type": "object", "properties": {"region": {"type": "integer"}}}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "transfer",
                    "Inspect a recorded shallow-water gate release receipt by event ID.",
                    json!({"type": "object", "properties": {"event": {"type": "integer"}}}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "sample",
                    "Sample committed fluid properties at a world point.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "point": v3
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "sampleBatch",
                    "Sample committed fluid properties at four world points simultaneously.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "points": {"type": "array", "items": v3, "minItems": 4, "maxItems": 4}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "volume",
                    "Read the mass/volume conservation ledger for a liquid region.",
                    json!({"type": "object", "properties": {"region": {"type": "integer"}}}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "inspect",
                    "Inspect region geometry, material, boundary, and optional source counters.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "source": {"type": "integer"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "profile",
                    "Inspect solver diagnostics, residual, divergence, memory, and work estimate.",
                    json!({"type": "object", "properties": {"region": {"type": "integer"}}}),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "contact",
                    "Read immersion fraction, displacement, and enter/exit events from a watcher.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "id": {"type": "integer"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "visibility",
                    "Integrate gas optical depth and transmittance along a world segment.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "start": v3,
                            "end": v3,
                            "steps": {"type": "integer"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "flux",
                    "Integrate normal volumetric flux across a 16-sample world cross-section.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "center": v3,
                            "axis": v3,
                            "extent": v3
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "slice",
                    "Read up to 16 local cell or parcel rows starting at an offset.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "start": {"type": "integer"},
                            "particles": {"type": "boolean"}
                        }
                    }),
                    json!({"type": "object"}),
                ),
                ScriptMethodDesc::query(
                    "fieldAt",
                    "Evaluate field acceleration, heat source, and density source at a world point.",
                    json!({
                        "type": "object",
                        "properties": {
                            "region": {"type": "integer"},
                            "point": v3,
                            "id": {"type": "integer"}
                        }
                    }),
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
        _ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let fluids = state
            .as_any()
            .downcast_ref::<FluidsState>()
            .ok_or("invalid FluidsState")?;
        fluids.execute_query(method, args)
    }

    fn script_command(
        &self,
        state: &mut dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &mut TickCtx<'_>,
    ) -> Result<Value> {
        let fluids = state
            .as_any_mut()
            .downcast_mut::<FluidsState>()
            .ok_or("invalid FluidsState")?;
        let world = WorldAccess {
            stage: ctx.stage,
            physics: ctx.physics,
            poses: ctx.poses,
            atmosphere: ctx.atmosphere(),
            water: ctx.water(),
        };
        let tick = fluids.tick.max(ctx.tick);
        let res = fluids.execute_command(method, args, tick, Some(&world));
        Ok(ack_json(res))
    }
}

/// Helper re-exported for tests/authoring to validate rotation quaternions cleanly.
pub fn identity_quat() -> [f32; 4] {
    IDENTITY_Q
}
