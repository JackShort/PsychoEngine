//! Browser picture scheduling. The player reports elapsed time and how far
//! published ticks reached. Fractional tick debt and uncommitted mouse motion
//! belong to this clock and never enter a saved simulation.
use std::collections::VecDeque;
use wasm_bindgen::prelude::wasm_bindgen;

fn bit(flag: bool) -> f64 {
    u8::from(flag).into()
}

#[derive(Default)]
struct Plan {
    rate: f64,
    steps: u32,
    predict: bool,
    pipeline: bool,
    deferred: bool,
    controls: bool,
    pulse: bool,
}

#[wasm_bindgen]
#[derive(Default)]
pub struct WebFrameClock {
    feedback: crate::FrameFeedback,
    carry: f64,
    plan: Plan,
    before: u32,
    tick: u32,
    depth: u32,
    levels: bool,
    timeline: bool,
    play: bool,
    menu: bool,
    asynchronous: bool,
    ended: bool,
    committed: [f64; 2],
    pending: [f64; 2],
    look: VecDeque<(u32, [f64; 2])>,
    // Primary camera, split-screen seats and render targets have independent
    // histories. A cut is new only on the first submission for its tick.
    cuts: [Option<u32>; 3],
    alpha: f64,
    fov_scale: f64,
    reduced_motion: bool,
}

impl WebFrameClock {
    fn fresh(&mut self, group: usize, cut: bool) -> bool {
        cut && self.cuts[group].replace(self.tick) != Some(self.tick)
    }

    fn update_look(&mut self, input_tick: u32, delta: [f64; 2]) {
        self.pending = [0.; 2];
        if self.menu || self.plan.rate == 0. || self.ended || self.timeline {
            self.committed = [0.; 2];
            self.look.clear();
            return;
        }
        let advanced = self.tick.saturating_sub(self.before);
        if advanced > 0 {
            self.committed = [0.; 2];
        }
        if input_tick != 0 && delta != [0.; 2] {
            self.look.push_back((input_tick, delta));
        }
        while let Some((tick, movement)) = self.look.pop_front_if(|(tick, _)| *tick <= self.tick) {
            if tick == self.tick {
                self.committed = movement;
            }
        }
        if !self.plan.pipeline && advanced == 1 {
            self.committed = delta;
        }
        if advanced == 0 {
            self.pending = delta;
        }
        for (_, [dx, dy]) in &self.look {
            self.pending[0] += dx;
            self.pending[1] += dy;
        }
    }
}

