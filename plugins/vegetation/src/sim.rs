//! Unified simulation runtime (`VegetationState` + `SimPlugin` + Psychoscript API).
//!
//! Unifies patch ecology (dynamic active plots, dormant cross-cell plots,
//! permanent removals, custom species profiles, 10 m spatial interaction index),
//! live `AtmosphereField` (wind/rain/snow/wetness/sun) and `WaterField` (shoreline bank
//! dampness & submersion) coupling, swept-disk trampling/bend physics, and GPU instance
//! preparation inside a single canonical deterministic `PluginState`.

use crate::VegetationPlugin;
use crate::bend::{
    BendContact, GpuBendSource, GpuFoliageInstance, build_gpu_instances, safe_dir_xz,
    step_contact, sweep_bend,
};
use crate::ecology::{
    Climate, MAX, Neighbours, Plant, PlotInput, SurfaceSample, WeatherSample, establish,
    grow, habitat, interact, season, unit,
};
use crate::schema::{
    MAX_BEND_CONTACTS, MAX_DORMANT, MAX_PLOTS, MAX_RETIRED, PlotComponent,
    StandComponent, TramplerComponent, VegetationConfig, read_entity_component_raw,
};
use crate::traits::{CAP, SpeciesBook, Traits};
use glam::Vec3;
use serde_json::{Value, json};
use std::any::Any;
use std::collections::{BTreeMap, BTreeSet};
use world::plugin::{
    ComponentSchemaDesc, InitCtx, PluginId, PluginScriptSchema, PluginState, QueryCtx,
    ScriptMethodDesc, SimPlugin, TickCtx, shift_place,
};
use world::{Issue, Project, Result, Terrain};

const SNAPSHOT_MAGIC: &[u8; 4] = b"PEVG";
const SNAPSHOT_VERSION: u32 = 2;

/// Authored scene registration for a live `vegetation.Plot` entity.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotRegistration {
    pub entity_id: String,
    pub input: PlotInput,
    pub authored_pos: [f32; 3],
}

/// Registered `vegetation.Trampler` entity with previous XZ position for continuous sweeps.
#[derive(Clone, Debug, PartialEq)]
pub struct TramplerRegistration {
    pub entity_id: String,
    pub config: TramplerComponent,
    pub authored_pos: [f32; 3],
    pub prev_xz: Option<[f32; 2]>,
}

/// Complete deterministic runtime state for `pe-vegetation`.
#[derive(Clone, Debug)]
pub struct VegetationState {
    // --- Authoritative state (serialized in canonical PEVG snapshot) ---
    pub tick: u32,
    pub world_seed: u32,
    pub water_y: f32,
    pub config: VegetationConfig,
    pub climate: Climate,
    pub day: u32,
    pub year: u32,
    pub interval: u32,
    pub days: u32,
    pub last: u32,
    pub steps: u32,
    pub dirty: u32,
    pub losses: u32,
    pub recruits: u32,
    pub edits: u32,
    pub elapsed: u32,
    pub visits: u32,
    pub deferred: u32,
    pub epoch: u32,
    pub book: SpeciesBook,
    pub roster: BTreeMap<String, PlotRegistration>,
    pub plants: Vec<Plant>,
    pub dormant: Vec<Plant>,
    pub retired: Vec<[u32; 3]>,
    pub tramplers: BTreeMap<String, TramplerRegistration>,
    pub body_prev_xz: BTreeMap<String, [f32; 2]>,
    pub contacts: Vec<BendContact>,
    pub resolved_wind: [f32; 3],
    pub resolved_wetness: f32,
    pub resolved_snow: f32,
    /// How far the origin of a streamed world has moved since the level opened, for the
    /// places in `config` and of the tramplers, which stay as authored.
    pub frame: [f32; 3],
    /// The phase of the gust front that `frame` stands for, in radians. It depends on where the
    /// wind blew at each move.
    pub front: f32,

    // --- Derived deterministic caches (rebuilt on init/tick/restore) ---
    pub stand_entities: Vec<(Vec3, StandComponent)>,
    pub terrain_snapshot: Terrain,
    pub gpu_instances: Vec<GpuFoliageInstance>,
    pub gpu_instances_generation: u64,
    pub gpu_bend_sources: Vec<GpuBendSource>,
    /// The instances were made without the live ground and water, and wait for the next tick.
    provisional: bool,
}

impl VegetationState {
    pub fn from_project(
        project: &Project,
        config: VegetationConfig,
        seed: u32,
    ) -> Result<Self> {
        config.validate()?;
        let max_plots = config.budgets.max_plots as usize;
        let max_tramplers = config.budgets.max_bend_contacts as usize;

        let mut roster = BTreeMap::new();
        let mut stand_entities = Vec::new();
        let mut tramplers = BTreeMap::new();
        let mut seen_stable = BTreeSet::new();

        for entity in &project.scene.entities {
            if let Some(raw) = read_entity_component_raw(entity, "Plot") {
                if roster.len() >= max_plots {
                    return Err(format!(
                        "vegetation supports at most {max_plots} active Plot entities (status 21)"
                    ));
                }
                let comp: PlotComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} vegetation.Plot: {e}", entity.id))?;
                comp.validate()?;
                let input = PlotInput::from_component(&comp, &entity.id);
                if !seen_stable.insert(input.stable) {
                    return Err(format!(
                        "duplicate vegetation Plot stable ID {} (status 24)",
                        input.stable
                    ));
                }
                roster.insert(
                    entity.id.clone(),
                    PlotRegistration {
                        entity_id: entity.id.clone(),
                        input,
                        authored_pos: project.position(entity),
                    },
                );
            }

            if let Some(raw) = read_entity_component_raw(entity, "Stand") {
                let comp: StandComponent = world::parse_json_value(raw)
                    .map_err(|e| format!("entity {} vegetation.Stand: {e}", entity.id))?;
                comp.validate()?;
                stand_entities.push((Vec3::from_array(project.position(entity)), comp));
            }

            if let Some(raw) = read_entity_component_raw(entity, "Trampler") {
                if tramplers.len() < max_tramplers {
                    let comp: TramplerComponent = world::parse_json_value(raw)
                        .map_err(|e| format!("entity {} vegetation.Trampler: {e}", entity.id))?;
                    comp.validate()?;
                    tramplers.insert(
                        entity.id.clone(),
                        TramplerRegistration {
                            entity_id: entity.id.clone(),
                            config: comp,
                            authored_pos: project.position(entity),
                            prev_xz: None,
                        },
                    );
                }
            }
        }

        let mut book = SpeciesBook::new();
        for sp in &config.species {
            if let Some(t) = Traits::from_profile(sp) {
                book.insert(sp.slot, t);
            }
        }

        let climate = Climate::from_config(&config.climate);
        let water_y = project.game.environment.water_y;
        let terrain_snapshot = project.game.terrain().clone();
        let resolved_wind = if config.wind.enabled {
            config.wind.baseline
        } else {
            [0.0; 3]
        };

