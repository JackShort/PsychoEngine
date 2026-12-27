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
        // Frame origins of both sides. A streamed region names its floating
        // origin. A plain grid names the scene's own cell.
        let frames = match (old.level.as_ref().and_then(|l| l.stream.as_ref()), level.stream.as_ref()) {
            (Some(a), Some(b)) => Some((a.origin, b.origin)),
            _ => None,
        };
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
        let target = level.id.clone();
        let shift = |grid: &cells::Grid, p: [f32; 3]| match frames {
            Some((from, to)) => cells::Address::new(from, p, grid.size)?.relative(to, grid.size),
            None => grid.rebase(&previous.id, &target, p),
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
                self.camera.eye = shift(grid, self.camera.eye)?;
                self.camera.target = shift(grid, self.camera.target)?;
                if let Some(p) = &mut self.camera.probe_target { *p = shift(grid, *p)?; }
                self.camera.validate()?;
            }
        }
        self.camera.cut = !level.cells.as_ref().is_some_and(|s| s.continuous_camera);
        self.previous_camera.clone_from(&self.camera);
        if let Some(c) = &old.cutscene {
            let next = c.carried((!carry.camera).then_some(&self.camera), |p| {
                if let Some(grid) = rebase {
                    *p = shift(grid, *p)?;
                }
                Ok(())
            })?;
            self.cutscene = Some(Box::new(next));
        }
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
                pose.translation = shift(grid, pose.translation)?;
            }
            if let (Some(grid), Some(staged)) = (rebase, &mut pose.staged) {
                for at in staged.places() {
                    *at = shift(grid, *at)?;
                }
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
        Arcade::check_carry_plugins(&old.native_states, carry)?;
        Arcade::check_carry_plugins(&self.native_states, carry)?;
        for plugin in stage.native_plugins.iter() {
            let id = plugin.id();
            if let (Some(prev), Some(next)) = (
                old.native_states.get_raw(id),
                self.native_states.get_raw_mut(id),
            ) {
                plugin
                    .carry(prev, next, carry)
                    .map_err(|e| format!("plugin {id}.carry: {e}"))?;
            }
        }
        self.previous.follow(&self.poses);
        if let (Some(next), Some(before)) = (&mut self.sdk, &old.sdk) {
            next.inherit(before, carry, frames.is_some().then_some(tick))?;
            if let Some(schema) = stage
                .plan
                .as_ref()
                .and_then(|p| p.config.state_schema.as_ref())
            {
                self.state = schema.value("carry.state", &self.state)?.into();
            }
        } else {
            level.generations.clone_from(&previous.generations);
            for id in self.poses.keys().filter(|k| !carry.entities.contains(*k)) {
                let n = level.generations.entry(id.clone()).or_default();
                *n = n.checked_add(1).ok_or("actor generation exhausted")?;
                // A streamed actor forgets its generation when its cell is
                // released. The activation tick keeps handles distinct.
                if frames.is_some() {
                    *n = (*n).max(tick.checked_add(1).ok_or("actor generation exhausted")?);
                }
            }
            if frames.is_some() {
                level.generations.retain(|id, _| self.poses.contains_key(id));
            }
        }
        if let Some(plan) = &stage.npc {
            let mut next = crate::npc::Storage::start(plan, self, &stage.terrain)?;
            next.carry_from(old.npc.as_ref(), &carry.entities, tick);
            self.npc = Some(next)
        }
        self.center_cells(stage)?;
        self.physics.validate()
    }
}

impl crate::sdk::Storage {
    fn inherit(&mut self, old: &Self, carry: &Carry, stream_tick: Option<u32>) -> Result<()> {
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
            if stream_tick.is_none() || self.members.contains_key(id) || self.generations.contains_key(id) {
                self.generations.insert(id.clone(), n);
            }
        }
        for (id, member) in &mut self.members {
            if !carry.entities.contains(id) {
                let mut base = old.generations.get(id).copied().unwrap_or(0);
                if let Some(t) = stream_tick {
                    base = base.max(t);
                }
                let generation = base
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
        Ok(())
    }
}
