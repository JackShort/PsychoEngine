//! A compiled input is an immutable project product. A transition replaces
//! exactly one product on a pinned guest, at a committed simulation boundary.
use super::*;
use crate::plugins::simulation::config::Input;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputChange {
    pub id: String,
    pub expected: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputReview {
    pub change: InputChange,
    pub target: String,
    pub module: String,
    pub strategy: String,
    pub method: Option<String>,
    pub buffer_bytes: usize,
    pub buffers: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputReceipt {
    pub review: InputReview,
    pub result: Value,
}

pub(super) fn changed(before: &Project, after: &Project) -> bool {
    fn inputs(p: &Project) -> Option<&BTreeMap<String, Input>> {
        p.game
            .play
            .as_ref()
            .map(|v| &v.plugin_inputs)
            .filter(|m| !m.is_empty())
    }
    inputs(before) != inputs(after)
}

impl InputReview {
    /// Authoring documents aren't simulation inputs. Every executable field,
    /// asset, permission, buffer declaration and package lock must still match.
    pub fn between(before: &Project, after: &Project, change: &InputChange) -> Result<Self> {
        let id = &change.id;
        let prior = before.game.play.as_ref().ok_or("missing extension host")?;
        let old = prior
            .plugin_inputs
            .get(id)
            .ok_or("expected an existing compiled plugin input")?;
        let plugin = prior.plugins.get(id).ok_or("missing pinned guest")?;
        let spec = plugin
            .manifest
            .simulation
            .as_ref()
            .ok_or("expected a simulation-v2 guest")?;
        if old.digest != change.expected {
            return Err(format!(
                "stale input for {id}, active digest {}",
                old.digest
            ));
        }
        let next = after
            .game
            .play
            .as_ref()
            .and_then(|host| host.plugin_inputs.get(id))
            .ok_or("missing replacement input")?;
        if old.digest == next.digest {
            return Err("the compiled plugin input is unchanged".into());
        }
        let mut game = before.game.clone();
        game.play
            .get_or_insert_with(Play::default)
            .plugin_inputs
            .insert(id.clone(), next.clone());
        if game != after.game
            || before.scene != after.scene
            || before.scripts != after.scripts
            || before.assets != after.assets
            || before.ui != after.ui
            || before.routes != after.routes
            || before.kits != after.kits
        {
            return Err(
                "restart_required: only one bound input on the same installed package may change"
                    .into(),
            );
        }
        Ok(Self {
            change: change.clone(),
            target: next.digest.clone(),
            module: plugin.digest.clone(),
            strategy: if spec.on_input_change.is_some() {
                "migrate"
            } else {
                "reset"
            }
            .into(),
            method: spec.on_input_change.clone(),
            buffer_bytes: next.buffer_bytes(),
            buffers: next.buffers.keys().cloned().collect(),
        })
    }
}

/// Preflight can outlive a GPU error scope. Never apply a prepared patch to
/// another tick, revision, command stream or simulation state.
pub struct PendingInput {
    tr: Transition,
    state: State,
    rules: Rules,
    guard: String,
}
impl PendingInput {
    pub fn receipt(&self) -> &Epoch {
        &self.tr.epoch
    }
    pub fn input(&self) -> &Input {
        let change = &self.tr.epoch.input.as_ref().unwrap().review.change;
        &self.tr.next.template.game.play.as_ref().unwrap().plugin_inputs[&change.id]
    }
}
impl Run {
    pub(super) fn trust_input(
        previous: &Edition,
        target: &Run,
        receipt: &InputReceipt,
    ) -> Result<Edition> {
        let change = &receipt.review.change;
        let product = target
            .plugin_input(&change.id)
            .ok_or("missing historical plugin input")?;
        if previous.code.as_slice() != target.code.as_slice() {
            return Err("plugin input epoch changed executable code".into());
        }
        let mut p = previous.template.as_ref().clone();
        p.game
            .play
            .get_or_insert_with(Play::default)
            .plugin_inputs
            .insert(change.id.clone(), product.clone());
        if InputReview::between(&previous.template, &p, change)? != receipt.review {
            return Err("historical plugin input review mismatch".into());
        }
        let reconstructed = Run::new(&p, &target.code, target.initial.seed, target.initial.player)?;
        if reconstructed.simulation != target.simulation {
            return Err("historical plugin input simulation mismatch".into());
        }
        Ok(reconstructed.edition())
    }

    /// A player starting a new game keeps its current edition. Do not schedule
    /// old development edits against a different seed or different inputs.
    pub fn restart(&mut self, seed: u32, seat: u8) -> Result<()> {
        if self.transitions.is_empty() && self.edits.is_empty() {
            return self.reset(seed, seat);
        }
        let mut fresh = self.fork_empty()?;
        fresh.transitions.clear();
        fresh.edits.clear();
        fresh.instrument(self.temp.profile.metrics.enabled);
        fresh.reset(seed, seat)?;
        *self = fresh;
        Ok(())
    }

    /// A checkpoint taken before a live edit is an exact prefix of the
    /// locally trusted timeline. Reconstruct on a private cursor so a failed
    /// load never truncates a valid development recording.
    pub fn restore_known(&mut self, r: &Recording) -> Result<()> {
        if r.epochs.len() >= self.transitions.len() {
            return self.restore(r);
        }
        if !self
            .transitions
            .iter()
            .zip(&r.epochs)
            .all(|(t, epoch)| t.epoch == *epoch)
        {
            return Err("incompatible_recording".into());
        }
        let mut previous = self.fork_empty()?;
        previous.rewind_rules(None)?;
        previous.transitions.truncate(r.epochs.len());
        previous.instrument(self.temp.profile.metrics.enabled);
        previous.restore(r)?;
        *self = previous;
        Ok(())
    }

    pub fn plugin_input(&self, id: &str) -> Option<&Input> {
        self.template.game.play.as_ref()?.plugin_inputs.get(id)
    }

    fn input_guard(&self) -> String {
        fingerprint(&(
            self.applied,
            self.transitions.len(),
            self.horizon,
            &self.paused_error,
            &self.simulation,
            self.state.digest(),
            self.inputs.get(&(self.state.tick + 1)),
        ))
    }

    fn try_input(&self, next: &Edition, change: &InputChange) -> Result<(State, InputReceipt)> {
        if self.code.as_slice() != next.code.as_slice() {
            return Err("restart_required: gameplay code changed with the input".into());
        }
        let review = InputReview::between(&self.template, &next.template, change)?;
        let mut state = self.state.clone();
        let game = state
            .play
            .as_mut()
            .ok_or("no active extension host")?;
        game.extensions
            .change_input(&change.id, review.method.is_some())?;
        let result = if let Some(method) = &review.method {
            let previous = self.nav.stage.as_deref().ok_or("no previous stage")?;
            let stage = next.nav.stage.as_deref().ok_or("no target stage")?;
            game.migrate_input(previous, stage, state.tick, state.seed, &change.id, method)?
        } else {
            Value::Null
        };
        state.invariant()?;
        Ok((state, InputReceipt { review, result }))
    }
    fn input_edition(&self, target: &Edition) -> Result<Edition> {
        let mut edition = target.clone();
        if let Some(nav) = super::super::level_runtime::matching_navigation(
            &edition.template,
            &self.state,
            &edition.nav,
        )? {
            edition.nav = nav
        }
        Ok(edition)
    }

    pub(super) fn replay_input(
        &self,
        target: &Edition,
        receipt: &InputReceipt,
    ) -> Result<(State, Rules)> {
        let next = self.input_edition(target)?;
        let (state, actual) = self.try_input(&next, &receipt.review.change)?;
        if &actual != receipt {
            return Err("plugin migration receipt mismatch".into());
        }
        Ok((state, Rules::new(&next.code)?))
    }

    /// Validate the candidate in isolation, including the first real command
    /// batch and the next complete fixed step. Drop its outputs afterwards.
    pub fn prepare_input(
        &self,
        next: &Run,
        from: &str,
        to: &str,
        change: &InputChange,
    ) -> Result<PendingInput> {
        if !self.interventions().is_empty() {
            return Err("restore a clean snapshot before changing an input".into());
        }
        if self.applied >= 32 {
            return Err("at most 32 epochs per run".into());
        }
        if self.state.tick >= self.state.limit || self.state.result.is_some() {
            return Err("match_finished".into());
        }
        let target = self.input_edition(&next.edition())?;
        let (state, receipt) = self.try_input(&target, change)?;
        let mut trial = self.fork_empty()?;
        trial.transitions.clear();
        trial.use_edition(&target, Rules::new(&target.code)?);
        trial.state = state.clone();
        let tick = self.state.tick;
        if let Some(batch) = self.inputs.get(&(tick + 1)) {
            trial.inputs.insert(tick + 1, batch.clone());
        }
        trial
            .step()
            .map_err(|e| format!("plugin input preflight failed: {e}"))?;
        trial.state.invariant()?;
        let epoch = Epoch {
            tick,
            from: from.into(),
            to: to.into(),
            source: self.simulation.clone(),
            target: target.simulation.clone(),
            before: self.state.digest(),
            after: state.digest(),
            input: Some(receipt),
            kind: None,
            pose_mode: None,
        };
        Ok(PendingInput {
            tr: Transition {
                epoch,
                previous: self.edition(),
                next: target,
            },
            state,
            rules: Rules::new(&self.code)?,
            guard: self.input_guard(),
        })
    }
    /// For hosts that already have a validated executable and receive only
    /// a replacement product. No code, grant or project path is accepted.
    pub fn prepare_product(
        &self,
        from: &str,
        to: &str,
        change: &InputChange,
        input: Input,
    ) -> Result<PendingInput> {
        let mut project = self.template.as_ref().clone();
        project
            .game
            .play
            .get_or_insert_with(Play::default)
            .plugin_inputs
            .insert(change.id.clone(), input);
        let next = Run::new(&project, &self.code, self.initial.seed, self.initial.player)?;
        self.prepare_input(&next, from, to, change)
    }

    /// The final commit has no guest calls, storage IO or level loads.
    pub fn commit_input(&mut self, pending: PendingInput) -> Result<Epoch> {
        if !Arc::ptr_eq(&self.template, &pending.tr.previous.template)
            || pending.guard != self.input_guard()
            || !self.interventions().is_empty()
        {
            return Err("stale plugin input preflight".into());
        }
        let PendingInput {
            tr, state, rules, ..
        } = pending;
        let epoch = tr.epoch.clone();
        self.transitions.truncate(self.applied);
        self.accept(&tr, state, rules);
        self.transitions.push(tr);
        self.cache.retain(|s| s.state.tick < epoch.tick);
        self.horizon = self.state.tick;
        self.prefetch_level();
        Ok(epoch)
    }
}
