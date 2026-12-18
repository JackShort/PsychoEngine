//! The worker stages a second recorder cursor during a seek or restore. GPU
//! readiness never supplies data to Psychoscript or advances the fixed clock.
use super::*;

impl Game {
    pub(crate) fn sync_level(&mut self) -> JsResult<()> {
        let Some(level) = self.run.active_level() else {
            return Ok(());
        };
        if self.project.scene.scene != level.id || world::levels::config(&self.project).is_some() {
            self.project = self.run.level_presentation(&level.id).map_err(err)?;
        }
        Ok(())
    }
}

#[wasm_bindgen]
impl Game {
    #[wasm_bindgen(js_name=levelStatus)]
    pub fn level_status(&self) -> String {
        let Some(active) = self.run.active_level() else {
            return "null".into();
        };
        let mut status = active.summary();
        status["cancelling"] = json!(self.run.level_cancellation());
        status.to_string()
    }
    #[wasm_bindgen(js_name=levelHeader)]
    pub fn level_header(&self) -> String {
        let p = &self.project;
        let members=self.run.level_members().unwrap_or(p.scene.entities.len());
        let ids = p.scene.entities.iter().take(members).map(|e| &e.id).collect::<Vec<_>>();
        let standins=p.scene.entities.iter().skip(members).map(|e|&e.id).collect::<Vec<_>>();
        json!({"scene":p.scene.scene,"environment":p.game.environment,"ids":ids,"standins":standins}).to_string()
    }
    #[wasm_bindgen(js_name=prepareLevel)]
    pub fn prepare_level(&mut self) {
        self.run.prepare_level();
    }
    #[wasm_bindgen(js_name=navigationCopy)]
    pub fn navigation_copy(&self) -> JsResult<Game> {
        let mut run = self.run.navigation_copy().map_err(err)?;
        run.instrument(self.monitoring);
        Ok(Self {
            renderer_epoch:crate::scene_epoch(),
            base_revision:self.base_revision.clone(),
            project: self.project.clone(),
            run,
            metrics: Vec::new(),
            monitoring: self.monitoring,
            spans: Vec::new(),
            preview_params: self.preview_params.clone(),
            sequence: self.sequence.clone(),
        })
    }
}
