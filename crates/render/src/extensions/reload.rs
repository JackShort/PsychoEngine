//! Transactional GPU product replacement. Pipelines and schedules are immutable.
//! Keep resource uploads and the first-frame reset local to the affected guest.
use super::*;
use world::plugins::{Plugin, simulation::config::Input};

impl Package {
    pub(super) fn for_input(
        id: &str,
        plugin: &Plugin,
        mut passes: Vec<Program>,
        input: Option<&Input>,
        local: Option<Buffer>,
        variant: Option<abi::variant::Selection>,
    ) -> Result<Self, String> {
        let g = plugin
            .manifest
            .gpu
            .as_ref()
            .ok_or("missing plugin GPU graph")?;
        // A caller that opted into fixed products must reconnect before an
        // input changes its selected shader or target attachments. Fail before
        // publishing the GPU package or committing the simulation epoch.
        if let Some(selection) = &variant {
            let fixed = selection.mode != abi::variant::Mode::Conservative;
            if g.select_product(fixed, input.map(|v| &v.buffers))? != variant {
                return Err("Product selection changed on a fixed renderer. Reconnect without fixedProducts for live input replacement.".into());
            }
        }
        let mut bytes = 0;
        let mut channels = vec![];
        for (key, desc) in &g.resources {
            bytes += desc.bytes() as usize;
            if let Resource::Buffer {
                channel: Some(name),
                ..
            } = desc
            {
                channels.push(Channel {
                    id: name.clone(),
                    key: key.clone(),
                    scratch: vec![],
                    used: 0,
                    published: None,
                });
            }
        }
        let mut resources = g.resources.clone();
        let mut descriptors = Vec::new();
        for (key, res) in &mut resources {
            let mut desc = serde_json::to_value(&*res).unwrap();
            desc.as_object_mut().unwrap().remove("data");
            let mut init = Value::Null;
            if let Resource::Buffer {
                product: Some(_),
                data,
                ..
            } = res
            {
                let override_data = input.and_then(|s| s.buffers.get(key));
                if let Some(bytes) = override_data {
                    data.clone_from(bytes)
                }
                let value = res.initial()?;
                for pass in &mut passes {
                    if let Some(rows) = &pass.spec.vertex_rows {
                        if rows.resource == *key {
                            pass.vertices = rows.count(value.len(), pass.spec.vertices)?;
                        }
                    }
                }
                init = json!({"origin":if override_data.is_some(){"project"}else{"package"},
                        "bytes":value.len(),"digest":world::digest(&value)});
            }
            descriptors.push(json!({"id":key,"size":res.bytes(),"description":desc,
                    "readOnly":res.read_only(),"initial":init}));
        }
        Ok(Package {
            id: id.to_owned(),
            variant,
            input: input.map(|v| v.digest.clone()),
            local,
            pending_reset: false,
            reset_at: None,
            digest: plugin.digest.clone(),
            version: plugin.manifest.version.clone(),
            passes,
            resources,
            descriptors,
            owned: Map::new(),
            windows: Vec::new(),
            channels,
            bytes,
        })
    }
    pub(super) fn rebuild(
        &self,
        d: &Device,
        q: &Queue,
        project: &world::Project,
        input: Option<&Input>,
    ) -> Result<Package, String> {
        let plugin = project
            .game
            .play
            .as_ref()
            .and_then(|h| h.plugins.get(&self.id))
            .ok_or("missing GPU package")?;
        if plugin.digest != self.digest {
            return Err("GPU package changed".into());
        }
        let mut passes = self.passes.clone();
        for pass in &mut passes {
            pass.bind = None;
            pass.vertices = pass.spec.vertices;
            pass.executed = false;
            pass.copies = [false; 2];
            pass.instances_per_layer = 0;
            pass.partial_row_bytes = 0;
        }
        let uniform = empty(
            d,
            "extension local clock",
            B::UNIFORM | B::COPY_DST,
            abi::FRAME_BYTES as usize,
        );
        let mut item = Self::for_input(&self.id, plugin, passes, input, Some(uniform), self.variant.clone())?;
        item.allocate(d, q, project)?;
        item.pending_reset = true;
        Ok(item)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Proposal {
    from_revision: String,
    input_revision: String,
    review: world::InputReview,
    input: Input,
}

impl Renderer {
    fn stage_input(
        &self,
        project: &world::Project,
        id: &str,
        input: &Input,
    ) -> Result<Option<(usize, Package)>, String> {
        let plugin = project
            .game
            .play
            .as_ref()
            .and_then(|h| h.plugins.get(id))
            .ok_or("missing bound package")?;
        if plugin.manifest.gpu.is_none() {
            return Ok(None);
        }
        let host = self.extensions.host.as_ref().ok_or("inactive GPU graph")?;
        let (slot, old) = self
            .extensions
            .packages
            .iter()
            .enumerate()
            .find(|(_, p)| p.id == id)
            .ok_or("missing GPU resource binding")?;
        let mut next = old.rebuild(&self.device, &self.queue, project, Some(input))?;
        for pass in &mut next.passes {
            pass.bind(
                &self.device,
                host,
                &self.program,
                &self.targets,
                &self.steady,
                &next.owned,
                next.local.as_ref(),
            );
        }
        Ok(Some((slot, next)))
    }
}

#[wasm_bindgen]
impl Renderer {
    /// Development hosts supply an authenticated build pair and serialize
    /// this operation with frame submission. Recheck the proposal against
    /// the exact guest state here; the static preflight is insufficient.
    #[wasm_bindgen(js_name=replacePluginInput)]
    pub async fn replace_plugin_input(
        &mut self,
        game: &mut Game,
        expected_tick: u32,
        descriptor: String,
    ) -> JsResult<String> {
        if self.film.is_some() {
            return Err(err("A film capture is in progress"));
        }
        if game.tick() != expected_tick {
            return Err(err("Plugin replacement tick mismatch"));
        }
        if let Some(why) = self.fault.lock().unwrap().as_ref() {
            return Err(err(why));
        }
        let Proposal {
            from_revision,
            input_revision,
            review,
            input,
        } = world::parse_json(&descriptor).map_err(err)?;
        if game.run.revision_at(&from_revision) != from_revision {
            return Err(err("Stale input revision"));
        }
        let id = &review.change.id;
        let pending = game
            .run
            .prepare_product(&from_revision, &input_revision, &review.change, input)
            .map_err(err)?;
        if pending.receipt().input.as_ref().map(|p| &p.review) != Some(&review) {
            return Err(err("Runtime product differs from preflight"));
        }
        let memory = self.device.push_error_scope(w::ErrorFilter::OutOfMemory);
        let validation = self.device.push_error_scope(w::ErrorFilter::Validation);
        let staged = self.stage_input(&game.project, id, pending.input());
        let validation_error = validation.pop().await;
        let memory_error = memory.pop().await;
        if let Some(error) = validation_error.or(memory_error) {
            return Err(err(error));
        }
        let published = staged.map_err(err)?;
        if let Some(why) = self.fault.lock().unwrap().as_ref() {
            return Err(err(why));
        }
        let product = pending.input().clone();
        let gpu=published.as_ref().map(|(_,item)|json!({"id":id,"bytes":item.bytes,
            "frameBytes":abi::FRAME_BYTES,"newBindings":item.passes.len(),"resources":item.descriptors}));
        // Nothing below this commit can reject. Keep the renderer epoch
        // stable: other adapters must not lose history or particle state.
        let epoch = game.run.commit_input(pending).map_err(err)?;
        if let Some((slot, next)) = published {
            self.extensions.packages[slot] = next;
        }
        game.project
            .game
            .play
            .get_or_insert_with(Default::default)
            .plugin_inputs
            .insert(id.clone(), product);
        Ok(json!({"tick":expected_tick,"receipt":epoch,"gpu":gpu}).to_string())
    }
}
