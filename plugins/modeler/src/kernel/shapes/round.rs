//! Shapes turned around an axis.
use super::{budget, plane, skin::strip};
use crate::kernel::{
    doc::Axis,
    fault::{Fault, Result},
    profile::{Area, Ring, SMALLEST, TOLERANCE, circle_count, count, not_negative, positive, show, show_most, triangulate, unit},
    solid::{Solid, Surface, SurfaceKind},
};
use glam::DVec2;

/// Rings of [distance from axis, position along axis], counter-clockwise, and
/// the surface of each edge. Edges on the axis have none.
pub struct Lathe {
    pub surfaces: Vec<Surface>,
    pub rings: Vec<(Vec<DVec2>, Vec<Option<u32>>)>,
    /// Triangles that close a part turn, counted through every ring, and the
    /// surfaces for the first and last.
    pub caps: Option<(Vec<[u32; 3]>, [u32; 2])>,
    /// A small ring may take fewer steps while it stays this close to a true
    /// circle. 0 keeps every step.
    pub thin: f64,
}
/// Closer to the axis than this is on it. Rings this small would weld shut.
pub const AXIS: f64 = 2e-6;

/// Turn the rings around an axis. `spokes` are the directions of each step in
/// the plane across the axis. A full turn joins the last to the first.
pub fn turn(lathe: &Lathe, axis: Axis, spokes: &[DVec2], full: bool) -> Result<Solid> {
    let [x, _, w] = plane(axis);
    let y = w.cross(x);
    let n = spokes.len();
    budget(lathe.rings.iter().map(|r| r.0.len() * n * 2).sum())?;
    let mut s = Solid { surfaces: lathe.surfaces.clone(), ..Solid::default() };
    let steps = if full { n } else { n - 1 };
    // Every outline point at the first and last spoke.
    let mut ends: Vec<[u32; 2]> = vec![];
    for (ring, owner) in &lathe.rings {
        // The points around each circle, the last one listed too. A pole is one
        // point, and small circles skip spokes.
        let circles: Vec<Vec<u32>> = ring
            .iter()
            .map(|p| {
                if p.x < AXIS {
                    return vec![s.point(w * p.y); 2];
                }
                let every = every(p.x, steps, full, lathe.thin);
                let mut ids: Vec<u32> =
                    (0..n).step_by(every).map(|k| s.point((x * spokes[k].x + y * spokes[k].y) * p.x + w * p.y)).collect();
                if full {
                    ids.push(ids[0]);
                }
                ids
            })
            .collect();
        ends.extend(circles.iter().map(|c| [c[0], if full { c[c.len() - 2] } else { c[c.len() - 1] }]));
        for (i, o) in owner.iter().enumerate() {
            let Some(o) = *o else { continue };
            let j = (i + 1) % ring.len();
            let (poles, level) = ([ring[i].x < AXIS, ring[j].x < AXIS], (ring[i].y - ring[j].y).abs() < 1e-9);
            if poles == [true, true] {
                continue;
            }
            if full && level && poles != [false, false] {
                // A flat disc needs no point at its centre.
                let (rim, up) = if poles[0] { (&circles[j], false) } else { (&circles[i], true) };
                let every = n / (rim.len() - 1);
                let disc = Area { outer: Ring::curve(spokes.iter().step_by(every).copied().collect()), holes: vec![] };
                for [a, b, c] in triangulate(&disc)? {
                    let t = if up { [a, b, c] } else { [a, c, b] };
                    s.triangle(t.map(|k| rim[k as usize]), o);
                }
                continue;
            }
            strip(&mut s, &circles[i], &circles[j], |_| Some(o));
        }
    }
    if let Some((flat, [start, end])) = &lathe.caps {
        for &[a, b, c] in flat {
            s.triangle([a, b, c].map(|i| ends[i as usize][0]), *start);
            s.triangle([a, c, b].map(|i| ends[i as usize][1]), *end);
        }
    }
    Ok(s)
}

/// Spokes from one point of a circle to the next: a power of two, so that
/// neighbouring circles always share points.
fn every(radius: f64, steps: usize, full: bool, thin: f64) -> usize {
    let mut every = 1;
    if thin <= 0. || !full {
        return every;
    }
    let need = circle_count(radius, thin.max(TOLERANCE)) as usize;
    while steps.is_multiple_of(every * 2) && steps / (every * 2) >= need {
        every *= 2;
    }
    every
}

pub fn spokes(n: u32) -> Vec<DVec2> {
    (0..n).map(|i| unit(i, n)).collect()
}
fn around(radius: f64, segments: Option<u32>) -> Result<u32> {
    count("segments", segments, 3, 1024)?;
    Ok(segments.unwrap_or_else(|| circle_count(radius, TOLERANCE)))
}
fn plain(ring: Vec<DVec2>, owner: Vec<Option<u32>>) -> Lathe {
    Lathe { surfaces: vec![curved("side")], rings: vec![(ring, owner)], caps: None, thin: 0. }
}
fn curved(name: &str) -> Surface {
    Surface::new(name, SurfaceKind::Curved)
}
fn flat(name: &str) -> Surface {
    Surface::new(name, SurfaceKind::Flat)
}

