//! Decals that a picture would show cut off or not at all.
use super::{Finding, Level, text::length};
use crate::kernel::{
    finish::seat::{half, seat},
    model::Model,
    place::Frame,
    solid::Solid,
};
use std::collections::BTreeMap;

/// Less than this share on the surface shows as cut off.
const WHOLE: f64 = 0.93;

pub fn findings(model: &Model) -> Vec<Finding> {
    let world = model.world(&BTreeMap::new());
    let mut out = vec![];
    for (i, p) in model.parts.iter().enumerate() {
        for d in &p.decals {
            let look = &d.look;
            let name = look.text.as_ref().or(look.image.as_ref()).map_or_else(
                || format!("The {} on `{}`", serde_json::to_value(look.sign.unwrap_or_default()).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_else(|| "sign".into()), p.name),
                |t| format!("The decal \"{t}\" on `{}`", p.name),
            );
            let own = half(look, None);
            let at = Some(world[i].transform_point3(d.frame.point));
            let Some(s) = seat(&p.solid, &d.frame, own) else {
                out.push(
                    Finding::new(Level::Warning, "decal_misses", format!("{name} lands on nothing, so it does not show. No face of `{}` near its spot looks that way.", p.name))
                        .fix("Move its `at` onto the face it belongs to, and point it the way that face looks.")
                        .parts([&p.name])
                        .at(at),
                );
                continue;
            };
            if let Some(m) = below(&p.solid, &s.frame).and_then(|o| p.solid.surfaces[o].material.or(p.material)).and_then(|m| model.materials.get(m as usize))
                && let Some(id) = &m.shared
            {
                let message = format!("{name} lies on \"{}\", which the project's material `{id}` draws, so it does not show.", m.name);
                let fix = "Put it on a thin plate with a material that the recipe makes, or paint the face below it with one.";
                out.push(Finding::new(Level::Warning, "decal_on_shared", message).fix(fix).parts([&p.name]).at(at));
                continue;
            }
            if s.on >= WHOLE {
                continue;
            }
            // The largest size that fits here.
            let fits = [0.85, 0.7, 0.55, 0.4, 0.25].into_iter().find(|k| seat(&p.solid, &d.frame, own * *k).is_some_and(|s| s.on >= WHOLE));
            let fix = match fits {
                Some(k) if look.size[0] > 0. => format!("Use size: [{}, {}], or move it further from the edge.", short(look.size[0] * k), short(look.size[1] * k)),
                Some(k) => format!("Use size: {}, or move it further from the edge.", short(look.size[1] * k)),
                None => "Move it to the middle of a larger face.".into(),
            };
            let message = format!("{name} is {} wide and {} high, and {:.0}% of it hangs over an edge or a hole, where it is cut off.", length(own.x * 2.), length(own.y * 2.), (1. - s.on) * 100.);
            out.push(Finding::new(Level::Warning, "decal_cropped", message).fix(fix).parts([&p.name]).at(at));
        }
    }
    out
}
/// The surface that lies nearest below the middle of a decal.
fn below(solid: &Solid, f: &Frame) -> Option<usize> {
    let mut best: Option<(f64, usize)> = None;
    for t in 0..solid.triangles.len() {
        let (c, n) = (solid.corners(t), solid.normal(t));
        let slope = n.dot(f.normal);
        if !n.is_finite() || slope < 0.25 {
            continue;
        }
        let far = (c[0] - f.point).dot(n) / slope;
        let q = f.point + f.normal * far;
        let inside = (0..3).all(|k| (c[(k + 1) % 3] - c[k]).cross(q - c[k]).dot(n) >= -1e-9);
        if inside && best.is_none_or(|b| far.abs() < b.0) {
            best = Some((far.abs(), solid.owner[t] as usize));
        }
    }
    best.map(|b| b.1)
}
fn short(x: f64) -> f64 {
    let step = 10f64.powi(x.abs().max(1e-9).log10().floor() as i32 - 1);
    // Down, so that it surely fits.
    ((x / step).floor() * step * 1e6).round() / 1e6
}
