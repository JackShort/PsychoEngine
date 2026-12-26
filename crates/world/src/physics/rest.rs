//! A world remembers which of its bodies rest.
//!
//! A tick is a function of the state and the ground. A group of bodies that a
//! tick leaves as it was, bit for bit, stays that way until something changes,
//! so later ticks leave it out. When that is every group, the tick is skipped.
//! This decides nothing about when a body falls asleep or wakes: the solver
//! found that nothing happens.
use super::solver::{Groups, Watch};
use super::{BodyKind, CachedManifold, ContactEvent, Entry, Joint, PhysicsConfig, Pose, Snapshot, Terrain};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};

/// The state of a world. Whoever may change all of it wakes the world, because
/// the only way to a mutable state forgets what rested.
#[derive(Clone, Debug, Default)]
pub(super) struct State {
    data: Snapshot,
    /// What the next tick may leave out. This is no part of the state: no
    /// digest, save or comparison contains it, and without it a tick gives the
    /// same.
    groups: Option<Groups>,
    watch: Watch,
    pub(super) notes: super::notes::Notes,
}

impl From<Snapshot> for State {
    fn from(data: Snapshot) -> Self {
        Self { data, ..Self::default() }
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
        self.forget();
        self.data.broad.invalidate();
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
    pub(super) fn forget(&mut self) {
        if let Some(groups) = self.groups.take() {
            self.watch.ended(groups.age);
        }
    }
    /// The state, for a change that no body can notice.
    pub(super) fn aside(&mut self) -> &mut Snapshot {
        &mut self.data
    }
    /// Put a body into the world. What rests stays at rest, unless the body
    /// reaches it.
    pub(super) fn insert(&mut self, id: &str, entry: Entry) {
        self.come(id, &entry);
        self.data.bodies.insert(id.to_owned(), entry);
        self.data.broad.invalidate();
    }
    fn come(&mut self, id: &str, entry: &Entry) {
        let plane = self.data.config.plane;
        if self.groups.as_mut().is_some_and(|groups| !groups.come(id, entry, plane)) {
            self.forget();
        }
    }
    /// Take bodies of the world out, with every contact and pending result that
    /// names them.
    pub(super) fn remove(&mut self, ids: &BTreeSet<String>) {
        let Self { data, groups, .. } = self;
        for id in ids {
            let entry = data.bodies.remove(id);
            data.cell_owners.remove(id);
            data.piece_owners.remove(id);
            if let (Some(groups), Some(entry)) = (&mut *groups, entry) {
                groups.go(id, &entry, data.config.plane);
            }
        }
        let gone = |id: &String| ids.contains(id);
        let events = data.events.iter().map(|c| !gone(&c.a) && !gone(&c.b)).collect::<Vec<_>>();
        let manifolds = data.contact_impulses.iter().map(|m| !gone(&m.a) && !gone(&m.b)).collect::<Vec<_>>();
        retain(&mut data.events, &events);
        retain(&mut data.contact_impulses, &manifolds);
        if let Some(groups) = groups {
            groups.drop_contacts(&events, &manifolds);
        }
        let held = data.bodies.iter().filter(|(_, entry)| entry.pose.holds(gone)).map(|(id, _)| id.clone());
        for id in held.collect::<Vec<_>>() {
            data.bodies.get_mut(&id).expect("a known body").pose.release(gone);
            if let Some(groups) = groups {
                groups.touch(&id);
            }
        }
        data.broad.invalidate();
    }
    /// Act on one body. Only its group wakes, and of a static one those that it
    /// touches before or after.
    pub(super) fn act(
        &mut self,
        id: &str,
        action: impl FnOnce(&mut Entry, &PhysicsConfig) -> crate::Result<()>,
    ) -> Option<crate::Result<()>> {
        let fixed = self.data.bodies.get(id)?.body.kind == BodyKind::Static;
        if !fixed {
            return self.touch(id).map(|(entry, config)| action(entry, config));
        }
        let Self { data, groups, .. } = self;
        let entry = data.bodies.get_mut(id)?;
        if let Some(groups) = groups {
            groups.go(id, entry, data.config.plane);
        }
        let done = action(entry, &data.config);
        if self.groups.is_some() {
            let entry = self.data.bodies.get(id)?.clone();
            self.come(id, &entry);
        }
        Some(done)
    }
    /// Let a body take part in the next tick, because another one refers to it.
    pub(super) fn need(&mut self, id: &str) {
        if let Some(groups) = &mut self.groups {
            groups.need_body(id);
        }
    }
    /// One body to act on, and the configuration. Only its group wakes, unless
    /// the body belongs to none.
    pub(super) fn touch(&mut self, id: &str) -> Option<(&mut Entry, &PhysicsConfig)> {
        if let Some(groups) = &mut self.groups {
            if groups.touch(id) {
                groups.asked = true;
            } else {
                self.forget();
            }
        }
        Some((self.data.bodies.get_mut(id)?, &self.data.config))
    }
    /// A joint to act on, by its place, with its bodies and the impulses of all
    /// joints. Only the group that it holds together wakes.
    pub(super) fn touch_joint(&mut self, joint: usize) -> &mut Snapshot {
        if let (Some(groups), Some(Joint { a, b, .. })) = (&mut self.groups, self.data.config.joints.get(joint)) {
            // One end may be static. The other one has the group.
            if groups.touch(a) | groups.touch(b) {
                groups.asked = true;
            } else {
                self.forget();
            }
        }
        &mut self.data
    }
    /// A joint that is new or holds its bodies in another way, by its place, with
    /// all that a change of it concerns. Only the groups at its ends wake.
    pub(super) fn link(&mut self, joint: usize) -> &mut Snapshot {
        if let (Some(groups), Some(Joint { a, b, .. })) = (&mut self.groups, self.data.config.joints.get(joint)) {
            if groups.link(joint as u32, [a, b]) {
                groups.asked = true;
            } else {
                self.forget();
            }
        }
        self.data.broad.invalidate();
        &mut self.data
    }
    /// Take a joint out. Only the groups at its ends wake.
    pub(super) fn unlink(&mut self, joint: usize) -> (Joint, &mut Snapshot) {
        self.link(joint);
        if let Some(groups) = &mut self.groups {
            groups.unlink(joint as u32);
        }
        let data = &mut self.data;
        if joint < data.joint_impulses.len() {
            data.joint_impulses.remove(joint);
        }
        (data.config.joints.remove(joint), data)
    }
    /// Let the bodies take part that a joint held until it broke in this tick.
    pub(super) fn part_broken(&mut self) {
        for joint in 0..self.data.broken_joints.len() {
            self.touch_joint(self.data.broken_joints[joint].index);
        }
    }
    /// Whether some bodies may be left out of this tick. Other ground or water
    /// under them ends that.
    pub(super) fn resume(&mut self, terrain: &Terrain, water_y: f32, field: bool) -> bool {
        // A flat world has no water.
        let field = field && self.data.config.plane.is_none();
        let holds = self.groups.as_ref().is_some_and(|g| g.hold(terrain, water_y, field));
        if !holds {
            self.forget();
            return false;
        }
        match &mut self.groups {
            Some(groups) if groups.worn() => {
                self.groups = None;
                self.watch.renew();
                false
            }
            Some(groups) => {
                groups.settle();
                true
            }
            None => false,
        }
    }
    /// Take a tick in which nothing happens, if this is one. Returns the
    /// bodies and pairs that a full tick would have visited.
    pub(super) fn skip(&mut self, terrain: &Terrain, water_y: f32, water_tick: Option<u32>) -> Option<usize> {
        if !self.data.broken_joints.is_empty() {
            return None;
        }
        if !self.resume(terrain, water_y, water_tick.is_some()) {
            return None;
        }
        let groups = self.groups.as_mut().filter(|g| g.resting())?;
        groups.age += 1;
        // The one field that a tick writes even so.
        self.data.water_tick = water_tick.filter(|_| self.data.config.plane.is_none());
        Some(groups.need())
    }
    /// The groups for a look at the world between two ticks.
    pub(super) fn groups(&self) -> Option<Cow<'_, Groups>> {
        self.groups.as_ref().map(|groups| {
            if groups.settled() {
                return Cow::Borrowed(groups);
            }
            let mut groups = groups.clone();
            groups.settle();
            Cow::Owned(groups)
        })
    }
    /// Whether most bodies are left out.
    pub(super) fn few(&self) -> bool {
        self.groups.as_ref().is_some_and(Groups::few)
    }
    /// All that a tick works on.
    pub(super) fn parts(&mut self) -> (&mut Snapshot, &mut Option<Groups>, &mut Watch) {
        (&mut self.data, &mut self.groups, &mut self.watch)
    }
    pub(super) fn invalidate_broad(&mut self) {
        self.data.broad.invalidate();
    }
    pub(super) fn mark_static_broad_dirty(&mut self) {
        self.data.broad.mark_static_dirty();
    }
    pub(super) fn clear_broad_mobile_mode(&mut self) {
        self.data.broad.clear_mobile_mode();
    }
    #[cfg(test)]
    pub(super) fn resting(&self) -> bool {
        self.groups().is_some_and(|groups| groups.resting())
    }
}

