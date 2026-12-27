//! Integrate asynchronous prefetch with the recorder. Read only the destination
//! ID until the exact activation tick. A cache miss performs the same work.
use super::*;
use crate::levels::{self, Active, loader::Loader};

pub(super) fn matching_navigation(
    p: &Project,
    state: &State,
    base: &Navigation,
) -> Result<Option<Navigation>> {
    let Some(active) = state.play.as_ref().and_then(|g| g.level.as_ref()) else {
        return Ok(None);
    };
    let plugins = base
        .stage
        .as_ref()
        .map(|s| s.native_plugins.clone())
        .unwrap_or_else(|| std::sync::Arc::new(crate::plugin::global_sim_registry()));
    if let Some(live) = &active.stream {
        let region = base
            .stage
            .as_ref()
            .and_then(|s| s.level.as_ref())
            .and_then(|c| c.stream.as_ref())
            .ok_or("streamed state without a streamed stage")?;
        if region.key == live.key() {
            return Ok(None);
        }
        let shift = region.world.cell(&active.id).map(|opened| {
            levels::stream::offset(opened, live.origin, region.world.size()).map(|v| v as f32)
        });
        let mut nav = levels::stream::Region::navigation(&region.world, live)?;
        if let Some(shift) = shift {
            region.world.place_shared_discs(&mut nav, shift);
        }
        if let Some(stage) = nav.stage.as_mut() {
            let stage = std::sync::Arc::make_mut(stage);
            stage.native_plugins = plugins;
            stage.follow_frame(shift.unwrap_or_default());
        }
        return Ok(Some(nav));
    }
    if base
        .stage
        .as_ref()
        .and_then(|s| s.level.as_ref())
        .is_some_and(|c| c.id == active.id)
    {
        return Ok(None);
    }
    Ok(Some(levels::scoped_with_plugins(p, &active.id, plugins)?.1))
}

impl Run {
    /// The source directory of a streamed world, shared by its regions.
    pub fn stream_world(&self) -> Option<std::sync::Arc<levels::stream::World>> {
        Some(self.nav.stage.as_ref()?.level.as_ref()?.stream.as_ref()?.world.clone())
    }
    pub fn stream_region(&self) -> Option<std::sync::Arc<levels::stream::Region>> {
        self.nav.stage.as_ref()?.level.as_ref()?.stream.clone()
    }
    /// How far a streamed level's frame has moved since it opened, in metres. A place given in the
    /// opening frame, like that of a scene camera, is this far away in the current one.
    pub fn frame_shift(&self) -> [f32; 3] {
        let moved = || levels::stream::moved(&*self.stream_world()?, self.active_level()?);
        moved().unwrap_or_default().map(|v| v as f32)
    }
    /// The game's own cuts in a tick in which a streamed world has moved its origin, or `None` in any
    /// other tick. The move marks every camera as cut. Who draws moves what it keeps of the last
    /// picture along, so there only a camera that the game cut or that leaped is.
    pub fn origin_moved(&self) -> Option<crate::Cuts> {
        crate::Cuts::moved(&self.events, self.state.tick)
    }
    /// True in a tick whose camera cut comes from a move of the frame alone. In the world the
    /// camera went on as before, so a listener there glides.
    pub fn carried(&self) -> bool {
        // Farther than this in one tick is faster than any sound may move.
        const LEAP: f32 = 1000. / crate::HZ as f32;
        let (Some(play), tick) = (&self.state.play, self.state.tick) else { return false };
        let entered = play.level.as_ref().is_some_and(|l| l.entered == tick);
        let [now, last] = [&play.camera, &play.previous_camera].map(|c| glam::Vec3::from(c.eye));
        play.camera.cut
            && !entered
            && now.distance(last) < LEAP
            && self.origin_moved().is_some_and(|own| !own.camera)
    }
    /// True in a tick in which a listener at the camera jumps and doesn't glide. In the first tick
    /// the game's camera takes over from the scene's, with or without a cut.
    pub fn jumps(&self) -> bool {
        self.state.play.as_ref().is_some_and(|p| self.state.tick == 1 || p.camera.cut && !self.carried())
    }
    pub fn active_level(&self) -> Option<&Active> {
        self.state.play.as_ref()?.level.as_ref()
    }

