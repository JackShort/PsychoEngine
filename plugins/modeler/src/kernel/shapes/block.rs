//! Solids with flat faces.
use super::skin::quad;
use crate::kernel::{
    doc::Point3,
    fault::{Fault, Result},
    profile::{TOLERANCE, circle_count, count, not_negative, positive, show, show_most, slight},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use std::f64::consts::FRAC_PI_2;

const SIDES: [&str; 6] = ["left", "right", "bottom", "top", "front", "back"];

fn sizes(size: Point3) -> Result<DVec3> {
    for (i, x) in size.into_iter().enumerate() {
        positive(&format!("size[{i}]"), x)?;
    }
    Ok(DVec3::from_array(size) * 0.5)
}

/// A flat face, turned so that it looks along `out`.
fn face(s: &mut Solid, corners: [DVec3; 4], out: DVec3, surface: u32) {
    let [a, b, c, d] = corners;
    let ids = if (c - a).cross(d - b).dot(out) > 0. { [a, b, c, d] } else { [d, c, b, a] }.map(|p| s.point(p));
    quad(s, ids, surface);
}

pub fn cuboid(size: Point3, round: f64, segments: Option<u32>) -> Result<Solid> {
    let half = sizes(size)?;
    let round = slight("round", round)?;
    count("segments", segments, 1, 64)?;
    let most = half.min_element();
    if round > most * (1. + 1e-9) {
        return Err(Fault::new(
            "round_too_big",
            format!("`round` is {}. The largest that fits is {}, half the shortest side.", show(round), show_most(most)),
        )
        .fix(format!("`round: {}`", show_most(most))));
    }
    let r = round.min(most);
    let flat = half - r;
    let mut s = Solid::default();
    for name in SIDES {
        s.surface(Surface::new(name, SurfaceKind::Flat));
    }
    // Each side is a rectangle of the flat part.
    for (k, axis) in DVec3::AXES.into_iter().enumerate() {
        let (u, v) = (DVec3::AXES[(k + 1) % 3] * flat, DVec3::AXES[(k + 2) % 3] * flat);
        for (i, sign) in [-1., 1.].into_iter().enumerate() {
            let c = axis * half * sign;
            face(&mut s, [c - u - v, c + u - v, c + u + v, c - u + v], axis * sign, (k * 2 + i) as u32);
        }
    }
    if r == 0. {
        return Ok(s);
    }
    let o = s.surface(Surface::new("round", SurfaceKind::Bevel));
    let m = segments.unwrap_or_else(|| circle_count(r, TOLERANCE) / 4) as usize;
    let sines: Vec<f64> = (0..=m)
        .map(|i| if i == m { 1. } else { libm::sin(FRAC_PI_2 * i as f64 / m as f64) })
        .collect();
    // Even steps along the three edges of an eighth of a sphere, blended
    // evenly inside. Exactly the arcs of the edges beside it.
    let ball = |i: usize, j: usize| DVec3::new(sines[i], sines[j], sines[m - i - j]).normalize();
    for sign in (0..8).map(|k| DVec3::new([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2])) {
        let at = |i: usize, j: usize| (flat + ball(i, j) * r) * sign;
        let mut put = |t: [DVec3; 3]| {
            let up = (t[1] - t[0]).cross(t[2] - t[0]).dot(sign) > 0.;
            let ids = if up { t } else { [t[0], t[2], t[1]] }.map(|p| s.point(p));
            s.triangle(ids, o);
        };
        for i in 0..m {
            for j in 0..m - i {
                put([at(i, j), at(i + 1, j), at(i, j + 1)]);
                if i + j + 1 < m {
                    put([at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]);
                }
            }
        }
    }
    for k in 0..3 {
        let (u, v) = ((k + 1) % 3, (k + 2) % 3);
        for (a, b) in [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
            let at = |i: usize, end: f64| {
                let mut p = DVec3::ZERO;
                p[k] = flat[k] * end;
                p[u] = a * (flat[u] + sines[i] * r);
                p[v] = b * (flat[v] + sines[m - i] * r);
                p
            };
            for i in 0..m {
                let q = [at(i, -1.), at(i, 1.), at(i + 1, 1.), at(i + 1, -1.)];
                let mut out = DVec3::ZERO;
                (out[u], out[v]) = (a, b);
                strip(&mut s, q, out, o);
            }
        }
    }
    Ok(s)
}
fn strip(s: &mut Solid, corners: [DVec3; 4], out: DVec3, surface: u32) {
    // A box as short as its rounds has strips of no length.
    if corners[0] != corners[1] {
        face(s, corners, out, surface);
    }
}

/// `top` is the slope. There is no `front` when the lip is zero.
pub fn wedge(size: Point3, lip: f64) -> Result<Solid> {
    let h = sizes(size)?;
    not_negative("lip", lip)?;
    if lip > size[1] {
        return Err(Fault::new(
            "lip_too_high",
            format!("`lip` is {} and the wedge is {} high. The front edge can be at most that high.", show(lip), show(size[1])),
        )
        .fix(format!("`lip: {}`, or 0 for a sharp edge", show_most(size[1] * 0.25))));
    }
    let low = lip - h.y;
    let mut s = Solid::default();
    for name in SIDES {
        s.surface(Surface::new(name, SurfaceKind::Flat));
    }
    // The outline of one side, front to back.
    let outline = [[-h.y, -h.z], [-h.y, h.z], [h.y, h.z], [low, -h.z]];
    let [a, b, c, d] = outline.map(|[y, z]| DVec3::new(-h.x, y, z));
    let [e, f, g, i] = outline.map(|[y, z]| DVec3::new(h.x, y, z));
    face(&mut s, [a, b, c, d], -DVec3::X, 0);
    face(&mut s, [e, f, g, i], DVec3::X, 1);
    face(&mut s, [a, b, f, e], -DVec3::Y, 2);
    face(&mut s, [d, c, g, i], DVec3::Y, 3);
    if lip > 0. {
        face(&mut s, [a, d, i, e], -DVec3::Z, 4);
    }
    face(&mut s, [b, c, g, f], DVec3::Z, 5);
    Ok(s)
}
