//! An outline turned around an axis.
use super::{
    round::{AXIS, Lathe, spokes, turn},
    skin::{caps, flatten, named_runs, number, sharp},
};
use crate::kernel::{
    doc::{Axis, Profile},
    fault::{Fault, Result},
    profile::{TOLERANCE, circle_count, count, degrees, finite, region, show, unseen},
    solid::{Solid, Surface, SurfaceKind},
};

/// A run of the outline that lies flat at the very top or bottom.
fn level(points: &[(glam::DVec2, glam::DVec2)], low: f64, high: f64) -> Option<&'static str> {
    let y = points.first()?.0.y;
    let flat = points.iter().all(|(a, b)| (a.y - y).abs() < 1e-9 && (b.y - y).abs() < 1e-9);
    // Counter-clockwise, so an edge leaving the axis faces down.
    let down = points.iter().all(|(a, b)| b.x > a.x);
    let up = points.iter().all(|(a, b)| b.x < a.x);
    match (flat, down && y - low < 1e-9, up && high - y < 1e-9) {
        (true, true, _) => Some("bottom"),
        (true, _, true) => Some("top"),
        _ => None,
    }
}

pub fn revolve(profile: &Profile, axis: Axis, angle: f64, segments: Option<u32>) -> Result<Solid> {
    finite("angle", &[angle])?;
    if angle <= 0. || angle > 360. + 1e-6 {
        return Err(Fault::new("angle_range", format!("`angle` is {}. It must be more than 0 and at most 360 degrees.", show(angle)))
            .fix("`angle: 180` for half a turn"));
    }
    let full = angle > 360. - 1e-6;
    count("segments", segments, if full { 3 } else { 1 }, 1024)?;
    let mut region = region(profile, TOLERANCE)?;
    let [min, max] = region.bounds();
    if min.x < -AXIS {
        return Err(Fault::new(
            "revolve_crosses_axis",
            format!(
                "The outline reaches {} on the far side of the axis. Its first coordinate is the distance from the axis, so it can't be negative.",
                show(min.x)
            ),
        )
        .fix(format!("move the outline by [{}, 0], or cut away what lies left of 0", show((-min.x * 1e6).ceil() / 1e6))));
    }
    for a in &mut region.areas {
        for r in std::iter::once(&mut a.outer).chain(&mut a.holes) {
            for p in r.points.iter_mut().filter(|p| p.x < AXIS) {
                p.x = 0.;
            }
        }
    }
    let steps = segments.unwrap_or_else(|| {
        let n = f64::from(circle_count(max.x, TOLERANCE));
        (n * angle / 360. - 1e-6).ceil().max(1.) as u32
    });
    // Two spokes half a turn apart would make a flat sheet of each quad.
    let steps = if angle / f64::from(steps) > 120. + 1e-9 { (angle / 120.).ceil() as u32 } else { steps };
    let spokes = if full {
        spokes(steps)
    } else {
        (0..=steps).map(|i| degrees(angle * f64::from(i) / f64::from(steps))).collect()
    };

    let mut surfaces: Vec<Surface> = vec![];
    let mut rings = vec![];
    let mut plain = vec![];
    let mut called = vec![];
    let mut hole = 0;
    for a in &region.areas {
        for (k, r) in a.rings().enumerate() {
            let edge = |i: usize| (r.at(i), r.at(i + 1));
            let on_axis = |i: usize| edge(i).0.x == 0. && edge(i).1.x == 0.;
            let (of, count, given) = named_runs(r, sharp(r));
            let mut owner = vec![None; r.len()];
            let mut part = 0;
            for (run, given) in given.iter().enumerate().take(count) {
                let mine: Vec<usize> = (0..r.len()).filter(|&i| of[i] == run && !on_axis(i)).collect();
                if mine.is_empty() {
                    continue;
                }
                let points: Vec<_> = mine.iter().map(|&i| edge(i)).collect();
                let name = match level(&points, min.y, max.y) {
                    _ if given.is_some() => {
                        called.push(surfaces.len());
                        given.as_deref().unwrap_or_default().into()
                    }
                    _ if k > 0 && count == 1 => format!("hole.{hole}"),
                    _ if k > 0 => format!("hole.{hole}.{part}"),
                    Some(name) => name.into(),
                    None => {
                        plain.push(surfaces.len());
                        String::new()
                    }
                };
                part += 1;
                for i in mine {
                    owner[i] = Some(surfaces.len() as u32);
                }
                surfaces.push(Surface::new(name, SurfaceKind::Curved));
            }
            hole += usize::from(k > 0);
            rings.push((r.points.clone(), owner));
        }
    }
    let mut names: Vec<(String, bool)> = called.iter().map(|&i| (surfaces[i].name.clone(), true)).collect();
    number(&mut names);
    for (i, (name, _)) in called.into_iter().zip(names) {
        surfaces[i].name = name;
    }
    let one = plain.len() == 1;
    for (n, i) in plain.into_iter().enumerate() {
        surfaces[i].name = if one { "side".into() } else { format!("side.{n}") };
    }
    let caps = if full {
        None
    } else {
        let first = surfaces.len() as u32;
        surfaces.extend(["start", "end"].map(|n| Surface::new(n, SurfaceKind::Flat)));
        Some((caps(&region)?, [first, first + 1]))
    };
    let mut s = turn(&Lathe { surfaces, rings, caps, thin: if segments.is_some() { 0. } else { unseen(max.x) } }, axis, &spokes, full)?;
    flatten(&mut s);
    Ok(s)
}
