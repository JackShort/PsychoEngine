//! GPU-only checkpoints for an opt-in offline film cursor. A sample borrows
//! the current tick, then discards any per-view compute writes. The canonical
//! cursor never sees the number, order, exposure or debug mode of those views.
use super::*;
use std::collections::BTreeSet;

const LIMIT: usize = 192 << 20;
const SLOTS: usize = 32;

struct Snapshot {
    tick: u32,
    clip: Mat4,
    data: Vec<Allocation>,
}

pub(super) struct History {
    key: String,
    level: String,
    first: u32,
    epoch: u32,
    layout: Vec<(usize, String)>,
    bytes: usize,
    scene: bool,
    raster_until: u32,
    slots: Vec<Option<Snapshot>>,
    pub(super) advancing: bool,
    cut: bool,
    last: Option<(u32, Mat4)>,
}

impl History {
    fn new(runtime: &Runtime, game: &Game, key: String) -> JsResult<Self> {
        if key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(err("invalid film history key"));
        }
        let first = game.run.active_level().map_or(0, |v| v.entered);
        let mut writes = BTreeSet::new();
        let mut scene = false;
        let mut raster_until = 0;
        for (index, item) in runtime.packages.iter().enumerate() {
            for program in &item.passes {
                let pass = &program.spec;
                if !pass.compute() {
                    continue;
                }
                // Legacy package order can place a draw before another
                // package's compute. Preserve these actual scene writers
                // when the later pass samples scene color or depth.
                if pass.requests("@scene") || pass.requests("@depth") {
                    raster_until = raster_until.max(program.index);
                }
                scene |= pass.lighting.is_some()
                    || ["@scene", "@depth", "@normals", "@ids", "@materialIds"]
                        .into_iter()
                        .any(|v| pass.requests(v));
                for binding in &pass.bindings {
                    if binding.access != Access::Read {
                        writes.insert((index, binding.resource.clone()));
                    }
                }
            }
        }
        let bytes: usize = writes
            .iter()
            .map(|(p, k)| runtime.packages[*p].resources[k].bytes() as usize)
            .sum();
        if bytes > LIMIT {
            return Err(err("film plugin history exceeds 192 MiB per checkpoint"));
        }
        let capacity = if bytes == 0 {
            0
        } else {
            (LIMIT / bytes).min(SLOTS)
        };
        Ok(Self {
            key,
            level: game.project.scene.scene.clone(),
            first,
            epoch: game.renderer_epoch,
            layout: writes.into_iter().collect(),
            bytes,
            scene,
            raster_until,
            slots: (0..capacity).map(|_| None).collect(),
            advancing: false,
            cut: true,
            last: None,
        })
    }
    fn validate(&self, game: &Game, key: &str) -> JsResult<()> {
        if self.key != key
            || self.epoch != game.renderer_epoch
            || self.level != game.project.scene.scene
            || self.first != game.run.active_level().map_or(0, |v| v.entered)
        {
            return Err(err("plugin checkpoint is outside the active take or level"));
        }
        Ok(())
    }
    pub(super) fn resident(&self) -> usize {
        self.bytes * self.slots.iter().flatten().count()
    }
    pub(super) fn needs_draw(&self, index: u32) -> bool {
        !self.advancing || index < self.raster_until
    }
    pub(super) fn stamp(&mut self, frame: &mut Uniform) {
        // OEFrame.ids.z cannot depend on actual draw count in a tick pass.
        let tick = frame.ids[0];
        frame.ids[2] = tick + 1;
        if self.advancing {
            let cut = self.cut || tick == self.first;
            frame.ids[3] = (frame.ids[3] & !8) | (u32::from(cut) << 3);
            frame.previous = if cut {
                frame.clip
            } else {
                self.last.map_or(frame.clip, |v| v.1)
            };
            self.last = Some((tick, frame.clip));
        } else {
            self.last = None;
        }
    }
}

impl Allocation {
    fn checkpoint(&self, d: &Device) -> Self {
        match self {
            Self::Buffer(b) => Self::Buffer(empty(
                d,
                "plugin history",
                B::COPY_SRC | B::COPY_DST,
                b.size() as usize,
            )),
            Self::Image(i) => Self::Image(Image::with_usage(
                d,
                "plugin history",
                i.width,
                i.height,
                i.texture.format(),
                T::COPY_SRC | T::COPY_DST,
            )),
        }
    }
    fn copy_into(&self, encoder: &mut w::CommandEncoder, target: &Self) -> JsResult<()> {
        match (self, target) {
            (Self::Buffer(a), Self::Buffer(b)) if a.size() == b.size() => {
                encoder.copy_buffer_to_buffer(a, 0, b, 0, a.size())
            }
            (Self::Image(a), Self::Image(b))
                if a.texture.size() == b.texture.size()
                    && a.texture.format() == b.texture.format() =>
            {
                encoder.copy_texture_to_texture(
                    a.texture.as_image_copy(),
                    b.texture.as_image_copy(),
                    a.texture.size(),
                )
            }
            _ => return Err(err("film checkpoint layout changed")),
        }
        Ok(())
    }
}

