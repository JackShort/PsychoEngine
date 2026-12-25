//! Closed shapes with known answers, for the tests of shading and pictures.
use crate::kernel::{
    model::{Model, Part},
    solid::{Solid, Surface, SurfaceKind, WELD},
};
use glam::DVec3;
use std::{f64::consts::TAU, sync::Arc};

/// Turn an outline of `[radius, height]` around Y. The outline runs from the
/// bottom of the axis to its top. `names` holds one surface for each step.
pub fn turned(outline: &[[f64; 2]], names: &[(&str, SurfaceKind)], segments: u32) -> Solid {
    let mut s = Solid::default();
    for i in 0..segments {
        let a = f64::from(i) / f64::from(segments) * TAU;
        for p in outline {
            s.point(DVec3::new(p[0] * libm::cos(a), p[1], -p[0] * libm::sin(a)));
        }
    }
    let n = outline.len() as u32;
    for (k, (name, kind)) in names.iter().enumerate() {
        let surface = s
            .surfaces
            .iter()
            .position(|x| x.name == *name)
            .map_or_else(|| s.surface(Surface::new(*name, *kind)), |i| i as u32);
        let k = k as u32;
        for i in 0..segments {
            let (a, b) = (i * n + k, (i + 1) % segments * n + k);
            s.fan(&[a, b, b + 1, a + 1], surface);
        }
    }
    s.weld(WELD);
    s
}
pub fn cylinder(radius: f64, height: f64, segments: u32) -> Solid {
    let h = height / 2.;
    turned(
        &[[0., -h], [radius, -h], [radius, h], [0., h]],
        &[("bottom", SurfaceKind::Flat), ("side", SurfaceKind::Curved), ("top", SurfaceKind::Flat)],
        segments,
    )
}
pub fn sphere(radius: f64, segments: u32) -> Solid {
    let rings = segments / 2;
    let outline: Vec<[f64; 2]> = (0..=rings)
        .map(|i| f64::from(i) / f64::from(rings) * TAU / 2.)
        .map(|a| [radius * libm::sin(a), -radius * libm::cos(a)])
        .collect();
    turned(&outline, &vec![("skin", SurfaceKind::Curved); rings as usize], segments)
}
/// A box with rounded edges and corners. Zero radius gives a plain box.
pub fn block(size: DVec3, radius: f64, steps: u32) -> Solid {
    let mut s = Solid::default();
    let core = size / 2. - radius;
    let rounds = radius > 0.;
    // Rows across a face: the lower bevel, the flat, then the upper bevel.
    let rows: Vec<(f64, f64)> = if rounds {
        let step = |i: u32| libm::tan(f64::from(i) / f64::from(steps) * TAU / 8.);
        (0..=steps).rev().map(|i| (-1., -step(i))).chain((0..=steps).map(|i| (1., step(i)))).collect()
    } else {
        vec![(-1., 0.), (1., 0.)]
    };
    let n = rows.len() as u32;
    let faces = [
        ("right", DVec3::X, DVec3::Y),
        ("left", -DVec3::X, DVec3::Z),
        ("top", DVec3::Y, DVec3::Z),
        ("bottom", -DVec3::Y, DVec3::X),
        ("back", DVec3::Z, DVec3::X),
        ("front", -DVec3::Z, DVec3::Y),
    ];
    let bevel = rounds.then(|| s.surface(Surface::new("edge", SurfaceKind::Bevel)));
    for (name, out, u) in faces {
        let v = out.cross(u);
        let flat = s.surface(Surface::new(name, SurfaceKind::Flat));
        let start = s.points.len() as u32;
        for (cv, tv) in &rows {
            for (cu, tu) in &rows {
                let corner = (out + u * *cu + v * *cv) * core;
                s.point(corner + (out + u * *tu + v * *tv).normalize() * radius);
            }
        }
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let middle = n / 2 - 1;
                let surface = if i == middle && j == middle { flat } else { bevel.unwrap_or(flat) };
                let a = start + j * n + i;
                s.fan(&[a, a + 1, a + n + 1, a + n], surface);
            }
        }
    }
    s.weld(WELD);
    s
}
pub fn part(name: &str, solid: Solid, origin: DVec3) -> Part {
    Part {
        name: name.into(),
        parent: None,
        origin,
        solid: Arc::new(solid),
        material: None,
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
pub fn model(parts: Vec<Part>) -> Model {
    Model { parts, ..Model::default() }
}

#[test]
fn the_samples_are_closed_and_have_their_volume() {
    let pi = TAU / 2.;
    let near = |s: Solid, v: f64| {
        assert!(s.closure().is_closed(), "{:?}", s.closure());
        assert!((s.volume() / v - 1.).abs() < 0.01, "{} is not {v}", s.volume());
    };
    near(cylinder(1., 2., 64), pi * 2.);
    near(sphere(1., 96), pi * 4. / 3.);
    near(block(DVec3::new(1., 2., 3.), 0., 0), 6.);
    let (r, c) = (0.1, DVec3::new(0.8, 1.8, 2.8));
    let faces = 2. * r * (c.x * c.y + c.y * c.z + c.z * c.x);
    let rods = pi * r * r * (c.x + c.y + c.z);
    near(block(DVec3::new(1., 2., 3.), r, 6), c.x * c.y * c.z + faces + rods + pi * 4. / 3. * r * r * r);
}