        let mut state = Self {
            tick: 0,
            world_seed: seed,
            water_y,
            day: config.calendar.day,
            year: 0,
            interval: config.calendar.interval,
            days: config.calendar.days,
            last: 0,
            steps: 0,
            dirty: 1,
            losses: 0,
            recruits: 0,
            edits: 0,
            elapsed: 0,
            visits: 0,
            deferred: 0,
            epoch: 0,
            book,
            roster,
            plants: Vec::new(),
            dormant: Vec::new(),
            retired: Vec::new(),
            tramplers,
            body_prev_xz: BTreeMap::new(),
            contacts: Vec::new(),
            resolved_wind,
            resolved_wetness: project.game.environment.rain * 0.65,
            resolved_snow: 0.0,
            frame: [0.0; 3],
            front: 0.0,
            stand_entities,
            terrain_snapshot,
            gpu_instances: Vec::new(),
            gpu_instances_generation: 0,
            gpu_bend_sources: Vec::new(),
            provisional: false,
            config,
            climate,
        };
        state.rebuild_derived(None);
        Ok(state)
    }

    /// Rebuild derived GPU instance buffers and bend-source packets deterministically.
    pub fn rebuild_derived(&mut self, water: Option<&dyn world::plugin::services::WaterField>) {
        self.gpu_instances = build_gpu_instances(
            &self.config,
            self.frame,
            self.world_seed,
            &self.terrain_snapshot,
            water,
            self.water_y,
            self.day,
            &self.stand_entities,
            &self.plants,
            &self.book,
        );
        self.gpu_instances_generation = self.gpu_instances_generation.wrapping_add(1);
        self.rebuild_gpu_bend_sources();
        self.provisional = false;
    }

    /// Move every place in the world, in the state and in what was made from it for drawing.
    fn shift(&mut self, delta: [f32; 3]) {
        let shift_xz = |xz: &mut [f32]| {
            xz[0] += delta[0];
            xz[1] += delta[2];
        };
        shift_place(&mut self.frame, delta);
        let [x, _, z] = self.resolved_wind;
        let speed = (x * x + z * z).sqrt();
        // As in `veg_wind_offset`, whose waves repeat together every ten turns.
        let dir = if speed > 1e-4 { [x / speed, z / speed] } else { [0.9325048, 0.3611576] };
        self.front = (self.front + (delta[0] * dir[0] + delta[2] * dir[1]) * 0.09) % (10.0 * std::f32::consts::TAU);
        self.climate.water += delta[1];
        for plot in self.roster.values_mut() {
            shift_place(&mut plot.authored_pos, delta);
        }
        for plant in self.plants.iter_mut().chain(&mut self.dormant) {
            plant.x += delta[0];
            plant.z += delta[2];
        }
        let steps = self.tramplers.values_mut().filter_map(|t| t.prev_xz.as_mut());
        steps.chain(self.body_prev_xz.values_mut()).for_each(|xz| shift_xz(xz));
        for contact in &mut self.contacts {
            shift_xz(&mut contact.from);
            shift_xz(&mut contact.to);
        }
        for (at, _) in &mut self.stand_entities {
            *at += Vec3::from_array(delta);
        }
        for instance in &mut self.gpu_instances {
            shift_place(&mut instance.pos_height, delta);
        }
        self.gpu_instances_generation = self.gpu_instances_generation.wrapping_add(1);
        for source in &mut self.gpu_bend_sources {
            source.segment.chunks_mut(2).for_each(shift_xz);
        }
    }

    /// Where a trampler without a body stands.
    fn trampler_place(&self, authored: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| authored[i] + self.frame[i])
    }

    pub fn rebuild_gpu_bend_sources(&mut self) {
        let cap = (self.config.trampling.max_sources as usize)
            .min(self.config.budgets.max_bend_contacts as usize)
            .min(MAX_BEND_CONTACTS);
        let recover = self.config.trampling.recover_ticks;
        self.gpu_bend_sources.clear();
        for c in self.contacts.iter().take(cap) {
            self.gpu_bend_sources
                .push(GpuBendSource::from_contact(c, self.tick, recover));
        }
    }

    /// Resolve current world position for a registered entity from live physics/poses or authored fallback.
    fn resolve_entity_pos(&self, id: &str, authored: [f32; 3], ctx: &TickCtx<'_>) -> [f32; 3] {
        if let Some(p) = ctx.physics.pose(id) {
            return p.translation;
        }
        if let Some(pres) = ctx.poses.get(id) {
            return pres.translation;
        }
        authored
    }

    /// Sample live wind, rain wetness, and snow cover from script airflow, `AtmosphereField`,
    /// or baseline project weather.
    fn update_environment_coupling(&mut self, ctx: &TickCtx<'_>) {
        let seconds = ctx.tick as f32 / world::HZ as f32;
        let probe = Vec3::new(0.0, 2.0, 0.0);
        let w = WeatherSample::sample(probe, seconds, &ctx.stage.weather, ctx.atmosphere());
        self.resolved_wetness = unit(w.wetness);
        self.resolved_snow = unit(w.snow_cover);

        if self.climate.wind.enabled {
            self.resolved_wind = self.climate.wind.actual;
        } else if !self.config.wind.enabled {
            self.resolved_wind = [0.0; 3];
        } else if ctx.atmosphere().is_some() {
            let c = unit(self.config.wind.atmosphere_coupling);
            let base = self.config.wind.baseline;
            self.resolved_wind = std::array::from_fn(|i| base[i] + c * (w.wind_vec[i] - base[i]));
        } else {
            let base = self.config.wind.baseline;
            let scale = if ctx.stage.weather.wind > 0.0 {
                ctx.stage.weather.wind
            } else {
                1.0
            };
            self.resolved_wind = [base[0] * scale, base[1] * scale, base[2] * scale];
        }
    }

    /// Capture previous trampler and moving physics body XZ coordinates before physics steps.
    pub fn snapshot_pre_physics_tramplers(&mut self, ctx: &TickCtx<'_>) {
        if !self.config.trampling.enabled {
            return;
        }
        let ids: Vec<(String, [f32; 3])> = self
            .tramplers
            .iter()
            .map(|(id, t)| (id.clone(), self.trampler_place(t.authored_pos)))
            .collect();
        for (id, authored) in ids {
            let pos = self.resolve_entity_pos(&id, authored, ctx);
            if let Some(entry) = self.tramplers.get_mut(&id) {
                let off = entry.config.offset;
                entry.prev_xz = Some([pos[0] + off[0], pos[2] + off[2]]);
            }
        }
        for (id, pose) in ctx.physics.poses() {
            if pose.enabled {
                self.body_prev_xz
                    .insert(id.to_string(), [pose.translation[0], pose.translation[2]]);
            }
        }
    }

    /// Update active swept-disk trampling contacts from registered `Trampler` components
    /// and moving physics bodies.
    fn update_trampling_contacts(&mut self, ctx: &TickCtx<'_>) {
        let recover = self.config.trampling.recover_ticks.max(1);
        let tick = ctx.tick;
        // Prune fully recovered contacts.
        self.contacts
            .retain(|c| tick.saturating_sub(c.born_tick) < recover);

        if !self.config.trampling.enabled || self.config.trampling.strength <= 0.0 {
            self.rebuild_gpu_bend_sources();
            return;
        }

        let max_contacts = (self.config.budgets.max_bend_contacts as usize).min(MAX_BEND_CONTACTS);
        let global_strength = self.config.trampling.strength;
        let radius_scale = self.config.trampling.body_radius_scale;

        // 1. Explicit `vegetation.Trampler` entities.
        let trampler_list: Vec<(String, TramplerComponent, [f32; 3], Option<[f32; 2]>)> = self
            .tramplers
            .iter()
            .map(|(id, t)| (id.clone(), t.config, self.trampler_place(t.authored_pos), t.prev_xz))
            .collect();
        for (id, cfg, authored, prev_xz) in trampler_list {
            if self.contacts.len() >= max_contacts {
                break;
            }
            let pos = self.resolve_entity_pos(&id, authored, ctx);
            let curr = [pos[0] + cfg.offset[0], pos[2] + cfg.offset[2]];
            let contact = step_contact(
                prev_xz,
                curr,
                cfg.radius,
                cfg.strength * global_strength,
                cfg.heading,
                tick,
                2.5,
            );
            self.push_or_merge_contact(contact, max_contacts);
            if let Some(entry) = self.tramplers.get_mut(&id) {
                entry.prev_xz = Some(curr);
            }
        }

        // 2. Automatic trampling from moving physics bodies near the ground.
        for (id, pose) in ctx.physics.poses() {
            if self.contacts.len() >= max_contacts {
                break;
            }
            if !pose.enabled || self.tramplers.contains_key(id) {
                continue;
            }
            let speed2 = pose.velocity[0] * pose.velocity[0] + pose.velocity[2] * pose.velocity[2];
            if speed2 < 0.01 {
                continue;
            }
            let curr = [pose.translation[0], pose.translation[2]];
            let ground_y = if ctx.stage.terrain.has_ground() {
                // Nothing grows in a hole or in a room below the ground.
                match ctx.stage.terrain.ground_at(pose.translation.into(), 0.25) {
                    Some(y) => y,
                    None => continue,
                }
            } else {
                0.0
            };
            if (pose.translation[1] - ground_y).abs() > 2.5 {
                continue;
            }
            let radius = ctx
                .physics
                .bounds(id)
                .map(|(lo, hi)| {
                    let rx = (hi[0] - lo[0]) * 0.5;
                    let rz = (hi[2] - lo[2]) * 0.5;
                    (rx.max(rz) * radius_scale).clamp(0.15, 4.0)
                })
                .unwrap_or(0.5 * radius_scale);
            let prev = self.body_prev_xz.get(id).copied();
            let heading = safe_dir_xz([pose.velocity[0], pose.velocity[2]]);
            let contact = step_contact(prev, curr, radius, global_strength, heading, tick, 2.5);
            self.push_or_merge_contact(contact, max_contacts);
            self.body_prev_xz.insert(id.to_string(), curr);
        }

        self.rebuild_gpu_bend_sources();
    }

    fn push_or_merge_contact(&mut self, contact: BendContact, max_contacts: usize) {
        if let Some(existing) = self.contacts.iter_mut().find(|c| {
            let dx = c.to[0] - contact.to[0];
            let dz = c.to[1] - contact.to[1];
            dx * dx + dz * dz < 0.04
        }) {
            *existing = contact;
            return;
        }
        if self.contacts.len() >= max_contacts {
            // Evict oldest contact deterministically.
            if let Some((idx, _)) = self
                .contacts
                .iter()
                .enumerate()
                .min_by_key(|(_, c)| c.born_tick)
            {
                self.contacts[idx] = contact;
            }
        } else {
            self.contacts.push(contact);
        }
    }

    /// Core ecology pulse matching legacy `State::pulse`, with native `Terrain`,
    /// `AtmosphereField`, and `WaterField` integration.
    pub fn pulse(&mut self, ctx: &TickCtx<'_>) -> Result<()> {
        let now = ctx.tick;
        self.tick = now;
        self.world_seed = ctx.seed;
        self.terrain_snapshot = ctx.stage.terrain.clone();
        self.water_y = ctx.stage.water_y;

        let reset = self.steps == 0 || self.dirty == 2;
        let due = !reset && self.days > 0 && now.saturating_sub(self.last) >= self.interval;
        let max_plots = (self.config.budgets.max_plots as usize).min(MAX);
        let max_dormant = (self.config.budgets.max_dormant as usize).min(MAX_DORMANT);

        let n = self.roster.len();
        if n > max_plots {
            return Err(format!(
                "vegetation plot limit exceeded: {n} > {max_plots} (status 21)"
            ));
        }

        let roster_list: Vec<PlotRegistration> = self.roster.values().cloned().collect();
        let same_roster = n == self.plants.len()
            && roster_list
                .iter()
                .zip(&self.plants)
                .all(|(r, p)| r.entity_id == p.entity_id && r.input.stable == p.stable);

        if self.dirty == 0 && !due && same_roster {
            if self.provisional {
                self.rebuild_derived(ctx.water());
            }
            return Ok(());
        }

        let days = if due { self.days } else { 0 };
        self.dirty = 0;
        if due || reset {
            self.last = now;
        }
        self.steps = self.steps.saturating_add(1);

        let seconds = now as f32 / world::HZ as f32;
        let water_field = ctx.water();
        let atmo_field = ctx.atmosphere();

        let mut positions = Vec::with_capacity(n);
        let mut inputs = Vec::with_capacity(n);
        let mut claimed = BTreeSet::new();

        for reg in &roster_list {
            let pos = self.resolve_entity_pos(&reg.entity_id, reg.authored_pos, ctx);
            let mut inp = reg.input;
            if inp.profile != 0 {
                let Some(t) = self.book.get(&inp.profile).filter(|t| t.species != 0) else {
                    return Err(format!(
                        "vegetation plot {} references undefined profile slot {} (status 23)",
                        reg.entity_id, inp.profile
                    ));
                };
                inp.guild = t.guild;
            }
            if !claimed.insert(inp.stable) {
                return Err(format!(
                    "duplicate vegetation stable ID {} (status 24)",
                    inp.stable
                ));
            }
            positions.push(pos);
            inputs.push(inp);
        }

        let mut land = Vec::with_capacity(n);
        let mut air = Vec::with_capacity(n);
        for pos in &positions {
            let surf = SurfaceSample::sample(
                &ctx.stage.terrain,
                water_field,
                ctx.stage.water_y,
                pos[0],
                pos[2],
                seconds,
            );
            let weather = WeatherSample::sample(
                Vec3::from_array(*pos),
                seconds,
                &ctx.stage.weather,
                atmo_field,
            );
            land.push(surf);
            air.push(weather);
        }

        // Match active and dormant rows by stable specimen identity.
        let changed = self.plants.len() != n
            || self
                .plants
                .iter()
                .zip(&inputs)
                .any(|(p, inp)| p.stable != inp.stable);

        let mut next = Vec::with_capacity(n);
        let mut seen_active = vec![false; self.plants.len()];
        let mut seen_dormant = vec![false; self.dormant.len()];

        let mut lookup: BTreeMap<u32, (bool, usize)> = BTreeMap::new();
        if changed {
            for (i, p) in self.plants.iter().enumerate() {
                lookup.insert(p.stable, (false, i));
            }
            for (i, p) in self.dormant.iter().enumerate() {
                lookup.entry(p.stable).or_insert((true, i));
            }
        }

        for i in 0..n {
            let reg = &roster_list[i];
            let inp = inputs[i];
            let existing = if !changed {
                seen_active[i] = true;
                Some(&self.plants[i])
            } else if let Some(&(is_dormant, slot)) = lookup.get(&inp.stable) {
                if is_dormant {
                    seen_dormant[slot] = true;
                    Some(&self.dormant[slot])
                } else {
                    seen_active[slot] = true;
                    Some(&self.plants[slot])
                }
            } else {
                None
            };

            let mut p = match existing {
                Some(p) => p.clone(),
                None => establish(
                    reg.entity_id.clone(),
                    inp.stable,
                    ctx.seed,
                    inp,
                    habitat(&land[i], &air[i], &self.climate, self.day),
                ),
            };

            if existing.is_none() {
                if let Some(t) = p.traits(&self.book)
                    && p.species != 0
                {
                    p.age = (inp.initial * t.days as f32) as u32;
                    p.size = t.size(p.age);
                }
                if let Some(row) = self.retired.iter().find(|row| row[0] == inp.stable) {
                    p.lose(1.0);
                    p.removed = row[1];
                    p.seed = [0.0; 4];
                }
            }
            p.entity_id = reg.entity_id.clone();
            p.x = positions[i][0];
            p.z = positions[i][2];
            next.push(p);
        }

        if changed {
            let mut next_dormant = Vec::with_capacity(self.dormant.len());
            for (i, p) in self.dormant.iter().enumerate() {
                if !seen_dormant[i] {
                    next_dormant.push(p.clone());
                }
            }
            for (i, p) in self.plants.iter().enumerate() {
                if !seen_active[i] && p.removed == 0 {
                    if next_dormant.len() >= max_dormant {
                        return Err(format!(
                            "vegetation dormant plot capacity ({max_dormant}) exceeded (status 25)"
                        ));
                    }
                    let mut saved = p.clone();
                    saved.entity_id.clear();
                    next_dormant.push(saved);
                }
            }
            self.dormant = next_dormant;
        }

        self.plants = next;

        // Substep growth in at most 7-day increments.
        let mut remaining = days;
        loop {
            let dt = remaining.min(7);
            self.day += dt;
            if self.day >= 365 {
                self.day -= 365;
                self.year = self.year.saturating_add(1);
            }
            let mut context = vec![Neighbours::default(); n];
            (self.visits, self.deferred) = interact(
                &self.plants,
                &mut context,
                &self.climate.wind,
                &self.book,
                self.epoch,
                self.config.budgets.max_visits as usize,
            );
            if dt != 0 {
                self.epoch = self.epoch.wrapping_add(1);
            }
            self.elapsed = self.elapsed.saturating_add(dt);
            for i in 0..n {
                let p = &mut self.plants[i];
                let previous = p.species;
                let h = habitat(&land[i], &air[i], &self.climate, self.day);
                grow(p, h, inputs[i], context[i], self.day, dt, &self.book);
                if previous != 0 && p.species == 0 {
                    self.losses = self.losses.saturating_add(1);
                }
                if previous == 0 && p.species != 0 {
                    self.recruits = self.recruits.saturating_add(1);
                }
            }
            remaining -= dt;
            if remaining == 0 {
                break;
            }
        }

        self.rebuild_derived(water_field);
        Ok(())
    }

    // ========================================================================
    // Psychoscript Commands & Queries
    // ========================================================================

    pub fn execute_command(&mut self, method: &str, args: &Value, ctx: &mut TickCtx<'_>) -> Result<Value> {
        let eff_tick = ctx.tick.max(self.tick.saturating_add(1));
        match method {
            "species" => self.cmd_species(args, eff_tick),
            "remove" => self.cmd_remove(args, eff_tick),
            "airflow" => self.cmd_airflow(args, eff_tick),
            "climate" => self.cmd_climate(args),
            "calendar" => self.cmd_calendar(args, eff_tick),
            "disturb" => self.cmd_area_edit(args, false, eff_tick),
            "sow" => self.cmd_area_edit(args, true, eff_tick),
            "trample" => self.cmd_trample(args, ctx.tick),
            _ => Err(format!("unknown plugin command vegetation.{method}")),
        }
    }

    pub fn execute_query(&self, method: &str, args: &Value, ctx: &QueryCtx<'_>) -> Result<Value> {
        match method {
            "page" => self.query_page(args),
            "progress" => Ok(self.query_progress()),
            "phenotype" => Ok(self.query_phenotype(args)),
            "flow" => Ok(self.query_flow()),
            "status" => Ok(self.query_status()),
            "plant" => Ok(self.query_plant(args)),
            "site" => self.query_site(args, ctx),
            "survey" => self.query_survey(args, ctx),
            "bend" => self.query_bend(args),
            _ => Err(format!("unknown plugin query vegetation.{method}")),
        }
    }

    fn cmd_species(&mut self, args: &Value, eff_tick: u32) -> Result<Value> {
        let slot = arg_u32(args, "slot", 0);
        if !(1..=CAP as u32).contains(&slot) {
            return Ok(json!({"accepted": false, "effectiveTick": eff_tick}));
        }
        let traits = Traits {
            species: arg_u32(args, "species", 0),
            guild: arg_u32(args, "guild", 0),
            days: arg_u32(args, "matureDays", 0),
            height: arg_f32(args, "heightM", 0.0),
            radius: arg_f32(args, "radiusM", 0.0),
            winter: arg_f32(args, "winterCover", 0.0),
            open: arg_vec2(args, "leafOn", [0.0; 2]),
            shed: arg_vec2(args, "leafOff", [0.0; 2]),
            flower: arg_vec2(args, "flower", [0.0; 2]),
            stages: arg_vec4(args, "sizeAtQuarters", [0.0; 4]),
            summer: arg_vec3(args, "summerColor", [0.0; 3]),
            autumn: arg_vec3(args, "fallColor", [0.0; 3]),
        };
        let mut accepted = false;
        if traits.is_valid() {
            let current = self.book.get(&slot).copied().unwrap_or(Traits::EMPTY);
            let unique = !self
                .book
                .iter()
                .any(|(&k, q)| k != slot && q.species == traits.species);
            if unique
                && (current.species == 0
                    || (current.species == traits.species && current.guild == traits.guild))
            {
                self.book.insert(slot, traits);
                self.dirty = self.dirty.max(1);
                accepted = true;
            }
        }
        Ok(json!({
            "accepted": accepted,
            "effectiveTick": eff_tick,
        }))
    }

    fn cmd_remove(&mut self, args: &Value, eff_tick: u32) -> Result<Value> {
        let plot_id = args.get("plot").and_then(Value::as_str).unwrap_or("");
        let event = arg_u32(args, "event", 0);
        let max_retired = (self.config.budgets.max_retired as usize).min(MAX_RETIRED);
        let mut ok = false;
        let mut stamp = eff_tick;
        let mut stable = 0u32;

        if event != 0
            && !plot_id.is_empty()
            && let Some(plant) = self.plants.iter_mut().find(|p| p.entity_id == plot_id)
        {
            stable = plant.stable;
            if let Some(row) = self
                .retired
                .iter()
                .find(|row| row[0] == stable || row[1] == event)
            {
                ok = row[0] == stable && row[1] == event;
                stamp = row[2];
            } else if self.retired.len() < max_retired {
                self.retired.push([stable, event, stamp]);
                if plant.species != 0 {
                    self.losses = self.losses.saturating_add(1);
                }
                plant.lose(1.0);
                plant.removed = event;
                plant.seed = [0.0; 4];
                self.dirty = self.dirty.max(1);
                self.edits = self.edits.saturating_add(1);
                ok = true;
            }
        }
        Ok(json!({
            "accepted": ok,
            "stable": stable,
            "effectiveTick": stamp,
            "event": event,
        }))
    }

    fn cmd_airflow(&mut self, args: &Value, eff_tick: u32) -> Result<Value> {
        let enabled = args.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let source = arg_u32(args, "sourceTick", 0);
        let mean = arg_vec3(args, "mean", [0.0; 3]);
        let gust = arg_vec3(args, "gust", [0.0; 3]);
        let response = arg_u32(args, "responseTicks", 0);

        let valid_vecs = mean.iter().chain(&gust).all(|v| v.is_finite() && v.abs() <= 256.0)
            && response <= 3600;
        let w = &mut self.climate.wind;
        let ok = valid_vecs
            && (!enabled || (source <= self.tick && (!w.enabled || source >= w.source)));
        if ok {
            w.received = eff_tick;
            w.source = source;
            w.enabled = enabled;
            w.mean = mean;
            w.gust = gust;
            w.response = response;
        }
        Ok(json!({"accepted": ok}))
    }

    fn cmd_climate(&mut self, args: &Value) -> Result<Value> {
        let mean = arg_f32(args, "mean", self.climate.mean);
        let amplitude = arg_f32(args, "amplitude", self.climate.amplitude);
        let rain = arg_f32(args, "rain", self.climate.rain);
        let water_table = arg_f32(args, "waterTable", self.climate.water);
        let solar = arg_f32(args, "solar", self.climate.solar);
        let weather = arg_f32(args, "weather", self.climate.coupling);

        let valid = (-60.0..=60.0).contains(&mean)
            && (0.0..=50.0).contains(&amplitude)
            && (0.0..=100.0).contains(&rain)
            && (-10_000.0..=10_000.0).contains(&water_table)
            && (0.0..=2.0).contains(&solar)
            && (0.0..=1.0).contains(&weather);
        if !valid {
            return Ok(json!({"accepted": false}));
        }
        self.climate.mean = mean;
        self.climate.amplitude = amplitude;
        self.climate.rain = rain;
        self.climate.water = water_table;
        self.climate.solar = solar;
        self.climate.coupling = weather;
        self.dirty = self.dirty.max(1);
        Ok(json!({"accepted": true}))
    }

    fn cmd_calendar(&mut self, args: &Value, eff_tick: u32) -> Result<Value> {
        let day = arg_u32(args, "day", self.day);
        let interval = arg_u32(args, "interval", self.interval);
        let days = arg_u32(args, "days", self.days);
        if day > 364 || !(1..=3600).contains(&interval) || days > 7 {
            return Ok(json!({"accepted": false, "effectiveTick": eff_tick}));
        }
        self.day = day;
        self.interval = interval;
        self.days = days;
        self.dirty = 2;
        Ok(json!({"accepted": true, "effectiveTick": eff_tick}))
    }

    fn cmd_area_edit(&mut self, args: &Value, sow: bool, eff_tick: u32) -> Result<Value> {
        let center = arg_vec2(args, "center", [0.0; 2]);
        let radius = arg_f32(args, "radius", 0.01);
        let amount = arg_f32(args, "amount", 0.0);
        let guild = arg_u32(args, "guild", 1);

        if !center.iter().all(|v| v.is_finite() && v.abs() <= 10_000.0)
            || !radius.is_finite()
            || !(0.01..=10_000.0).contains(&radius)
            || !amount.is_finite()
            || !(0.0..=1.0).contains(&amount)
            || (sow && !(1..=4).contains(&guild))
        {
            return Err("invalid area edit arguments".into());
        }

        let mut affected = 0u32;
        let mut stable = [0u32; 16];
        for p in &mut self.plants {
            let dx = center[0] - p.x;
            let dz = center[1] - p.z;
            let falloff = unit(2.0 - 2.0 * (dx * dx + dz * dz) / (radius * radius));
            if falloff <= 0.0 || amount == 0.0 || p.removed != 0 {
                continue;
            }
            let dose = falloff * amount;
            if sow {
                let k = (guild - 1) as usize;
                p.seed[k] = unit(p.seed[k] + dose);
            } else {
                if p.species == 0 {
                    continue;
                }
                p.lose(dose);
                for x in &mut p.seed {
                    *x *= 1.0 - 0.5 * dose;
                }
                if p.species == 0 {
                    self.losses = self.losses.saturating_add(1);
                }
            }
            if affected < 16 {
                stable[affected as usize] = p.stable;
            }
            affected += 1;
        }
        self.edits = self.edits.saturating_add(1);
        self.dirty = self.dirty.max(1);
        Ok(json!({
            "affected": affected,
            "effectiveTick": eff_tick,
            "ids": stable,
            "truncated": affected > 16,
        }))
    }

    fn cmd_trample(&mut self, args: &Value, tick: u32) -> Result<Value> {
        let to = arg_vec2(args, "to", arg_vec2(args, "point", [0.0; 2]));
        let from = arg_vec2(args, "from", to);
        let radius = arg_f32(args, "radius", 0.6);
        let strength = arg_f32(args, "strength", 1.0);
        let heading = arg_vec2(args, "heading", [0.0, 1.0]);

        if !from.iter().chain(&to).all(|v| v.is_finite() && v.abs() <= 10_000.0)
            || !radius.is_finite()
            || !(0.01..=32.0).contains(&radius)
            || !strength.is_finite()
            || !(0.0..=1.0).contains(&strength)
        {
            return Ok(json!({"accepted": false, "activeContacts": self.contacts.len()}));
        }

        let max_contacts = (self.config.budgets.max_bend_contacts as usize).min(MAX_BEND_CONTACTS);
        let contact = BendContact {
            from,
            to,
            radius,
            strength,
            heading: safe_dir_xz(heading),
            born_tick: tick,
        };
        self.push_or_merge_contact(contact, max_contacts);
        self.rebuild_gpu_bend_sources();
        Ok(json!({
            "accepted": true,
            "activeContacts": self.contacts.len(),
        }))
    }

    fn query_page(&self, args: &Value) -> Result<Value> {
        let offset = arg_u32(args, "offset", 0).min(MAX as u32);
        let total = self.plants.len() as u32;
        let start = total.min(offset);
        let end = total.min(start + 32);

        let mut plots = vec![Value::Null; 32];
        let mut stable = [0u32; 32];
        let mut species = [0u32; 32];
        let mut removed = [false; 32];
        let mut age_days = [0u32; 32];
        let mut size = [0.0f32; 32];
        let mut leaves = [0.0f32; 32];
        let mut flowering = [0.0f32; 32];
        let mut health = [0.0f32; 32];
        let mut tint = [[0.0f32; 3]; 32];

        for (i, p) in self.plants[start as usize..end as usize].iter().enumerate() {
            plots[i] = Value::String(p.entity_id.clone());
            stable[i] = p.stable;
            species[i] = p.public_species(&self.book);
            removed[i] = p.removed != 0;
            age_days[i] = p.age;
            size[i] = p.size;
            leaves[i] = p.leaves;
            flowering[i] = p.flowering;
            health[i] = p.health;
            tint[i] = p.tint(self.day, &self.book);
        }

        Ok(json!({
            "tick": self.tick,
            "total": total,
            "count": end - start,
            "next": end,
            "plots": plots,
            "stable": stable,
            "species": species,
            "removed": removed,
            "ageDays": age_days,
            "size": size,
            "leaves": leaves,
            "flowering": flowering,
            "health": health,
            "tint": tint,
        }))
    }

    pub fn query_progress(&self) -> Value {
        let paused = self.days == 0;
        let next = if paused {
            0
        } else {
            self.last.saturating_add(self.interval)
        };
        let profiles = self.book.values().filter(|t| t.species != 0).count() as u32;
        json!({
            "tick": self.tick,
            "seed": self.world_seed,
            "elapsedDays": self.elapsed,
            "interval": self.interval,
            "days": self.days,
            "paused": paused,
            "nextUpdate": next,
            "visits": self.visits,
            "deferred": self.deferred,
            "visitLimit": self.config.budgets.max_visits,
            "plotLimit": self.config.budgets.max_plots,
            "speciesLimit": CAP as u32,
            "profiles": profiles,
            "removed": self.retired.len() as u32,
            "dormant": self.dormant.len() as u32,
            "dormantLimit": self.config.budgets.max_dormant,
        })
    }

    fn query_phenotype(&self, args: &Value) -> Value {
        let plot_id = args.get("plot").and_then(Value::as_str).unwrap_or("");
        let found_plant = if plot_id.is_empty() {
            None
        } else {
            self.plants.iter().find(|p| p.entity_id == plot_id)
        };
        let found = found_plant.is_some();
        let empty = Plant::empty();
        let p = found_plant.unwrap_or(&empty);
        let traits = p.traits(&self.book);
        let maturity = traits.map_or(if p.species <= 2 { 3650 } else { 160 }, |t| t.days);
        let next = traits.map_or(
            if self.day < 65 || self.day >= 277 {
                65
            } else {
                277
            },
            |t| t.next_day(self.day),
        );
        json!({
            "found": found,
            "tick": self.tick,
            "stable": p.stable,
            "patch": p.patch,
            "profile": p.profile,
            "guild": p.species,
            "species": p.public_species(&self.book),
            "ageDays": p.age,
            "normalizedAge": unit(p.age as f32 / maturity as f32),
            "flowering": p.flowering,
            "nextDay": next,
            "seedBank": p.seed,
            "removed": p.removed != 0,
            "event": p.removed,
        })
    }

    pub fn query_flow(&self) -> Value {
        let w = &self.climate.wind;
        json!({
            "ready": w.enabled,
            "active": w.enabled,
            "tick": self.tick,
            "sourceTick": w.source,
            "receivedTick": w.received,
            "responseTicks": w.response,
            "mean": w.mean,
            "gust": w.gust,
            "requested": w.target(),
            "wind": w.actual,
            "clipped": false,
        })
    }

    pub fn query_status(&self) -> Value {
        let mut living = 0u32;
        let mut cover = 0.0f32;
        let mut water = 0.0f32;
        for p in &self.plants {
            living += u32::from(p.species != 0);
            cover += p.size * p.leaves;
            water += p.water;
        }
        let count = self.plants.len() as u32;
        let den = count.max(1) as f32;
        json!({
            "tick": self.tick,
            "day": self.day,
            "year": self.year,
            "season": season(self.day),
            "steps": self.steps,
            "plots": count,
            "living": living,
            "losses": self.losses,
            "recruits": self.recruits,
            "edits": self.edits,
            "meanWater": water / den,
            "meanCover": cover / den,
        })
    }

    fn query_plant(&self, args: &Value) -> Value {
        let plot_id = args.get("plot").and_then(Value::as_str).unwrap_or("");
        let found_plant = if plot_id.is_empty() {
            None
        } else {
            self.plants.iter().find(|p| p.entity_id == plot_id)
        };
        let found = found_plant.is_some();
        let empty = Plant::empty();
        let p = found_plant.unwrap_or(&empty);
        json!({
            "found": found,
            "age": p.age,
            "height": p.height(&self.book),
            "radius": p.radius(&self.book),
            "competition": p.demand,
            "snow": p.snow,
            "humus": p.humus,
            "seedBank": p.seed,
            "recoveryDays": p.delay,
            "species": p.public_species(&self.book),
            "biome": p.biome,
            "water": p.water,
            "health": p.health,
            "light": p.light,
            "size": p.size,
            "leaves": p.leaves,
        })
    }

    fn query_site(&self, args: &Value, ctx: &QueryCtx<'_>) -> Result<Value> {
        let xz = arg_vec2(args, "point", [0.0; 2]);
        if !xz.iter().all(|v| v.is_finite() && v.abs() <= 10_000.0) {
            return Err("vegetation.site point must be finite XZ within ±10000 m".into());
        }
        let seconds = ctx.tick as f32 / world::HZ as f32;
        let land = SurfaceSample::sample(
            &ctx.stage.terrain,
            ctx.water(),
            ctx.stage.water_y,
            xz[0],
            xz[1],
            seconds,
        );
        let air = WeatherSample::sample(
            Vec3::new(xz[0], land.height + 1.0, xz[1]),
            seconds,
            &ctx.stage.weather,
            ctx.atmosphere(),
        );
        let h = habitat(&land, &air, &self.climate, self.day);
        Ok(json!({
            "ground": land.ground,
            "biome": h.biome,
            "height": h.height,
            "slope": h.slope,
            "temperature": h.temperature,
            "rain": h.rain,
            "sun": h.sun,
            "soil": h.soil,
            "flood": h.flood,
            "scores": h.scores,
        }))
    }

    fn query_survey(&self, args: &Value, ctx: &QueryCtx<'_>) -> Result<Value> {
        let mut pts = Vec::new();
        if let Some(arr) = args.get("points").and_then(Value::as_array) {
            if arr.len() > MAX_PLOTS {
                return Err(format!("vegetation.survey accepts at most {MAX_PLOTS} points"));
            }
            pts.reserve(arr.len().max(16));
            for item in arr {
                if let Some(pair) = item.as_array()
                    && pair.len() == 2
                {
                    let x = pair[0].as_f64().unwrap_or(0.0) as f32;
                    let z = pair[1].as_f64().unwrap_or(0.0) as f32;
                    if !x.is_finite() || !z.is_finite() || x.abs() > 10_000.0 || z.abs() > 10_000.0 {
                        return Err("vegetation.survey point out of ±10000 m range".into());
                    }
                    pts.push([x, z]);
                } else {
                    pts.push([0.0, 0.0]);
                }
            }
        }
        if pts.len() < 16 {
            pts.resize(16, [0.0, 0.0]);
        }
        let seconds = ctx.tick as f32 / world::HZ as f32;
        let air = WeatherSample::default();
        let mut biomes = Vec::with_capacity(pts.len());
        let mut scores = Vec::with_capacity(pts.len());
        for pt in &pts {
            let land = SurfaceSample::sample(
                &ctx.stage.terrain,
                ctx.water(),
                ctx.stage.water_y,
                pt[0],
                pt[1],
                seconds,
            );
            let h = habitat(&land, &air, &self.climate, self.day);
            biomes.push(h.biome);
            scores.push(h.scores);
        }
        Ok(json!({
            "biomes": biomes,
            "scores": scores,
        }))
    }

    fn query_bend(&self, args: &Value) -> Result<Value> {
        let xz = arg_vec2(args, "point", [0.0; 2]);
        if !xz.iter().all(|v| v.is_finite() && v.abs() <= 10_000.0) {
            return Err("vegetation.bend point must be finite XZ within ±10000 m".into());
        }
        let eval = sweep_bend(
            xz,
            &self.contacts,
            None,
            self.tick,
            self.config.trampling.recover_ticks,
            self.config.trampling.max_sources as usize,
        );
        Ok(json!({
            "bend": eval.bend,
            "angle": eval.angle,
            "rotation": eval.rotation,
            "clipped": eval.clipped,
            "wetness": self.resolved_wetness,
            "snowCover": self.resolved_snow,
            "wind": self.resolved_wind,
        }))
    }
}

