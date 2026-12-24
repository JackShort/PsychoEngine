//! How far one solid can slide toward another before they touch. Bounds are a
//! poor guide to that: a post beside the bolts of a base would float at the
//! height of the bolts.
use crate::kernel::solid::Solid;
use glam::{DVec2, DVec3};

/// A triangle seen along the direction of travel.
struct Facet {
    corners: [DVec2; 3],
    min: DVec2,
    max: DVec2,
    /// Height is `slope . p + rise`.
    slope: DVec2,
    rise: f64,
    low: f64,
    high: f64,
}
impl Facet {
    fn at(&self, p: DVec2) -> f64 {
        // Rounding on a steep face must not reach past its own corners.
        (self.slope.dot(p) + self.rise).clamp(self.low, self.high)
    }
}
/// Overlaps thinner than this are edges passing each other, not contact.
const GRAZE: f64 = 1e-7;

/// The distance `shape` can move against `normal` until it meets `target`.
/// Negative when it has to back out. None when it would pass by.
pub fn travel(shape: &Solid, target: &Solid, normal: DVec3) -> Option<f64> {
    let (u, v) = normal.any_orthonormal_pair();
    let facets = |solid: &Solid, side: f64| -> Vec<Facet> {
        (0..solid.triangles.len()).filter_map(|t| {
            let n = solid.normal(t);
            // Walls along the direction of travel cannot be landed on.
            if n.dot(normal) * side < 1e-6 {
                return None;
            }
            let c = solid.corners(t);
            let corners = c.map(|p| DVec2::new(p.dot(u), p.dot(v)));
            let height = c.map(|p| p.dot(normal));
            let slope = -DVec2::new(n.dot(u), n.dot(v)) / n.dot(normal);
            Some(Facet {
                corners,
                min: corners[0].min(corners[1]).min(corners[2]),
                max: corners[0].max(corners[1]).max(corners[2]),
                slope,
                rise: height[0] - slope.dot(corners[0]),
                low: height[0].min(height[1]).min(height[2]),
                high: height[0].max(height[1]).max(height[2]),
            })
        }).collect()
    };
    let (above, below) = (facets(shape, -1.), facets(target, 1.));
    let grid = Grid::new(&below)?;
    let mut best = f64::INFINITY;
    let mut near = vec![];
    for a in &above {
        grid.near(a, &mut near);
        for &i in &near {
            let b = &below[i as usize];
            let apart = a.min.cmpgt(b.max).any() || b.min.cmpgt(a.max).any();
            if apart || a.low - b.high >= best {
                continue;
            }
            let shared = overlap(&a.corners, &b.corners);
            let area: f64 = (0..shared.len()).map(|i| shared[i].perp_dot(shared[(i + 1) % shared.len()])).sum::<f64>().abs() * 0.5;
            let around: f64 = (0..shared.len()).map(|i| shared[i].distance(shared[(i + 1) % shared.len()])).sum();
            if shared.len() < 3 || area <= around * GRAZE {
                continue;
            }
            for p in shared {
                best = best.min(a.at(p) - b.at(p));
            }
        }
    }
    best.is_finite().then_some(best)
}

/// Where a line along `up` through `at` leaves `target` last, and the normal
/// there. On a ridge it is the average of both sides.
pub fn ground(target: &Solid, at: DVec3, up: DVec3) -> Option<(DVec3, DVec3)> {
    let (u, v) = up.any_orthonormal_pair();
    let (mut best, mut normal) = (f64::NEG_INFINITY, DVec3::ZERO);
    let size = target.bounds()?.size().max_element();
    for t in 0..target.triangles.len() {
        let n = target.normal(t);
        if n.dot(up) < 1e-6 {
            continue;
        }
        let c = target.corners(t).map(|p| p - at);
        let flat = c.map(|p| DVec2::new(p.dot(u), p.dot(v)));
        let inside = (0..3).all(|k| {
            let (a, b) = (flat[k], flat[(k + 1) % 3]);
            // Counter-clockwise from above, since the triangle faces up.
            (b - a).normalize_or_zero().perp_dot(-a) * (u.cross(v)).dot(up) > -size * 1e-9
        });
        if !inside {
            continue;
        }
        let height = c[0].dot(n) / n.dot(up);
        if height > best + size * 1e-7 {
            (best, normal) = (height, n);
        } else if height > best - size * 1e-7 {
            normal += n;
        }
    }
    best.is_finite().then(|| (at + up * best, normal.normalize_or(up)))
}

