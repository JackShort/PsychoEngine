//! Bend, twist and taper. All three move each cross-section rigidly or by a
//! scale, so cutting the mesh into thin slices along the axis is enough to make
//! the result smooth. Shared edges are cut once, which keeps it closed.
use super::{Shape, sin_cos};
use crate::kernel::{
    doc::Axis,
    fault::{Fault, Result},
    solid::{Bounds, MAX_TRIANGLES, Solid, SurfaceKind, WELD},
};
use glam::{DMat3, DVec3};
use std::collections::HashMap;

/// Largest turn between neighbouring slices, in degrees.
const STEP: f64 = 5.;

/// Curl a shape that extends along `axis` through `angle` degrees toward a
/// direction. The cross-section at `hold`, a share of the length, stays put.
/// The default is toward the front for Y and up for X and Z.
pub fn bend(shape: &mut Shape, axis: Axis, angle: f64, toward: Option<DVec3>, hold: f64) -> Result<()> {
    range("bend", angle, 350.)?;
    if !(0. ..=1.).contains(&hold) {
        return Err(Fault::new("bend_hold", format!("`hold` is a share of the length from 0 to 1, not {hold}.")).fix("hold: 0.5"));
    }
    let along = axis.vector();
    let default = if axis == Axis::Y { -DVec3::Z } else { DVec3::Y };
    let given = toward.unwrap_or(default);
    let flat = given - along * given.dot(along);
    if !given.is_finite() || flat.length_squared() < 1e-12 * given.length_squared().max(1e-12) {
        return Err(Fault::new("bend_direction", format!("A shape cannot bend along its own axis toward {:?}.", given.to_array()))
            .fix(format!("toward: {:?}", default.to_array())));
    }
    if angle == 0. {
        return Ok(());
    }
    let toward = flat.normalize() * angle.signum();
    let b = bounds(shape)?;
    let (low, length) = (b.min.dot(along), b.size().dot(along));
    let start = b.center() + along * (length * (hold - 0.5));
    let radius = length / angle.abs().to_radians();
    let reach = shape.solid.points.iter().map(|p| (*p - start).dot(toward)).fold(0., f64::max);
    if reach >= radius * 0.999 {
        let most = (length / reach).to_degrees() * 0.95;
        return Err(Fault::new(
            "bend_too_tight",
            format!(
                "Bending {length:.4} m by {:.1} degrees needs a radius of {radius:.4} m, but the shape is {reach:.4} m thick on the inside and would fold.",
                angle.abs()
            ),
        )
        .fix(format!("Bend by {:.0} degrees or less, or make the shape longer or thinner.", most.floor())));
    }
    deform(shape, along, stations(low, length, slices(angle)), |p| {
        let d = p - start;
        let (t, inward) = (d.dot(along), d.dot(toward));
        let (s, c) = sin_cos(angle.abs() * t / length);
        let side = d - along * t - toward * inward;
        start + side + toward * (radius - (radius - inward) * c) + along * ((radius - inward) * s)
    })
}
/// Turn the high end by `angle` degrees about `axis`, right-handed.
pub fn twist(shape: &mut Shape, axis: Axis, angle: f64) -> Result<()> {
    range("twist", angle, 7200.)?;
    if angle == 0. {
        return Ok(());
    }
    let along = axis.vector();
    let b = bounds(shape)?;
    let (low, length, center) = (b.min.dot(along), b.size().dot(along), b.center());
    deform(shape, along, stations(low, length, slices(angle)), |p| {
        let turn = super::rotation(along, angle * (p.dot(along) - low) / length);
        center + turn * (p - center)
    })
}
/// Scale the high end across `axis`. Zero makes a point.
pub fn taper(shape: &mut Shape, axis: Axis, scale: f64) -> Result<()> {
    if !(0. ..=100.).contains(&scale) {
        return Err(Fault::new("taper_range", format!("A taper scales the far end by 0 to 100, not {scale}.")).fix("scale: 0.6"));
    }
    let along = axis.vector();
    let b = bounds(shape)?;
    let (low, length, center) = (b.min.dot(along), b.size().dot(along), b.center());
    // Walls along the axis and caps across it stay flat without more points.
    let slanted = (0..shape.solid.triangles.len()).any(|t| {
        let lean = shape.solid.normal(t).dot(along).abs();
        let heights = shape.solid.corners(t).map(|p| p.dot(along));
        let tall = heights.into_iter().fold(f64::MIN, f64::max) - heights.into_iter().fold(f64::MAX, f64::min);
        (0.001..0.999).contains(&lean) && tall > length / 16.
    });
    deform(shape, along, if slanted { stations(low, length, 16) } else { vec![] }, |p| {
        let d = p - center;
        let t = d.dot(along);
        center + along * t + (d - along * t) * (1. + (scale - 1.) * (p.dot(along) - low) / length)
    })
}

