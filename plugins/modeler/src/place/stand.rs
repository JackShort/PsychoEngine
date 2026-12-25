//! Where a placed model stands, and what an earlier version left there.
use super::level::Level;
use glam::{DAffine3, DQuat, DVec3};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::{Entity, Project, Transform};

/// The place, turn and size a model was given in the scene.
pub struct Stand<'a> {
    /// The entity that tells: the base, or any body of a model without one.
    pub entity: &'a Entity,
    /// In the world, with the height above the ground there.
    pub at: DVec3,
    pub turn: DQuat,
    pub scale: DVec3,
}

pub fn shows(e: &Entity, id: &str) -> bool {
    e.components.visual.as_ref().is_some_and(|v| v.asset.as_deref() == Some(id))
}
/// `gate.left` belongs to `gate`.
pub fn within(id: &str, name: &str) -> bool {
    id.strip_prefix(name).is_some_and(|rest| rest.starts_with('.'))
}
/// The body in a screw shows nothing. The one it is named after does.
pub fn slides(p: &Project, e: &Entity, id: &str) -> bool {
    e.components.visual.is_none() && e.id.strip_suffix(".slide").and_then(|k| p.by_id(k)).is_some_and(|e| shows(e, id))
}

fn affine(t: &Transform) -> DAffine3 {
    let three = |v: [f32; 3]| DVec3::from(v.map(f64::from));
    DAffine3::from_scale_rotation_translation(three(t.scale), DQuat::from_array(t.rotation.map(f64::from)).normalize(), three(t.translation))
}
/// An entity in the world. A root counts its height from the ground under it,
/// and anything else hangs on its parent.
pub fn frame(p: &Project, e: &Entity, ground: &Level) -> DAffine3 {
    let own = affine(&e.components.transform);
    match e.parent.as_ref().and_then(|id| p.by_id(id)) {
        Some(up) => frame(p, up, ground) * own,
        None => DAffine3::from_translation(DVec3::Y * ground.under(own.translation)) * own,
    }
}

/// Every body draws the whole model moved back by where the body is in it, so
/// any of them tells where the model stands.
pub fn stand<'a>(p: &'a Project, id: &str, name: &str) -> Option<Stand<'a>> {
    let entity = p.by_id(name).or_else(|| p.scene.entities.iter().find(|e| within(&e.id, name) && e.parent.is_none() && shows(e, id)))?;
    let ground = Level::of(p, &entity.id);
    let world = frame(p, entity, &ground);
    let back = entity.components.visual.as_ref().map_or(DVec3::ZERO, |v| DVec3::from(v.translation.map(f64::from)));
    let there = world.transform_point3(back);
    let (scale, turn) = if entity.parent.is_none() {
        let t = &entity.components.transform;
        (DVec3::from(t.scale.map(f64::from)), DQuat::from_array(t.rotation.map(f64::from)).normalize())
    } else {
        let (scale, turn, _) = world.to_scale_rotation_translation();
        (scale, turn)
    };
    Some(Stand { entity, at: there - DVec3::Y * ground.under(there), turn, scale })
}

/// Entities of this placement that the model no longer has a body for.
pub fn stale(p: &Project, id: &str, name: &str, bodies: &BTreeSet<String>) -> Vec<String> {
    let ours = |e: &&Entity| (e.id == name || within(&e.id, name)) && (shows(e, id) || slides(p, e, id)) && !bodies.contains(&e.id);
    p.scene.entities.iter().filter(ours).map(|e| e.id.clone()).collect()
}
/// Take them out. What someone else hung on one stays where it is.
pub fn clear(p: &Project, stale: &[String], notices: &mut Vec<String>) -> Vec<Value> {
    let gone = |id: &str| stale.iter().any(|s| s == id);
    let mut ops = vec![];
    for e in p.scene.entities.iter().filter(|e| !gone(&e.id) && e.parent.as_deref().is_some_and(gone)) {
        ops.push(json!({"op":"reparent","entity":e.id,"preserveWorld":true}));
        notices.push(format!("`{}` hung on `{}`, which the model no longer has. It stays where it is.", e.id, e.parent.as_deref().unwrap_or_default()));
    }
    // Children first.
    let deep = |id: &String| std::iter::successors(p.by_id(id), |e| e.parent.as_ref().and_then(|up| p.by_id(up))).take(64).count();
    let mut stale: Vec<&String> = stale.iter().collect();
    stale.sort_by_key(|id| std::cmp::Reverse(deep(id)));
    ops.extend(stale.iter().map(|id| json!({"op":"remove","entity":id})));
    ops
}
