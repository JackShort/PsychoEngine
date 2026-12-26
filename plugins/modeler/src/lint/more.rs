//! Lamps, colliders and pictures on surfaces: faults that one thing has by
//! itself or with its surroundings, always in the scene as it stands.
use super::{Finding, Kind, Who, World, gather::{Scene, Skin, Thing}, look::{finding, length, who}};
use crate::kernel::{
    check::scene::apart,
    doc::{Axis, Op},
    lint::{Lamp, Placed, Shape, Side, lamp, outside},
    shapes,
    solid::{Solid, Surface, SurfaceKind},
};
use glam::{DAffine3, DQuat, DVec3};
use rayon::prelude::*;
use std::{collections::BTreeMap, sync::Arc};
use world::{BodyKind, Physics, Project, Shape as Collider};

/// Nobody bumps into what is higher than this above the ground, in metres.
const REACH: f64 = 2.;
/// A collider may be this rough before a player feels it.
const ROUGH: f64 = 0.05;
/// Measured no further than this.
const FAR: f64 = 2.;

/// A body as physics has it.
pub struct Hull {
    pub id: String,
    pub placed: Placed,
}

/// The solid bodies of a scene. Characters are left out: a capsule does not
/// follow anybody's shape.
pub fn hulls(p: &Project, physics: &Physics) -> Vec<Hull> {
    let of = |e: &world::Entity| {
        let body = e.components.body.as_ref().filter(|b| b.enabled && !b.sensor && b.kind != BodyKind::Kinematic)?;
        let pose = physics.pose(&e.id)?;
        let solid = solid(&body.shape)?;
        let place = DAffine3::from_rotation_translation(DQuat::from_array(pose.rotation.map(f64::from)).normalize(), DVec3::from(pose.translation.map(f64::from)));
        Some(Hull { id: e.id.clone(), placed: Placed { shape: Arc::new(Shape::new(&solid)), place } })
    };
    p.scene.entities.par_iter().filter_map(of).collect()
}
fn solid(shape: &Collider) -> Option<Solid> {
    let three = |v: &[f32; 3]| DVec3::from(v.map(f64::from));
    // A round one that stands along its axis, moved to where it is.
    let along = |op: Op, center: &[f32; 3], axis: &[f32; 3]| {
        let mut s = shapes::build(&op).ok()?;
        s.transform(DAffine3::from_rotation_translation(DQuat::from_rotation_arc(DVec3::Y, three(axis).normalize_or(DVec3::Y)), three(center)));
        Some(s)
    };
    let soup = |vertices: &[[f32; 3]], triangles: &[[u16; 3]]| {
        let mut s = Solid::default();
        let skin = s.surface(Surface::new("collider", SurfaceKind::Free));
        s.points = vertices.iter().map(three).collect();
        triangles.iter().for_each(|t| s.triangle(t.map(u32::from), skin));
        Some(s)
    };
    let (r, h) = (|r: &f32| f64::from(*r), |h: &f32| 2. * f64::from(*h));
    match shape {
        Collider::Box { half_extents } => shapes::build(&Op::Box { size: (three(half_extents) * 2.).to_array().into(), round: 0., segments: None }).ok(),
        Collider::Sphere { radius } => shapes::build(&Op::Sphere { radius: r(radius), segments: Some(32) }).ok(),
        Collider::Capsule { radius, half_height } => shapes::build(&Op::Capsule { radius: r(radius), height: h(half_height) + 2. * r(radius), axis: Axis::Y, segments: Some(32) }).ok(),
        Collider::Cylinder { radius, half_height, center, axis } => along(Op::Cylinder { radius: r(radius), top: None, height: h(half_height), axis: Axis::Y, segments: Some(32) }, center, axis),
        Collider::Cone { radius, half_height, center, axis } => along(Op::Cylinder { radius: r(radius), top: Some(0.), height: h(half_height), axis: Axis::Y, segments: Some(32) }, center, axis),
        Collider::Convex { vertices, triangles } | Collider::Mesh { vertices, triangles } => soup(vertices, triangles),
        Collider::Compound { parts } => {
            let mut all = Solid::default();
            parts.iter().filter_map(solid).for_each(|s| all.append(&s));
            (!all.is_empty()).then_some(all)
        }
    }
}