fn range(name: &str, angle: f64, most: f64) -> Result<()> {
    if angle.abs() <= most {
        return Ok(());
    }
    let more = if name == "bend" { " For a closed ring use `torus`, or `sweep` a closed path." } else { "" };
    Err(Fault::new(&format!("{name}_range"), format!("A {name} goes from -{most} to {most} degrees, not {angle}.{more}"))
        .fix(format!("angle: {}", if angle < 0. { -most } else { most })))
}
fn bounds(shape: &Shape) -> Result<Bounds> {
    shape
        .solid
        .bounds()
        .filter(|b| b.size().min_element() > 0.)
        .ok_or_else(|| Fault::new("empty_shape", "This shape has no volume left to deform."))
}
fn slices(angle: f64) -> usize {
    (angle.abs() / STEP).ceil().max(1.) as usize
}
fn stations(low: f64, length: f64, count: usize) -> Vec<f64> {
    (1..count).map(|i| low + length * i as f64 / count as f64).collect()
}

fn deform(shape: &mut Shape, along: DVec3, stations: Vec<f64>, map: impl Fn(DVec3) -> DVec3) -> Result<()> {
    let b = bounds(shape)?;
    let spacing = b.size().dot(along) / (stations.len() + 1) as f64;
    refine(&mut shape.solid, along, &stations, spacing * 0.05)?;
    for p in &mut shape.solid.points {
        *p = map(*p);
    }
    let h = b.size().max_element() * 1e-6;
    for mark in shape.marks.values_mut() {
        let slope = |e: DVec3| (map(mark.point + e * h) - map(mark.point - e * h)) / (2. * h);
        let matrix = DMat3::from_cols(slope(DVec3::X), slope(DVec3::Y), slope(DVec3::Z));
        *mark = mark.carried(map(mark.point), matrix);
    }
    shape.solid.weld(WELD);
    curve(&mut shape.solid);
    let c = shape.solid.closure();
    if !c.is_closed() || shape.solid.volume() <= 0. {
        return Err(Fault::new("deform_folded", "The shape folds onto itself when deformed this far.")
            .fix("Use a smaller angle, or a scale above 0."));
    }
    Ok(())
}
/// Flat surfaces that no longer lie in a plane shade as curved ones.
fn curve(solid: &mut Solid) {
    let Some(b) = solid.bounds() else { return };
    let slack = b.size().max_element() * 1e-6;
    let mut sums = vec![(DVec3::ZERO, None); solid.surfaces.len()];
    for t in 0..solid.triangles.len() {
        let s = &mut sums[solid.owner[t] as usize];
        s.0 += solid.cross(t);
        s.1.get_or_insert(solid.corners(t)[0]);
    }
    for t in 0..solid.triangles.len() {
        let o = solid.owner[t] as usize;
        let (sum, Some(origin)) = sums[o] else { continue };
        let n = sum.normalize_or_zero();
        if solid.surfaces[o].kind == SurfaceKind::Flat
            && (n == DVec3::ZERO || solid.corners(t).iter().any(|p| (*p - origin).dot(n).abs() > slack))
        {
            solid.surfaces[o].kind = SurfaceKind::Curved;
        }
    }
}