/// The part of `a` inside `b`, one edge of `b` at a time.
fn overlap(a: &[DVec2; 3], b: &[DVec2; 3]) -> Vec<DVec2> {
    let turn = (b[1] - b[0]).perp_dot(b[2] - b[0]).signum();
    let mut out = a.to_vec();
    for k in 0..3 {
        let (from, along) = (b[k], b[(k + 1) % 3] - b[k]);
        let side = |p: DVec2| along.perp_dot(p - from) * turn;
        let before = std::mem::take(&mut out);
        for (i, &p) in before.iter().enumerate() {
            let q = before[(i + 1) % before.len()];
            let (sp, sq) = (side(p), side(q));
            if sp >= 0. {
                out.push(p);
            }
            if (sp > 0. && sq < 0.) || (sp < 0. && sq > 0.) {
                out.push(p.lerp(q, sp / (sp - sq)));
            }
        }
    }
    out
}

/// Facets by the square cells their bounds cover.
struct Grid {
    origin: DVec2,
    cell: DVec2,
    side: usize,
    cells: Vec<Vec<u32>>,
}
impl Grid {
    fn new(facets: &[Facet]) -> Option<Self> {
        let origin = facets.iter().map(|f| f.min).reduce(DVec2::min)?;
        let end = facets.iter().map(|f| f.max).reduce(DVec2::max)?;
        let side = ((facets.len() as f64).sqrt() as usize).clamp(1, 128);
        let cell = ((end - origin) / side as f64).max(DVec2::splat(1e-9));
        let mut grid = Self { origin, cell, side, cells: vec![vec![]; side * side] };
        for (i, f) in facets.iter().enumerate() {
            let [lo, hi] = grid.span(f);
            for y in lo[1]..=hi[1] {
                for x in lo[0]..=hi[0] {
                    grid.cells[y * side + x].push(i as u32);
                }
            }
        }
        Some(grid)
    }
    fn span(&self, f: &Facet) -> [[usize; 2]; 2] {
        [f.min, f.max].map(|p| ((p - self.origin) / self.cell).to_array().map(|c| (c.max(0.) as usize).min(self.side - 1)))
    }
    fn near(&self, f: &Facet, out: &mut Vec<u32>) {
        out.clear();
        let [lo, hi] = self.span(f);
        for y in lo[1]..=hi[1] {
            for x in lo[0]..=hi[0] {
                out.extend(&self.cells[y * self.side + x]);
            }
        }
        out.sort_unstable();
        out.dedup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{doc::Op, shapes};
    use serde_json::json;

    fn solid(op: serde_json::Value, at: [f64; 3]) -> Solid {
        let op: Op = serde_json::from_value(op).unwrap();
        let mut s = shapes::build(&op).unwrap();
        s.transform(glam::DAffine3::from_translation(DVec3::from_array(at)));
        s
    }
    fn close(got: Option<f64>, want: f64, slack: f64) {
        assert!(got.is_some_and(|d| (d - want).abs() < slack), "{got:?} is not {want}");
    }
    #[test]
    fn stops_at_the_first_thing_in_the_way() {
        let slab = solid(json!({"op":"box","size":[4,1,4]}), [0., 0., 0.]);
        let post = |x: f64| solid(json!({"op":"box","size":[1,1,1]}), [x, 5., 0.]);
        close(travel(&post(0.), &slab, DVec3::Y), 4., 1e-9);
        // Bars that cross have no corner of one over the other.
        let bar = solid(json!({"op":"box","size":[9,1,0.5]}), [0., 5., 0.]);
        let under = solid(json!({"op":"box","size":[0.5,1,9]}), [0., 0., 0.]);
        close(travel(&bar, &under, DVec3::Y), 4., 1e-9);
        // Beside it, or only sharing an edge: nothing to land on.
        assert_eq!(travel(&post(3.), &slab, DVec3::Y), None);
        assert_eq!(travel(&post(2.5), &slab, DVec3::Y), None);
        // Already inside, so it backs out.
        close(travel(&solid(json!({"op":"box","size":[1,1,1]}), [0., 0.8, 0.]), &slab, DVec3::Y), -0.2, 1e-9);
    }
    #[test]
    fn round_shapes_meet_where_spheres_would() {
        // Centres 3 to the side and 5 apart when they touch, so 4 up.
        let ball = |x: f64, y: f64| solid(json!({"op":"sphere","radius":2.5,"segments":96}), [x, y, 0.]);
        close(travel(&ball(3., 10.), &ball(0., 0.), DVec3::Y), 6., 0.02);
        close(travel(&ball(10., 3.), &ball(0., 0.), DVec3::X), 6., 0.02);
        // A ball drops into a cup's hole down to its rim.
        let ring = solid(json!({"op":"tube","radius":2,"wall":0.5,"height":1,"segments":96}), [0., 0., 0.]);
        close(travel(&ball(0., 10.), &ring, DVec3::Y), 10. - 0.5 - 2., 0.02);
    }
}
