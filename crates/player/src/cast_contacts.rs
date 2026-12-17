//! Real-time contact stabilization for the compact crowd palette. Only a
//! consecutive presentation may supply an anchor. A cut, a replay seek, a
//! large time step or reappearance after culling discards the old positions.
//! No simulation fields or clip histories are changed here.
use super::*;

pub(super) struct History {
    frame: u32,
    last: Vec<u32>,
    tick: u32,
    alpha: f32,
    delta: f32,
    active: bool,
    clock: f32,
    held: bool,
}
impl History {
    pub(super) fn new(count: usize) -> Self {
        Self {
            frame: 0,
            last: vec![u32::MAX; count],
            tick: 0,
            alpha: 0.,
            delta: 0.,
            active: false,
            clock: f32::NAN,
            held: false,
        }
    }
    pub(super) fn begin(&mut self, tick: u32, alpha: f32, clock: f32, reset: bool, enabled: bool) {
        let gap = tick.saturating_sub(self.tick) as f32 + (alpha - self.alpha);
        self.active = enabled && !reset && tick >= self.tick && (0.0..=6.).contains(&gap);
        self.held = self.active && tick == self.tick && alpha == self.alpha && clock == self.clock;
        self.clock = if enabled { clock } else { f32::NAN };
        self.delta = gap / world::HZ as f32;
        self.tick = tick;
        self.alpha = alpha;
        self.frame = self.frame.wrapping_add(1);
    }
    fn recent(&self, slot: usize) -> bool {
        self.last[slot] == self.frame.wrapping_sub(1)
    }
    pub(super) fn held(&self, slot: usize) -> bool {
        self.held && self.recent(slot)
    }
    /// A path segment may reverse on one tick. Rotate the presentation
    /// through the short arc without changing the legal movement direction.
    pub(super) fn face(
        &self,
        slot: usize,
        old: Motion,
        current: &mut Motion,
        horse: bool,
        desired: f32,
    ) {
        if !self.active || !self.recent(slot) {
            return;
        }
        let limit = self.delta * if horse { 4.4 } else { 7.8 };
        current.heading = wrap(old.heading + wrap(desired - old.heading).clamp(-limit, limit));
    }
    pub(super) fn step<'a>(&self, slot: usize, poses: &'a [Pose]) -> Option<Step<'a>> {
        (self.active && self.recent(slot)).then(|| Step {
            previous: &poses[slot],
            dt: self.delta,
        })
    }
    pub(super) fn publish(&mut self, slot: usize) -> bool {
        let recent = self.active && self.recent(slot);
        self.last[slot] = self.frame;
        recent
    }
}
pub(super) use world::visual::ensemble::solver::contacts::Step;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_camera_only_frames_preserve_active_poses() {
        let mut h = History::new(2);
        h.begin(4, 0.3, 0.8, true, true);
        h.publish(0);
        h.begin(4, 0.3, 0.8, false, true);
        assert!(h.held(0));
        assert!(!h.held(1));
        for (alpha, clock, cut, live) in [
            (0.4, 0.8, false, true),
            (0.4, 0.9, false, true),
            (0.4, 0.9, true, true),
            (0.4, 0.9, false, false),
        ] {
            h.publish(0);
            h.begin(4, alpha, clock, cut, live);
            assert!(!h.held(0))
        }
    }
    #[test]
    fn cuts_seeks_culled_slots_and_offline_poses_invalidate_previous_steps() {
        let poses = [REST; 2];
        let mut h = History::new(2);
        h.begin(1, 0., 0., false, true);
        assert!(h.step(1, &poses).is_none());
        assert!(!h.publish(1));
        h.begin(2, 0., 0., false, true);
        assert!(h.step(0, &poses).is_none());
        assert!(h.step(1, &poses).is_some());
        h.begin(3, 0., 0., false, true);
        assert!(h.step(1, &poses).is_none());
        for (tick, alpha, reset, realtime) in [
            (4, 0., true, true),
            (4, 0.5, false, false),
            (13, 0., false, true),
            (12, 0.6, false, true),
            (12, 0.4, false, true),
        ] {
            h.publish(1);
            h.begin(tick, alpha, 0., reset, realtime);
            assert!(h.step(1, &poses).is_none());
        }
    }
    #[test]
    fn steering_takes_the_short_arc_and_obeys_elapsed_time() {
        let mut h = History::new(1);
        h.begin(1, 0., 0., false, true);
        h.publish(0);
        h.begin(2, 0., 0., false, true);
        let old = Motion {
            heading: PI - 0.01,
            ..Default::default()
        };
        let mut next = Motion {
            heading: -PI + 0.55,
            ..Default::default()
        };
        h.face(0, old, &mut next, true, -PI + 0.55);
        assert!((wrap(next.heading - old.heading) - 4.4 / 60.).abs() < 1e-5);
        h.publish(0);
        h.begin(2, 0.5, 0., false, true);
        h.face(0, next, &mut next, true, -PI + 0.55);
        assert!((wrap(next.heading - old.heading) - 4.4 / 40.).abs() < 1e-5);
    }
}