/// Cut every triangle at planes across `along`. A point close to a plane counts
/// as on it, which avoids slivers and costs no accuracy, because points are
/// moved by where they are and not by the slice they belong to.
fn refine(solid: &mut Solid, along: DVec3, stations: &[f64], near: f64) -> Result<()> {
    if stations.is_empty() {
        return Ok(());
    }
    let height: Vec<f64> = solid.points.iter().map(|p| p.dot(along)).collect();
    // Even levels are slices, odd ones the planes between them.
    let level = |t: f64| {
        let i = stations.partition_point(|&s| s < t - near);
        if i < stations.len() && stations[i] <= t + near { 2 * i + 1 } else { 2 * i }
    };
    let levels: Vec<usize> = height.iter().map(|&t| level(t)).collect();
    let mut cuts: HashMap<(u32, u32, usize), u32> = HashMap::new();
    let mut points = std::mem::take(&mut solid.points);
    let (mut triangles, mut owner) = (vec![], vec![]);
    for (t, &corners) in solid.triangles.iter().enumerate() {
        let of = corners.map(|i| levels[i as usize]);
        let (low, high) = (of[0].min(of[1]).min(of[2]), of[0].max(of[1]).max(of[2]));
        if high <= low.div_ceil(2) * 2 + 1 {
            triangles.push(corners);
            owner.push(solid.owner[t]);
            continue;
        }
        let mut ring: Vec<(u32, usize)> = vec![];
        for k in 0..3 {
            let (a, b) = (corners[k], corners[(k + 1) % 3]);
            let (la, lb) = (of[k], of[(k + 1) % 3]);
            ring.push((a, la));
            let mut planes: Vec<usize> = (la.min(lb) + 1..la.max(lb)).filter(|l| l % 2 == 1).collect();
            if la > lb {
                planes.reverse();
            }
            for l in planes {
                let (lo, hi) = (a.min(b), a.max(b));
                let id = *cuts.entry((lo, hi, l)).or_insert_with(|| {
                    let (x, y) = (height[lo as usize], height[hi as usize]);
                    points.push(points[lo as usize].lerp(points[hi as usize], (stations[l / 2] - x) / (y - x)));
                    points.len() as u32 - 1
                });
                ring.push((id, l));
            }
        }
        for slice in low / 2..=high.div_ceil(2) {
            let piece: Vec<u32> =
                ring.iter().filter(|(_, l)| l + 1 >= 2 * slice && *l <= 2 * slice + 1).map(|(i, _)| *i).collect();
            if piece.len() < 3 {
                continue;
            }
            let apex = best_apex(&points, &piece);
            let n = piece.len();
            for i in 1..n - 1 {
                triangles.push([piece[apex], piece[(apex + i) % n], piece[(apex + i + 1) % n]]);
                owner.push(solid.owner[t]);
            }
        }
        if triangles.len() > MAX_TRIANGLES {
            return Err(Fault::new("too_many_triangles", format!("Smoothing this deformation needs over {MAX_TRIANGLES} triangles."))
                .fix("Deform before adding detail, or use a smaller angle."));
        }
    }
    (solid.points, solid.triangles, solid.owner) = (points, triangles, owner);
    Ok(())
}
/// The corner whose fan has the shortest inner edges.
fn best_apex(points: &[DVec3], ring: &[u32]) -> usize {
    let n = ring.len();
    let cost = |k: usize| -> f64 {
        (2..n - 1).map(|i| points[ring[k] as usize].distance_squared(points[ring[(k + i) % n] as usize])).sum()
    };
    let costs: Vec<f64> = (0..n).map(cost).collect();
    let least = costs.iter().copied().fold(f64::MAX, f64::min);
    costs.iter().position(|c| *c <= least * (1. + 1e-9)).unwrap_or(0)
}