impl Runtime {
    pub(in crate::render) fn advancing_history(&self) -> bool {
        self.history.as_ref().is_some_and(|h| h.advancing)
    }
    pub(in crate::render) fn compute_history(&self) -> bool {
        self.history
            .as_ref()
            .is_some_and(|h| h.advancing && !h.scene)
    }
    pub(in crate::render) fn dispatch_history(&self, d: &Device, q: &Queue, t: &Targets) {
        let Some(host) = self.host.as_ref() else {
            return;
        };
        let mut e = d.create_command_encoder(&Default::default());
        for (_, pass) in self.ordered_passes() {
            if pass.executed && pass.spec.compute() {
                pass.record(&mut e, t, host, None);
            }
        }
        q.submit([e.finish()]);
    }
    fn timeline(&mut self, game: &Game, key: &str) -> JsResult<&mut History> {
        let h = self
            .history
            .as_mut()
            .ok_or_else(|| err("film history is inactive"))?;
        h.validate(game, key)?;
        Ok(h)
    }
}

#[wasm_bindgen]
impl Renderer {
    #[wasm_bindgen(js_name=filmHistoryVersion)]
    pub fn film_history_version(&self) -> u32 {
        1
    }

    #[wasm_bindgen(js_name=filmHistoryStart)]
    pub fn film_history_start(&mut self, game: &Game, key: String) -> JsResult<String> {
        if self.film.is_none() || self.extensions.history.is_some() {
            return Err(err("history requires a fresh film level"));
        }
        let history = History::new(&self.extensions, game, key)?;
        let report = json!({"version":1,"key":history.key,"from":history.first,"sceneDraw":history.scene,
            "resources":history.layout.len(),"checkpointBytes":history.bytes,"slots":history.slots.len(),
            "capacityBytes":LIMIT});
        self.extensions.history = Some(history);
        Ok(report.to_string())
    }

    #[wasm_bindgen(js_name=filmHistoryStep)]
    pub fn film_history_step(
        &mut self,
        game: &Game,
        key: &str,
        options: &str,
        cut: bool,
    ) -> JsResult<()> {
        let tick = game.run.state.tick;
        let h = self.extensions.timeline(game, key)?;
        if tick != h.first && h.last.is_none_or(|(prev, _)| prev + 1 != tick) {
            return Err(err("film history requires consecutive canonical ticks"));
        }
        let first = tick == h.first;
        h.advancing = true;
        h.cut = cut;
        // Re-entry at the origin is intentional even for a one-tick take.
        if first && self.extensions.tick.is_some() {
            self.extensions.epoch = game.renderer_epoch.wrapping_add(1);
        }
        let outcome = self.draw(game, options);
        let h = self.extensions.timeline(game, key)?;
        h.advancing = false;
        if !outcome? || h.last.is_none_or(|v| v.0 != tick) {
            return Err(err("canonical plugin tick did not execute"));
        }
        Ok(())
    }

    #[wasm_bindgen(js_name=filmHistorySave)]
    pub fn film_history_save(&mut self, game: &Game, key: &str, slot: usize) -> JsResult<()> {
        let r = &mut self.extensions;
        r.timeline(game, key)?;
        let Some(h) = &mut r.history else {
            unreachable!()
        };
        let (tick, clip) = h
            .last
            .filter(|v| v.0 == game.run.state.tick)
            .ok_or_else(|| err("no canonical film state at this tick"))?;
        let dest = h
            .slots
            .get_mut(slot)
            .ok_or_else(|| err("invalid history slot"))?;
        let mut snapshot = dest.take().unwrap_or_else(|| Snapshot {
            tick,
            clip,
            data: h
                .layout
                .iter()
                .map(|(owner, id)| r.packages[*owner].owned[id].checkpoint(&self.device))
                .collect(),
        });
        let mut commands = self.device.create_command_encoder(&Default::default());
        for ((owner, id), saved) in h.layout.iter().zip(&snapshot.data) {
            r.packages[*owner].owned[id].copy_into(&mut commands, saved)?;
        }
        self.queue.submit([commands.finish()]);
        snapshot.tick = tick;
        snapshot.clip = clip;
        *dest = Some(snapshot);
        Ok(())
    }

    #[wasm_bindgen(js_name=filmHistoryRestore)]
    pub fn film_history_restore(&mut self, game: &Game, key: &str, slot: usize) -> JsResult<()> {
        let r = &mut self.extensions;
        r.timeline(game, key)?;
        let Some(h) = &mut r.history else {
            unreachable!()
        };
        let tick = game.run.state.tick;
        let snapshot = h
            .slots
            .get(slot)
            .and_then(Option::as_ref)
            .filter(|s| s.tick == tick)
            .ok_or_else(|| err("stale or missing canonical plugin tick"))?;
        // Channels and read-only product inputs belong to the committed CPU
        // state. Rebuild the exact edition before restoring GPU-owned bytes.
        for item in &mut r.packages {
            let input = game.run.plugin_input(&item.id);
            if item.input.as_deref() != input.map(|v| v.digest.as_str()) {
                *item = item
                    .rebuild(&self.device, &self.queue, &game.project, input)
                    .map_err(err)?;
            }
            item.pending_reset = false;
            item.update_channels(&self.queue, game).map_err(err)?;
        }
        let mut commands = self.device.create_command_encoder(&Default::default());
        for ((owner, id), saved) in h.layout.iter().zip(&snapshot.data) {
            saved.copy_into(&mut commands, &r.packages[*owner].owned[id])?;
        }
        self.queue.submit([commands.finish()]);
        h.last = Some((tick, snapshot.clip));
        r.tick = Some(tick);
        r.epoch = game.renderer_epoch;
        Ok(())
    }
}