fn far(m: f64) -> String {
    if m < FAR { length(m) } else { format!("{} or more", length(m)) }
}

/// Lamps whose light goes nowhere.
pub fn lamps(scene: &Scene, ground: &(dyn Fn(f64, f64) -> Option<f64> + Sync)) -> Vec<Finding> {
    let dark: Vec<Option<&Placed>> = scene.things.iter().map(|t| (!t.clear && t.shades).then_some(&t.placed)).collect();
    let one = |l: &super::gather::Bulb| {
        let who = |more: Option<usize>| std::iter::once(l.who.clone()).chain(more.map(|i| who(&scene.things[i]))).collect();
        let at = DVec3::from(l.who.at);
        Some(match lamp(at, l.beam, l.radius, &dark, ground)? {
            Lamp::Inside(i, deep) => {
                let text = format!("The lamp `{}` stands {} inside `{}`, and no light gets out.", l.who.id, length(deep), scene.things[i].id);
                finding(Kind::Dark, who(Some(i)), deep, at, text, "Move it out, or set castsShadow: false on what is around it.")
            }
            Lamp::Blocked(i, share) => {
                let text = format!("{:.0} % of the light of `{}` ends within 5 cm, at `{}`.", share * 100., l.who.id, scene.things[i].id);
                finding(Kind::Dark, who(Some(i)), 0., at, text, "Move it away from there, or set castsShadow: false on it.")
            }
            Lamp::Idle => {
                let text = format!("Nothing is within {} of the lamp `{}`, where its light ends.", length(l.radius), l.who.id);
                finding(Kind::Dark, who(None), 0., at, text, "Raise its radius, or remove it.")
            }
        })
    };
    scene.lamps.par_iter().filter_map(one).collect()
}

/// Colliders that stand out of what is drawn, or fall short of it.
pub fn colliders(scene: &Scene, world: &World) -> Vec<Finding> {
    let drawn: Vec<&Placed> = scene.things.iter().map(|t| &t.placed).collect();
    let hulls: Vec<&Placed> = world.hulls.iter().map(|h| &h.placed).collect();
    let mut own: BTreeMap<&str, Vec<&Thing>> = BTreeMap::new();
    scene.things.iter().filter(|t| !t.skinned).for_each(|t| own.entry(t.id.as_str()).or_default().push(t));
    // Nobody gets to what is in the ground, or far above it.
    let off = |p: DVec3| (world.ground)(p.x, p.z).is_some_and(|h| p.y < h || p.y > h + REACH);
    let one = |h: &Hull| {
        // Many games give a wall its collider in an entity of its own.
        let things = own.get(h.id.as_str()).map_or(&[][..], Vec::as_slice);
        let whose = things.first().map_or_else(|| Who { id: h.id.clone(), what: "body".into(), at: h.placed.place.translation.to_array() }, |t| who(t));
        let air = outside(&h.placed, &drawn, FAR, &off);
        let short = things.iter().map(|t| outside(&t.placed, &hulls, FAR, &off)).max_by(|a, b| a.worst.total_cmp(&b.worst)).unwrap_or_default();
        let (side, text) = if air.worst >= short.worst {
            (air, format!("The collider of `{}` stands up to {} outside of what is drawn, {} on average. A player bumps into nothing there.", h.id, far(air.worst), length(air.mean)))
        } else {
            (short, format!("`{}` is drawn up to {} outside of any collider, {} on average. A player walks into it there.", h.id, far(short.worst), length(short.mean)))
        };
        let Side { worst, at, .. } = side;
        let size = h.placed.shape.bounds.map(|b| (b.size() * 100.).round());
        (worst > ROUGH).then(|| (format!("{} {size:?}", whose.what), finding(Kind::Collider, vec![whose], worst, at, text, "Fit it with model.build, or geometry.fit for an imported model.")))
    };
    let found: Vec<(String, Finding)> = world.hulls.par_iter().filter_map(one).collect();
    // A fence of twenty equal pieces is one thing to look at.
    let mut by: BTreeMap<String, (Finding, usize)> = BTreeMap::new();
    for (key, f) in found {
        let new = f.mm;
        match by.get_mut(&key) {
            Some((old, n)) => {
                *n += 1;
                if new > old.mm {
                    *old = f;
                }
            }
            None => drop(by.insert(key, (f, 0))),
        }
    }
    let more = |(mut f, n): (Finding, usize)| {
        if n > 0 {
            f.message += &format!(" {n} more `{}` have the same collider.", f.who[0].what);
        }
        f
    };
    by.into_values().map(more).collect()
}

