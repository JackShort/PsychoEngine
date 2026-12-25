//! Single measurements for `model.inspect`: distance between parts, a cut
//! through the model, wall thickness and a table of parts.
use super::{
    depth::{self, Ask},
    parts::{self, Stats},
    rest::{self, Contacts},
    scene::Scene,
    text::{length, point},
    whole,
};
use crate::kernel::{
    fault::{Fault, Result, nearest},
    model::Model,
    solid::basis,
};
use glam::DVec3;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Joint values in radians or metres, by part name.
pub type Pose = BTreeMap<String, f64>;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Distance {
    /// Zero when the parts touch or overlap.
    pub distance: f64,
    pub from: [f64; 3],
    pub to: [f64; 3],
    /// How far they reach into each other, when they do.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<f64>,
    pub message: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    /// The two directions that `points` count along, and the plane's origin.
    pub origin: [f64; 3],
    pub u: [f64; 3],
    pub v: [f64; 3],
    pub parts: Vec<Outline>,
    /// Sum over parts in square metres.
    pub area: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outline {
    pub part: String,
    pub area: f64,
    /// Smallest and largest `[u, v]`.
    pub bounds: [[f64; 2]; 2],
    /// Closed loops. Holes run clockwise and have a negative area.
    pub loops: Vec<Loop>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loop {
    pub area: f64,
    pub points: Vec<[f64; 2]>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thickness {
    /// The surface point nearest to the one asked for, in model space.
    pub at: [f64; 3],
    pub normal: [f64; 3],
    pub surface: String,
    /// From there straight through to the next surface of the same part.
    pub thickness: f64,
    pub opposite: String,
}

fn index(model: &Model, name: &str) -> Result<usize> {
    model.find(name).ok_or_else(|| {
        let all: Vec<&str> = model.parts.iter().map(|p| p.name.as_str()).collect();
        let hint = nearest(name, all.iter().copied()).map(|n| format!("Use `{n}`."));
        Fault::new("unknown_part", format!("No part is named `{name}`. Parts are: {}.", all.join(", ")))
            .fix(hint.unwrap_or_else(|| "Use one of the listed names.".into()))
    })
}
fn tidy(p: DVec3) -> [f64; 3] {
    p.to_array().map(|x| (x * 1e6).round() / 1e6 + 0.)
}

/// How far apart two parts are, or how deep in each other.
pub fn distance(model: &Model, a: &str, b: &str, pose: &Pose) -> Result<Distance> {
    let (i, j) = (index(model, a)?, index(model, b)?);
    if i == j {
        return Err(Fault::new("same_part", format!("`{a}` was given twice.")).fix("Name two different parts."));
    }
    let bodies = [i, j].map(|k| super::body::Body::new(&model.parts[k].solid));
    let world = model.world(pose);
    let place = Scene::place(&world, i, j);
    let to = |p: DVec3| world[i].transform_point3(p);
    let Some(gap) = bodies[0].gap(&bodies[1], &place, f64::INFINITY) else {
        return Err(Fault::new("part_empty", format!("`{a}` or `{b}` has no geometry to measure.")));
    };
    let slack = 1e-5;
    let deep = (bodies[0].closed && bodies[1].closed)
        .then(|| {
            let ask = Ask { slack, enough: f64::INFINITY, thorough: true, skip: None };
            depth::depth(&bodies[0], &bodies[1], &place, &ask)
        })
        .flatten();
    let (message, from, end, apart) = match deep {
        Some(d) => (format!("`{a}` and `{b}` overlap by {}.", length(d.depth)), d.at, d.at, 0.),
        None if gap.distance < slack => (format!("`{a}` touches `{b}`."), gap.from, gap.to, 0.),
        None => {
            let way = to(gap.to) - to(gap.from);
            (format!("`{a}` is {} from `{b}`. Moving `{a}` by {} closes the gap.", length(gap.distance), point(way)), gap.from, gap.to, gap.distance)
        }
    };
    Ok(Distance { distance: apart, from: tidy(to(from)), to: tidy(to(end)), depth: deep.map(|d| d.depth), message })
}

/// Cut every part by a plane. An empty list means the plane misses them all.
pub fn section(model: &Model, at: DVec3, normal: DVec3, pose: &Pose) -> Result<Section> {
    let n = normal.try_normalize().filter(|n| n.is_finite()).ok_or_else(|| {
        Fault::new("bad_normal", "The normal of a section has no length.").fix("Use [0, 1, 0] for a level cut.")
    })?;
    // Seen from the side the normal points to.
    let m = basis(n);
    let (u, v) = (m.z_axis, m.x_axis);
    let world = model.world(pose);
    let mut parts = vec![];
    for (p, w) in model.parts.iter().zip(&world) {
        let points: Vec<DVec3> = p.solid.points.iter().map(|&x| w.transform_point3(x) - at).collect();
        let side: Vec<f64> = points.iter().map(|x| x.dot(n)).collect();
        // A corner exactly on the plane counts as above it, always, so every
        // triangle is crossed by none or two of its edges and loops close.
        let above = |i: u32| side[i as usize] >= 0.;
        let mut next: BTreeMap<(u32, u32), (u32, u32)> = BTreeMap::new();
        for t in &p.solid.triangles {
            let (mut enter, mut leave) = (None, None);
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let key = (a.min(b), a.max(b));
                match (above(a), above(b)) {
                    (true, false) => enter = Some(key),
                    (false, true) => leave = Some(key),
                    _ => {}
                }
            }
            if let (Some(a), Some(b)) = (enter, leave) {
                next.insert(a, b);
            }
        }
        let place = |(a, b): (u32, u32)| {
            let (s, t) = (side[a as usize], side[b as usize]);
            let x = points[a as usize].lerp(points[b as usize], s / (s - t));
            [x.dot(u), x.dot(v)]
        };
        let mut loops: Vec<Loop> = vec![];
        while let Some((&start, _)) = next.iter().next() {
            let mut points: Vec<[f64; 2]> = vec![];
            let mut key = start;
            while let Some(to) = next.remove(&key) {
                let q = place(key);
                if points.last().is_none_or(|p| (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-9) {
                    points.push(q);
                }
                key = to;
            }
            let points = straighten(points);
            let area = (0..points.len())
                .map(|i| {
                    let (a, b) = (points[i], points[(i + 1) % points.len()]);
                    a[0] * b[1] - b[0] * a[1]
                })
                .sum::<f64>()
                * 0.5;
            if points.len() > 2 && area.abs() > 1e-12 {
                loops.push(Loop { area, points });
            }
        }
        if loops.is_empty() {
            continue;
        }
        let all = || loops.iter().flat_map(|l| &l.points);
        let edge = |k: usize, f: fn(f64, f64) -> f64, from: f64| all().map(|p| p[k]).fold(from, f);
        let (lo, hi) = (f64::INFINITY, f64::NEG_INFINITY);
        parts.push(Outline {
            part: p.name.clone(),
            area: loops.iter().map(|l| l.area).sum(),
            bounds: [
                [edge(0, f64::min, lo), edge(1, f64::min, lo)],
                [edge(0, f64::max, hi), edge(1, f64::max, hi)],
            ],
            loops,
        });
    }
    Ok(Section { origin: tidy(at), u: tidy(u), v: tidy(v), area: parts.iter().map(|p| p.area).sum(), parts })
}
/// Drop points in the middle of straight runs.
fn straighten(points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    let n = points.len();
    (0..n)
        .filter(|&i| {
            let (a, b, c) = (points[(i + n - 1) % n], points[i], points[(i + 1) % n]);
            let (p, q) = ([b[0] - a[0], b[1] - a[1]], [c[0] - b[0], c[1] - b[1]]);
            let long = p[0].hypot(p[1]) * q[0].hypot(q[1]);
            (p[0] * q[1] - p[1] * q[0]).abs() > 1e-9 * long || p[0] * q[0] + p[1] * q[1] < 0.
        })
        .map(|i| points[i])
        .collect()
}

/// How thick a part is at the surface point nearest to `at`, in model space.
pub fn thickness(model: &Model, part: &str, at: DVec3) -> Result<Thickness> {
    let i = index(model, part)?;
    let solid = &model.parts[i].solid;
    let body = super::body::Body::new(solid);
    let world = model.world(&Pose::new())[i];
    let name = |t: u32| solid.surfaces[solid.owner[t as usize] as usize].name.clone();
    let near = body
        .nearest(world.inverse().transform_point3(at), f64::INFINITY)
        .ok_or_else(|| Fault::new("part_empty", format!("`{part}` has no geometry to measure.")))?;
    let n = body.normals[near.triangle as usize];
    let hit = body.ray(near.point, -n, 1e-7, f64::INFINITY).ok_or_else(|| {
        Fault::new("part_open", format!("`{part}` has no surface behind this point, so it is not closed."))
            .fix("Run the checks first. They show where it is open.")
    })?;
    Ok(Thickness {
        at: tidy(world.transform_point3(near.point)),
        normal: tidy(world.transform_vector3(n)),
        surface: name(near.triangle),
        thickness: hit.distance,
        opposite: name(hit.triangle),
    })
}

/// One row for each part. `check` returns the same rows.
pub fn table(model: &Model) -> Value {
    let scene = Scene::new(model);
    rows(&scene, &parts::measure(&scene), &rest::contacts(&scene))
}
pub(super) fn rows(scene: &Scene, stats: &[Stats], contacts: &Contacts) -> Value {
    let short = |x: f64| (x * 1e5).round() / 1e5 + 0.;
    let triple = |p: DVec3| p.to_array().map(short);
    let row = |i: usize| {
        let (part, item, s) = (scene.part(i), &scene.items[i], &stats[i]);
        let touches: Vec<&str> = contacts
            .pairs
            .iter()
            .filter(|c| c.has(i) && c.touching(scene))
            .map(|c| scene.name(if c.parts[0] == i { c.parts[1] } else { c.parts[0] }))
            .collect();
        let mut materials: Vec<&str> = part
            .solid
            .surfaces
            .iter()
            .filter_map(|x| scene.model.materials.get(x.material.or(part.material)? as usize))
            .map(|m| m.name.as_str())
            .collect();
        materials.sort_unstable();
        materials.dedup();
        let mut row = json!({
            "name": part.name,
            "size": item.bounds.map(|b| triple(b.size())),
            "center": item.bounds.map(|b| triple(b.center())),
            "volume": (s.volume * 1e9).round() / 1e9,
            "massCenter": triple(whole::mass(scene, i).1),
            "triangles": part.solid.triangles.len(),
            "touching": touches,
        });
        // Only what differs from the usual, to keep the table short.
        let mut set = |key: &str, value: Value| {
            row[key] = value;
        };
        if let Some(p) = part.parent {
            set("parent", json!(scene.name(p)));
        }
        if let Some(j) = &part.joint {
            set("joint", json!(j.kind));
        }
        if !materials.is_empty() {
            set("materials", json!(materials));
        }
        if !item.body.closed {
            set("closed", json!(false));
        }
        if item.body.shells > 1 {
            set("shells", json!(item.body.shells));
        }
        if let Some(w) = s.wall {
            set("thinnest", json!(short(w.thickness)));
        }
        row
    };
    Value::Array((0..scene.items.len()).map(row).collect())
}
