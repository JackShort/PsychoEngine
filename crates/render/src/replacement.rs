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
    pipelines_rebuilt: bool,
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
    custom_shader_changed: bool,
    graph_shader_changed: bool,
) -> SurfaceProgramPlan {
    let next_visuals = has_visuals || want_visuals;
    let next_detail = has_detail || (!compact && want_detail);
    let next_rtt = has_rtt || want_rtt;
    let skin_on = current_signals.scatter || (!compact && want_skin);
    let tiles_on = current_signals.feedback || (!compact && want_tiles);
    let next_signals = current_signals
        .with_indirect(false)
        .with_skin(skin_on)
        .with_feedback(tiles_on)
        .with_indirect(!compact);
    let targets_rebuilt = next_signals != current_signals;
    let pipelines_rebuilt = targets_rebuilt
        || next_visuals != has_visuals
        || next_detail != has_detail
        || next_rtt != has_rtt
        || custom_shader_changed
        || graph_shader_changed;
    let add_skin_pipeline = !current_signals.scatter && next_signals.scatter;
    SurfaceProgramPlan {
        next_signals,
        next_visuals,
        next_detail,
        next_rtt,
        add_skin_pipeline,
        pipelines_rebuilt,
        targets_rebuilt,
    }
}

pub(super) struct ReconcileOutcome {
    pub(super) pipelines_rebuilt: bool,
    pub(super) targets_rebuilt: bool,
}

fn elapsed_ms(started: f64) -> f64 {
    (((crate::timestamp() - started).max(0.0)) * 100.0).round() / 100.0
}

