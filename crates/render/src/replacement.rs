//! Prepare validated replacements alongside resident GPU resources. Publish
//! at one committed game tick and keep world, input and replay state intact.
use super::*;
use crate::{
    materials::Materials,
    stream::{check_manifest, fixed_signature},
    visual::Visuals,
};

/// Coalesced transition plan for surface pipelines and forward MRT targets.
/// Combining visuals, skin scatter, virtual-tile feedback, material detail,
/// and RTT admission into a single pass avoids double shader compilation and
/// preserves warm render targets whenever attachment formats did not change.
#[derive(Clone, Copy, PartialEq, Eq)]
struct SurfaceProgramPlan {
    next_signals: opaque::Demand,
    next_visuals: bool,
    next_detail: bool,
    next_rtt: bool,
    add_skin_pipeline: bool,
    base_pipelines_rebuilt: bool,
    targets_rebuilt: bool,
}

#[allow(clippy::too_many_arguments)]
fn plan_surface_reconcile(
    current_signals: opaque::Demand,
    has_visuals: bool,
    has_detail: bool,
    has_rtt: bool,
    compact: bool,
    want_visuals: bool,
    want_skin: bool,
    want_tiles: bool,
    want_detail: bool,
    want_rtt: bool,
    graph_shader_changed: bool,
) -> SurfaceProgramPlan {
    let next_visuals = has_visuals || want_visuals;
    let next_detail = has_detail || (!compact && want_detail);
    let next_rtt = has_rtt || want_rtt;
    let skin_on = current_signals.scatter || (!compact && want_skin);
    let tiles_on = current_signals.feedback || (!compact && want_tiles);
    let next_signals = current_signals
        .with_glossy(false)
        .with_indirect(false)
        .with_skin(skin_on)
        .with_feedback(tiles_on)
        .with_indirect(!compact)
        .with_glossy(current_signals.glossy);
    let targets_rebuilt = next_signals != current_signals;
    let base_pipelines_rebuilt = targets_rebuilt
        || next_visuals != has_visuals
        || next_detail != has_detail
        || next_rtt != has_rtt
        || graph_shader_changed;
    let add_skin_pipeline = !current_signals.scatter && next_signals.scatter;
    SurfaceProgramPlan {
        next_signals,
        next_visuals,
        next_detail,
        next_rtt,
        add_skin_pipeline,
        base_pipelines_rebuilt,
        targets_rebuilt,
    }
}

pub(super) struct ReconcileOutcome {
    pub(super) pipelines_rebuilt: bool,
    pub(super) base_pipelines_rebuilt: bool,
    pub(super) custom_masters_compiled: u64,
    pub(super) custom_masters_cached: u64,
    pub(super) custom_compile_ms: f64,
    pub(super) targets_rebuilt: bool,
}

struct BaseReconcile {
    plan: SurfaceProgramPlan,
    graph_shader_changed: bool,
    terrain_master_changed: bool,
    custom_plan: custom_pipelines::CustomProjectPlan,
}

fn elapsed_ms(started: f64) -> f64 {
    (((crate::timestamp() - started).max(0.0)) * 100.0).round() / 100.0
}

impl Renderer {
    fn prepare_surface_reconcile(
        &mut self,
        project: &world::Project,
    ) -> Result<BaseReconcile, String> {
        let want_visuals = self.steady.world.visuals.is_some();
        let want_skin = opaque::holds_skin(&self.steady.world.manifest.visuals, project);
        let want_tiles = self.steady.materials.tiles.active();
        let want_detail = self
            .steady
            .world
            .manifest
            .materials
            .iter()
            .any(|m| m.detail_edge.is_some());
        let want_rtt = self.steady.rtt.has_targets();
        let custom_plan = custom_pipelines::CustomProjectPlan::from_project(project)?;
        let prev_terrain_master = self.steady.custom_materials.terrain_master_id;
        self.steady.custom_materials.refresh(project);
        let terrain_master_changed =
            prev_terrain_master != self.steady.custom_materials.terrain_master_id;
        let graph_shader_changed = graphics::graph_shader_changed(
            self.program.graph.spec.as_ref(),
            project.game.gpu.as_ref(),
        );

        // Such as the first lamp of a scene.
        let forward = self.program.forward.union(ForwardFeatures::new(project, self.switching).for_profile(self.compact));

        let plan = |want_tiles, want_detail| {
            plan_surface_reconcile(
                self.program.signals,
                self.program.visuals.is_some(),
                self.program.detail,
                self.program.rtt,
                self.compact,
                want_visuals,
                want_skin,
                want_tiles,
                want_detail,
                want_rtt,
                graph_shader_changed || forward != self.program.forward,
            )
        };
        // Finer textures alone can wait for a group that compiles behind the game.
        let without = plan(false, false);
        let plan = if self.live() && !without.base_pipelines_rebuilt { without } else { plan(want_tiles, want_detail) };

        if graph_shader_changed {
            self.program.graph = graphics::Modules::new(&self.device, project.game.gpu.as_ref());
        } else {
            self.program.graph.spec = project.game.gpu.clone();
        }

        if plan.base_pipelines_rebuilt {
            let p = &mut self.program;
            p.signals = plan.next_signals;
            p.forward = forward;
            if plan.add_skin_pipeline {
                p.skin = Some(crate::skin::pipeline(&self.device));
            }
            // Skin that arrives moves the notes of glossy surfaces.
            if p.glossy.as_ref().map(|g| g.keep) != p.signals.keep() {
                p.glossy = p.signals.keep().map(|keep| crate::glossy::Programs::new(&self.device, keep));
            }
            p.surface = SurfacePrograms::new(
                &self.device,
                plan.next_visuals,
                p.graph.spec.as_ref(),
                p.signals,
                p.forward,
                plan.next_detail,
                plan.next_rtt,
                p.held().union(crate::surfaces::opening(&self.steady.world.manifest, project)),
                custom_plan.has_deferred() || p.surface.custom_resolve_ready(),
            );
        }

        Ok(BaseReconcile {
            plan,
            graph_shader_changed,
            terrain_master_changed,
            custom_plan,
        })
    }

