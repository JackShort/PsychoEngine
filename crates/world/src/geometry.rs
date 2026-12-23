//! Authoring-only metre-space spatial queries (`AuthoredSpace`, `PointIndex`,
//! and 2D search `Region`).
//!
//! Procedural mesh generation, sweeps, boolean polygon overlays, triangulation,
//! collision fitting, terrain layers, interiors, scatter, and PCG graphs live
//! in the `pe-pcg` plugin crate (`plugins/pcg`). On non-`compiler` targets
//! (`wasm32`, `player`, `desktop`), this module compiles zero code.

#[cfg(feature = "compiler")]
use crate::{Result, Terrain};
#[cfg(feature = "compiler")]
use glam::{DVec2, DVec3, Vec3};
#[cfg(feature = "compiler")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "compiler")]
use std::cmp::Ordering;

#[cfg(feature = "compiler")]
mod index;
#[cfg(feature = "compiler")]
pub use index::{PointIndex, QueryStats};

#[cfg(feature = "compiler")]
mod space;
#[cfg(feature = "compiler")]
pub use space::{
    AuthoredSpace, EntityFilter, Neighbor, Neighborhood, SampleRequest, SpatialQuery, TerrainSample,
};

#[cfg(feature = "compiler")]
pub type Point = [f64; 2];
#[cfg(feature = "compiler")]
pub type Ring = Vec<Point>;
#[cfg(feature = "compiler")]
const REGION_EPS: f64 = 1e-10;

#[cfg(feature = "compiler")]
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub outer: Ring,
    #[serde(default)]
    pub holes: Vec<Ring>,
}

#[cfg(feature = "compiler")]
fn region_edges(r: &[Point]) -> impl Iterator<Item = (Point, Point)> + '_ {
    r.iter().copied().zip(r.iter().copied().cycle().skip(1))
}
#[cfg(feature = "compiler")]
fn region_area(r: &[Point]) -> f64 {
    if r.is_empty() {
        return 0.;
    }
    let p = DVec2::from_array(r[0]);
    region_edges(r)
        .map(|(a, b)| (DVec2::from_array(a) - p).perp_dot(DVec2::from_array(b) - p))
        .sum::<f64>()
        * 0.5
}
#[cfg(feature = "compiler")]
fn region_cmp(a: &Point, b: &Point) -> Ordering {
    a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
}
#[cfg(feature = "compiler")]
fn region_turn(a: Point, b: Point, c: Point) -> f64 {
    let p = DVec2::from_array(a);
    (DVec2::from_array(b) - p).perp_dot(DVec2::from_array(c) - p)
}
#[cfg(feature = "compiler")]
fn region_crosses(a: Point, b: Point, c: Point, d: Point) -> bool {
    for i in 0..2 {
        if a[i].max(b[i]) < c[i].min(d[i]) - REGION_EPS
            || c[i].max(d[i]) < a[i].min(b[i]) - REGION_EPS
        {
            return false;
        }
    }
    let spans = |x: f64, y: f64| x.max(y) >= -REGION_EPS && x.min(y) <= REGION_EPS;
    spans(region_turn(a, b, c), region_turn(a, b, d))
        && spans(region_turn(c, d, a), region_turn(c, d, b))
}
#[cfg(feature = "compiler")]
fn ring_contains(r: &[Point], p: Point) -> bool {
    let mut inside = false;
    for (a, b) in region_edges(r) {
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        {
            inside = !inside
        }
    }
    inside
}
#[cfg(feature = "compiler")]
fn rings_meet(a: &[Point], b: &[Point]) -> bool {
    region_edges(a).any(|(p, q)| region_edges(b).any(|(r, s)| region_crosses(p, q, r, s)))
}
#[cfg(feature = "compiler")]
fn orient_ring(r: &mut Ring, hole: bool) {
    if (region_area(r) > 0.) == hole {
        r.reverse()
    }
    if let Some((i, _)) = r.iter().enumerate().min_by(|a, b| region_cmp(a.1, b.1)) {
        r.rotate_left(i)
    }
}
#[cfg(feature = "compiler")]
pub fn validate_path_2d(r: &[Point]) -> Result<()> {
    if !(2..=4096).contains(&r.len())
        || r.iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 4096.)
        || r.windows(2)
            .any(|v| DVec2::from_array(v[0]).distance_squared(DVec2::from_array(v[1])) < 1e-12)
    {
        return Err(
            "Expected 2–4096 finite XZ points within ±4096 m without duplicate neighbours".into(),
        );
    }
    Ok(())
}
#[cfg(feature = "compiler")]
fn validate_ring(r: &mut Ring, hole: bool) -> Result<()> {
    if r.first() == r.last() {
        r.pop();
    }
    validate_path_2d(r)?;
    let n = r.len();
    if n < 3 || region_area(r).abs() < 1e-9 {
        return Err("Collapsed polygon contour".into());
    }
    for i in 0..n {
        let (a, b, c) = (r[i], r[(i + 1) % n], r[(i + 2) % n]);
        let p = DVec2::from_array(b);
        if region_turn(a, b, c).abs() < REGION_EPS
            && (DVec2::from_array(a) - p).dot(DVec2::from_array(c) - p) > 0.
        {
            return Err(format!("Backtracking polygon edge at {i}"));
        }
        for j in i + 2..n {
            if (j + 1) % n != i && region_crosses(a, b, r[j], r[(j + 1) % n]) {
                return Err(format!("Self-intersection between edges {i} and {j}"));
            }
        }
    }
    orient_ring(r, hole);
    Ok(())
}

#[cfg(feature = "compiler")]
impl Region {
    pub fn area(&self) -> f64 {
        region_area(&self.outer).abs()
            - self.holes.iter().map(|r| region_area(r).abs()).sum::<f64>()
    }
    pub fn contains(&self, p: Point) -> bool {
        ring_contains(&self.outer, p) && !self.holes.iter().any(|h| ring_contains(h, p))
    }
    pub fn vertices(&self) -> usize {
        self.outer.len() + self.holes.iter().map(Vec::len).sum::<usize>()
    }
    pub fn normalized(&self) -> Result<Self> {
        if self.vertices() > 4096 || self.holes.len() > 256 {
            return Err("Region exceeds 4096 points or 256 holes".into());
        }
        let mut r = self.clone();
        validate_ring(&mut r.outer, false)?;
        for h in &mut r.holes {
            validate_ring(h, true)?
        }
        for (i, h) in r.holes.iter().enumerate() {
            if !ring_contains(&r.outer, h[0]) || rings_meet(&r.outer, h) {
                return Err(format!("Hole {i} touches or escapes its outer ring"));
            }
            for other in &r.holes[..i] {
                if ring_contains(other, h[0])
                    || ring_contains(h, other[0])
                    || rings_meet(h, other)
                {
                    return Err(format!("Hole {i} overlaps another hole"));
                }
            }
        }
        r.holes.sort_by(|a, b| region_cmp(&a[0], &b[0]));
        Ok(r)
    }
}

#[cfg(feature = "compiler")]
fn vector(a: [f32; 3]) -> DVec3 {
    Vec3::from_array(a).as_dvec3()
}
