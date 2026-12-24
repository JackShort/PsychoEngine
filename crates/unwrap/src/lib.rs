//! Give every triangle of a mesh its own place in an image.
//!
//! `charts` cuts a mesh into charts and lays them flat, with `bend` for what
//! cannot simply be unrolled. `pack` fits charts into one square at whatever
//! size fills it, and `rects` lays boxes of whole texels side by side at a
//! size that is given. The same input gives the same output on every run.
mod bend;
mod facets;
mod grow;
pub mod pack;
pub mod rects;
#[cfg(test)]
mod tests;

pub use facets::{COPLANAR, Facet, facets, mates};
pub use grow::{Chart, charts};

use glam::DVec3;

/// What is known about a surface before it is cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    /// Every triangle lies in one plane.
    #[default]
    Flat,
    /// Facets that approximate one smooth surface, such as a cylinder side.
    Curved,
    /// Added by a bevel or fillet. Shades smoothly into its neighbours.
    Bevel,
    /// Organic or imported. Hard edges come from the angle between faces.
    Free,
}

/// Neighbours in a free form that meet more sharply than this have an edge.
pub const CREASE: f64 = 0.6109; // 35 degrees

/// A welded triangle mesh in which each triangle belongs to a surface.
/// Triangles run counter-clockwise seen from outside.
#[derive(Clone, Copy, Debug)]
pub struct Shape<'a> {
    pub points: &'a [DVec3],
    pub triangles: &'a [[u32; 3]],
    /// The surface of each triangle.
    pub owner: &'a [u32],
    pub kinds: &'a [SurfaceKind],
}
impl Shape<'_> {
    pub fn corners(&self, triangle: usize) -> [DVec3; 3] {
        self.triangles[triangle].map(|i| self.points[i as usize])
    }
    /// Unnormalized. Its length is twice the area.
    pub fn cross(&self, triangle: usize) -> DVec3 {
        let [a, b, c] = self.corners(triangle);
        (b - a).cross(c - a)
    }
    pub fn normal(&self, triangle: usize) -> DVec3 {
        self.cross(triangle).normalize_or_zero()
    }
}
