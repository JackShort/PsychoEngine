//! Turn bones so that they point at, face or touch a place in the model.
//!
//! A reach moves two bones. The lengths of the two and the distance to the
//! place fix the angles by the law of cosines, and the pole says to which side
//! the joint between them goes.
use super::turn;
use crate::kernel::{
    fault::{Fault, Result},
    model::Bone,
    place::rotation,
};
use glam::{DAffine3, DQuat, DVec3};
use serde::Deserialize;
use std::collections::BTreeMap;

/// Where a bone goes. Places and directions are in model space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Goal {
    /// The bone's tail points at a place. `roll` turns it about its own length,
    /// in degrees, right-handed seen along it.
    Aim { at: DVec3, roll: f64 },
    /// The front of the bone's surroundings faces a place, upright.
    Look(DVec3),
    /// The bone's tail touches a place. Its parent turns too, and the joint
    /// between them goes toward `pole`, or the way it bends at rest.
    Reach { to: DVec3, pole: Option<DVec3>, roll: f64 },
}
/// A bone in a pose: degrees about X, Y and Z, or a goal.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Bend {
    Turn([f64; 3]),
    Goal(Fields),
}
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Fields {
    pub aim: Option<[f64; 3]>,
    pub look: Option<[f64; 3]>,
    pub reach: Option<[f64; 3]>,
    pub pole: Option<[f64; 3]>,
    pub roll: Option<f64>,
}
impl Fields {
    /// None without a goal.
    pub fn goal(self) -> Result<Option<Goal>> {
        let bad = |message: &str| Err(Fault::new("bone_goal", message).fix("{ reach: [0.1, 1.2, -0.3], pole: [1, 0, 0] }"));
        let v = |p: Option<[f64; 3]>| p.map(DVec3::from_array);
        if [self.aim, self.look, self.reach, self.pole].into_iter().flatten().flatten().chain(self.roll).any(|x| !x.is_finite()) {
            return bad("A place for a bone is not a finite number.");
        }
        if self.pole.is_some() && self.reach.is_none() {
            return bad("`pole` says which way a joint bends in a `reach`, and there is none.");
        }
        if self.roll.is_some() && self.aim.is_none() && self.reach.is_none() {
            return bad("`roll` turns a bone about its length in an `aim` or a `reach`, and there is none.");
        }
        let roll = self.roll.unwrap_or(0.);
        Ok(match (v(self.aim), v(self.look), v(self.reach)) {
            (None, None, None) => None,
            (Some(at), None, None) => Some(Goal::Aim { at, roll }),
            (None, Some(at), None) => Some(Goal::Look(at)),
            (None, None, Some(to)) => Some(Goal::Reach { to, pole: v(self.pole), roll }),
            _ => return bad("A bone takes one of `aim`, `look` and `reach` at a time."),
        })
    }
}

/// What carries a bone: how far its parent is turned, and where the bone's own
/// head is.
#[derive(Clone, Copy, Debug)]
pub struct Held {
    pub turn: DQuat,
    pub head: DVec3,
}
impl Held {
    /// `above` is the parent's place in the model, `offset` the head from it.
    pub fn by(above: DAffine3, offset: DVec3) -> Self {
        Self { turn: above.to_scale_rotation_translation().1.normalize(), head: above.transform_point3(offset) }
    }
    fn toward(&self, place: DVec3) -> DVec3 {
        self.turn.inverse() * (place - self.head)
    }
}

/// The turn of one bone, relative to its parent.
pub fn aim(bone: &Bone, at: DVec3, roll: f64, held: Held) -> DQuat {
    let along = (bone.tail - bone.head).normalize();
    let swing = held.toward(at).try_normalize().map_or(DQuat::IDENTITY, |way| DQuat::from_rotation_arc(along, way));
    swing * rolled(along, roll)
}
/// About a unit axis at rest, so it goes before the turn that points the bone.
pub fn rolled(along: DVec3, degrees: f64) -> DQuat {
    DQuat::from_mat3(&rotation(along, degrees))
}
/// Turn sideways, then up or down, so that the head never tips over.
pub fn look(at: DVec3, held: Held) -> DQuat {
    let Some(way) = held.toward(at).try_normalize() else { return DQuat::IDENTITY };
    let side = if way.x.hypot(way.z) < 1e-9 { 0. } else { libm::atan2(-way.x, -way.z) };
    turn([libm::asin(way.y.clamp(-1., 1.)).to_degrees(), side.to_degrees(), 0.])
}