    /// The project with every level. `Game::project` holds the active one alone.
    pub fn whole_project(&self) -> &Project {
        &self.template
    }

    pub fn level_view(&self) -> Option<Value> {
        self.state
            .play
            .as_ref()?
            .level_view(self.nav.stage.as_deref()?)
    }

    pub fn level_project(&self, id: &str) -> Result<Project> {
        levels::project(&self.template, id)
    }

    pub fn level_presentation(&self, id: &str) -> Result<Project> {
        if let Some(world) = self.stream_world() {
            return levels::stream::region::shell(&world, id);
        }
        let p = &self.template;
        let c = levels::config(p).ok_or("project has no levels")?;
        let layout = levels::Layout::new(p, c)?;
        let stage = if self.active_level().is_some_and(|a| a.id == id) {
            self.nav.stage.as_deref()
        } else {
            self.loading
                .as_ref()
                .filter(|task| task.id() == id)
                .and_then(Loader::ready_stage)
        };
        let mut active = layout.project_with_ground(p, c, id, stage)?;
        layout.append_scenery(p, c, &mut active)?;
        Ok(active)
    }

    pub fn level_members(&self) -> Option<usize> {
        Some(self.nav.stage.as_ref()?.level.as_ref()?.members)
    }

    pub fn cancel_action(&self) -> Option<&str> {
        self.nav
            .stage
            .as_ref()?
            .level
            .as_ref()?
            .cancel_input
            .as_deref()
    }

    pub fn level_cancellation(&self) -> bool {
        let Some(axis) = self.cancel_action() else {
            return false;
        };
        let next = self.state.tick + 1;
        if let Some(command) = self.inputs.get(&next).and_then(|v| {
            v.iter()
                .rfind(|c| c.seat == self.state.player && c.action == Action::Input)
        }) {
            return command.input[axis]
                .as_f64()
                .is_some_and(|v| (v * 1000.).round() > 0.);
        }
        self.state
            .play
            .as_ref()
            .and_then(|g| g.controls.get(axis))
            .is_some_and(|&v| v > 0)
    }

    /// Browser hosts may prepare in a gap between render submissions.
    pub fn prepare_level(&mut self) {
        #[cfg(target_arch = "wasm32")]
        if let Some(region) = self.stream_region() {
            region.world.warm_now(2);
        }
        if let Some(task) = &mut self.loading {
            task.prepare(&self.template)
        }
    }

