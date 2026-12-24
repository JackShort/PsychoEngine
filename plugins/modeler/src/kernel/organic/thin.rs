//! How thick a solid is, and which parts of it a grid would miss.
use super::field::{Field, Scratch, Source};
use crate::kernel::check::body::Body;
use glam::DVec3;

/// Sample points on each solid, about.
const SAMPLES: usize = 500;

#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub point: DVec3,
    /// Through the solid from here, straight in.
    pub thickness: f64,
    pub triangle: u32,
}

/// Points spread evenly over a solid's surface.
pub fn probes(source: &Source) -> Vec<Probe> {
    let body = &source.body;
    let n = body.triangles.len() as u32;
    let area = |t: u32| {
        let [a, b, c] = body.corners(t);
        (b - a).cross(c - a).length() * 0.5
    };
    let step = (0..n).map(area).sum::<f64>() / SAMPLES as f64;
    let (mut out, mut carry, mut count) = (vec![], step * 0.5, 0u32);
    for t in 0..n {
        carry += area(t);
        while carry >= step && step > 0. {
            carry -= step;
            count += 1;
            // Roberts' R2 sequence, folded into the triangle.
            let (mut u, mut v) = ((f64::from(count) * 0.754_877_666_246_692_7).fract(), (f64::from(count) * 0.569_840_290_998_053_2).fract());
            if u + v > 1. {
                (u, v) = (1. - u, 1. - v);
            }
            let [a, b, c] = body.corners(t);
            let point = a + (b - a) * u + (c - a) * v;
            let inward = -body.normals[t as usize];
            let Some(hit) = body.ray(point, inward, 1e-7, f64::INFINITY) else { continue };
            out.push(Probe { point, thickness: hit.distance, triangle: t });
        }
    }
    out
}
/// Nearly everything is at least this thick. Tips and rims are not counted.
pub fn thinnest(probes: &[Probe]) -> f64 {
    let mut all: Vec<f64> = probes.iter().map(|p| p.thickness).collect();
    all.sort_by(f64::total_cmp);
    all.get(all.len() / 25).copied().unwrap_or(f64::INFINITY)
}

/// The probes of one source that should lie on the finished surface but do
/// not, if they are more than a tip or a rim.
pub fn lost<'a>(field: &Field, probes: &'a [Probe], made: &Body, cell: f64) -> Vec<&'a Probe> {
    let all = field.everything();
    let mut scratch = Scratch::default();
    let (mut seen, mut lost) = (0, vec![]);
    for p in probes {
        if field.at(p.point, &all, &mut scratch).distance.abs() > 0.25 * cell {
            continue;
        }
        seen += 1;
        if made.nearest(p.point, 1.5 * cell).is_none() {
            lost.push(p);
        }
    }
    if lost.len() * 25 > seen { lost } else { vec![] }
}