/// Keep the items that `stay` marks.
fn retain<T: Clone>(items: &mut crate::Lent<Vec<T>>, stay: &[bool]) {
    // Take a mutable reference to the vector only once a contact needs to
    // go. Most shape replacements are unrelated to the resting contacts.
    if stay.contains(&false) {
        let mut stay = stay.iter();
        items.retain(|_| stay.next() == Some(&true));
    }
}

impl Pose {
    /// Whether one of the bodies that are gone carries this one or touches it.
    fn holds(&self, gone: impl Fn(&String) -> bool) -> bool {
        self.support.as_ref().is_some_and(&gone)
            || self.frame.as_ref().is_some_and(&gone)
            || self.movement.as_ref().is_some_and(|m| {
                m.support.as_ref().is_some_and(&gone) || m.hits.iter().any(|hit| gone(&hit.id))
            })
            || self.wheels.iter().any(|wheel| wheel.hit.as_ref().is_some_and(|hit| gone(&hit.id)))
    }
    /// Let go of all bodies that are gone.
    fn release(&mut self, gone: impl Fn(&String) -> bool) {
        if self.support.as_ref().is_some_and(&gone) {
            self.support = None;
            self.grounded = false;
        }
        if self.frame.as_ref().is_some_and(&gone) {
            self.frame = None;
        }
        if let Some(m) = &mut self.movement {
            m.hits.retain(|h| !gone(&h.id));
            if m.support.as_ref().is_some_and(&gone) {
                m.support = None;
                m.grounded = false;
            }
        }
        for wheel in &mut self.wheels {
            if wheel.hit.as_ref().is_some_and(|h| gone(&h.id)) {
                wheel.hit = None;
            }
        }
    }
}