/// Pictures that are pulled or have no coordinates. Once for each model.
pub fn pictures(scene: &Scene) -> Vec<Finding> {
    let mut by: BTreeMap<&str, (&Thing, &Skin, usize)> = BTreeMap::new();
    for (t, s) in skins(scene) {
        by.entry(&t.what).or_insert((t, s, 0)).2 += 1;
    }
    let one = |(t, s, n): (&Thing, &Skin, usize)| {
        let places = if n > 1 { format!(" It stands in {n} places.") } else { String::new() };
        let (text, hint) = if s.bare > 0.02 {
            let text = format!("{:.0} % of the textured surface of `{}` has no texture coordinates, so it shows a single texel.{places}", s.bare * 100., t.id);
            (text, "Lay it out with model.bake, or in the program that made it.")
        } else if s.pulled > 0.2 {
            let text = format!("The picture on {:.0} % of the surface of `{}` is pulled to more than {PULLED:.0} times its length.{places}", s.pulled * 100., t.id);
            (text, "Lay it out again with model.bake and uv: \"new\".")
        } else {
            return None;
        };
        Some(finding(Kind::Texture, vec![who(t)], 0., middle(t), text, hint))
    };
    by.into_values().filter_map(one).collect()
}
/// Pictures that are much coarser than those of solid things right beside.
pub fn coarse(scene: &Scene) -> Vec<Finding> {
    let list: Vec<(&Thing, f64)> = skins(scene).filter_map(|(t, s)| Some((t, s.texels? / t.size.determinant().abs().cbrt().max(1e-9)))).collect();
    let mut out: BTreeMap<&str, (Finding, f64)> = BTreeMap::new();
    for (t, fine) in &list {
        let Some(own) = t.placed.bounds() else { continue };
        let beside = |o: &Thing| o.what != t.what && o.placed.shape.solid() && o.placed.bounds().is_some_and(|b| apart(own, b) < 1.);
        let mut around: Vec<f64> = list.iter().filter(|(o, _)| beside(o)).map(|o| o.1).collect();
        around.sort_by(f64::total_cmp);
        let Some(usual) = around.get(around.len() / 2).copied().filter(|_| around.len() >= 3) else { continue };
        let times = usual / fine;
        if times > COARSE && out.get(t.what.as_str()).is_none_or(|o| o.1 < times) {
            let text = format!("`{}` has {fine:.0} texels for a metre, and what stands beside it {usual:.0}.", t.id);
            let hint = "If a player comes close, give it larger maps or let its picture repeat more often.";
            out.insert(&t.what, (finding(Kind::Coarse, vec![who(t)], 0., middle(t), text, hint), times));
        }
    }
    out.into_values().map(|o| o.0).collect()
}
fn skins(scene: &Scene) -> impl Iterator<Item = (&Thing, &Skin)> {
    scene.things.iter().filter_map(|t| Some((t, t.skin.as_deref()?)))
}
fn middle(t: &Thing) -> DVec3 {
    t.placed.bounds().map_or(t.placed.place.translation, |b| (b.min + b.max) * 0.5)
}
/// Pulled this many times as long as wide, a picture turns into streaks.
pub const PULLED: f64 = 8.;
/// This many times fewer texels than the neighbours have catch the eye.
const COARSE: f64 = 8.;
