//! Prepare validated replacements alongside resident GPU resources. Publish
//! at one committed game tick and keep world, input and replay state intact.
use super::*;
use crate::{
    materials::Materials,
    stream::{check_manifest, fixed_signature},
    visual::Visuals,
};

impl Renderer {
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
        )?;
        let mut materials = Materials::new(&self.device, &next.materials, self.compact)?;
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
        let manifest: Manifest = serde_json::from_str(&manifest_text).map_err(err)?;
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
        world.manifest.pages = manifest.pages;
        world.manifest.materials = manifest.materials;
        world.manifest.visuals = manifest.visuals;
        world.resident.retain(|&id| id < 32);
        world.requests.clear();
        world.model_generation = world.model_generation.saturating_add(1);
        self.steady.materials = materials;
        self.extensions.material_change();
        self.steady.local.plan.clear();
        self.bind = bindings;
        self.targets.rebind_steady(&self.device, &self.program, &self.steady);
        self.generation = 0;
        self.light_frame = 0;
        self.box_signature = "changed models".into();
        let world = &self.steady.world;
        Ok(json!({"tick":expected_tick,"modelGeneration":world.model_generation,"oldBytes":before,"newBytes":after,
            "models":world.manifest.visuals.models.len(),"slots":world.manifest.visuals.slots.len(),
            "materials":world.manifest.materials.len(),"invalidated":["visuals","materials","motionVectors",
                "shadows","depthHistory","temporalAA","indirectLighting"]}).to_string())
    }
}