// ============================================================================
// Argument Helpers
// ============================================================================

fn arg_u32(args: &Value, key: &str, default: u32) -> u32 {
    args.get(key)
        .and_then(|v| v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)))
        .and_then(|u| u32::try_from(u).ok())
        .unwrap_or(default)
}

fn arg_f32(args: &Value, key: &str, default: f32) -> f32 {
    args.get(key)
        .and_then(Value::as_f64)
        .map(|f| f as f32)
        .unwrap_or(default)
}

fn arg_vec2(args: &Value, key: &str, default: [f32; 2]) -> [f32; 2] {
    args.get(key)
        .and_then(Value::as_array)
        .filter(|a| a.len() == 2)
        .map(|a| [a[0].as_f64().unwrap_or(0.0) as f32, a[1].as_f64().unwrap_or(0.0) as f32])
        .unwrap_or(default)
}

fn arg_vec3(args: &Value, key: &str, default: [f32; 3]) -> [f32; 3] {
    args.get(key)
        .and_then(Value::as_array)
        .filter(|a| a.len() == 3)
        .map(|a| {
            [
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
            ]
        })
        .unwrap_or(default)
}

fn arg_vec4(args: &Value, key: &str, default: [f32; 4]) -> [f32; 4] {
    args.get(key)
        .and_then(Value::as_array)
        .filter(|a| a.len() == 4)
        .map(|a| {
            [
                a[0].as_f64().unwrap_or(0.0) as f32,
                a[1].as_f64().unwrap_or(0.0) as f32,
                a[2].as_f64().unwrap_or(0.0) as f32,
                a[3].as_f64().unwrap_or(0.0) as f32,
            ]
        })
        .unwrap_or(default)
}

