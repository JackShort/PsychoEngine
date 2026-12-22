//! Prepare all level-dependent allocations before the first destination
//! tick. The device, shader pipelines, UI, frame targets and shadow images
//! survive the transition. Old pages remain drawable until commit.
use super::*;

#[wasm_bindgen]
pub struct PreparedLevel {
    id: String,
    catalog: bool,
    dimensions: [u32; 4],
    steady: Persistent,
    extensions:extensions::Runtime,
    native_plugins: Vec<Box<dyn crate::plugin::RenderPluginInstance>>,
    bind: SteadyBindings,
    detail_program: bool,
    rtt_program: bool,
    custom_program: [u8; 32],
    /// The pipelines that `bind` has groups for. More can compile meanwhile.
    kinds: Kinds,
    custom_spec: crate::materials::CustomShaderSpec,
    select: scene_order::Selection,
    compose: [BindGroup; 2],
    dust: ParticleGroups,
}

impl Renderer {
    fn stage_level(
        &self,
        project: &world::Project,
        manifest: Manifest,
        base: &[u8],
        coarse: &[u8],
        sky: &[u8],
        catalog: bool,
    ) -> Result<PreparedLevel, String> {
        crate::stream::check_manifest(&manifest, project.budgets().is_native())?;
        if project
            .scene
            .entities
            .iter()
            .enumerate()
            .any(|(i, e)| manifest.labels.get(&(2000 + i as u32)) != Some(&e.id))
        {
            return Err("level entity index does not match the scenery package".into());
        }
        let d = &self.device;
        let q = &self.queue;
        let p = &self.program;
        let t = &self.targets;
        let mut dome = crate::dome::Dome::new(d, &project.game, self.compact);
        if !sky.is_empty() {
            dome.install(q, sky)?
        }
        if catalog && dome.panorama && !dome.ready {
            return Err("missing level sky".into());
        }
        let mut materials = crate::materials::Materials::new(d, &manifest.materials, self.compact, &self.render_budgets)?;
        if !coarse.is_empty() {
            // A masked foliage atlas may have a larger minimum resident
            // mip than other surfaces in the same level.
            art::material::check_initial(&manifest.materials,coarse)?;
            materials.install(q, coarse)?;
        } else if catalog && !manifest.materials.is_empty() {
            return Err("missing level base materials".into());
        }
        materials.inherit(d,q,&self.steady.materials,&self.steady.world.manifest.materials,&manifest.materials);
        let world = Resources::new(d, q, project, manifest, base, &self.render_budgets)?;
        let mut transport = Transport::new_with_water(d, &world.manifest, self.compact, project.game.terrain(), &project.game.environment, Some(world::plugin::services::static_water_field(project, None)), world.trace(crate::lighting::TRACE_BASE));
        if !coarse.is_empty() {
            transport.ingest_material_albedo(q, coarse);
        }
        let fx = crate::effects::Effects::new(d, project, self.compact);
        let custom_materials = crate::materials::CustomMaterials::new(d, project);
        let custom_spec = crate::materials::CustomShaderSpec::from_project(project);
        let steady = Persistent {
            local:local_shadow::Atlas::new_with_edge(d,project,self.tier,self.render_budgets.local_shadow_atlas,&p.blits),
            // A new world has new casters, so its distant cascades start empty.
            distant:distant_shadow::Distant::new(d,self.steady.distant.image.width),
            lamps:crate::lamps::Lamps::new(project),
            decals:crate::decals::Decals::new(project,self.compact),bends:crate::bends::authored(project),
            rtt:rtt::RttAtlas::new(d,p,project,self.compact,p.rtt),
            medium:medium::Grid::new(d,project,self.tier.froxels()),
            clouds:crate::clouds::CloudSystem::new(d,q,self.tier),
            dome,
            fx,
            transport,
            materials,
            custom_materials,
            world,
            shadow: self.steady.shadow.clone(),
            uniform: self.steady.uniform.clone(),
            exposure: self.steady.exposure.clone(),
            noise: self.steady.noise.clone(),
        };
        let gpu_ctx = crate::plugin::GpuCtx {
            device: d,
            queue: q,
            hdr_format: HDR,
            depth_format: DEPTH,
            extent: [t.color.width, t.color.height],
            frame_bind_group_layout: &p.plugin_frame_layout,
        };
        let native_plugins = crate::plugin::global_render_registry()
            .instantiate_active(&gpu_ctx, project)?;
        let bind = SteadyBindings::new(
            d,
            p,
            &steady,
            Renderer::resolve_water_records(&native_plugins, &self.water_records_fallback),
        );
        let u = &steady.uniform;
        let s = &steady.world;
        let select = p.select.bind(d,u,s,&t.hiz.view);
        let compose = Targets::compose_groups(d, p, &steady, &t.color, &t.motion, &t.depth, &t.contact, &t.clouds);
        let dust = Targets::dust_group(d, p, &steady, &t.depth, &t.water);
        let extensions=extensions::Runtime::new(d,q,project,t,p,&steady)?;
        Ok(PreparedLevel {
            extensions,
            native_plugins,
            id: project.scene.scene.clone(),
            catalog,
            dimensions: t.dimensions(),
            steady,
            bind,
            detail_program: p.detail,
            rtt_program: p.rtt,
            custom_program: p.custom.fingerprint,
            kinds: p.held(),
            custom_spec,
            select,
            compose,
            dust,
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) async fn prepare_scene(
        &self,
        game: &Game,
        manifest_text: &str,
        base: &[u8],
        coarse: &[u8],
        sky: &[u8],
    ) -> JsResult<PreparedLevel> {
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let manifest = world::parse_json(manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = self.stage_level(
            &game.project,
            manifest,
            base,
            coarse,
            sky,
            false,
        );
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        staged.map_err(err)
    }
}

#[wasm_bindgen]
impl Renderer {
    /// Keep film targets and recorded pose history alive while switching
    /// complete level packages at the verified replay cursor.
    #[wasm_bindgen(js_name=filmLevelVersion)]
    pub fn film_level_version(&self) -> u32 {
        1
    }

    #[wasm_bindgen(js_name=prepareLevel)]
    pub async fn prepare_level(
        &self,
        game: &Game,
        id: String,
        manifest_text: String,
        base: Vec<u8>,
        coarse: Vec<u8>,
        sky: Vec<u8>,
    ) -> JsResult<PreparedLevel> {
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        let active = game
            .run
            .active_level()
            .ok_or_else(|| err("no level catalog"))?;
        if self.film.is_some() && active.id != id {
            return Err(err("film preparation requires the committed replay level"));
        }
        if active.id != id && active.pending.as_ref().is_none_or(|p| p.request.to != id) {
            return Err(err("unrequested level"));
        }
        let projected;
        let project = if game.project.scene.scene == id {
            &game.project
        } else {
            projected = game.run.level_presentation(&id).map_err(err)?;
            &projected
        };
        let manifest = world::parse_json(&manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = self.stage_level(project, manifest, &base, &coarse, &sky, true);
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        if let Some(reason) = self.fault.lock().unwrap().as_ref() {
            return Err(err(reason));
        }
        staged.map_err(err)
    }

    #[wasm_bindgen(js_name=commitLevel)]
    pub fn commit_level(&mut self, game: &Game, level: PreparedLevel) -> JsResult<()> {
        let matched = if level.catalog {
            game.run.active_level().is_some_and(|s| s.id == level.id)
        } else {
            game.run
                .active_level()
                .map_or(game.project.scene.scene.as_str(), |s| s.id.as_str())
                == level.id
        };
        if self.targets.dimensions() != level.dimensions || !matched {
            return Err(err("staged level no longer matches the current frame"));
        }
        self.extensions=level.extensions;
        self.native_plugins = level.native_plugins;
        self.steady = level.steady;
        self.rtt_slots = Default::default();
        if !level.catalog {
            let bind_matches = level.detail_program == self.program.detail
                && level.rtt_program == self.program.rtt
                && level.custom_program == self.program.custom.fingerprint
                && level.kinds == self.program.held();
            self.reconcile_surface_programs(
                &game.project,
                bind_matches.then_some(level.bind),
                Some((level.select, level.dust)),
                !bind_matches,
            );
        } else {
            let custom_changed = level.custom_spec.fingerprint != self.program.custom.fingerprint;
            if custom_changed {
                let p = &mut self.program;
                p.surface = SurfacePrograms::new(
                    &self.device,
                    p.visuals.is_some(),
                    p.graph.spec.as_ref(),
                    &level.custom_spec,
                    p.signals,
                    p.forward,
                    p.detail,
                    p.rtt,
                    p.held(),
                );
            }
            self.bind = if !custom_changed
                && level.detail_program == self.program.detail
                && level.rtt_program == self.program.rtt
                && level.custom_program == self.program.custom.fingerprint
                && level.kinds == self.program.held()
            {
                level.bind
            } else {
                SteadyBindings::new(&self.device, &self.program, &self.steady, self.water_records_buffer())
            };
            self.targets.select = level.select;
            if !custom_changed
                && level.detail_program == self.program.detail
                && level.rtt_program == self.program.rtt
                && level.custom_program == self.program.custom.fingerprint
                && self.targets.clouds.active == self.steady.clouds.is_allocated()
            {
                self.targets.compose = level.compose;
                self.targets.dust = level.dust;
            } else {
                self.targets.rebind_steady(&self.device, &self.program, &self.steady);
            }
            if custom_changed {
                self.rebind_subs();
            }
            self.admit_tiles();
            self.admit_rtt();
        }
        self.frame = Frame::default();
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature.clear();
        self.cells.invalidate();
        *self.reference.borrow_mut() = None;
        self.shadow_attribution = None;
        self.frozen_shadow_attribution = None;
        self.invalidate_live_inspector();
        Ok(())
    }
}