    fn finish_surface_reconcile(
        &mut self,
        base: BaseReconcile,
        custom: custom_pipelines::CustomReconcileOutcome,
        staged_bind: Option<SteadyBindings>,
        staged_targets: Option<(scene_order::Selection, Option<ParticleGroups>)>,
        traced_grown: bool,
    ) -> ReconcileOutcome {
        let plan = base.plan;
        let need_rebind = plan.base_pipelines_rebuilt
            || custom.active_changed
            || base.terrain_master_changed
            || traced_grown;
        let had_staged_bind = staged_bind.is_some();
        if need_rebind {
            self.bind = SteadyBindings::new(
                &self.device,
                &self.program,
                &self.steady,
                self.water_records_buffer(),
            );
        } else if let Some(bind) = staged_bind {
            self.bind = bind;
        }

        if plan.targets_rebuilt {
            self.targets = Targets::new(
                &self.device,
                &self.program,
                &self.steady,
                self.targets.dimensions(),
                self.frame.uses_lens(),
            );
            self.resize_native_plugins();
        } else {
            if let Some((select, dust)) = staged_targets {
                self.targets.select = select;
                self.targets.dust = dust;
            }
            if base.graph_shader_changed {
                self.targets.custom = graphics::Scratch::new(
                    &self.device,
                    &self.program.graph,
                    &self.steady.closing,
                    &self.targets.water,
                );
            }
            if need_rebind || had_staged_bind || base.graph_shader_changed {
                self.targets.rebind_steady(
                    &self.device,
                    &self.program,
                    &self.steady,
                    self.bind.viewmodel_uniform(),
                );
            }
        }
        if need_rebind || plan.targets_rebuilt || base.graph_shader_changed {
            self.rebind_subs();
        }

        ReconcileOutcome {
            pipelines_rebuilt: plan.base_pipelines_rebuilt || custom.compiled > 0,
            base_pipelines_rebuilt: plan.base_pipelines_rebuilt,
            custom_masters_compiled: custom.compiled,
            custom_masters_cached: custom.cached,
            custom_compile_ms: custom.compile_ms,
            targets_rebuilt: plan.targets_rebuilt,
        }
    }

    /// Reconcile base surface programs and per-Master custom pipelines synchronously.
    pub(super) fn reconcile_surface_programs(
        &mut self,
        project: &world::Project,
        staged_bind: Option<SteadyBindings>,
        staged_targets: Option<(scene_order::Selection, Option<ParticleGroups>)>,
        traced_grown: bool,
    ) -> Result<ReconcileOutcome, String> {
        let base = self.prepare_surface_reconcile(project)?;
        let env = self.program.env_key();
        let custom = self.program.custom.reconcile_sync(
            &self.device,
            self.program.graph.spec.as_ref(),
            env,
            base.custom_plan.clone(),
        );
        Ok(self.finish_surface_reconcile(base, custom, staged_bind, staged_targets, traced_grown))
    }

    /// Reconcile base surface programs and per-Master custom pipelines, using
    /// async `PipelineBatch` on `wasm32` and parallel worker threads on native.
    pub(super) async fn reconcile_surface_programs_async(
        &mut self,
        project: &world::Project,
        staged_bind: Option<SteadyBindings>,
        staged_targets: Option<(scene_order::Selection, Option<ParticleGroups>)>,
        traced_grown: bool,
    ) -> Result<ReconcileOutcome, String> {
        let base = self.prepare_surface_reconcile(project)?;
        let env = self.program.env_key();
        #[cfg(target_arch = "wasm32")]
        let custom = self
            .program
            .custom
            .reconcile_async(
                &self.device,
                self.pipelines.as_ref(),
                self.program.graph.spec.as_ref(),
                env,
                base.custom_plan.clone(),
            )
            .await;
        #[cfg(not(target_arch = "wasm32"))]
        let custom = self.program.custom.reconcile_sync(
            &self.device,
            self.program.graph.spec.as_ref(),
            env,
            base.custom_plan.clone(),
        );
        Ok(self.finish_surface_reconcile(base, custom, staged_bind, staged_targets, traced_grown))
    }
    fn stage_models(
        &self,
        game: &Game,
        next: &Manifest,
        base: &[u8],
        coarse: &[u8],
    ) -> Result<(Option<Visuals>, Option<Box<Materials>>, SteadyBindings), String> {
        let native = game.project.budgets().is_unlimited();
        check_manifest(next, native)?;
        let world = &self.steady.world;
        let geometry = scene::Geometry::decode_for(&next.pages[0], base, native)?;
        if fixed_signature(next, base) != world.fixed_signature {
            return Err("Static scenery, terrain instances, labels, lights or cast changed".into());
        }
        let current = &world.manifest.visuals;
        let candidate = &next.visuals;
        if current.slots != candidate.slots || current.models.len() != candidate.models.len() {
            return Err("Visual references changed".into());
        }
        for (old, new) in current.models.iter().zip(&candidate.models) {
            if old.source != new.source {
                return Err(format!("Model ID changed from {}", old.source));
            }
            old.rig.compatible_rest(&new.rig)?;
            old.rig.compatible_clocks(&new.rig)?;
        }
        let keep_materials = coarse.is_empty()
            && !next.materials.is_empty()
            && world::fingerprint(&next.materials) == world::fingerprint(&world.manifest.materials);
        if !keep_materials {
            material::check_initial(&next.materials, coarse)?;
        }
        let visuals = Visuals::new(
            &self.device,
            &self.queue,
            &game.project,
            next,
            geometry.visuals,
            if self.compact { 0 } else { crate::traced::VISUAL_ROWS },
            &self.render_budgets,
            self.sim_programs().as_deref(),
        )?;
        let materials = if keep_materials {
            None
        } else {
            let mut materials = Materials::new(&self.device, &next.materials, self.compact, &self.render_budgets)?;
            materials.install(&self.queue, coarse)?;
            materials.inherit(
                &self.device,
                &self.queue,
                &self.steady.materials,
                &world.manifest.materials,
                &next.materials,
            );
            Some(materials)
        };
        let bindings = SteadyBindings::for_visuals(
            &self.device,
            &self.program,
            &self.steady,
            materials.as_ref().unwrap_or(&self.steady.materials),
            visuals.as_ref(),
            self.water_records_buffer(),
        );
        Ok((visuals, materials, bindings))
    }
}