// ============================================================================
// Canonical Little-Endian Binary Snapshot / Restore (PEVG v1)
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
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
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
    fn str(&mut self, s: &str) {
        self.u32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
    fn plant(&mut self, p: &Plant) {
        self.str(&p.entity_id);
        self.u32(p.stable);
        self.u32(p.profile);
        self.bool(p.patch);
        self.u32(p.removed);
        self.f32(p.flowering);
        self.u32(p.species);
        self.u32(p.biome);
        self.u32(p.age);
        self.f32(p.x);
        self.f32(p.z);
        self.f32(p.size);
        self.f32(p.leaves);
        self.f32(p.water);
        self.f32(p.snow);
        self.f32(p.humus);
        self.f32(p.health);
        self.f32(p.light);
        self.f32(p.demand);
        self.f32s(&p.seed);
        self.f32(p.delay);
        self.f32(p.variation);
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
            .ok_or_else(|| "vegetation snapshot overflow".to_string())?;
        if end > self.data.len() {
            return Err("truncated vegetation snapshot".into());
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
            other => Err(format!("invalid bool byte {other} in vegetation snapshot")),
        }
    }
    fn u32(&mut self) -> Result<u32> {
        let b: [u8; 4] = self.take(4)?.try_into().unwrap();
        Ok(u32::from_le_bytes(b))
    }
    fn f32(&mut self) -> Result<f32> {
        let v = f32::from_bits(self.u32()?);
        if !v.is_finite() {
            return Err("non-finite float in vegetation snapshot".into());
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
            return Err("string exceeds limit in vegetation snapshot".into());
        }
        let bytes = self.take(len)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|e| format!("invalid utf-8 in vegetation snapshot: {e}"))
    }
    fn plant(&mut self) -> Result<Plant> {
        Ok(Plant {
            entity_id: self.string(256)?,
            stable: self.u32()?,
            profile: self.u32()?,
            patch: self.bool()?,
            removed: self.u32()?,
            flowering: self.f32()?,
            species: self.u32()?,
            biome: self.u32()?,
            age: self.u32()?,
            x: self.f32()?,
            z: self.f32()?,
            size: self.f32()?,
            leaves: self.f32()?,
            water: self.f32()?,
            snow: self.f32()?,
            humus: self.f32()?,
            health: self.f32()?,
            light: self.f32()?,
            demand: self.f32()?,
            seed: self.f32_array()?,
            delay: self.f32()?,
            variation: self.f32()?,
        })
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

impl PluginState for VegetationState {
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
        w.f32(self.water_y);

        // Config as canonical JSON.
        let mut cfg_val = serde_json::to_value(&self.config).unwrap_or(Value::Null);
        normalize_json_floats(&mut cfg_val);
        let cfg_bytes = serde_json::to_vec(&cfg_val).unwrap_or_default();
        w.u32(cfg_bytes.len() as u32);
        w.bytes(&cfg_bytes);

        // Climate + wind channel
        w.bool(self.climate.wind.enabled);
        w.u32(self.climate.wind.received);
        w.u32(self.climate.wind.source);
        w.u32(self.climate.wind.response);
        w.f32s(&self.climate.wind.mean);
        w.f32s(&self.climate.wind.gust);
        w.f32s(&self.climate.wind.actual);
        w.f32(self.climate.mean);
        w.f32(self.climate.amplitude);
        w.f32(self.climate.rain);
        w.f32(self.climate.water);
        w.f32(self.climate.solar);
        w.f32(self.climate.coupling);

        // Calendar & counters
        w.u32(self.day);
        w.u32(self.year);
        w.u32(self.interval);
        w.u32(self.days);
        w.u32(self.last);
        w.u32(self.steps);
        w.u32(self.dirty);
        w.u32(self.losses);
        w.u32(self.recruits);
        w.u32(self.edits);
        w.u32(self.elapsed);
        w.u32(self.visits);
        w.u32(self.deferred);
        w.u32(self.epoch);

        // Species book (sorted by 1-based slot)
        w.u32(self.book.len() as u32);
        for (&slot, t) in &self.book {
            w.u32(slot);
            w.u32(t.species);
            w.u32(t.guild);
            w.u32(t.days);
            w.f32(t.height);
            w.f32(t.radius);
            w.f32(t.winter);
            w.f32s(&t.open);
            w.f32s(&t.shed);
            w.f32s(&t.flower);
            w.f32s(&t.stages);
            w.f32s(&t.summer);
            w.f32s(&t.autumn);
        }

        // Roster (BTreeMap order)
        w.u32(self.roster.len() as u32);
        for (id, reg) in &self.roster {
            w.str(id);
            w.u32(reg.input.guild);
            w.u32(reg.input.stable);
            w.u32(reg.input.profile);
            w.bool(reg.input.patch);
            w.f32(reg.input.initial);
            w.f32(reg.input.exposure);
            w.f32(reg.input.fertility);
            w.f32(reg.input.irrigation);
            w.f32s(&reg.authored_pos);
        }

        // Active plants
        w.u32(self.plants.len() as u32);
        for p in &self.plants {
            w.plant(p);
        }

        // Dormant plants
        w.u32(self.dormant.len() as u32);
        for p in &self.dormant {
            w.plant(p);
        }

        // Retired records
        w.u32(self.retired.len() as u32);
        for r in &self.retired {
            w.u32(r[0]);
            w.u32(r[1]);
            w.u32(r[2]);
        }

        // Trampler prev_xz + body_prev_xz + active contacts
        w.u32(self.tramplers.len() as u32);
        for (id, t) in &self.tramplers {
            w.str(id);
            w.bool(t.prev_xz.is_some());
            if let Some(xz) = t.prev_xz {
                w.f32s(&xz);
            }
        }
        w.u32(self.body_prev_xz.len() as u32);
        for (id, xz) in &self.body_prev_xz {
            w.str(id);
            w.f32s(xz);
        }
        w.u32(self.contacts.len() as u32);
        for c in &self.contacts {
            w.f32s(&c.from);
            w.f32s(&c.to);
            w.f32(c.radius);
            w.f32(c.strength);
            w.f32s(&c.heading);
            w.u32(c.born_tick);
        }

        // Resolved environment state
        w.f32s(&self.resolved_wind);
        w.f32(self.resolved_wetness);
        w.f32(self.resolved_snow);

        // Only a world whose origin has moved has these.
        if self.frame != [0.0; 3] {
            w.f32s(&self.frame);
            w.f32(self.front);
        }

        w.0
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<()> {
        let mut r = Reader::new(bytes);
        let magic = r.take(4)?;
        if magic != SNAPSHOT_MAGIC {
            return Err("invalid vegetation snapshot magic (expected PEVG)".into());
        }
        let version = r.u32()?;
        if version != SNAPSHOT_VERSION {
            return Err(format!("unsupported vegetation snapshot version {version}"));
        }
        let tick = r.u32()?;
        let world_seed = r.u32()?;
        let water_y = r.f32()?;

        let cfg_len = r.u32()? as usize;
        if cfg_len > 64 * 1024 * 1024 {
            return Err("vegetation snapshot config exceeds 64 MiB".into());
        }
        let cfg_bytes = r.take(cfg_len)?;
        let config: VegetationConfig = world::parse_json_slice(cfg_bytes)
            .map_err(|e| format!("invalid vegetation config in snapshot: {e}"))?;
        config.validate()?;

        let climate = Climate {
            wind: crate::ecology::Wind {
                enabled: r.bool()?,
                received: r.u32()?,
                source: r.u32()?,
                response: r.u32()?,
                mean: r.f32_array()?,
                gust: r.f32_array()?,
                actual: r.f32_array()?,
            },
            mean: r.f32()?,
            amplitude: r.f32()?,
            rain: r.f32()?,
            water: r.f32()?,
            solar: r.f32()?,
            coupling: r.f32()?,
        };

        let day = r.u32()?;
        if day > 364 {
            return Err("invalid day in vegetation snapshot".into());
        }
        let year = r.u32()?;
        let interval = r.u32()?;
        if !(1..=3600).contains(&interval) {
            return Err("invalid interval in vegetation snapshot".into());
        }
        let days = r.u32()?;
        if days > 7 {
            return Err("invalid days step in vegetation snapshot".into());
        }
        let last = r.u32()?;
        let steps = r.u32()?;
        let dirty = r.u32()?;
        let losses = r.u32()?;
        let recruits = r.u32()?;
        let edits = r.u32()?;
        let elapsed = r.u32()?;
        let visits = r.u32()?;
        let deferred = r.u32()?;
        let epoch = r.u32()?;

        let book_len = r.u32()? as usize;
        if book_len > CAP {
            return Err("vegetation snapshot species book exceeds limit".into());
        }
        let mut book = SpeciesBook::new();
        for _ in 0..book_len {
            let slot = r.u32()?;
            if !(1..=CAP as u32).contains(&slot) {
                return Err("invalid species slot in vegetation snapshot".into());
            }
            let traits = Traits {
                species: r.u32()?,
                guild: r.u32()?,
                days: r.u32()?.max(1),
                height: r.f32()?,
                radius: r.f32()?,
                winter: r.f32()?,
                open: r.f32_array()?,
                shed: r.f32_array()?,
                flower: r.f32_array()?,
                stages: r.f32_array()?,
                summer: r.f32_array()?,
                autumn: r.f32_array()?,
            };
            book.insert(slot, traits);
        }

        let roster_len = r.u32()? as usize;
        if roster_len > MAX_PLOTS {
            return Err("vegetation snapshot roster exceeds limit".into());
        }
        let mut roster = BTreeMap::new();
        for _ in 0..roster_len {
            let entity_id = r.string(256)?;
            let input = PlotInput {
                guild: r.u32()?,
                stable: r.u32()?,
                profile: r.u32()?,
                patch: r.bool()?,
                initial: r.f32()?,
                exposure: r.f32()?,
                fertility: r.f32()?,
                irrigation: r.f32()?,
            };
            let authored_pos = r.f32_array()?;
            roster.insert(
                entity_id.clone(),
                PlotRegistration {
                    entity_id,
                    input,
                    authored_pos,
                },
            );
        }

        let plants_len = r.u32()? as usize;
        if plants_len > MAX_PLOTS {
            return Err("vegetation snapshot active plots exceed limit".into());
        }
        let mut plants = Vec::with_capacity(plants_len.min(4096));
        for _ in 0..plants_len {
            plants.push(r.plant()?);
        }

        let dormant_len = r.u32()? as usize;
        if dormant_len > MAX_DORMANT {
            return Err("vegetation snapshot dormant plots exceed limit".into());
        }
        let mut dormant = Vec::with_capacity(dormant_len.min(4096));
        for _ in 0..dormant_len {
            dormant.push(r.plant()?);
        }

        let retired_len = r.u32()? as usize;
        if retired_len > MAX_RETIRED {
            return Err("vegetation snapshot retired plots exceed limit".into());
        }
        let mut retired = Vec::with_capacity(retired_len.min(4096));
        for _ in 0..retired_len {
            retired.push([r.u32()?, r.u32()?, r.u32()?]);
        }

        let trampler_len = r.u32()? as usize;
        if trampler_len > MAX_BEND_CONTACTS {
            return Err("vegetation snapshot tramplers exceed limit".into());
        }
        let mut trampler_prev = BTreeMap::new();
        for _ in 0..trampler_len {
            let id = r.string(256)?;
            let has = r.bool()?;
            let prev = if has { Some(r.f32_array()?) } else { None };
            trampler_prev.insert(id, prev);
        }

        let body_prev_len = r.u32()? as usize;
        if body_prev_len > MAX_PLOTS {
            return Err("vegetation snapshot body prev map exceeds limit".into());
        }
        let mut body_prev_xz = BTreeMap::new();
        for _ in 0..body_prev_len {
            let id = r.string(256)?;
            let xz = r.f32_array()?;
            body_prev_xz.insert(id, xz);
        }

        let contact_len = r.u32()? as usize;
        if contact_len > MAX_BEND_CONTACTS {
            return Err("vegetation snapshot contacts exceed limit".into());
        }
        let mut contacts = Vec::with_capacity(contact_len.min(4096));
        for _ in 0..contact_len {
            contacts.push(BendContact {
                from: r.f32_array()?,
                to: r.f32_array()?,
                radius: r.f32()?,
                strength: r.f32()?,
                heading: r.f32_array()?,
                born_tick: r.u32()?,
            });
        }

        let resolved_wind = r.f32_array()?;
        let resolved_wetness = r.f32()?;
        let resolved_snow = r.f32()?;
        let frame: [f32; 3] = if r.pos < bytes.len() { r.f32_array()? } else { [0.0; 3] };
        let front = if r.pos < bytes.len() { r.f32()? } else { 0.0 };

        if r.pos != bytes.len() {
            return Err("trailing bytes in vegetation snapshot".into());
        }

        // Commit atomically after full validation.
        self.tick = tick;
        self.world_seed = world_seed;
        self.water_y = water_y;
        self.config = config;
        self.climate = climate;
        self.day = day;
        self.year = year;
        self.interval = interval;
        self.days = days;
        self.last = last;
        self.steps = steps;
        self.dirty = dirty;
        self.losses = losses;
        self.recruits = recruits;
        self.edits = edits;
        self.elapsed = elapsed;
        self.visits = visits;
        self.deferred = deferred;
        self.epoch = epoch;
        self.book = book;
        self.roster = roster;
        self.plants = plants;
        self.dormant = dormant;
        self.retired = retired;
        for (id, t) in &mut self.tramplers {
            t.prev_xz = trampler_prev.get(id).copied().flatten();
        }
        self.body_prev_xz = body_prev_xz;
        self.contacts = contacts;
        self.resolved_wind = resolved_wind;
        self.resolved_wetness = resolved_wetness;
        self.resolved_snow = resolved_snow;
        for (at, _) in &mut self.stand_entities {
            *at += Vec3::from_array(frame) - Vec3::from_array(self.frame);
        }
        self.frame = frame;
        self.front = front;
        self.rebuild_derived(None);
        self.provisional = true;
        Ok(())
    }
}

// ============================================================================
// SimPlugin Implementation
// ============================================================================

impl SimPlugin for VegetationPlugin {
    fn id(&self) -> PluginId {
        "vegetation"
    }

    fn dependencies(&self) -> &'static [PluginId] {
        &[]
    }

    fn optional_dependencies(&self) -> &'static [PluginId] {
        &["atmosphere", "ocean"]
    }

    fn is_active(&self, project: &Project) -> bool {
        VegetationConfig::is_project_active(project)
    }

    fn validate_project(&self, project: &Project) -> Vec<Issue> {
        VegetationConfig::validate_project_issues(project)
    }

    fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
        let config = VegetationConfig::from_value(ctx.config)?;
        let state = VegetationState::from_project(ctx.project, config, ctx.seed)?;
        Ok(Box::new(state))
    }

    fn pre_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VegetationState>()
            .ok_or_else(|| "invalid vegetation state".to_string())?;
        s.snapshot_pre_physics_tramplers(ctx);
        Ok(())
    }

    fn post_physics(&self, state: &mut dyn PluginState, ctx: &mut TickCtx<'_>) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VegetationState>()
            .ok_or_else(|| "invalid vegetation state".to_string())?;
        s.climate.wind.advance();
        s.update_environment_coupling(ctx);
        s.update_trampling_contacts(ctx);
        s.pulse(ctx)
    }

    fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
        let s = state
            .as_any_mut()
            .downcast_mut::<VegetationState>()
            .ok_or_else(|| "invalid vegetation state".to_string())?;
        s.shift(delta);
        Ok(())
    }

    fn carry(
        &self,
        prev: &dyn PluginState,
        next: &mut dyn PluginState,
        carry: &world::levels::Carry,
    ) -> Result<()> {
        if !carry.extensions.contains("vegetation") {
            return Ok(());
        }
        let Some(src) = prev.as_any().downcast_ref::<VegetationState>() else {
            return Ok(());
        };
        let Some(dst) = next.as_any_mut().downcast_mut::<VegetationState>() else {
            return Ok(());
        };
        // Preserve destination cell's entity roster & terrain while carrying ecology memory.
        dst.tick = src.tick;
        dst.world_seed = src.world_seed;
        dst.climate = src.climate;
        dst.day = src.day;
        dst.year = src.year;
        dst.interval = src.interval;
        dst.days = src.days;
        dst.last = src.last;
        dst.steps = src.steps;
        dst.dirty = src.dirty.max(1);
        dst.losses = src.losses;
        dst.recruits = src.recruits;
        dst.edits = src.edits;
        dst.elapsed = src.elapsed;
        dst.visits = src.visits;
        dst.deferred = src.deferred;
        dst.epoch = src.epoch;
        dst.book = src.book.clone();
        dst.plants = src.plants.clone();
        dst.dormant = src.dormant.clone();
        dst.retired = src.retired.clone();
        dst.contacts = src.contacts.clone();
        dst.resolved_wind = src.resolved_wind;
        dst.resolved_wetness = src.resolved_wetness;
        dst.resolved_snow = src.resolved_snow;
        dst.rebuild_derived(None);
        Ok(())
    }

    fn script_schema(&self) -> PluginScriptSchema {
        build_script_schema()
    }

    fn script_query(
        &self,
        state: &dyn PluginState,
        method: &str,
        args: &Value,
        ctx: &QueryCtx<'_>,
    ) -> Result<Value> {
        let s = state
            .as_any()
            .downcast_ref::<VegetationState>()
            .ok_or_else(|| "invalid vegetation state".to_string())?;
        s.execute_query(method, args, ctx)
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
            .downcast_mut::<VegetationState>()
            .ok_or_else(|| "invalid vegetation state".to_string())?;
        s.execute_command(method, args, ctx)
    }
}