/// Equal bits, so a zero that changes its sign counts as a change.
pub(super) fn same<const N: usize>(a: [f32; N], b: [f32; N]) -> bool {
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
    /// Whether the next event of the same pair says the same.
    pub(super) fn stays(&self, next: &Self) -> bool {
        (self.phase, self.sensor, self.part_a, self.part_b)
            == (next.phase, next.sensor, next.part_a, next.part_b)
            && self.surface_a == next.surface_a
            && self.surface_b == next.surface_b
            && same(self.point, next.point)
            && same(self.normal, next.normal)
            && same(
                [
                    self.penetration,
                    self.impulse,
                    self.tangent_impulse,
                    self.closing_speed,
                    self.tangent_speed,
                ],
                [
                    next.penetration,
                    next.impulse,
                    next.tangent_impulse,
                    next.closing_speed,
                    next.tangent_speed,
                ],
            )
    }
}

impl CachedManifold {
    /// Whether the next cached warm-start manifold of the same pair is bit-identical.
    pub(super) fn stays(&self, next: &Self) -> bool {
        same(self.normal, next.normal)
            && self.points.len() == next.points.len()
            && self.points.iter().zip(&next.points).all(|(a, b)| {
                a.feature == b.feature
                    && same(a.local_a, b.local_a)
                    && same(a.local_b, b.local_b)
                    && a.normal_impulse.to_bits() == b.normal_impulse.to_bits()
                    && same(a.tangent_impulse, b.tangent_impulse)
            })
    }
}