    /// Go on in another place. The one where the run began is let go, except in a streamed world.
    /// There the two share most of what they hold, and freeing the rest would hold up a tick.
    fn go(&mut self, nav: Navigation) {
        self.nav = nav;
        self.opening = self.opening.take().filter(|o| o.streamed() && std::sync::Arc::ptr_eq(&o.project, &self.template));
    }
    pub(super) fn sync_level(&mut self) -> Result<()> {
        if let Some(nav) = matching_navigation(&self.template, &self.state, &self.nav)? {
            self.go(nav);
        }
        self.prefetch_level();
        Ok(())
    }
    pub(super) fn prefetch_level(&mut self) {
        if let (Some(region), Some(game)) = (self.stream_region(), self.state.play.as_ref()) {
            if game.level.as_ref().is_some_and(|l| l.stream.is_some() && l.pending.is_none()) {
                levels::stream::prefetch(&region, game);
                self.loading = None;
                return;
            }
        }
        let Some(target) = self
            .active_level()
            .and_then(|a| {
                a.pending
                    .as_ref()
                    .map(|p| p.request.to.as_str())
                    .or_else(|| a.cells.as_ref().and_then(|s| s.prefetch()))
            })
            .filter(|_| self.state.result.is_none())
        else {
            self.loading = None;
            return;
        };
        if self.loading.as_ref().is_some_and(|l| l.id() == target) {
            return;
        }
        self.loading = Some(Loader::begin_with_plugins(
            &self.template,
            target,
            self.stream_world(),
            self.native_plugins.clone(),
            self.state.seed,
        ));
    }
    pub(super) fn step_level(&mut self, next: u32) -> Result<Step> {
        let commands = self.inputs.get(&next).map(Vec::as_slice).unwrap_or(&[]);
        let Some(pending) = self
            .active_level()
            .and_then(|level| level.pending.as_ref())
            .filter(|p| p.at == next)
            .cloned()
        else {
            if self.active_level().is_some_and(|a| a.stream.is_some()) {
                // The next region is derived before publication, so a failed
                // build leaves the previous tick and stage in place.
                let mut staged = self.state.clone();
                let step = staged.step_staged(commands, &self.nav, &mut self.rules, &mut self.temp)?;
                if let Some(nav) = matching_navigation(&self.template, &staged, &self.nav)? {
                    staged.refresh_plugins(&nav)?;
                    self.go(nav);
                }
                crate::parallel::discard(std::mem::replace(&mut self.state, staged));
                return Ok(step);
            }
            return self
                .state
                .step_live(commands, &self.nav, &mut self.rules, &mut self.temp);
        };
        let request = &pending.request;
        let to = &request.to;
        let mut staged = self.state.clone();
        let previous = self.state.play.as_ref().ok_or("missing prior game")?;
        let previous_level = previous.level.as_ref().ok_or("missing prior level")?;
        let mut entry = Step::default();
        let mut navigation = None;
        let cancel = self.level_cancellation();
        let loader = self.loading.take().filter(|l| l.id() == to);
        let prepared = if cancel {
            None
        } else {
            Some(
                loader
                    .map_or_else(
                        || {
                            levels::load_with_plugins(
                                &self.template,
                                to,
                                self.stream_world().as_ref(),
                                self.native_plugins.clone(),
                                self.state.seed,
                            )
                        },
                        |task| task.finish(&self.template),
                    )
                    .and_then(|(mut game, nav)| {
                        let stage = nav.stage.as_deref().ok_or("missing destination stage")?;
                        let previous_stage =
                            self.nav.stage.as_deref().ok_or("missing source stage")?;
                        game.inherit_level(previous, previous_stage, stage, next, request)?;
                        Ok((game, nav))
                    }),
            )
        };
        match prepared {
            Some(Ok((mut game, nav))) => {
                let active = game.level.as_mut().ok_or("missing destination level")?;
                let mut outgoing = previous_level.clone();
                outgoing.receipt(&mut entry, next, to, "unloaded", None);
                outgoing.receipt(&mut entry, next, to, "loaded", None);
                active.last = outgoing.last;
                navigation = Some(nav);
                staged.play = Some(game)
            }
            failure => {
                let level = staged
                    .play
                    .as_mut()
                    .and_then(|g| g.level.as_mut())
                    .ok_or("missing prior level")?;
                level.pending = None;
                if let Some(Err(e)) = failure {
                    level.receipt(&mut entry, next, to, "failed", Some(e))
                } else {
                    level.receipt(&mut entry, next, to, "cancelled", None)
                }
            }
        }
        let mut step = staged.step_staged(
            commands,
            navigation.as_ref().unwrap_or(&self.nav),
            &mut self.rules,
            &mut self.temp,
        )?;
        staged.invariant()?;
        entry.events.append(&mut step.events);
        entry.receipts = step.receipts;
        entry.progress = step.progress;
        if let Some(nav) = navigation {
            self.go(nav)
        }
        crate::parallel::discard(std::mem::replace(&mut self.state, staged));
        Ok(entry)
    }
}

impl Run {
    /// A private recorder cursor for staging an asynchronous reset, seek or
    /// restore. It keeps the complete future tape until the host publishes it.
    pub fn navigation_copy(&self) -> Result<Self> {
        let mut next = self.fork_empty()?;
        next.state = self.state.clone();
        next.receipts = self.receipts.clone();
        next.events = self.events.clone();
        next.inputs = self.inputs.clone();
        next.keys = self.keys.clone();
        next.horizon = self.horizon;
        next.cache = self.cache.clone();
        next.applied = self.applied;
        next.exchange = self.exchange.clone();
        next.taken = self.taken.clone();
        next.paused_error = self.paused_error.clone();
        Ok(next)
    }
}