// ============================================================================
// Psychoscript Schema
// ============================================================================

fn build_script_schema() -> PluginScriptSchema {
    let num = json!({"type": "number"});
    let boolean = json!({"type": "boolean"});
    let vec2 = json!({"type": "vec2"});
    let vec3 = json!({"type": "vec3"});
    let vec4 = json!({"type": "vec4"});
    let entity = json!({"type": "entity"});
    let area_params = json!({
        "type": "object",
        "properties": {"center": vec2, "radius": num, "amount": num}
    });
    let area_result = json!({
        "type": "object",
        "properties": {
            "affected": num,
            "effectiveTick": num,
            "ids": {"type": "array", "items": num},
            "truncated": boolean
        },
        "required": ["affected", "effectiveTick", "ids", "truncated"]
    });

    PluginScriptSchema {
        components: vec![
            ComponentSchemaDesc {
                name: PlotComponent::COMPONENT_NAME,
                summary: PlotComponent::COMPONENT_SUMMARY,
                schema: PlotComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: StandComponent::COMPONENT_NAME,
                summary: StandComponent::COMPONENT_SUMMARY,
                schema: StandComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: TramplerComponent::COMPONENT_NAME,
                summary: TramplerComponent::COMPONENT_SUMMARY,
                schema: TramplerComponent::component_schema(),
            },
        ],
        methods: vec![
            // --- Commands ---
            ScriptMethodDesc::command(
                "species",
                "Register a species trait profile in a 1-based slot (species >= 5, guild 1..=4).",
                json!({
                    "type": "object",
                    "properties": {
                        "slot": num, "species": num, "guild": num, "matureDays": num,
                        "heightM": num, "radiusM": num, "winterCover": num,
                        "leafOn": vec2, "leafOff": vec2, "flower": vec2,
                        "sizeAtQuarters": vec4, "summerColor": vec3, "fallColor": vec3
                    }
                }),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean, "effectiveTick": num},
                    "required": ["accepted", "effectiveTick"]
                }),
            ),
            ScriptMethodDesc::command(
                "remove",
                "Permanently retire an active plot's stable ID with a unique nonzero event ID.",
                json!({"type": "object", "properties": {"plot": entity, "event": num}}),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean, "stable": num, "effectiveTick": num, "event": num},
                    "required": ["accepted", "stable", "effectiveTick", "event"]
                }),
            ),
            ScriptMethodDesc::command(
                "airflow",
                "Supply optional external wind, gust, and response ticks for plot ecology and wind queries.",
                json!({
                    "type": "object",
                    "properties": {
                        "enabled": boolean, "mean": vec3, "gust": vec3,
                        "sourceTick": num, "responseTicks": num
                    }
                }),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean},
                    "required": ["accepted"]
                }),
            ),
            ScriptMethodDesc::command(
                "climate",
                "Configure climate temperature, rainfall, water table, solar irradiance, and weather coupling.",
                json!({
                    "type": "object",
                    "properties": {
                        "mean": num, "amplitude": num, "rain": num,
                        "waterTable": num, "solar": num, "weather": num
                    }
                }),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean},
                    "required": ["accepted"]
                }),
            ),
            ScriptMethodDesc::command(
                "calendar",
                "Set day of year (0..=364), tick interval (1..=3600), and days advanced per pulse (0..=7).",
                json!({"type": "object", "properties": {"day": num, "interval": num, "days": num}}),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean, "effectiveTick": num},
                    "required": ["accepted", "effectiveTick"]
                }),
            ),
            ScriptMethodDesc::command(
                "disturb",
                "Apply localized disturbance/clearing dose over an XZ disk.",
                area_params,
                area_result.clone(),
            ),
            ScriptMethodDesc::command(
                "sow",
                "Sow propagules of a guild (1..=4) over an XZ disk.",
                json!({
                    "type": "object",
                    "properties": {"center": vec2, "radius": num, "amount": num, "guild": num}
                }),
                area_result,
            ),
            ScriptMethodDesc::command(
                "trample",
                "Emit an explicit swept-disk trampling contact bending nearby grass and understory.",
                json!({
                    "type": "object",
                    "properties": {
                        "from": vec2, "to": vec2, "point": vec2,
                        "radius": num, "strength": num, "heading": vec2
                    }
                }),
                json!({
                    "type": "object",
                    "properties": {"accepted": boolean, "activeContacts": num},
                    "required": ["accepted", "activeContacts"]
                }),
            ),
            // --- Queries ---
            ScriptMethodDesc::query(
                "page",
                "Read up to 32 active plot records starting at offset (padded to 32).",
                json!({"type": "object", "properties": {"offset": num}}),
                json!({
                    "type": "object",
                    "properties": {
                        "tick": num, "total": num, "count": num, "next": num,
                        "plots": {"type": "array", "items": entity},
                        "stable": {"type": "array", "items": num},
                        "species": {"type": "array", "items": num},
                        "removed": {"type": "array", "items": boolean},
                        "ageDays": {"type": "array", "items": num},
                        "size": {"type": "array", "items": num},
                        "leaves": {"type": "array", "items": num},
                        "flowering": {"type": "array", "items": num},
                        "health": {"type": "array", "items": num},
                        "tint": {"type": "array", "items": vec3}
                    },
                    "required": ["tick", "total", "count", "next", "plots", "stable", "species", "removed", "ageDays", "size", "leaves", "flowering", "health", "tint"]
                }),
            ),
            ScriptMethodDesc::query(
                "progress",
                "Inspect simulation clock, pulse schedule, neighbour visit counts, profiles, removals, and dormant plots.",
                json!({"type": "object", "properties": {}}),
                json!({
                    "type": "object",
                    "properties": {
                        "tick": num, "seed": num, "elapsedDays": num, "interval": num, "days": num,
                        "paused": boolean, "nextUpdate": num, "visits": num, "deferred": num,
                        "visitLimit": num, "plotLimit": num, "speciesLimit": num, "profiles": num,
                        "removed": num, "dormant": num, "dormantLimit": num
                    },
                    "required": ["tick", "seed", "elapsedDays", "interval", "days", "paused", "nextUpdate", "visits", "deferred", "visitLimit", "plotLimit", "speciesLimit", "profiles", "removed", "dormant", "dormantLimit"]
                }),
            ),
            ScriptMethodDesc::query(
                "phenotype",
                "Inspect stable specimen identity, profile, age, flowering, seasonal transition day, seed bank, and removal state.",
                json!({"type": "object", "properties": {"plot": entity}}),
                json!({
                    "type": "object",
                    "properties": {
                        "found": boolean, "tick": num, "stable": num, "patch": boolean,
                        "profile": num, "guild": num, "species": num, "ageDays": num,
                        "normalizedAge": num, "flowering": num, "nextDay": num,
                        "seedBank": vec4, "removed": boolean, "event": num
                    },
                    "required": ["found", "tick", "stable", "patch", "profile", "guild", "species", "ageDays", "normalizedAge", "flowering", "nextDay", "seedBank", "removed", "event"]
                }),
            ),
            ScriptMethodDesc::query(
                "flow",
                "Inspect the active script-supplied wind channel state.",
                json!({"type": "object", "properties": {}}),
                json!({
                    "type": "object",
                    "properties": {
                        "ready": boolean, "active": boolean, "tick": num,
                        "sourceTick": num, "receivedTick": num, "responseTicks": num,
                        "mean": vec3, "gust": vec3, "requested": vec3, "wind": vec3,
                        "clipped": boolean
                    },
                    "required": ["ready", "active", "tick", "sourceTick", "receivedTick", "responseTicks", "mean", "gust", "requested", "wind", "clipped"]
                }),
            ),
            ScriptMethodDesc::query(
                "status",
                "Inspect committed day, year, season, step totals, living/lost/recruited counts, mean soil water, and cover.",
                json!({"type": "object", "properties": {}}),
                json!({
                    "type": "object",
                    "properties": {
                        "tick": num, "day": num, "year": num, "season": num, "steps": num,
                        "plots": num, "living": num, "losses": num, "recruits": num, "edits": num,
                        "meanWater": num, "meanCover": num
                    },
                    "required": ["tick", "day", "year", "season", "steps", "plots", "living", "losses", "recruits", "edits", "meanWater", "meanCover"]
                }),
            ),
            ScriptMethodDesc::query(
                "plant",
                "Inspect ecological state (height, radius, competition, soil water, snow, humus, light, size, leaves) for one plot.",
                json!({"type": "object", "properties": {"plot": entity}}),
                json!({
                    "type": "object",
                    "properties": {
                        "found": boolean, "age": num, "height": num, "radius": num,
                        "competition": num, "snow": num, "humus": num, "seedBank": vec4,
                        "recoveryDays": num, "species": num, "biome": num, "water": num,
                        "health": num, "light": num, "size": num, "leaves": num
                    },
                    "required": ["found", "age", "height", "radius", "competition", "snow", "humus", "seedBank", "recoveryDays", "species", "biome", "water", "health", "light", "size", "leaves"]
                }),
            ),
            ScriptMethodDesc::query(
                "site",
                "Evaluate terrain habitat suitability, shoreline flood, soil moisture, and guild scores at one XZ point.",
                json!({"type": "object", "properties": {"point": vec2}}),
                json!({
                    "type": "object",
                    "properties": {
                        "ground": boolean, "biome": num, "height": num, "slope": num,
                        "temperature": num, "rain": num, "sun": num, "soil": num,
                        "flood": num, "scores": vec4
                    },
                    "required": ["ground", "biome", "height", "slope", "temperature", "rain", "sun", "soil", "flood", "scores"]
                }),
            ),
            ScriptMethodDesc::query(
                "survey",
                "Batch-evaluate habitat biome and guild suitability scores at XZ points (padded to at least 16).",
                json!({"type": "object", "properties": {"points": {"type": "array", "items": vec2}}}),
                json!({
                    "type": "object",
                    "properties": {
                        "biomes": {"type": "array", "items": num},
                        "scores": {"type": "array", "items": vec4}
                    },
                    "required": ["biomes", "scores"]
                }),
            ),
            ScriptMethodDesc::query(
                "bend",
                "Query live swept-disk trampling bend vector, quaternion rotation, wetness, snow cover, and resolved wind at an XZ point.",
                json!({"type": "object", "properties": {"point": vec2}}),
                json!({
                    "type": "object",
                    "properties": {
                        "bend": vec2, "angle": num, "rotation": vec4, "clipped": boolean,
                        "wetness": num, "snowCover": num, "wind": vec3
                    },
                    "required": ["bend", "angle", "rotation", "clipped", "wetness", "snowCover", "wind"]
                }),
            ),
        ],
    }
}
