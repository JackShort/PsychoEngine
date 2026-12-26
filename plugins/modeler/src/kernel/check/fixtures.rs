//! Small shapes and models for the tests, independent of the other modules.
use crate::kernel::{
    doc::JointKind,
    model::{Joint, Model, Part},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::{DAffine3, DVec3};
use std::sync::Arc;

pub fn block(size: [f64; 3], at: [f64; 3]) -> Solid {
    let (h, c) = (DVec3::from(size) * 0.5, DVec3::from(at));
    let mut s = Solid::default();
    for i in 0..8 {
        let sign = |bit: i32| if i & bit > 0 { 1. } else { -1. };
        s.point(c + h * DVec3::new(sign(1), sign(2), sign(4)));
    }
    for (name, q) in [
        ("right", [1, 3, 7, 5]),
        ("left", [0, 4, 6, 2]),
        ("top", [2, 6, 7, 3]),
        ("bottom", [0, 1, 5, 4]),
        ("back", [4, 5, 7, 6]),
        ("front", [0, 2, 3, 1]),
    ] {
        let side = s.surface(Surface::new(name, SurfaceKind::Flat));
        s.fan(&q, side);
    }
    s
}
/// Upright, with fans on both caps.
pub fn rod(radius: f64, height: f64, sides: u32, at: [f64; 3]) -> Solid {
    let c = DVec3::from(at);
    let mut s = Solid::default();
    let names = [("side", SurfaceKind::Curved), ("top", SurfaceKind::Flat), ("bottom", SurfaceKind::Flat)];
    let [side, top, bottom] = names.map(|(n, k)| s.surface(Surface::new(n, k)));
    for y in [-0.5, 0.5] {
        for i in 0..sides {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(sides);
            s.point(c + DVec3::new(a.cos() * radius, y * height, -a.sin() * radius));
        }
    }
    for i in 0..sides {
        let j = (i + 1) % sides;
        s.fan(&[i, j, j + sides, i + sides], side);
    }
    let ring: Vec<u32> = (0..sides).collect();
    s.fan(&ring.iter().rev().copied().collect::<Vec<_>>(), bottom);
    s.fan(&ring.iter().map(|i| i + sides).collect::<Vec<_>>(), top);
    s
}
/// An upright tube, open at both ends.
pub fn pipe(outer: f64, inner: f64, height: f64, sides: u32, at: [f64; 3]) -> Solid {
    let c = DVec3::from(at);
    let mut s = Solid::default();
    let names = [("side", SurfaceKind::Curved), ("bore", SurfaceKind::Curved), ("top", SurfaceKind::Flat), ("bottom", SurfaceKind::Flat)];
    let [side, bore, top, bottom] = names.map(|(n, k)| s.surface(Surface::new(n, k)));
    for (r, y) in [(outer, -0.5), (outer, 0.5), (inner, -0.5), (inner, 0.5)] {
        for i in 0..sides {
            let a = std::f64::consts::TAU * f64::from(i) / f64::from(sides);
            s.point(c + DVec3::new(a.cos() * r, y * height, -a.sin() * r));
        }
    }
    for i in 0..sides {
        let j = (i + 1) % sides;
        let ring = |k: u32| [i + k * sides, j + k * sides];
        let ([a, b], [c, d], [e, f], [g, h]) = (ring(0), ring(1), ring(2), ring(3));
        s.fan(&[a, b, d, c], side);
        s.fan(&[f, e, g, h], bore);
        s.fan(&[c, d, h, g], top);
        s.fan(&[b, a, e, f], bottom);
    }
    s
}
/// Lay an upright shape along another axis.
pub fn laid(mut s: Solid, axis: DVec3) -> Solid {
    s.transform(DAffine3::from_mat3(crate::kernel::solid::basis(axis)));
    s
}
pub fn both(mut a: Solid, b: &Solid) -> Solid {
    a.append(b);
    a
}

pub fn part(name: &str, solid: Solid) -> Part {
    Part {
        name: name.into(),
        parent: None,
        origin: DVec3::ZERO,
        solid: Arc::new(solid),
        material: Some(0),
        joint: None,
        reach: None,
        sockets: vec![],
        decals: vec![],
        pelts: vec![],
        colliders: vec![],
        touches: vec![],
        mass: None,
        digest: String::new(),
    }
}
/// `solid` is given in model space. The part's origin becomes `pivot`, which
/// is right for children of an unmoved root.
pub fn jointed(name: &str, mut solid: Solid, kind: JointKind, axis: DVec3, pivot: [f64; 3], limits: [f64; 2]) -> Part {
    let pivot = DVec3::from(pivot);
    solid.transform(DAffine3::from_translation(-pivot));
    let turn = |x: f64| if kind == JointKind::Slider { x } else { x.to_radians() };
    Part {
        parent: Some(0),
        origin: pivot,
        joint: Some(Joint { kind, axis, limits: Some(limits.map(turn)), pitch: 0., follows: None, physics: Default::default() }),
        ..part(name, solid)
    }
}
pub fn model(parts: Vec<Part>) -> Model {
    let material = |name: &str| crate::kernel::doc::Material { name: name.into(), ..Default::default() };
    Model { parts, materials: vec![material("wood"), material("metal")], ..Model::default() }
}
