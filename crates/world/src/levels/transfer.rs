//! Transfer only named fields and live shared actors. The candidate is private
//! through validation and the first committed tick in the destination.
use super::*;

impl Arcade {
    pub(crate) fn inherit_level(
        &mut self,
        old: &Arcade,
        previous_stage: &Stage,
        stage: &Stage,
        tick: u32,
        request: &Request,
    ) -> Result<()> {
        let carry = &request.carry;
        let previous = old.level.as_ref().ok_or("missing prior level")?;
        let level = self.level.as_mut().ok_or("missing level metadata")?;
        let rebase = match (
            previous_stage.level.as_ref().and_then(|c| c.cells.as_ref()),
            stage.level.as_ref().and_then(|c| c.cells.as_ref()),
            previous.cells.as_ref(),
        ) {
            (Some(before), Some(next), Some(state)) => {
                let mut storage = state.transfer(before, next, tick)?;
                storage.continuous_camera = carry.camera
                    && carry.rebase
                    && cells::distance(before.origin, next.origin) == 1;
                level.cells = Some(storage);
                carry.rebase.then_some(&next.grid)
            }
            (None, None, None) if !carry.rebase => None,
            _ => return Err("incompatible grid during level transfer".into()),
        };
        level.entered = tick;
        level.serial = previous
            .serial
            .checked_add(1)
            .ok_or("level counter exhausted")?;
        self.controls.clone_from(&old.controls);
        if carry.camera {
            self.camera.clone_from(&old.camera);
            if let Some(grid) = rebase {
                self.camera.eye = grid.rebase(&previous.id, &level.id, self.camera.eye)?;
                self.camera.target = grid.rebase(&previous.id, &level.id, self.camera.target)?;
                self.camera.validate()?;
            }
        }
        self.camera.cut = !level.cells.as_ref().is_some_and(|s| s.continuous_camera);
        self.previous_camera.clone_from(&self.camera);
        if carry.weather {
            self.weather = Some(old.weather(previous_stage).clone());
            self.weather_blend.clone_from(&old.weather_blend);
        }
        if let Some(mut flags) = old.locks.clone() {
            flags.actors.retain(|id| carry.entities.contains(id));
            self.locks = Some(flags)
        }
        for key in &carry.state {
            self.state[key] = old
                .state
                .get(key)
                .ok_or_else(|| format!("missing carry.state field {key}"))?
                .clone();
        }
        if self.state.to_string().len() > 65536 {
            return Err("transferred state exceeds 64 KiB".into());
        }
        for id in &carry.entities {
            if old
                .sdk
                .as_ref()
                .is_some_and(|s| !s.members.contains_key(id))
            {
                return Err(format!("cannot carry inactive actor {id}"));
            }
            let mut pose = old
                .poses
                .get(id)
                .ok_or_else(|| format!("missing carry actor {id}"))?
                .clone();
            let place = request.place.get(id);
            if let Some(v) = place.and_then(|p| p.translation) {
                pose.translation = v
            } else if let Some(grid) = rebase {
                pose.translation = grid.rebase(&previous.id, &level.id, pose.translation)?;
            }
            if let Some(v) = place.and_then(|p| p.rotation) {
                pose.rotation = glam::Quat::from_array(v).normalize().to_array()
            }
            if let Some(body) = old.physics.pose(id) {
                self.physics.inherit_motion(
                    id,
                    body,
                    pose.translation,
                    pose.rotation,
                    place.is_some_and(|p| p.stop),
                )?;
            }
            *self
                .poses
                .get_mut(id)
                .ok_or_else(|| format!("missing destination slot {id}"))? = pose;
        }
        if let Some(grid)=rebase {
            self.physics.transfer_solids(&old.physics,grid,&previous.id,&level.id,request)?;
        }
        self.extensions.inherit_extensions(&old.extensions, stage, carry)?;
        self.previous.clone_from(&self.poses);
        if let (Some(next), Some(before)) = (&mut self.sdk, &old.sdk) {
            next.inherit(before, carry)?;
            if let Some(schema) = stage
                .plan
                .as_ref()
                .and_then(|p| p.config.state_schema.as_ref())
            {
                self.state = schema.value("carry.state", &self.state)?;
            }
        } else {
            level.generations.clone_from(&previous.generations);
            for id in self.poses.keys().filter(|k| !carry.entities.contains(*k)) {
                let n = level.generations.entry(id.clone()).or_default();
                *n = n.checked_add(1).ok_or("actor generation exhausted")?;
            }
        }
        if let Some(plan) = &stage.npc {
            let mut next = crate::npc::Storage::start(plan, self, &stage.terrain)?;
            next.tick = tick.saturating_sub(1);
            for id in &carry.entities {
                if let (Some(agent), Some(before)) = (
                    next.agents.get_mut(id),
                    old.npc.as_ref().and_then(|s| s.agents.get(id)),
                ) {
                    // Perception and queued sounds belong to the old space. Typed
                    // memories are pruned against fresh handles before dispatch.
                    agent.view.facts.clone_from(&before.view.facts);
                }
            }
            self.npc = Some(next)
        }
        self.center_cells(stage)?;
        self.physics.validate()
    }
}

impl crate::sdk::Storage {
    fn inherit(&mut self, old: &Self, carry: &Carry) -> Result<()> {
        let owns = |owner: &str| {
            owner
                .split_once('/')
                .is_some_and(|(id, _)| carry.entities.contains(id))
        };
        self.serial = old.serial;
        if carry.world_streams {
            self.streams.clone_from(&old.streams)
        }
        for (id, &n) in &old.generations {
            self.generations.insert(id.clone(), n);
        }
        for (id, member) in &mut self.members {
            if !carry.entities.contains(id) {
                let generation = old
                    .generations
                    .get(id)
                    .copied()
                    .unwrap_or(0)
                    .checked_add(1)
                    .ok_or("SDK generation exhausted")?;
                member.handle.generation = generation;
                self.generations.insert(id.clone(), generation);
            }
        }
        for id in &carry.entities {
            let member = old
                .members
                .get(id)
                .ok_or_else(|| format!("missing SDK actor {id}"))?;
            self.members.insert(id.clone(), member.clone());
        }
        for (key, timer) in &old.timers {
            if owns(&timer.owner) || (carry.world_timers && timer.owner == "world") {
                self.timers.insert(key.clone(), timer.clone());
            }
        }
        self.queue.extend(
            old.queue
                .iter()
                .filter(|msg| owns(&msg.target) && owns(&msg.source))
                .cloned(),
        );
        if serde_json::to_vec(self).map_err(|e| e.to_string())?.len() > 1_048_576 {
            return Err("persistent SDK state exceeds 1 MiB".into());
        }
        Ok(())
    }
}
