//! Bend a rigged model, the way a player's vertex shader does.
use crate::kernel::{
    coat,
    fault::{Fault, Result, nearest},
    model::{Bone, Model, Target},
    place,
    solid::Solid,
};
use glam::{DAffine3, DQuat, DVec3};
use std::{collections::BTreeMap, sync::Arc};

/// Degrees about X, then Y, then Z, as `rotate` in a clip.
pub fn turn(degrees: [f64; 3]) -> DQuat {
    DQuat::from_mat3(&place::euler(degrees))
}

/// The model with some bones turned about their heads, relative to their
/// parents. Bones that are not named stay as they are.
pub fn pose(model: &Model, turns: &BTreeMap<String, DQuat>) -> Model {
    bent(model, |_, b, offset| DAffine3::from_rotation_translation(turns.get(&b.name).copied().unwrap_or(DQuat::IDENTITY), offset))
}

/// The model as a clip shows it at a time. Parts are moved for good, so their
/// solids hold the turns that a [`Part`](crate::kernel::model::Part) cannot.
pub fn moment(model: &Model, clip: &str, time: f64) -> Result<Model> {
    let names = || model.clips.iter().map(|c| c.name.as_str());
    let Some(clip) = model.clips.iter().find(|c| c.name == clip) else {
        let list = names().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
        let message = if list.is_empty() { format!("There is no clip `{clip}`. The model has none.") } else { format!("There is no clip `{clip}`. Clips: {list}.") };
        return Err(Fault::new("unknown_clip", message).fix(nearest(clip, names()).map_or("Add one with clip().".into(), |n| format!("\"{n}\""))));
    };
    if !(0. ..=clip.seconds).contains(&time) {
        return Err(Fault::new("clip_time", format!("Clip `{}` runs from 0 to {} s, so {time} s is outside it.", clip.name, clip.seconds))
            .fix(format!("{}", clip.seconds * 0.5)));
    }
    let at = |target: Target| clip.tracks.iter().find(|t| t.target == target).map(|t| t.at(time));
    let mut out = bent(model, |i, _, offset| at(Target::Bone(i)).unwrap_or(DAffine3::from_translation(offset)));
    let mut world: Vec<DAffine3> = vec![];
    for i in 0..out.parts.len() {
        let p = &mut out.parts[i];
        let above = p.parent.map_or(DAffine3::IDENTITY, |up| world[up]);
        let here = above * at(Target::Part(i)).unwrap_or(DAffine3::from_translation(p.origin));
        world.push(here);
        p.origin = here.translation - p.parent.map_or(DVec3::ZERO, |up| world[up].translation);
        let turn = DAffine3::from_mat3(here.matrix3);
        if turn == DAffine3::IDENTITY {
            continue;
        }
        if turn.matrix3.determinant().abs() < 1e-9 {
            // Scaled away to nothing.
            p.solid = Arc::default();
            p.pelts.clear();
            continue;
        }
        let moved = |s: &Solid| {
            let mut s = s.clone();
            s.transform(turn);
            Arc::new(s)
        };
        p.solid = moved(&p.solid);
        p.pelts = coat::carry(&p.pelts, turn);
        for c in &mut p.colliders {
            c.solid = c.solid.as_deref().map(moved);
        }
        for s in &mut p.sockets {
            s.frame = turn * s.frame;
        }
        for d in &mut p.decals {
            d.frame = d.frame.moved(turn);
        }
        if let Some(j) = &mut p.joint {
            j.axis = turn.transform_vector3(j.axis).normalize_or(j.axis);
        }
    }
    Ok(out)
}

/// `local` places each bone in its parent, given the offset it has at rest.
fn bent(model: &Model, local: impl Fn(usize, &Bone, DVec3) -> DAffine3) -> Model {
    let mut out = model.clone();
    out.eyes = Some(crate::kernel::eye::places(model));
    let Some(s) = &model.skeleton else { return out };
    let mut world: Vec<DAffine3> = vec![];
    for (i, b) in s.bones.iter().enumerate() {
        let from = b.parent.map_or(DVec3::ZERO, |p| s.bones[p].head);
        let local = local(i, b, b.head - from);
        world.push(b.parent.map_or(local, |p| world[p] * local));
    }
    let moves: Vec<DAffine3> = world.iter().zip(&s.bones).map(|(m, b)| *m * DAffine3::from_translation(-b.head)).collect();
    // The bones move along, so a close-up finds them.
    for (b, m) in out.skeleton.iter_mut().flat_map(|s| &mut s.bones).zip(&moves) {
        (b.head, b.tail) = (m.transform_point3(b.head), m.transform_point3(b.tail));
    }
    let rest = model.world(&BTreeMap::new());
    for (&i, weights) in &s.weights {
        let mut solid = (*model.parts[i].solid).clone();
        let back = rest[i].inverse();
        for (p, w) in solid.points.iter_mut().zip(weights) {
            let at = rest[i].transform_point3(*p);
            let sum = w.iter().map(|&(b, x)| moves[b as usize].transform_point3(at) * f64::from(x)).sum();
            *p = back.transform_point3(sum);
        }
        out.parts[i].solid = Arc::new(solid);
        // A piece hangs on the skin where it grows and moves with that place.
        let old = &model.parts[i];
        for pelt in &mut out.parts[i].pelts {
            let hung = pelt.weights(&old.solid, weights);
            let at = |piece: usize| {
                let mut sum = [0.; 12];
                for &(b, x) in &hung[piece] {
                    sum.iter_mut().zip(moves[b as usize].to_cols_array()).for_each(|(s, m)| *s += m * f64::from(x));
                }
                back * DAffine3::from_cols_array(&sum) * rest[i]
            };
            *pelt = Arc::new(pelt.moved(at));
        }
    }
    out
}