pub fn cylinder(radius: f64, top: Option<f64>, height: f64, axis: Axis, segments: Option<u32>) -> Result<Solid> {
    positive("height", height)?;
    let top = top.unwrap_or(radius);
    if radius == 0. && top > 0. { Ok(()) } else { positive("radius", radius) }?;
    not_negative("top", top)?;
    let n = around(radius.max(top), segments)?;
    let h = height * 0.5;
    let ring = [[0., -h], [radius, -h], [top, h], [0., h]].map(DVec2::from_array).to_vec();
    let lathe = Lathe {
        surfaces: vec![curved("side"), flat("top"), flat("bottom")],
        rings: vec![(ring, vec![Some(2), Some(0), Some(1), None])],
        caps: None,
        thin: 0.,
    };
    turn(&lathe, axis, &spokes(n), true)
}

pub fn tube(radius: f64, wall: f64, height: f64, axis: Axis, segments: Option<u32>) -> Result<Solid> {
    positive("radius", radius)?;
    positive("wall", wall)?;
    positive("height", height)?;
    if radius - wall < SMALLEST {
        return Err(Fault::new(
            "wall_too_thick",
            format!("`wall` is {} and `radius` is {}, which leaves no hole. `wall` must be less than `radius`.", show(wall), show(radius)),
        )
        .fix(format!("`wall: {}`, or a cylinder for a solid rod", show_most(radius * 0.2))));
    }
    let n = around(radius, segments)?;
    let (h, inner) = (height * 0.5, radius - wall);
    let ring = [[inner, -h], [radius, -h], [radius, h], [inner, h]].map(DVec2::from_array).to_vec();
    let lathe = Lathe {
        surfaces: vec![curved("side"), flat("top"), flat("bottom"), curved("bore")],
        rings: vec![(ring, vec![Some(2), Some(0), Some(1), Some(3)])],
        caps: None,
        thin: 0.,
    };
    turn(&lathe, axis, &spokes(n), true)
}

/// Half circle from the south pole to the north, on `rows` steps.
fn meridian(radius: f64, rows: u32) -> Vec<DVec2> {
    (0..=rows).map(|i| unit(3 * rows + 2 * i, 4 * rows) * radius).collect()
}

pub fn sphere(radius: f64, segments: Option<u32>) -> Result<Solid> {
    positive("radius", radius)?;
    let n = around(radius, segments)?;
    let ring = meridian(radius, (n / 2).max(2));
    let mut owner = vec![Some(0); ring.len() - 1];
    owner.push(None);
    turn(&plain(ring, owner), Axis::Y, &spokes(n), true)
}

pub fn capsule(radius: f64, height: f64, axis: Axis, segments: Option<u32>) -> Result<Solid> {
    positive("radius", radius)?;
    positive("height", height)?;
    if height < radius * 2. * (1. - 1e-9) {
        return Err(Fault::new(
            "capsule_too_short",
            format!("`height` is {} and `radius` is {}. `height` includes both round ends, so it must be at least {}.", show(height), show(radius), show(radius * 2.)),
        )
        .fix(format!("`height: {}`, or `radius: {}`", show(radius * 3.), show_most(height * 0.5))));
    }
    let n = around(radius, segments)?;
    let quarter = (n / 4).max(1);
    let h = height * 0.5 - radius;
    let round = meridian(radius, quarter * 2);
    let mut ring: Vec<DVec2> = round[..=quarter as usize].iter().map(|p| *p - DVec2::Y * h).collect();
    let from = quarter as usize + usize::from(h < AXIS);
    ring.extend(round[from..].iter().map(|p| *p + DVec2::Y * h));
    let mut owner = vec![Some(0); ring.len() - 1];
    owner.push(None);
    turn(&plain(ring, owner), axis, &spokes(n), true)
}

pub fn torus(radius: f64, tube: f64, axis: Axis, segments: Option<u32>) -> Result<Solid> {
    positive("radius", radius)?;
    positive("tube", tube)?;
    if radius - tube < SMALLEST {
        return Err(Fault::new(
            "tube_too_thick",
            format!(
                "`tube` is {} and `radius` is {}. `radius` reaches the middle of the tube, so `tube` must be smaller or the ring closes up.",
                show(tube),
                show(radius)
            ),
        )
        .fix(format!("`tube: {}`", show_most(radius * 0.4))));
    }
    let n = around(radius + tube, segments)?;
    // Keep the quads close to square when the count is given.
    let m = segments.map_or_else(
        || circle_count(tube, TOLERANCE),
        |n| ((f64::from(n) * tube / radius / 2.).round() as u32 * 2).clamp(6.min(n), n),
    );
    let ring: Vec<DVec2> = (0..m).map(|i| unit(i, m) * tube + DVec2::X * radius).collect();
    let owner = vec![Some(0); ring.len()];
    turn(&plain(ring, owner), axis, &spokes(n), true)
}