/// The turns of `upper` and `lower`, each relative to its parent. `held` is
/// what carries `upper`. Out of reach is a fault when `strict`. Otherwise the
/// bones go as far as they can.
pub fn reach(upper: &Bone, lower: &Bone, to: DVec3, pole: Option<DVec3>, held: Held, strict: bool) -> Result<[DQuat; 2]> {
    let (thigh, shin) = (lower.head - upper.head, lower.tail - lower.head);
    let (a, b) = (thigh.length(), shin.length());
    let goal = held.toward(to);
    let (far, most, least) = (goal.length(), a + b, (a - b).abs());
    let slack = most * 1e-3;
    if strict && !(least - slack..=most + slack).contains(&far) {
        let (near, how) = if far > most { (most * 0.999, "at most") } else { (least + slack, "at least") };
        let way = goal.try_normalize().unwrap_or(shin / b);
        let p = (held.head + held.turn * way * near).to_array().map(|x| (x * 1000.).round() / 1000.);
        return Err(Fault::new(
            "out_of_reach",
            format!(
                "`{}` cannot reach {:?}. That is {far:.3} m from the head of `{}`, and the two bones reach {how} {:.3} m. `reach` names the bone that ends there, such as the forearm for a hand.",
                lower.name, to.to_array(), upper.name, if far > most { most } else { least }
            ),
        )
        .fix(format!("reach: {p:?}, or move the body closer")));
    }
    let way = goal.try_normalize().unwrap_or_else(|| (thigh + shin).normalize_or(DVec3::NEG_Y));
    let far = far.clamp((least + slack).min(most), most);
    // Without a pole the joint goes where it is at rest, seen from the body.
    let rest = (thigh + shin).normalize_or(way);
    let bent = thigh - rest * thigh.dot(rest);
    let pole = match pole {
        Some(p) => held.turn.inverse() * p,
        None if bent.length() > most * 0.01 => bent,
        None if !strict => DVec3::Z,
        None => {
            return Err(Fault::new("no_pole", format!("`{}` and `{}` are in one line at rest, so it is not clear which way the joint between them bends.", upper.name, lower.name))
                .fix("pole: [0, 0, 1] bends an elbow back, pole: [0, 0, -1] a knee forward"));
        }
    };
    let side = pole - way * pole.dot(way);
    let side = match side.try_normalize().filter(|_| side.length() > pole.length() * 1e-3) {
        Some(side) => side,
        None if !strict => way.any_orthonormal_vector(),
        None => {
            return Err(Fault::new("no_pole", format!("The pole of `{}` points along the line it reaches along, so it does not say which way to bend.", lower.name))
                .fix("Give a pole that points to one side, such as [1, 0, 0]"));
        }
    };
    let cos = ((a * a + far * far - b * b) / (2. * a * far)).clamp(-1., 1.);
    let joint = way * (a * cos) + side * (a * (1. - cos * cos).sqrt());
    let first = DQuat::from_rotation_arc(thigh / a, joint.normalize());
    let second = DQuat::from_rotation_arc(shin / b, (first.inverse() * (way * far - joint)).normalize());
    Ok([first, second])
}

/// Turns for [`super::pose`], solved from the root outward.
pub fn bends(bones: &[Bone], wanted: &BTreeMap<String, Bend>) -> Result<BTreeMap<String, DQuat>> {
    let mut turns: Vec<Option<DQuat>> = vec![None; bones.len()];
    let mut goals: Vec<Option<Goal>> = vec![None; bones.len()];
    for (name, bend) in wanted {
        let Some(i) = bones.iter().position(|b| b.name == *name) else { continue };
        match bend {
            Bend::Turn(degrees) => turns[i] = Some(turn(*degrees)),
            Bend::Goal(fields) => {
                let empty = || Fault::new("bone_goal", format!("`{name}` has no goal.")).fix("{ aim: [0, 1.5, -2] }");
                goals[i] = Some(fields.goal()?.ok_or_else(empty)?);
            }
        }
    }
    let mut world: Vec<DAffine3> = vec![];
    for (i, b) in bones.iter().enumerate() {
        let above = b.parent.map_or(DAffine3::IDENTITY, |p| world[p]);
        let offset = b.head - b.parent.map_or(DVec3::ZERO, |p| bones[p].head);
        let held = Held::by(above, offset);
        match goals[i] {
            Some(Goal::Aim { at, roll }) => turns[i] = Some(aim(b, at, roll, held)),
            Some(Goal::Look(at)) => turns[i] = Some(look(at, held)),
            Some(Goal::Reach { .. }) if b.parent.is_none() => return Err(alone(b)),
            _ => {}
        }
        for (k, goal) in goals.iter().enumerate() {
            let (Some(Goal::Reach { to, pole, roll }), true) = (goal, bones[k].parent == Some(i)) else { continue };
            if turns[i].is_some() {
                return Err(taken(b, &bones[k]));
            }
            let [first, second] = reach(b, &bones[k], *to, *pole, held, true)?;
            (turns[i], turns[k]) = (Some(first), Some(second * rolled((bones[k].tail - bones[k].head).normalize(), *roll)));
        }
        world.push(above * DAffine3::from_rotation_translation(turns[i].unwrap_or(DQuat::IDENTITY), offset));
    }
    Ok(bones.iter().zip(turns).filter_map(|(b, t)| Some((b.name.clone(), t?))).collect())
}
/// Only one bone can bend.
pub fn alone(bone: &Bone) -> Box<Fault> {
    Fault::new("out_of_reach", format!("`{}` has no parent, and a reach bends two bones.", bone.name))
        .fix("Name the second of two bones, such as the forearm or the shin. For one bone use `aim`.")
}
pub fn taken(upper: &Bone, lower: &Bone) -> Box<Fault> {
    Fault::new("bone_goal", format!("The reach of `{}` also turns `{}`, which has a turn of its own at that time.", lower.name, upper.name))
        .fix(format!("Leave out `{}`, and use `pole` to say which way the joint goes.", upper.name))
}