impl Renderer {
    /// Reconcile surface programs, steady bindings, and frame targets in one
    /// coalesced step. Compiles shaders at most once, reallocates `Targets`
    /// only when forward attachment formats actually change (preserving warm
    /// history/exposure/scene_copy/lens targets otherwise), and rebinds when
    /// traced acceleration storage grew.
    pub(super) fn reconcile_surface_programs(
        &mut self,
        project: &world::Project,
        staged_bind: Option<SteadyBindings>,
        staged_targets: Option<(scene_order::Selection, ParticleGroups)>,
        traced_grown: bool,
    ) -> ReconcileOutcome {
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
        let next_custom = crate::materials::CustomShaderSpec::from_project(project);
        let custom_shader_changed = next_custom.fingerprint != self.program.custom.fingerprint;
        self.steady.custom_materials.refresh(project);
        let graph_shader_changed =
            graphics::graph_shader_changed(self.program.graph.spec.as_ref(), project.game.gpu.as_ref());

        let plan = plan_surface_reconcile(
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
            custom_shader_changed,
            graph_shader_changed,
        );

        if graph_shader_changed {
            self.program.graph = graphics::Modules::new(&self.device, project.game.gpu.as_ref());
        } else {
            self.program.graph.spec = project.game.gpu.clone();
        }

        if plan.pipelines_rebuilt {
            let p = &mut self.program;
            p.signals = plan.next_signals;
            if plan.add_skin_pipeline {
                p.skin = Some(crate::skin::pipeline(&self.device));
            }
            p.surface = SurfacePrograms::new(
                &self.device,
                plan.next_visuals,
                p.graph.spec.as_ref(),
                &next_custom,
                p.signals,
                p.forward,
                plan.next_detail,
                plan.next_rtt,
            );
            self.bind = SteadyBindings::new(&self.device, &self.program, &self.steady);
        } else if traced_grown {
            self.bind = SteadyBindings::new(&self.device, &self.program, &self.steady);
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
            self.extensions.targets_changed();
            self.resize_native_plugins();
        } else {
            if let Some((select, dust)) = staged_targets {
                self.targets.select = select;
                self.targets.dust = dust;
            }
            if graph_shader_changed {
                self.targets.custom = graphics::Scratch::new(
                    &self.device,
                    &self.program.graph,
                    &self.steady.uniform,
                    &self.targets.water,
                );
            }
            self.targets.rebind_steady(&self.device, &self.program, &self.steady);
        }
        self.rebind_subs();

        ReconcileOutcome {
            pipelines_rebuilt: plan.pipelines_rebuilt,
            targets_rebuilt: plan.targets_rebuilt,
        }
    }
    fn stage_models(
        &self,
        game: &Game,
        next: &Manifest,
        base: &[u8],
        coarse: &[u8],
    ) -> Result<(Option<Visuals>, Option<Materials>, SteadyBindings), String> {
        check_manifest(next)?;
        self.extensions.check_layers(next)?;
        let world = &self.steady.world;
        let geometry = scene::Geometry::decode(&next.pages[0], base)?;
        if fixed_signature(next, base, geometry.visuals.byte_len()) != world.fixed_signature {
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
        self.extensions.material_change();
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        let outcome = self.reconcile_surface_programs(&game.project, Some(bindings), None, traced_grown);
        let changed = before != after
            || !coarse.is_empty()
            || old_fp != new_fp
            || traced_grown
            || outcome.targets_rebuilt;
        if changed {
            self.generation = 0;
            self.light_frame = 0;
            self.box_signature = "changed models".into();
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
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = (|| -> Result<(Materials, SteadyBindings), String> {
            check_manifest(&manifest)?;
            self.extensions.check_layers(&manifest)?;
            if !coarse.is_empty() {
                material::check_initial(&manifest.materials, &coarse)?;
            }
            let mut materials = Materials::new(&self.device, &manifest.materials, self.compact, &self.render_budgets)?;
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
            );
            Ok((materials, bindings))
        })();
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        let (materials, bindings) = staged.map_err(err)?;
        if game.tick() != expected_tick {
            return Err(err("Game moved beyond the requested material replacement boundary"));
        }
        let old_bytes = self.steady.materials.bytes;
        let new_bytes = materials.bytes;
        let materials_changed = !coarse.is_empty()
            || old_bytes != new_bytes
            || world::fingerprint(&self.steady.world.manifest.materials)
                != world::fingerprint(&manifest.materials);
        self.steady.materials = materials;
        self.steady.world.manifest.materials = manifest.materials;
        if let Some(vis) = &mut self.steady.world.visuals {
            vis.refresh_materials(&game.project, &self.steady.world.manifest).map_err(err)?;
        }
        self.steady.world.model_generation = self.steady.world.model_generation.saturating_add(1);
        let generation = self.steady.world.model_generation;
        let mat_count = self.steady.world.manifest.materials.len();
        if !coarse.is_empty() {
            self.steady.transport.ingest_material_albedo(&self.queue, &coarse);
        }
        self.extensions.material_change();
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        let outcome = self.reconcile_surface_programs(&game.project, Some(bindings), None, false);
        if self.steady.custom_materials.enabled {
            let r = &mut self.steady;
            r.custom_materials.begin_frame(&game.project, &game.run.state, 1.0, &r.materials);
            r.custom_materials.upload(&self.queue);
        }
        if materials_changed
            || outcome.pipelines_rebuilt
            || outcome.targets_rebuilt
            || self.steady.custom_materials.enabled
        {
            self.generation = 0;
            self.light_frame = 0;
            self.box_signature = "changed materials".into();
        }
        *self.reference.borrow_mut() = None;
        self.invalidate_live_inspector();
        Ok(json!({
            "tick": expected_tick,
            "modelGeneration": generation,
            "oldBytes": old_bytes,
            "newBytes": new_bytes,
            "materials": mat_count,
            "swapMs": elapsed_ms(started),
            "pipelinesRebuilt": outcome.pipelines_rebuilt,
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
        let staged = (|| -> Result<(Persistent, SteadyBindings, scene_order::Selection, ParticleGroups, extensions::Runtime), String> {
            check_manifest(&manifest)?;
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
            let mut world = Resources::new(d, q, &game.project, manifest, base, &self.render_budgets)?;
            let mut transport = Transport::new(
                d,
                &world.manifest,
                self.compact,
                game.project.game.terrain(),
                &game.project.game.environment,
                world.trace(crate::lighting::TRACE_BASE),
            );
            if !coarse.is_empty() {
                transport.ingest_material_albedo(q, coarse);
            }
            world.model_generation = next_gen;
            let fx = crate::effects::Effects::new(d, &game.project, self.compact);
            let custom_materials = crate::materials::CustomMaterials::new(d, &game.project);
            let steady = Persistent {
                local: local_shadow::Atlas::new_with_edge(d, &game.project, self.tier, self.render_budgets.local_shadow_atlas, &p.blits),
                // A new world has new casters, so its distant cascades start empty.
                distant: distant_shadow::Distant::new(d, self.steady.distant.image.width),
                lamps: crate::lamps::Lamps::new(&game.project),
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
                hydrology: self.steady.hydrology.clone(),
                exposure: self.steady.exposure.clone(),
                noise: self.steady.noise.clone(),
            };
            let bind = SteadyBindings::new(d, p, &steady);
            let u = &steady.uniform;
            let s = &steady.world;
            let select = p.select.bind(d, u, s, &t.hiz.view);
            let dust = Targets::dust_group(d, p, &steady, &t.depth, &t.water);
            let extensions = extensions::Runtime::new(d, q, &game.project, t, p, &steady)?;
            Ok((steady, bind, select, dust, extensions))
        })();
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        let (steady, bind, select, dust, extensions) = staged.map_err(err)?;
        if game.tick() != expected_tick {
            return Err(err("Game moved beyond the requested scene replacement boundary"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        self.steady = steady;
        self.rtt_slots = Default::default();
        self.extensions = extensions;
        let outcome = self.reconcile_surface_programs(
            &game.project,
            Some(bind),
            Some((select, dust)),
            false,
        );
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature = "changed scene".into();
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
        let base = opaque::Demand::default().with_indirect(true);
        assert!(base.indirect && !base.scatter && !base.feedback);

        // 1. Hot-swapping models/materials with no new features rebuilds neither pipelines nor targets.
        let noop = plan_surface_reconcile(base, true, false, false, false, true, false, false, false, false, false, false);
        assert!(!noop.pipelines_rebuilt && !noop.targets_rebuilt && !noop.add_skin_pipeline);
        assert!(noop.next_signals == base);

        // 2. Introducing skin AND virtual tiles simultaneously coalesces into ONE single rebuild
        //    (instead of compiling shaders and reallocating Targets twice).
        let both = plan_surface_reconcile(base, true, false, false, false, true, true, true, false, false, false, false);
        assert!(both.pipelines_rebuilt && both.targets_rebuilt && both.add_skin_pipeline);
        assert!(both.next_signals.scatter && both.next_signals.feedback && !both.next_signals.indirect);
        // A second identical swap after admission is a clean zero-hitch no-op.
        let steady = plan_surface_reconcile(both.next_signals, true, false, false, false, true, true, true, false, false, false, false);
        assert!(!steady.pipelines_rebuilt && !steady.targets_rebuilt && !steady.add_skin_pipeline);

        // 3. Introducing visuals + detail + RTT without changing forward MRT formats rebuilds
        //    pipelines ONCE and preserves warm Targets/history/exposure/scene_copy.
        let prog_only = plan_surface_reconcile(base, false, false, false, false, true, false, false, true, true, false, false);
        assert!(prog_only.pipelines_rebuilt && !prog_only.targets_rebuilt);
        assert!(prog_only.next_visuals && prog_only.next_detail && prog_only.next_rtt);
        assert!(prog_only.next_signals == base);

        // 4. Plugin signals consuming 28 B leave room for tile feedback (4 B) but not skin (8 B).
        let crowded = opaque::Demand { normals: true, ids: true, ..Default::default() };
        let capped = plan_surface_reconcile(crowded, true, false, false, false, true, true, true, false, false, false, false);
        assert!(!capped.next_signals.scatter && capped.next_signals.feedback && !capped.next_signals.indirect);
        assert!(capped.pipelines_rebuilt && capped.targets_rebuilt && !capped.add_skin_pipeline);
        // Every plugin signal at once fills the 32 B, so feedback has no room either.
        let full = opaque::Demand { material_ids: true, ..crowded };
        assert!(!plan_surface_reconcile(full, true, false, false, false, true, true, true, false, false, false, false).next_signals.feedback);

        // 5. Compact profile never admits skin scatter, virtual tile feedback, detail banks, or indirect G-buf.
        let compact = plan_surface_reconcile(opaque::Demand::default(), true, false, false, true, true, true, true, true, false, false, false);
        assert!(!compact.pipelines_rebuilt && !compact.targets_rebuilt);
        assert!(!compact.next_signals.scatter && !compact.next_signals.feedback && !compact.next_signals.indirect);

        // 6. Editing ONLY MaterialInstance parameter values keeps shader_fingerprint identical
        //    (pipelines_rebuilt = false); editing Master Material WGSL changes shader_fingerprint
        //    and rebuilds pipelines ONCE while preserving warm Targets.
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
        let no_recompile = plan_surface_reconcile(base, true, false, false, false, true, false, false, false, false, fp_initial != fp_instance_edit, false);
        assert!(!no_recompile.pipelines_rebuilt && !no_recompile.targets_rebuilt);

        proj.materials.get_mut("glow").unwrap().surface =
            Some("var o = oe_surface(p); o.base = params.tint * 0.5; return o;".into());
        let fp_wgsl_edit = crate::materials::custom::shader_fingerprint(&proj);
        assert_ne!(fp_initial, fp_wgsl_edit, "master WGSL edit must change shader fingerprint");
        let recompile = plan_surface_reconcile(base, true, false, false, false, true, false, false, false, false, fp_initial != fp_wgsl_edit, false);
        assert!(recompile.pipelines_rebuilt && !recompile.targets_rebuilt);
    }
}