#[wasm_bindgen]
impl Renderer {
    #[wasm_bindgen(js_name=replaceModels)]
    pub async fn replace_models(
        &mut self,
        game: &Game,
        expected_tick: u32,
        manifest_text: String,
        base: Vec<u8>,
        coarse: Vec<u8>,
    ) -> JsResult<String> {
        let started = crate::timestamp();
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Model replacement tick mismatch"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let manifest: Manifest = world::parse_json(&manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = self.stage_models(game, &manifest, &base, &coarse);
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        let (visuals, materials, bindings) = staged.map_err(err)?;
        if game.tick() != expected_tick {
            return Err(err("Game moved beyond the requested replacement boundary"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }

        let world = &mut self.steady.world;
        let old_fp = (
            world::fingerprint(&world.manifest.visuals),
            world::fingerprint(&world.manifest.materials),
            world::fingerprint(&world.manifest.pages),
        );
        let new_fp = (
            world::fingerprint(&manifest.visuals),
            world::fingerprint(&manifest.materials),
            world::fingerprint(&manifest.pages),
        );
        let before = world.visuals.as_ref().map_or(0, |v| v.bytes) + self.steady.materials.bytes;
        let mat_after = materials.as_ref().map_or(self.steady.materials.bytes, |m| m.bytes);
        let after = visuals.as_ref().map_or(0, |v| v.bytes) + mat_after;
        world.visuals = visuals;
        let traced = world.trace(crate::lighting::TRACE_BASE);
        if !coarse.is_empty() && !self.compact {
            self.steady.transport.traced.albedo_cache.ingest_stream(&coarse);
        }
        let traced_grown = self.steady.transport.install_traced(&self.device, &self.queue, traced);
        let world = &mut self.steady.world;
        world.manifest.pages = manifest.pages;
        world.manifest.materials = manifest.materials;
        world.manifest.visuals = manifest.visuals;
        world.resident.retain(|&id| id < 32);
        world.requests.clear();
        world.model_generation = world.model_generation.saturating_add(1);
        if let Some(materials) = materials {
            self.steady.materials = materials;
        }
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        let outcome = self
            .reconcile_surface_programs_async(&game.project, Some(bindings), None, traced_grown)
            .await
            .map_err(err)?;
        let changed = before != after
            || !coarse.is_empty()
            || old_fp != new_fp
            || traced_grown
            || outcome.targets_rebuilt;
        if changed {
            self.generation = 0;
            self.light_frame = 0;
        }
        let world = &self.steady.world;
        let swap_ms = elapsed_ms(started);
        let reply = json!({"tick":expected_tick,"modelGeneration":world.model_generation,"oldBytes":before,"newBytes":after,
            "models":world.manifest.visuals.models.len(),"slots":world.manifest.visuals.slots.len(),
            "materials":world.manifest.materials.len(),"swapMs":swap_ms,
            "pipelinesRebuilt":outcome.pipelines_rebuilt,"targetsRebuilt":outcome.targets_rebuilt,"tracedGrown":traced_grown,
            "invalidated":["visuals","materials","motionVectors",
                "shadows","depthHistory","temporalAA","indirectLighting"]}).to_string();
        *self.reference.borrow_mut() = None;
        self.invalidate_live_inspector();
        Ok(reply)
    }

    #[wasm_bindgen(js_name=replaceMaterials)]
    pub async fn replace_materials(
        &mut self,
        game: &Game,
        expected_tick: u32,
        manifest_text: String,
        coarse: Vec<u8>,
    ) -> JsResult<String> {
        let started = crate::timestamp();
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Material replacement tick mismatch"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let manifest: Manifest = world::parse_json(&manifest_text).map_err(err)?;
        let manifest_same = world::fingerprint(&manifest.materials)
            == world::fingerprint(&self.steady.world.manifest.materials);
        let all_digested_resident = !manifest.materials.is_empty()
            && manifest.materials.iter().all(|m| {
                m.digest
                    .as_deref()
                    .is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
                    && self
                        .steady
                        .materials
                        .parameters
                        .get(m.slot as usize)
                        .is_some_and(|p| p[0] > 0.0 && (p[2] as u32 & 255) == (m.flags & 255))
            });
        let keep_materials = manifest_same && (coarse.is_empty() || all_digested_resident);

        let native = self.steady.world.native;
        let staged = if keep_materials {
            (|| -> Result<Option<(Box<Materials>, SteadyBindings)>, String> {
                check_manifest(&manifest, native)?;
                if !coarse.is_empty() {
                    material::check_initial(&manifest.materials, &coarse)?;
                }
                Ok(None)
            })()
            .map_err(err)?
        } else {
            let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
            let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
            let built = (|| -> Result<(Box<Materials>, SteadyBindings), String> {
                check_manifest(&manifest, native)?;
                if !coarse.is_empty() {
                    material::check_initial(&manifest.materials, &coarse)?;
                }
                let mut materials = Materials::new(
                    &self.device,
                    &manifest.materials,
                    self.compact,
                    &self.render_budgets,
                )?;
                if !coarse.is_empty() {
                    materials.install(&self.queue, &coarse)?;
                }
                materials.inherit(
                    &self.device,
                    &self.queue,
                    &self.steady.materials,
                    &self.steady.world.manifest.materials,
                    &manifest.materials,
                );
                let bindings = SteadyBindings::for_visuals(
                    &self.device,
                    &self.program,
                    &self.steady,
                    &materials,
                    self.steady.world.visuals.as_ref(),
                    self.water_records_buffer(),
                );
                Ok((materials, bindings))
            })();
            let validation_error = validation.pop().await;
            let memory_error = memory.pop().await;
            if let Some(error) = validation_error.or(memory_error) {
                return Err(err(error));
            }
            let (materials, bindings) = built.map_err(err)?;
            if game.tick() != expected_tick {
                return Err(err("Game moved beyond the requested material replacement boundary"));
            }
            Some((materials, bindings))
        };
        let old_bytes = self.steady.materials.bytes;
        let textures_reused = staged.is_none();
        let staged_bind = if let Some((materials, bindings)) = staged {
            self.steady.materials = materials;
            self.steady.world.manifest.materials = manifest.materials;
            if !coarse.is_empty() {
                self.steady.transport.ingest_material_albedo(&self.queue, &coarse);
            }
            Some(bindings)
        } else {
            None
        };
        let new_bytes = self.steady.materials.bytes;

        if let Some(vis) = &mut self.steady.world.visuals {
            vis.refresh_materials(&game.project, &self.steady.world.manifest).map_err(err)?;
        }
        self.steady.world.model_generation = self.steady.world.model_generation.saturating_add(1);
        let generation = self.steady.world.model_generation;
        let mat_count = self.steady.world.manifest.materials.len();
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        let outcome = self
            .reconcile_surface_programs_async(&game.project, staged_bind, None, false)
            .await
            .map_err(err)?;
        if self.steady.custom_materials.enabled {
            let r = &mut self.steady;
            r.custom_materials.begin_frame(&game.project, &game.run.state, 1.0, &r.materials);
            self.upload_material_values();
        }
        self.generation = 0;
        self.light_frame = 0;
        *self.reference.borrow_mut() = None;
        self.invalidate_live_inspector();
        Ok(json!({
            "ok": true,
            "tick": expected_tick,
            "modelGeneration": generation,
            "oldBytes": old_bytes,
            "newBytes": new_bytes,
            "materials": mat_count,
            "swapMs": elapsed_ms(started),
            "texturesReused": textures_reused,
            "pipelinesRebuilt": outcome.pipelines_rebuilt,
            "basePipelinesRebuilt": outcome.base_pipelines_rebuilt,
            "customMastersCompiled": outcome.custom_masters_compiled,
            "customMastersCached": outcome.custom_masters_cached,
            "customCompileMs": outcome.custom_compile_ms,
            "customMaterials": self.program.custom.report(self.program.surface.custom_resolve_ready()),
            "targetsRebuilt": outcome.targets_rebuilt,
            "tracedGrown": false,
            "invalidated": ["materials", "shadows", "temporalAA", "indirectLighting"]
        })
        .to_string())
    }

    #[wasm_bindgen(js_name=replaceScene)]
    pub async fn replace_scene(
        &mut self,
        game: &Game,
        expected_tick: u32,
        manifest_text: String,
        base: Vec<u8>,
        coarse: Vec<u8>,
        sky: Vec<u8>,
    ) -> JsResult<String> {
        self.replace_scene_inner(game, expected_tick, &manifest_text, &base, &coarse, &sky)
            .await
    }

    /// Follow a change of the scene that only moved or painted objects. Meshes, textures, light
    /// and what the picture remembers stay as they are. Without an answer nothing was done, and
    /// the change takes `replaceScene`.
    #[wasm_bindgen(js_name=rearrangeScene)]
    pub fn rearrange_scene(&mut self, game: &Game, expected_tick: u32) -> JsResult<Option<String>> {
        let started = crate::timestamp();
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Scene replacement tick mismatch"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let Some(change) = &game.rearranged else { return Ok(None) };
        let project = &game.project;
        let moved = || change.moved.iter().filter_map(|id| project.by_id(id)).map(|e| &e.components);
        if world::levels::config(project).is_some() || change.shares(project)
            || moved().any(|c| c.render_target.is_some() || c.emitter.is_some())
        {
            return Ok(None);
        }
        let ids = change.changed.union(&change.moved).cloned().collect();
        let steady = &mut *self.steady;
        if let Some(visuals) = &mut steady.world.visuals
            && !visuals.rearrange(project, &steady.world.manifest, &ids).map_err(err)?
        {
            return Ok(None);
        }
        if moved().any(|c| c.decal.is_some()) {
            steady.decals = crate::decals::Decals::new(project, self.compact);
        }
        if moved().any(|c| c.bend_volume.is_some()) {
            steady.bends = crate::bends::authored(project);
        }
        steady.world.model_generation = steady.world.model_generation.saturating_add(1);
        let generation = steady.world.model_generation;
        *self.reference.borrow_mut() = None;
        self.invalidate_live_inspector();
        Ok(Some(json!({
            "tick": expected_tick,
            "modelGeneration": generation,
            "entities": project.scene.entities.len(),
            "rearranged": ids.len(),
            "swapMs": elapsed_ms(started),
        }).to_string()))
    }
}

impl Renderer {
    pub(super) async fn replace_scene_inner(
        &mut self,
        game: &Game,
        expected_tick: u32,
        manifest_text: &str,
        base: &[u8],
        coarse: &[u8],
        sky: &[u8],
    ) -> JsResult<String> {
        let started = crate::timestamp();
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Scene replacement tick mismatch"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let manifest: Manifest = world::parse_json(manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let next_gen = self.steady.world.model_generation.saturating_add(1);
        let staged = (|| -> Result<(Box<Persistent>, SteadyBindings, scene_order::Selection, Option<ParticleGroups>, Vec<Box<dyn crate::plugin::RenderPluginInstance>>), String> {
            check_manifest(&manifest, game.project.budgets().is_unlimited())?;
            let d = &self.device;
            let q = &self.queue;
            let p = &self.program;
            let t = &self.targets;
            let mut dome = crate::dome::Dome::new(d, &game.project.game, self.compact);
            if !sky.is_empty() {
                dome.install(q, sky)?;
            }
            let mut materials = Materials::new(d, &manifest.materials, self.compact, &self.render_budgets)?;
            if !coarse.is_empty() {
                material::check_initial(&manifest.materials, coarse)?;
                materials.install(q, coarse)?;
            }
            materials.inherit(
                d,
                q,
                &self.steady.materials,
                &self.steady.world.manifest.materials,
                &manifest.materials,
            );
            let mut world = Resources::new(d, q, &game.project, manifest, base, &self.render_budgets, self.sim_programs().as_deref())?;
            let mut transport = Transport::new_with_water(
                d,
                &world.manifest,
                self.compact,
                game.project.game.terrain(),
                &game.project.game.environment,
                Some(world::plugin::services::static_water_field(&game.project, None)),
                world.trace(crate::lighting::TRACE_BASE),
            )
            .with_reach_tables(d, &game.project);
            if !coarse.is_empty() {
                transport.ingest_material_albedo(q, coarse);
            }
            world.model_generation = next_gen;
            let fx = crate::particles::Effects::new(d, &game.project, self.compact, &materials);
            let custom_materials = crate::materials::CustomMaterials::new(d, &game.project);
            let steady = Box::new(Persistent {
                haze: crate::haze_shadow::HazeShadow::new(self.compact),
                local: local_shadow::Atlas::new_with_edge(d, &game.project, game.run.stream_world().as_deref(), self.tier, self.render_budgets.local_shadow_atlas, &p.blits),
                // A new world has new casters, so its distant cascades start empty.
                distant: distant_shadow::Distant::new(d, self.steady.distant.image.width),
                lamps: crate::lamps::Lamps::new(&game.project, game.run.stream_world().as_deref()),
                decals: crate::decals::Decals::new(&game.project, self.compact),
                bends: crate::bends::authored(&game.project),
                rtt: rtt::RttAtlas::new(d, p, &game.project, self.compact, p.rtt),
                medium: medium::Grid::new(d, &game.project, self.tier.froxels()),
                clouds: crate::clouds::CloudSystem::new(d, q, self.tier),
                dome,
                fx,
                transport,
                materials,
                custom_materials,
                world,
                shadow: self.steady.shadow.clone(),
                uniform: self.steady.uniform.clone(),
                closing: self.steady.closing.clone(),
                exposure: self.steady.exposure.clone(),
                noise: self.steady.noise.clone(),
                stream: game.run.stream_world(),
            });
            let gpu_ctx = crate::plugin::GpuCtx {
                device: d,
                queue: q,
                hdr_format: HDR,
                depth_format: DEPTH,
                extent: [t.color.width, t.color.height],
                frame_bind_group_layout: &p.plugin_frame_layout,
            };
            let native_plugins = crate::plugin::global_render_registry()
                .instantiate_active(&gpu_ctx, &game.project)?;
            let bind = SteadyBindings::new(
                d,
                p,
                &steady,
                Renderer::resolve_water_records(&native_plugins, &self.water_records_fallback),
            );
            let u = &steady.uniform;
            let s = &steady.world;
            let select = p.select.bind(d, u, s, &t.hiz.view);
            let dust = Targets::dust_group(d, p, &steady, &steady.closing, &t.depth, &t.water, &t.veil);
            Ok((steady, bind, select, dust, native_plugins))
        })();
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        let (steady, bind, select, dust, native_plugins) = staged.map_err(err)?;
        if game.tick() != expected_tick {
            return Err(err("Game moved beyond the requested scene replacement boundary"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        self.steady = steady;
        self.cells.invalidate();
        self.rtt_slots = Default::default();
        self.native_plugins = native_plugins;
        let outcome = self
            .reconcile_surface_programs_async(
                &game.project,
                Some(bind),
                Some((select, dust)),
                false,
            )
            .await
            .map_err(err)?;
        self.generation = 0;
        self.light_frame = 0;
        *self.reference.borrow_mut() = None;
        self.invalidate_live_inspector();
        Ok(json!({
            "tick": expected_tick,
            "modelGeneration": self.steady.world.model_generation,
            "entities": game.project.scene.entities.len(),
            "materials": self.steady.world.manifest.materials.len(),
            "lights": self.steady.lamps.source_count(),
            "swapMs": elapsed_ms(started),
            "pipelinesRebuilt": outcome.pipelines_rebuilt,
            "targetsRebuilt": outcome.targets_rebuilt,
            "tracedGrown": false,
            "invalidated": ["scene", "materials", "lights", "shadows", "depthHistory", "temporalAA", "indirectLighting"]
        })
        .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_surface_programs_coalesces_transitions_and_preserves_warm_targets() {
        let base = opaque::Demand::default().with_indirect(true).with_glossy(true);
        assert!(base.indirect && base.glossy && !base.scatter && !base.feedback);

        // 1. Hot-swapping models/materials with no new features rebuilds neither pipelines nor targets.
        let noop = plan_surface_reconcile(base, true, false, false, false, true, false, false, false, false, false);
        assert!(!noop.base_pipelines_rebuilt && !noop.targets_rebuilt && !noop.add_skin_pipeline);
        assert!(noop.next_signals == base);

        // 2. Introducing skin AND virtual tiles simultaneously coalesces into ONE single rebuild
        //    (instead of compiling shaders and reallocating Targets twice).
        let both = plan_surface_reconcile(base, true, false, false, false, true, true, true, false, false, false);
        assert!(both.base_pipelines_rebuilt && both.targets_rebuilt && both.add_skin_pipeline);
        assert!(both.next_signals.scatter && both.next_signals.feedback && !both.next_signals.indirect);
        // The notes of glossy surfaces trade places with the light they replace.
        assert_eq!(both.next_signals.keep(), Some(crate::glossy::Keep::LightInSkin));
        // A second identical swap after admission is a clean zero-hitch no-op.
        let steady = plan_surface_reconcile(both.next_signals, true, false, false, false, true, true, true, false, false, false);
        assert!(!steady.base_pipelines_rebuilt && !steady.targets_rebuilt && !steady.add_skin_pipeline);

        // 3. Introducing visuals + detail + RTT without changing forward MRT formats rebuilds
        //    pipelines ONCE and preserves warm Targets/history/exposure/scene_copy.
        let prog_only = plan_surface_reconcile(base, false, false, false, false, true, false, false, true, true, false);
        assert!(prog_only.base_pipelines_rebuilt && !prog_only.targets_rebuilt);
        assert!(prog_only.next_visuals && prog_only.next_detail && prog_only.next_rtt);
        assert!(prog_only.next_signals == base);

        // 4. Plugin signals consuming 28 B leave room for tile feedback (4 B) but not skin (8 B).
        let crowded = opaque::Demand { normals: true, ids: true, ..Default::default() };
        let capped = plan_surface_reconcile(crowded, true, false, false, false, true, true, true, false, false, false);
        assert!(!capped.next_signals.scatter && capped.next_signals.feedback && !capped.next_signals.indirect);
        assert!(capped.base_pipelines_rebuilt && capped.targets_rebuilt && !capped.add_skin_pipeline);
        // Every plugin signal at once fills the 32 B, so feedback has no room either.
        let full = opaque::Demand { material_ids: true, ..crowded };
        assert!(!plan_surface_reconcile(full, true, false, false, false, true, true, true, false, false, false).next_signals.feedback);

        // 5. Compact profile never admits skin scatter, virtual tile feedback, detail banks, or indirect G-buf.
        let compact = plan_surface_reconcile(opaque::Demand::default(), true, false, false, true, true, true, true, true, false, false);
        assert!(!compact.base_pipelines_rebuilt && !compact.targets_rebuilt);
        assert!(!compact.next_signals.scatter && !compact.next_signals.feedback && !compact.next_signals.indirect);

        // 6. Editing ONLY MaterialInstance parameter values keeps shader_fingerprint identical;
        //    editing Master Material WGSL changes shader_fingerprint while leaving base
        //    SurfacePrograms untouched (per-Master pipelines recompile selectively).
        let mut proj = world::fixtures::example();
        let mut params = std::collections::BTreeMap::new();
        params.insert(
            "tint".into(),
            world::materials::ParamSpec {
                kind: world::materials::ParamKind::Color,
                default: world::materials::ParamValue::Text("#ff2244".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        proj.materials.insert(
            "glow".into(),
            world::materials::MaterialAsset {
                params,
                surface: Some("var o = oe_surface(p); o.base = params.tint; return o;".into()),
                ..Default::default()
            },
        );
        proj.material_instances.insert(
            "glow_a".into(),
            world::materials::MaterialInstance {
                parent: "glow".into(),
                params: std::collections::BTreeMap::from([(
                    "tint".into(),
                    world::materials::ParamValue::Text("#00ff00".into()),
                )]),
                ..Default::default()
            },
        );
        let fp_initial = crate::materials::custom::shader_fingerprint(&proj);
        proj.material_instances
            .get_mut("glow_a")
            .unwrap()
            .params
            .insert("tint".into(), world::materials::ParamValue::Text("#0044ff".into()));
        let fp_instance_edit = crate::materials::custom::shader_fingerprint(&proj);
        assert_eq!(fp_initial, fp_instance_edit, "instance param edit must not change shader fingerprint");

        proj.materials.get_mut("glow").unwrap().surface =
            Some("var o = oe_surface(p); o.base = params.tint * 0.5; return o;".into());
        let fp_wgsl_edit = crate::materials::custom::shader_fingerprint(&proj);
        assert_ne!(fp_initial, fp_wgsl_edit, "master WGSL edit must change shader fingerprint");
        let base_unchanged = plan_surface_reconcile(base, true, false, false, false, true, false, false, false, false, false);
        assert!(!base_unchanged.base_pipelines_rebuilt && !base_unchanged.targets_rebuilt);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prepared_mlv1_tile(slot: u32, edge: u32, flags: u32) -> Vec<u8> {
        let pyramid: usize = (0..=edge.ilog2())
            .map(|i| {
                let s = (edge >> i) as usize;
                s * s * 4
            })
            .sum();
        let mut out = Vec::with_capacity(16 + 2 * pyramid);
        out.extend_from_slice(b"MLV1");
        for w in [slot, edge, flags] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.resize(16 + 2 * pyramid, 180);
        out
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn replace_materials_fast_path_reuses_textures_updates_uniforms_and_recompiles_only_on_wgsl_change() {
        let mut stream = art::visual::Stream::default();
        let v0 = stream.vertices.len() as u32;
        stream.vertices.extend([
            art::visual::ModelVertex::new(vec3(-1.5, 0.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
            art::visual::ModelVertex::new(vec3(1.5, 0.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
            art::visual::ModelVertex::new(vec3(1.5, 2.5, 0.0), Vec3::Z, vec2(1.0, 1.0)),
            art::visual::ModelVertex::new(vec3(-1.5, 2.5, 0.0), Vec3::Z, vec2(0.0, 1.0)),
        ]);
        let first = stream.indices.len() as u32;
        stream
            .indices
            .extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
        let mut piece = art::visual::Piece::measure(&stream, first as usize).unwrap();
        piece.material = art::visual::Finish {
            color: [0.8, 0.8, 0.8, 1.0],
            roughness: 0.5,
            metallic: 0.0,
            ..Default::default()
        };

        let geo = art::scene::Geometry {
            visuals: stream,
            ..Default::default()
        };
        let (page, base) = geo.encode(0, "base.bin", 0);
        let mut manifest = Manifest {
            version: 1,
            ..Default::default()
        };
        manifest.pages.push(page);
        manifest.materials.push(art::material::Layer {
            slot: 0,
            id: "stone".into(),
            digest: Some("a".repeat(64)),
            flags: 0,
            average: Some([0.4, 0.4, 0.4]),
            ..Default::default()
        });
        manifest.visuals.models.push(art::visual::Model {
            source: "pillar".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(0);
        manifest.labels.insert(2000, "camera".into());
        manifest.labels.insert(2001, "pillar".into());
        let manifest_text = serde_json::to_string(&manifest).unwrap();

        let mut project = world::fixtures::example();
        project.game.requirements.clear();
        project.kits.clear();
        project.game.terrain = Some(world::Terrain::default());
        project.game.play = Some(world::Play::default());
        project.assets.insert(
            "pillar".into(),
            serde_json::from_value(json!({
                "format": "model",
                "digest": "abc",
                "source": "pillar.glb",
                "license": "fixture"
            }))
            .unwrap(),
        );
        project.assets.insert(
            "stone".into(),
            serde_json::from_value(json!({
                "format": "surface",
                "digest": "a".repeat(64),
                "source": "stone.mat",
                "license": "fixture"
            }))
            .unwrap(),
        );
        let mut params = std::collections::BTreeMap::new();
        params.insert(
            "tint".into(),
            world::materials::ParamSpec {
                kind: world::materials::ParamKind::Color,
                default: world::materials::ParamValue::Text("#ff2244".into()),
                min: None,
                max: None,
                description: None,
            },
        );
        project.materials.insert(
            "glow".into(),
            world::materials::MaterialAsset {
                base_surface: Some("stone".into()),
                params,
                surface: Some("var o = oe_surface(p); o.base = params.tint; return o;".into()),
                ..Default::default()
            },
        );
        project.material_instances.insert(
            "glow_a".into(),
            world::materials::MaterialInstance {
                parent: "glow".into(),
                params: std::collections::BTreeMap::from([(
                    "tint".into(),
                    world::materials::ParamValue::Text("#00ff00".into()),
                )]),
                ..Default::default()
            },
        );
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id": "camera", "name": "Camera", "components": {
                    "Transform": {"translation": [0, 2, 6]},
                    "Camera": {"target": [0, 1, 0], "fov": 50}
                }},
                {"id": "pillar", "name": "Pillar", "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Driver": {},
                    "Visual": {"kind": "model", "asset": "pillar", "material": "glow_a"}
                }}
            ]
        }))
        .unwrap();
        let src = "return {step(f){return {state:{t:f.tick}}}}";
        project.scripts.insert(project.game.rules.clone(), src.into());
        let code = world::cook_rules(src).unwrap();

        let make_game = |p: &world::Project| {
            Game::new(&serde_json::to_string(p).unwrap(), &code).expect("game")
        };
        let game1 = make_game(&project);
        let mut renderer = Renderer::open_headless(
            &game1,
            &manifest_text,
            false,
            64,
            48,
            1.0,
            false,
            None,
            None,
            None,
            crate::Level {
                base,
                coarse: None,
            },
        )
        .expect("open_headless");

        // Stream a 256x256 tile into slot 0 so we can assert resident textures survive swaps.
        let fine_tile = prepared_mlv1_tile(0, 256, 0);
        renderer.materials(&fine_tile).expect("upload fine tile");
        assert_eq!(renderer.resident_materials()[0], 256);

        let draw_opts = r#"{"eye":[0,2,6],"target":[0,1,0],"fov":50}"#;
        assert!(renderer.draw(&game1, draw_opts).expect("initial draw"));
        let green = world::visual::parse_hex_color("#00ff00").unwrap();
        let blue = world::visual::parse_hex_color("#0044ff").unwrap();
        let has_color = |rows: &[[f32; 4]], rgb: [f32; 3]| {
            rows.iter().any(|r| {
                (r[0] - rgb[0]).abs() < 1e-3
                    && (r[1] - rgb[1]).abs() < 1e-3
                    && (r[2] - rgb[2]).abs() < 1e-3
            })
        };
        assert!(has_color(&renderer.steady.custom_materials.data(), green));

        // 1. Editing ONLY a MaterialInstance param reuses warm GPU textures, updates uniforms,
        //    and performs ZERO shader recompiles (pipelinesRebuilt == false).
        project
            .material_instances
            .get_mut("glow_a")
            .unwrap()
            .params
            .insert("tint".into(), world::materials::ParamValue::Text("#0044ff".into()));
        let game2 = make_game(&project);
        let reply_param: Value = serde_json::from_str(
            &renderer
                .replace_materials_now(&game2, &manifest_text, &[])
                .expect("replace_materials param edit"),
        )
        .unwrap();
        assert_eq!(reply_param["ok"], true);
        assert_eq!(reply_param["texturesReused"], true);
        assert_eq!(reply_param["pipelinesRebuilt"], false);
        assert_eq!(reply_param["basePipelinesRebuilt"], false);
        assert_eq!(reply_param["customMastersCompiled"], 0);
        assert_eq!(reply_param["customMastersCached"], 1);
        assert_eq!(reply_param["targetsRebuilt"], false);
        assert_eq!(renderer.resident_materials()[0], 256, "warm texture must stay resident");
        assert!(
            has_color(&renderer.steady.custom_materials.data(), blue),
            "custom material uniform table must reflect updated MaterialInstance param"
        );
        assert!(!has_color(&renderer.steady.custom_materials.data(), green));
        assert!(renderer.draw(&game2, draw_opts).expect("draw after param edit"));

        // 2. Editing Master Material WGSL recompiles ONLY that Master's pipelines
        //    (basePipelinesRebuilt == false, customMastersCompiled == 1) while keeping
        //    resident textures and warm render targets alive.
        project.materials.get_mut("glow").unwrap().surface =
            Some("var o = oe_surface(p); o.base = params.tint * 0.5; return o;".into());
        let game3 = make_game(&project);
        let reply_wgsl: Value = serde_json::from_str(
            &renderer
                .replace_materials_now(&game3, &manifest_text, &[])
                .expect("replace_materials wgsl edit"),
        )
        .unwrap();
        assert_eq!(reply_wgsl["ok"], true);
        assert_eq!(reply_wgsl["texturesReused"], true);
        assert_eq!(reply_wgsl["pipelinesRebuilt"], true);
        assert_eq!(reply_wgsl["basePipelinesRebuilt"], false);
        assert_eq!(reply_wgsl["customMastersCompiled"], 1);
        assert_eq!(reply_wgsl["customMastersCached"], 0);
        assert_eq!(reply_wgsl["targetsRebuilt"], false);
        assert_eq!(
            renderer.resident_materials()[0],
            256,
            "warm texture must stay resident across WGSL recompile"
        );
        assert!(renderer.draw(&game3, draw_opts).expect("draw after wgsl edit"));

        // 3. A subsequent MaterialInstance param tweak after WGSL recompile must again skip
        //    shader recompilation (verifying per-Master cache hit).
        project
            .material_instances
            .get_mut("glow_a")
            .unwrap()
            .params
            .insert("tint".into(), world::materials::ParamValue::Text("#ff8800".into()));
        let game4 = make_game(&project);
        let reply_param2: Value = serde_json::from_str(
            &renderer
                .replace_materials_now(&game4, &manifest_text, &[])
                .expect("replace_materials second param edit"),
        )
        .unwrap();
        assert_eq!(reply_param2["ok"], true);
        assert_eq!(reply_param2["texturesReused"], true);
        assert_eq!(reply_param2["pipelinesRebuilt"], false);
        assert_eq!(reply_param2["basePipelinesRebuilt"], false);
        assert_eq!(reply_param2["customMastersCompiled"], 0);
        assert_eq!(reply_param2["customMastersCached"], 1);
        assert_eq!(reply_param2["targetsRebuilt"], false);
        assert_eq!(renderer.resident_materials()[0], 256);
    }
}
