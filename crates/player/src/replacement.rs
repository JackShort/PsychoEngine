//! Prepare validated replacements alongside resident GPU resources. Publish
//! at one committed game tick and keep world, input and replay state intact.
use super::*;
use crate::{
    materials::Materials,
    stream::{check_manifest, fixed_signature},
    visual::Visuals,
};

impl Renderer {
    /// A project that gains its first skin gains the attachment that light
    /// on skin is written to. The surface programs, their bindings and the
    /// frame's targets are made again around it. Says whether they were.
    fn admit_skin(&mut self, project: &world::Project) -> bool {
        let p = &mut self.program;
        let held = !self.compact && opaque::holds_skin(&self.steady.world.manifest.visuals, project);
        let next = p.signals.with_indirect(false).with_skin(held).with_indirect(!self.compact);
        if p.signals.scatter || !next.scatter {
            return false;
        }
        p.signals = next;
        p.skin = Some(crate::skin::pipeline(&self.device));
        p.surface = SurfacePrograms::new(&self.device, p.visuals.is_some(), p.graph.spec.as_ref(), p.signals, p.forward, p.detail, p.rtt);
        self.bind = SteadyBindings::new(&self.device, &self.program, &self.steady);
        self.targets = Targets::new(&self.device, &self.program, &self.steady, self.targets.dimensions(), self.frame.uses_lens());
        self.extensions.targets_changed();
        true
    }
    fn stage_models(
        &self,
        game: &Game,
        next: &Manifest,
        base: &[u8],
        coarse: &[u8],
    ) -> Result<(Option<Visuals>, Materials, SteadyBindings), String> {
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
        material::check_initial(&next.materials, coarse)?;
        let visuals = Visuals::new(
            &self.device,
            &self.queue,
            &game.project,
            next,
            geometry.visuals,
            if self.compact { 0 } else { crate::traced::VISUAL_ROWS },
            self.tier,
        )?;
        let mut materials = Materials::new_with_virtual_budget(&self.device, &next.materials, self.compact, self.render_budgets.virtual_cache_bytes)?;
        materials.install(&self.queue, coarse)?;
        let bindings = SteadyBindings::for_visuals(
            &self.device,
            &self.program,
            &self.steady,
            &materials,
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
        let before = world.visuals.as_ref().map_or(0, |v| v.bytes) + self.steady.materials.bytes;
        let after = visuals.as_ref().map_or(0, |v| v.bytes) + materials.bytes;
        world.bytes = world.bytes - world.visuals.as_ref().map_or(0, |v| v.bytes)
            + visuals.as_ref().map_or(0, |v| v.bytes);
        world.visuals = visuals;
        let traced = world.trace(crate::lighting::TRACE_BASE);
        self.steady.transport.install_traced(&self.queue, traced);
        world.manifest.pages = manifest.pages;
        world.manifest.materials = manifest.materials;
        world.manifest.visuals = manifest.visuals;
        world.resident.retain(|&id| id < 32);
        world.requests.clear();
        world.model_generation = world.model_generation.saturating_add(1);
        self.steady.materials = materials;
        self.extensions.material_change();
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        self.bind = bindings;
        if !(self.admit_skin(&game.project) | self.admit_tiles()) {
            self.targets.rebind_steady(&self.device, &self.program, &self.steady);
        }
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature = "changed models".into();
        let world = &self.steady.world;
        let reply = json!({"tick":expected_tick,"modelGeneration":world.model_generation,"oldBytes":before,"newBytes":after,
            "models":world.manifest.visuals.models.len(),"slots":world.manifest.visuals.slots.len(),
            "materials":world.manifest.materials.len(),"invalidated":["visuals","materials","motionVectors",
                "shadows","depthHistory","temporalAA","indirectLighting"]}).to_string();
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
            let mut materials = Materials::new_with_virtual_budget(&self.device, &manifest.materials, self.compact, self.render_budgets.virtual_cache_bytes)?;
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
        self.steady.materials = materials;
        self.steady.world.manifest.materials = manifest.materials;
        self.steady.world.model_generation = self.steady.world.model_generation.saturating_add(1);
        let generation = self.steady.world.model_generation;
        let mat_count = self.steady.world.manifest.materials.len();
        self.extensions.material_change();
        self.steady.local.plan.clear();
        self.steady.distant.invalidate();
        self.bind = bindings;
        // A surface that brings in the first virtual layer needs the tile
        // feedback attachment, as a model or scene replacement does.
        if !self.admit_tiles() {
            self.targets.rebind_steady(&self.device, &self.program, &self.steady);
        }
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature = "changed materials".into();
        self.invalidate_live_inspector();
        Ok(json!({
            "tick": expected_tick,
            "modelGeneration": generation,
            "oldBytes": old_bytes,
            "newBytes": new_bytes,
            "materials": mat_count,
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
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Scene replacement tick mismatch"));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let manifest: Manifest = world::parse_json(&manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let next_gen = self.steady.world.model_generation.saturating_add(1);
        let staged = (|| -> Result<(Persistent, SteadyBindings, scene_order::Selection, BindGroup, extensions::Runtime), String> {
            check_manifest(&manifest)?;
            let d = &self.device;
            let q = &self.queue;
            let p = &self.program;
            let t = &self.targets;
            let mut dome = crate::dome::Dome::new(d, &game.project.game, self.compact);
            if !sky.is_empty() {
                dome.install(q, &sky)?;
            }
            let mut materials = Materials::new_with_virtual_budget(d, &manifest.materials, self.compact, self.render_budgets.virtual_cache_bytes)?;
            if !coarse.is_empty() {
                material::check_initial(&manifest.materials, &coarse)?;
                materials.install(q, &coarse)?;
            }
            materials.inherit(
                d,
                q,
                &self.steady.materials,
                &self.steady.world.manifest.materials,
                &manifest.materials,
            );
            let cast = Cast::new(&game.project);
            let mut world = Resources::new(d, q, &game.project, manifest, &base, self.tier, &[])?;
            let transport = Transport::new(
                d,
                &world.manifest,
                self.compact,
                game.project.game.terrain(),
                &game.project.game.environment,
                world.trace(crate::lighting::TRACE_BASE),
            );
            world.model_generation = next_gen;
            let fx = crate::effects::Effects::new(d, &game.project, self.compact);
            let steady = Persistent {
                local: local_shadow::Atlas::new_with_edge(d, &game.project, self.tier, self.render_budgets.local_shadow_atlas),
                // A new world has new casters, so its distant cascades start empty.
                distant: distant_shadow::Distant::new(d, self.steady.distant.image.width),
                lamps: crate::lamps::Lamps::new(&game.project),
                decals: crate::decals::Decals::new(&game.project, self.compact),
                rtt: rtt::RttAtlas::new(d, p, &game.project, self.compact, p.rtt),
                medium: medium::Grid::new(d, &game.project, self.tier.froxels()),
                clouds: crate::clouds::CloudSystem::new(d, q, self.tier),
                dome,
                fx,
                transport,
                materials,
                cast,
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
            let dust = Targets::dust_group(d, p, &steady, &t.depth);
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
        let need_visuals = self.program.visuals.is_none() && steady.world.visuals.is_some();
        let need_detail = !self.compact
            && !self.program.detail
            && steady.world.manifest.materials.iter().any(|m| m.detail_edge.is_some());
        let need_rtt = !self.program.rtt && steady.rtt.has_targets();
        self.steady = steady;
        self.rtt_slots = Default::default();
        if need_visuals || need_detail || need_rtt {
            let p = &mut self.program;
            p.surface = SurfacePrograms::new(
                &self.device,
                p.visuals.is_some() || need_visuals,
                p.graph.spec.as_ref(),
                p.signals,
                p.forward,
                p.detail || need_detail,
                p.rtt || need_rtt,
            );
            self.bind = SteadyBindings::new(&self.device, &self.program, &self.steady);
        } else {
            self.bind = bind;
        }
        self.extensions = extensions;
        if !(self.admit_skin(&game.project) | self.admit_tiles()) {
            self.targets.select = select;
            self.targets.dust = dust;
            self.targets.rebind_steady(&self.device, &self.program, &self.steady);
        }
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature = "changed scene".into();
        self.invalidate_live_inspector();
        Ok(json!({
            "tick": expected_tick,
            "modelGeneration": self.steady.world.model_generation,
            "entities": game.project.scene.entities.len(),
            "materials": self.steady.world.manifest.materials.len(),
            "lights": self.steady.lamps.source_count(),
            "invalidated": ["scene", "materials", "lights", "shadows", "depthHistory", "temporalAA", "indirectLighting"]
        })
        .to_string())
    }
}
