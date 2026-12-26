//! Where each body goes. A door that somebody left open in the scene stays
//! open, also when its hinge moves.
use super::{
    Draft, Old,
    draft::Made,
    level::Level,
    stand::frame,
};
use crate::record::tidy;
use glam::{DAffine3, DQuat, DVec3};
use crate::kernel::doc::JointKind;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::{Entity, Project};

/// Below this, in metres and radians, a body is where it was put.
const STILL: f64 = 2e-3;

pub struct Spots<'a> {
    p: &'a Project,
    ground: &'a Level,
    scale: DVec3,
    /// In the world, without the scale.
    at: BTreeMap<&'a str, DAffine3>,
    /// Of what reaches, on the body that it is a child of.
    own: BTreeMap<&'a str, DAffine3>,
}
impl<'a> Spots<'a> {
    /// `root` is where the model's own origin goes.
    pub fn new(p: &'a Project, olds: &[Old], new: &'a Draft, ground: &'a Level, root: DAffine3, scale: DVec3) -> Self {
        let mut out = Self { p, ground, scale, at: BTreeMap::new(), own: BTreeMap::new() };
        for m in &new.made {
            // A chain of bodies can only be as long as there are some.
            let chain: Vec<&Made> = std::iter::successors(Some(m), |m| new.made.iter().find(|x| m.up.as_ref().is_some_and(|u| u.0 == x.key))).take(new.made.len()).collect();
            let mut at = root * DAffine3::from_translation(scale * chain[chain.len() - 1].from);
            for (m, up) in chain.iter().zip(&chain[1..]).rev() {
                let moved = olds.iter().find_map(|o| out.moved(o, &m.key)).unwrap_or(DAffine3::IDENTITY);
                at = at * DAffine3::from_translation(scale * (m.from - up.from)) * moved;
            }
            // One that reaches lies between its ends, as they stand now.
            if let (Some(up), Some(link)) = (&m.rides, &m.link)
                && let (Some(near), Some(far)) = (out.at.get(up.as_str()), out.at.get(link.far.as_str()))
            {
                let sized = |at: &DAffine3| *at * DAffine3::from_scale(scale);
                let local = link.reach.local(&sized(near), &sized(far));
                out.own.insert(&m.key, local);
                at = *near * DAffine3::from_rotation_translation(DQuat::from_mat3(&local.matrix3), scale * local.translation);
            }
            out.at.insert(&m.key, at);
        }
        out
    }
    /// How far a body was moved from its rest on what carries it, if its joint
    /// allows that. Anything else is a model whose base alone was moved, and
    /// the others follow it.
    fn moved(&self, old: &Old, key: &str) -> Option<DAffine3> {
        let m = old.find(key)?;
        let (carrier, kind, axis) = m.up.as_ref()?;
        let rest = self.scale * (m.from - old.find(carrier)?.from);
        let world = |id: &str| -> Option<DAffine3> {
            let (_, turn, at) = frame(self.p, self.p.by_id(id)?, self.ground).to_scale_rotation_translation();
            Some(DAffine3::from_rotation_translation(turn, at))
        };
        let (_, turn, at) = (world(carrier)?.inverse() * world(key)?).to_scale_rotation_translation();
        let shift = at - rest;
        let (way, angle) = turn.normalize().to_axis_angle();
        let turns = angle.abs() > STILL && angle.abs() < std::f64::consts::TAU - STILL;
        let along = |v: DVec3| v.cross(*axis).length() < 1e-2 * v.length().max(1e-9);
        match kind {
            JointKind::Hinge | JointKind::Spin => turns && along(way) && shift.length() < STILL,
            JointKind::Ball => turns && shift.length() < STILL,
            JointKind::Slider => !turns && shift.length() > STILL && along(shift),
            // Its small body would have to come along by the right amount.
            JointKind::Screw => false,
        }
        .then(|| if turns { DAffine3::from_quat(turn) } else { DAffine3::from_translation(shift) })
    }
    /// The component of the entity `e` for a body of the placement `name`.
    pub fn transform(&self, m: &Made, e: Option<&Entity>, name: &str) -> Value {
        let write = |scale: DVec3, turn: DQuat, at: DVec3| json!({"translation":at.to_array().map(tidy),"rotation":turn.to_array().map(tidy),"scale":scale.to_array().map(tidy)});
        if let Some(own) = self.own.get(m.key.as_str()) {
            return write(DVec3::ONE, DQuat::from_mat3(&own.matrix3), own.translation);
        }
        if m.rides.is_some() {
            return write(DVec3::ONE, DQuat::IDENTITY, m.from);
        }
        let world = self.at[m.key.as_str()];
        let turn = DQuat::from_mat3(&world.matrix3.into());
        let parent = e.and_then(|e| e.parent.as_deref()).filter(|up| *up != name).and_then(|up| self.p.by_id(up));
        let Some(up) = parent else {
            // Heights are measured from the ground under each body.
            let at = world.translation;
            return write(self.scale, turn, at - DVec3::Y * self.ground.under(at));
        };
        let own = DAffine3::from_scale_rotation_translation(self.scale, turn, world.translation);
        let (scale, turn, at) = (frame(self.p, up, self.ground).inverse() * own).to_scale_rotation_translation();
        let new = write(scale, turn, at);
        // Rounding on the way to the world and back is no move.
        let old = e.map(|e| json!(e.components.transform)).unwrap_or_default();
        if super::alike(&old, &new) { old } else { new }
    }
}
