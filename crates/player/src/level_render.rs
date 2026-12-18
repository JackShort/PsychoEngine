//! Prepare all level-dependent allocations before the first destination
//! tick. The device, shader pipelines, UI, frame targets and shadow images
//! survive the transition. Old pages remain drawable until commit.
use super::*;

#[wasm_bindgen]
pub struct PreparedLevel {
    id: String,
    dimensions: [u32; 4],
    steady: Persistent,
    extensions:extensions::Runtime,
    bind: SteadyBindings,
    detail_program: bool,
    select: scene_order::Selection,
    compose: BindGroup,
    dust: BindGroup,
}

impl Renderer {
    fn stage_level(
        &self,
        project: &world::Project,
        manifest: Manifest,
        base: &[u8],
        coarse: &[u8],
        sky: &[u8],
    ) -> Result<PreparedLevel, String> {
        crate::stream::check_manifest(&manifest)?;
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
        if dome.panorama && !dome.ready {
            return Err("missing level sky".into());
        }
        let mut materials = crate::materials::Materials::new(d, &manifest.materials, self.compact)?;
        if !coarse.is_empty() {
            // A masked foliage atlas may have a larger minimum resident
            // mip than other surfaces in the same level.
            art::material::check_initial(&manifest.materials,coarse)?;
            materials.install(q, coarse)?;
        } else if !manifest.materials.is_empty() {
            return Err("missing level base materials".into());
        }
        materials.inherit(d,q,&self.steady.materials,&self.steady.world.manifest.materials,&manifest.materials);
        let transport = Transport::new(d, &manifest, self.compact, project.game.terrain(), &project.game.environment);
        let cast = Cast::new(project);
        // Authored scripted actors are Visual instances. Cast dossiers belong
        // to the separate formation and fixed-traveler modes.
        let world = Resources::new(d, q, project, manifest, base, self.compact, &[])?;
        let fx = crate::effects::Effects::new(d, project, self.compact);
        let steady = Persistent {
            local:local_shadow::Atlas::new(d,project,self.compact),
            lamps:crate::lamps::Lamps::new(project),
            medium:medium::Grid::new(d,project,self.compact),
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
        let select = p.select.bind(d,u,s,&t.hiz.view);
        let compose = group(
            d,
            &p.compose,
            &[
                buf(0, u),
                tex(1, &t.color.view),
                tex(2, &t.motion.view),
                tex(3, &t.depth.view),
                sample(4, &p.sampler),
                tex(8, &steady.shadow[0].view),
                tex(22, &steady.dome.view),
                sample(23, &p.tile),
                buf(27, &steady.hydrology),
                buf(28,&steady.transport.lights),buf(29,&steady.transport.tiles),buf(13,&steady.transport.acceleration),tex(31,&steady.medium.view),tex(33,&steady.local.image.view),sample(34,&p.shadow_filter),
            ],
        );
        let dust = group(
            d,
            &p.dust,
            &[
                buf(0, u),
                buf(1, &steady.fx.buffer),
                tex(2, &t.depth.view),
                tex(3, &steady.noise),
                sample(4, &p.tile),
                tex(22, &steady.dome.view),
                sample(23, &p.tile),
            ],
        );
        let extensions=extensions::Runtime::new(d,q,project,t,p,&steady)?;
        Ok(PreparedLevel {
            extensions,
            id: project.scene.scene.clone(),
            dimensions: t.dimensions(),
            steady,
            bind,
            detail_program: p.detail,
            select,
            compose,
            dust,
        })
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
        let manifest = serde_json::from_str(&manifest_text).map_err(err)?;
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = self.stage_level(project, manifest, &base, &coarse, &sky);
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
        if self.targets.dimensions() != level.dimensions
            || game.run.active_level().is_none_or(|s| s.id != level.id)
        {
            return Err(err("staged level no longer matches the current frame"));
        }
        self.extensions=level.extensions;
        self.steady = level.steady;
        self.bind = if level.detail_program==self.program.detail {level.bind} else {
            SteadyBindings::new(&self.device,&self.program,&self.steady)
        };
        self.targets.select = level.select;
        self.targets.compose = level.compose;
        self.targets.dust = level.dust;
        self.frame = Frame::default();
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature.clear();
        Ok(())
    }
}
