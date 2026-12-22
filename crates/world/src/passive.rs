//! A host may participate in a controller's tick without taking its seats,
//! inputs or outcome. Never expose a partially advanced controller on failure.
use super::*;
use crate::plugins::simulation::{Phase, providers::Budget};

impl State {
    pub fn host(&self) -> Option<&Arcade> {
        self.play.as_ref().or(self.passive.as_ref())
    }

    pub(super) fn passive_tick(
        &mut self,
        commands: &[Command],
        nav: &Navigation,
        rules: &mut impl OrderPolicy,
        temp: &mut Scratch,
    ) -> Result<Step> {
        let stage = nav.stage.as_deref().ok_or("no extension stage")?;
        let mut pending = self.clone();
        let mut game = pending.passive.take().ok_or("missing extension state")?;
        let tick = self.tick + 1;
        let locks = game.locks.clone().unwrap_or_default();
        if !locks.has("weather") {
            game.advance_weather()
        }
        if !locks.has("physics") {
            game.systems(stage, tick, self.seed, Phase::PrePhysics)?;
            game.run_native_phase(stage, tick, self.seed, crate::plugin::NativePhase::PrePhysics)?;
        }
        game.previous.clone_from(&game.poses);
        game.joint_layers.advance(&locks);
        if !locks.has("animation") {
            for (id, pose) in &mut game.poses {
                if !locks.actors.contains(id) {
                    pose.advance_animation()
                }
            }
        }
        let step = pending.controller_tick(commands, nav, rules, temp)?;
        if !game.physics.is_empty() && !locks.has("physics") {
            game.step_bodies(stage, tick, self.seed, &locks, &Budget::default())?;
            for (id, body) in game.physics.poses() {
                let pose = game
                    .poses
                    .get_mut(id)
                    .ok_or("missing extension body transform")?;
                pose.translation = body.translation;
                pose.rotation = body.rotation;
            }
        }
        crate::sdk::extensions::shared("subjects",||game.capture_subjects(stage, &pending))?;
        if !locks.has("animation") {
            stage
                .timelines
                .locomote(&mut game, &stage.terrain, tick, &locks)?;
            game.systems(stage, tick, self.seed, Phase::Animation)?;
            game.run_native_phase(stage, tick, self.seed, crate::plugin::NativePhase::Animation)?;
        }
        if !locks.has("physics") {
            game.systems(stage, tick, self.seed, Phase::PostPhysics)?;
            game.run_native_phase(stage, tick, self.seed, crate::plugin::NativePhase::PostPhysics)?;
        }
        game.record_emitter_trails(stage, tick);
        game.advance_bends();
        pending.passive = Some(game);
        *self = pending;
        Ok(step)
    }
}
impl Arcade {
    /// Logical roots work even in a headless controller without rig assets.
    /// Use the solved drive when it exists.
    pub(super) fn capture_subjects(&mut self, stage: &Stage, state: &State) -> Result<()> {
        self.capture_ensemble(stage, state)?;
        for subject in &stage.subjects {
            let pose = self.poses.entry(subject.entity.clone()).or_default();
            let (point, heading, visible, size) =
                if let Some(v) = self.ensemble.at(subject.slot, 1.) {
                    (v.base, v.motion.heading, v.visible, v.size)
                } else {
                    let (p, dir, visible) = if let Some(w) = &state.walker {
                        (w.p, w.dir, true)
                    } else {
                        let u = state
                            .units
                            .get(subject.slot)
                            .ok_or("missing controller subject")?;
                        (u.p, u.dir, u.alive())
                    };
                    let [x, z] = p.xy();
                    (
                        stage.terrain.position(x, z).to_array(),
                        crate::visual::ensemble::solver::facing(dir),
                        visible,
                        1.,
                    )
                };
            pose.translation = point;
            pose.rotation = glam::Quat::from_rotation_y(heading).to_array();
            pose.scale = [size; 3];
            pose.visible = visible;
            pose.seconds = state.tick as f32 / crate::HZ as f32;
        }
        Ok(())
    }
}
