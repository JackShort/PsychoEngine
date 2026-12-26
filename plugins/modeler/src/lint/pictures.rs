//! Drawings of two things where they meet: from outside, and cut open.
use crate::kernel::{
    doc::Material,
    lint::Shape,
    model::{Model, Part},
    preview::{At, Close, Lens, Picture, Shot, sheet},
    solid::{Solid, Surface, SurfaceKind},
};
use anyhow::Result;
use glam::{DAffine3, DVec3};
use serde_json::json;
use std::sync::Arc;

pub struct Spot<'a> {
    /// In the world.
    pub shapes: [(&'a Shape, DAffine3); 2],
    pub at: DVec3,
    pub depth: f64,
    pub label: String,
}

fn again(shape: &Shape, place: &DAffine3, material: u32) -> Solid {
    let mut out = Solid::default();
    let s = out.surface(Surface { material: Some(material), ..Surface::new("skin", SurfaceKind::Free) });
    for body in shape.shells.iter().map(|s| &s.body).chain([&shape.sheets]) {
        let first = out.points.len() as u32;
        out.points.extend(body.points.iter().map(|p| place.transform_point3(*p)));
        body.triangles.iter().for_each(|t| out.triangle(t.map(|i| i + first), s));
    }
    out
}

/// Two tiles: from outside and cut open. The first thing is red and the
/// second blue.
pub fn draw(spot: &Spot, tile: u32) -> Result<Picture> {
    let paint = |name: &str, color: &str| Material { name: name.into(), settings: json!({"color":color}).as_object().cloned().unwrap_or_default(), ..Material::default() };
    let mut model = Model { materials: vec![paint("first", "#c8412f"), paint("second", "#4a7fb5")], ..Model::default() };
    // Far from the origin a picture is as sharp as near it.
    let home = DAffine3::from_translation(-spot.at);
    for (k, (shape, place)) in spot.shapes.iter().enumerate() {
        model.parts.push(part(format!("thing_{k}"), again(shape, &(home * *place), k as u32)));
    }
    let small = spot.shapes.iter().filter_map(|(s, _)| s.bounds).map(|b| b.size().length()).fold(f64::MAX, f64::min);
    let wide = (small * 1.3).clamp(0.05, 3.).max(spot.depth * 4.);
    let [azimuth, elevation] = open(spot, wide);
    let close = Some(Close { at: At::Point([0.; 3]), size: Some(wide) });
    // Cut across the way that the first view looks.
    let (normal, side) = if azimuth.to_radians().sin().abs() > 0.7 { ([1., 0., 0.], Lens::Right) } else { ([0., 0., -1.], Lens::Front) };
    let shots = [
        Shot { lens: Lens::Orbit { azimuth, elevation }, close: close.clone(), label: spot.label.clone(), ..Shot::default() },
        Shot { lens: side, close, section: Some(([0.; 3], normal)), label: format!("cut, {:.1} mm, {wide:.2} m wide", spot.depth * 1e3), ..Shot::default() },
    ];
    Ok(sheet(&model, &shots, [tile, tile], &[])?)
}
fn part(name: String, solid: Solid) -> Part {
    Part {
        name,
        parent: None,
        origin: DVec3::ZERO,
        solid: Arc::new(solid),
        material: None,
        mass: None,
        joint: None,
        reach: None,
        sockets: vec![],
        decals: vec![],
        pelts: vec![],
        colliders: vec![],
        touches: vec![],
        digest: String::new(),
    }
}

/// The direction from which the place is hidden least.
fn open(spot: &Spot, wide: f64) -> [f64; 2] {
    let mut best = ([35., 25.], f64::MIN);
    for elevation in [25., 50., 5., -20.] {
        for k in 0..12 {
            let azimuth = 35. + f64::from(k) * 30.;
            let (a, e) = (f64::to_radians(azimuth), f64::to_radians(elevation));
            let way = DVec3::new(a.sin() * e.cos(), e.sin(), -a.cos() * e.cos());
            // How much lies over it on that side.
            let from = spot.at + way * wide * 2.;
            let first = spot.shapes.iter().filter_map(|(shape, place)| {
                let back = place.inverse();
                let (o, d) = (back.transform_point3(from), back.transform_vector3(-way));
                shape.shells.iter().filter_map(|s| s.body.ray(o, d, 0., wide * 2.)).map(|h| h.distance).reduce(f64::min)
            });
            let clear = first.fold(wide * 2., f64::min) - f64::from(k) * 1e-6;
            if clear > best.1 + 1e-3 * wide {
                best = ([azimuth, elevation], clear);
            }
        }
    }
    best.0
}