#[wasm_bindgen]
impl WebFrameClock {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self {
            alpha: 1.,
            fov_scale: 1.,
            ..Self::default()
        }
    }

    pub fn reset(&mut self, cuts_only: bool) {
        if cuts_only {
            self.cuts = [None; 3];
        } else {
            // Reset picture timing without silently replaying the event log.
            let feedback = std::mem::take(&mut self.feedback);
            *self = Self { feedback, ..Self::new() };
        }
    }

    /// Read the current picture before handing the game to another worker.
    pub fn feedback(&mut self, game: &mut crate::Game, refresh: bool, all: bool) -> Option<String> {
        self.feedback.picture(game, self.play, self.plan.rate == 0., self.timeline, refresh, all)
    }

    /// Stop ticks and streaming boundaries are synchronous. Only the regular
    /// real-time player can publish a speculative prefix while rendering.
    #[allow(clippy::too_many_arguments)]
    pub fn begin(
        &mut self,
        tick: u32,
        elapsed: f64,
        speed: f64,
        stopping: bool,
        stop_tick: u32,
        hold: bool,
        levels: bool,
        timeline: bool,
        menu: bool,
        stereo: bool,
        ended: bool,
        worker: bool,
        publish: bool,
        asynchronous: bool,
        play: bool,
        input: bool,
        pulse: bool,
        live: bool,
    ) -> Vec<f64> {
        self.before = tick;
        self.levels = levels;
        self.timeline = timeline;
        self.menu = menu;
        self.play = play;
        self.asynchronous = asynchronous;
        let cancel = timeline || menu || stereo;
        let rate = if hold && !cancel {
            0.
        } else {
            speed.clamp(0., 16.)
        };
        let elapsed = elapsed.clamp(0., 0.24);
        let predict = worker && !levels && rate > 0. && !cancel && !stopping;
        let controls = play && input;
        let pipeline = predict && publish && controls && rate == 1. && asynchronous;
        let deferred = predict && !pulse && live;
        let mut steps = 0;
        if !timeline && rate > 0. && !ended {
            self.carry += elapsed * 60. * rate;
            let limit = (rate * 15.).ceil().max(30.);
            steps = self.carry.floor().clamp(0., limit) as u32;
            if stopping {
                steps = steps.min(stop_tick.saturating_sub(tick));
            }
        }
        self.plan = Plan {
            rate,
            steps,
            predict,
            pipeline,
            deferred,
            controls,
            pulse: controls && pulse,
        };
        vec![
            rate,
            f64::from(steps),
            elapsed * rate,
            bit(predict),
            bit(pipeline),
            bit(deferred),
            bit(controls),
            bit(self.plan.pulse),
            bit(cancel),
        ]
    }

    /// Charge only the prefix actually published by a deferred worker.
    pub fn commit(&mut self, tick: u32, ended: bool, advanced: u32, reset: bool) -> u32 {
        self.tick = tick;
        self.ended = ended;
        self.depth = 0;
        let paid = tick.saturating_sub(self.before);
        if self.plan.steps > 0 {
            if self.levels {
                self.carry = if reset {
                    0.
                } else {
                    self.carry - f64::from(advanced)
                };
            } else if self.plan.pipeline {
                self.carry -= f64::from(paid);
                if paid > 0 && !ended {
                    self.depth = (self.carry + 1.34).floor().clamp(1., 4.) as u32;
                }
            } else {
                self.carry -= f64::from(if self.plan.deferred && !ended {
                    paid
                } else {
                    self.plan.steps
                });
            }
        }
        if self.plan.predict && !self.plan.pipeline && !ended && self.asynchronous {
            self.depth = 4;
        }
        self.depth
    }

    /// Retire only an input consumed by this callback. A no-op controls
    /// submission may return the current tick without recording a new row.
    /// Predicted work can reserve a later tick beyond this picture.
    pub fn input_tick(&self, accepted: u32, recorded: u32) -> u32 {
        if accepted <= self.before || !self.plan.controls || self.timeline || self.menu {
            return 0;
        }
        recorded.max(self.before + 1)
    }

    /// Restore held inputs on the first free tick after a pulse.
    pub fn release(&self, first: u32) -> Vec<u32> {
        let count = first.saturating_sub(self.tick);
        let release = if self.plan.pulse && count < self.depth {
            count
        } else {
            0
        };
        vec![release, count.max(self.depth)]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn present(
        &mut self,
        input_tick: u32,
        dx: f64,
        dy: f64,
        held: bool,
        time: f64,
        sample_alpha: f64,
        sample_seconds: f64,
        fov_scale: f64,
        reduced_motion: bool,
    ) -> Vec<f64> {
        self.update_look(input_tick, [dx, dy]);
        self.fov_scale = fov_scale.clamp(0.6, 1.5);
        self.reduced_motion = reduced_motion;
        self.alpha = if sample_alpha.is_finite() {
            sample_alpha
        } else if self.plan.rate > 0. && !held && !self.ended {
            self.carry.clamp(0., 1.)
        } else {
            1.
        };
        let seconds = if sample_seconds.is_finite() {
            sample_seconds
        } else if self.menu {
            time
        } else {
            (f64::from(self.tick) - 1. + self.alpha).max(0.) / 60.
        };
        vec![self.alpha, seconds]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn camera(
        &mut self,
        lens_cut: bool,
        missed: bool,
        forced: bool,
        sample: bool,
        manual: bool,
        stereo: bool,
        views: bool,
        fov: f64,
        preview: bool,
        yaw: f64,
        pitch: f64,
        max_pitch: f64,
        viewmodel: bool,
    ) -> Vec<f64> {
        let fresh = self.fresh(0, lens_cut);
        let cut = forced || fresh || (!sample && !manual && missed);
        let adjust = !sample && self.play && !self.menu;
        let fov = if adjust { fov * self.fov_scale } else { fov };
        // Show only the part that interpolation has yet to incorporate. On a
        // cut, the previous camera contributes nothing to the new view.
        if cut {
            self.committed = [0.; 2];
        }
        let lag = if cut { 0. } else { (1. - self.alpha).max(0.) };
        let dx = self.pending[0] + lag * self.committed[0];
        let dy = self.pending[1] + lag * self.committed[1];
        let enabled = preview
            && !stereo
            && !views
            && !sample
            && !manual
            && !self.menu
            && self.plan.rate > 0.
            && !self.ended
            && (dx != 0. || dy != 0.);
        let turn = |delta: f64, sensitivity: f64| {
            let scale = if sensitivity.is_finite() {
                sensitivity
            } else {
                1.
            };
            (delta * scale).clamp(-std::f64::consts::TAU, std::f64::consts::TAU)
        };
        vec![
            bit(cut),
            fov,
            bit(adjust && self.reduced_motion),
            bit(enabled),
            turn(dx, yaw),
            turn(dy, pitch),
            if max_pitch.is_finite() {
                max_pitch
            } else {
                89.
            },
            bit(viewmodel),
        ]
    }

    /// Each row holds cut, missed cut, field of view and roll reset.
    pub fn views(&mut self, targets: bool, rows: &mut [f64]) -> bool {
        if !rows.len().is_multiple_of(4) {
            return false;
        }
        let cut = rows.chunks_exact(4).any(|row| row[0] != 0.);
        let fresh = self.fresh(if targets { 2 } else { 1 }, cut);
        for row in rows.chunks_exact_mut(4) {
            row[0] = bit((fresh && row[0] != 0.) || row[1] != 0.);
            if !targets {
                row[2] = (row[2] * self.fov_scale).clamp(5., 155.);
                row[3] = bit(self.reduced_motion);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::WebFrameClock;

    #[test]
    fn partial_publication_preserves_the_unpaid_prefix() {
        let mut c = WebFrameClock::new();
        let plan = c.begin(
            10,
            3.5 / 60.,
            1.,
            false,
            0,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            false,
            true,
            true,
            true,
            false,
            true,
        );
        assert_eq!(plan[1], 3.);
        assert_eq!(&plan[3..=5], &[1., 0., 1.]);
        assert_eq!(c.commit(11, false, 0, false), 4);
        assert_eq!(c.input_tick(10, 11), 0);
        assert_eq!(c.input_tick(11, 0), 11);
        assert_eq!(c.input_tick(11, 9), 11);
        assert_eq!(c.input_tick(11, 10), 11);
        assert_eq!(c.input_tick(11, 14), 14);
        let stop = c.begin(
            11, 0., 1., true, 12, false, false, false, false, false, false, true, true, true, true,
            true, false, true,
        );
        assert_eq!(stop[1], 1.);
        assert_eq!(stop[3], 0.);
        c.commit(12, false, 0, false);
        assert_eq!(c.carry, 1.5);
    }

    #[test]
    fn look_is_released_at_its_tick_and_camera_groups_cut_independently() {
        let mut c = WebFrameClock::new();
        c.begin(
            10,
            1.5 / 60.,
            1.,
            false,
            0,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            true,
            true,
            true,
            true,
            true,
            true,
        );
        c.commit(11, false, 0, false);
        assert_eq!(c.release(12), [0, 1]);
        let at = c.present(12, 2., -1., false, 0., f64::NAN, f64::NAN, 2., true);
        assert_eq!(at[0], 0.5);
        let view = c.camera(
            true, false, false, false, false, false, false, 60., true, 0.2, 0.4, 70., true,
        );
        assert_eq!(view, [1., 90., 1., 1., 0.4, -0.4, 70., 1.]);
        let mut seats = [1., 0., 2., 0., 1., 1., 110., 0.];
        assert!(c.views(false, &mut seats));
        assert_eq!(seats, [1., 0., 5., 1., 1., 1., 155., 1.]);
        assert!(c.views(true, &mut seats));
        assert_eq!(seats[0], 1.);
        assert!(c.views(false, &mut seats));
        assert_eq!(seats[0], 0.);
        assert_eq!(seats[4], 1.);
        c.begin(
            11,
            1. / 60.,
            1.,
            false,
            0,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            true,
            true,
            true,
            true,
            false,
            true,
        );
        c.commit(12, false, 0, false);
        c.present(0, 0., 0., false, 0., f64::NAN, f64::NAN, 1., false);
        assert_eq!(c.committed, [2., -1.]);
        assert_eq!(c.pending, [0., 0.]);
    }

    #[test]
    fn level_reset_and_timeline_do_not_accumulate_debt() {
        let mut c = WebFrameClock::new();
        let plan = c.begin(
            0, 2., 32., false, 0, false, true, false, false, false, false, true, true, true, true,
            true, false, true,
        );
        assert_eq!(&plan[..2], &[16., 230.]);
        assert_eq!(plan[3], 0.);
        c.commit(2, false, 2, true);
        assert_eq!(c.carry, 0.);
        let timeline = c.begin(
            2, 1., 2., false, 0, true, false, true, false, false, false, true, true, true, true,
            true, false, true,
        );
        assert_eq!(&timeline[1..4], &[0., 0.48, 0.]);
        assert_eq!(timeline[8], 1.);
    }
}
