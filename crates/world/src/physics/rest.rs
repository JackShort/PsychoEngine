//! A world in which nothing moves costs nothing.
//!
//! A tick is a function of the state and the ground. When no body is awake and
//! a tick leaves the state as it was, bit for bit, the next one would do the
//! same, and so on until something changes. Such ticks are skipped. This decides
//! nothing about when a body falls asleep or wakes: the solver found that
//! nothing happens. The exception is a water field. It changes with the clock
//! and can lift a sleeping body, so it allows no rest to a body that floats.
use super::{ContactEvent, Entry, Pose, Snapshot, Terrain};
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// The state of a world. Whoever may change it wakes the world, because the
/// only way to a mutable state forgets that it was at rest.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    data: Snapshot,
    rest: Option<Rest>,
}

/// The last tick changed nothing. This is no part of the state: no digest,
/// save or comparison contains it, and without it a tick gives the same.
///
/// The terrain is the only ground outside the state. What a plugin makes is
/// static bodies, so changing that changes the state. If a tick ever reads
/// ground from anywhere else, it has to be compared here as well.
#[derive(Clone, Debug)]
struct Rest {
    terrain: Arc<Terrain>,
    /// Bodies and pairs of that tick, for the buffers that a thread keeps.
    need: usize,
    /// The water level, if some body floats. Another level can wake it, and a
    /// water field could in any tick.
    level: Option<f32>,
}

impl From<Snapshot> for State {
    fn from(data: Snapshot) -> Self {
        Self { data, rest: None }
    }
}
impl Deref for State {
    type Target = Snapshot;
    fn deref(&self) -> &Snapshot {
        &self.data
    }
}
impl DerefMut for State {
    fn deref_mut(&mut self) -> &mut Snapshot {
        self.rest = None;
        &mut self.data
    }
}
impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}
impl serde::Serialize for State {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        self.data.serialize(to)
    }
}

impl State {
    /// Note that a tick with `need` bodies and pairs changed nothing.
    pub(super) fn settle(&mut self, terrain: &Terrain, water_y: f32, need: usize) {
        let floats = self.data.bodies.values().any(|e| e.pose.enabled && e.body.buoyancy > 0.);
        self.rest = Some(Rest { terrain: Arc::new(terrain.clone()), need, level: floats.then_some(water_y) });
    }
    /// Take a tick in which nothing happens, if this is one. Returns the
    /// bodies and pairs that a full tick would have visited.
    pub(super) fn skip(&mut self, terrain: &Terrain, water_y: f32, water_tick: Option<u32>) -> Option<usize> {
        let rest = self.rest.as_ref()?;
        // A flat world has no water.
        let water_tick = water_tick.filter(|_| self.data.config.plane.is_none());
        if rest.level.is_some_and(|level| water_tick.is_some() || level != water_y) {
            return None;
        }
        let same = rest.terrain.elevation.to_bits() == terrain.elevation.to_bits() && *rest.terrain == *terrain;
        if !same {
            return None;
        }
        // The one field that a tick writes even so.
        self.data.water_tick = water_tick;
        Some(rest.need)
    }
    #[cfg(test)]
    pub(super) fn resting(&self) -> bool {
        self.rest.is_some()
    }
}

/// Equal bits, so a zero that changes its sign counts as a change.
fn same<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
    a.map(f32::to_bits) == b.map(f32::to_bits)
}

impl Entry {
    /// Whether a tick that gives a body this pose leaves the entry as it is,
    /// with no request waiting in it.
    pub(super) fn stays(&self, pose: &Pose, quiet: u16, lift: Option<f32>) -> bool {
        let old = &self.pose;
        self.quiet == quiet
            && self.lift.map(f32::to_bits) == lift.map(f32::to_bits)
            && same(self.force, [0.; 3])
            && same(self.torque, [0.; 3])
            && self.target.is_none()
            && self.controller.is_none()
            && self.wheels.is_empty()
            && self.frame_motion.is_none()
            && same(old.translation, pose.translation)
            && same(old.rotation, pose.rotation)
            && same(old.velocity, pose.velocity)
            && same(old.angular_velocity, pose.angular_velocity)
            && (old.enabled, old.sleeping, old.grounded) == (pose.enabled, pose.sleeping, pose.grounded)
            && (&old.support, &old.frame) == (&pose.support, &pose.frame)
            && old.movement.is_none()
            && pose.movement.is_none()
            && old.wheels.is_empty()
            && pose.wheels.is_empty()
    }
}

impl ContactEvent {
    pub(super) fn stays(&self, next: &Self) -> bool {
        (&self.a, &self.b, self.phase, self.sensor) == (&next.a, &next.b, next.phase, next.sensor)
            && same(self.point, next.point)
            && same(self.normal, next.normal)
            && same([self.penetration, self.impulse], [next.penetration, next.impulse])
    }
}

/// Whether two lists of joint impulses are equal bit for bit.
pub(super) fn same_impulses(a: &[[f32; 6]], b: &[[f32; 6]]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(*a, *b))
}
