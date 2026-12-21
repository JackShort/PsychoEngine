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
    /// Fast integer status poll for steady-state multi-tick batching without
    /// per-tick JSON serialization across the JS↔WASM boundary.
    /// - bit 0 (1): a level transition is pending
    /// - bit 1 (2): a cell prefetch hint (`cell.warm`) is active
    /// - bit 2 (4): simulation has ended
    #[wasm_bindgen(js_name=levelFlags)]
    pub fn level_flags(&self) -> u32 {
        let mut flags = 0u32;
        if self.ended() {
            flags |= 4;
        }
        if let Some(active) = self.run.active_level() {
            if active.pending.is_some() {
                flags |= 1;
            }
            if active.cells.as_ref().and_then(|c| c.prefetch()).is_some() {
                flags |= 2;
            }
        }
        flags
    }
    /// Advance up to `n` profiled ticks in one WASM call, breaking early only
    /// when the simulation ends or any level state observed by `LevelStream`
    /// changes (level serial, pending transition, or cell prefetch target), and
    /// never stepping into a due activation tick. Returns ticks advanced.
    #[wasm_bindgen(js_name=advanceLevelsProfiled)]
    pub fn advance_levels_profiled(&mut self, n: u32) -> JsResult<u32> {
        let limit = n.min(30);
        if limit == 0 || self.ended() {
            return Ok(0);
        }
        let before = self.run.active_level().map(|a| {
            (
                a.serial,
                a.pending.as_ref().map(|p| (p.request.to.clone(), p.at)),
                a.cells
                    .as_ref()
                    .and_then(|c| c.prefetch().map(str::to_owned)),
            )
        });
        if before
            .as_ref()
            .is_some_and(|(_, p, _)| p.as_ref().is_some_and(|(_, at)| *at == self.tick() + 1))
        {
            return Ok(0);
        }
        self.run.observe(Some(timestamp));
        let mut advanced = 0u32;
        for _ in 0..limit {
            if self.ended() {
                break;
            }
            if self
                .run
                .active_level()
                .and_then(|a| a.pending.as_ref())
                .is_some_and(|p| p.at == self.tick() + 1)
            {
                break;
            }
            if let Err(reason) = self.run.step() {
                self.run.observe(None);
                return Err(err(reason));
            }
            advanced += 1;
            if self.monitoring && self.spans.len() < 8 * 384 {
                self.spans.push(self.tick() as f64);
                self.spans.extend_from_slice(&self.run.timing_boundaries());
            }
            if self.metrics.len() < 7 * 384 {
                self.metrics.extend_from_slice(&self.run.timing());
            }
            let changed = match (&before, self.run.active_level()) {
                (Some((ser, pend, warm)), Some(a)) => {
                    a.serial != *ser
                        || a.pending.as_ref().map(|p| (p.request.to.as_str(), p.at))
                            != pend.as_ref().map(|(to, at)| (to.as_str(), *at))
                        || a.cells.as_ref().and_then(|c| c.prefetch()) != warm.as_deref()
                }
                (None, None) => false,
                _ => true,
            };
            if changed {
                break;
            }
        }
        self.run.observe(None);
        self.sync_level()?;
        Ok(advanced)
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
