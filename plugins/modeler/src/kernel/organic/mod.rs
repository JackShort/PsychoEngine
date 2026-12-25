//! Soft forms: creatures, plants, rocks, cushions and grips. Owner: organic.
//!
//! [`blend`] melts closed solids together over a distance field, [`subdivide`]
//! rounds a coarse cage, [`reduce`] brings any solid to a triangle count with
//! even triangles, [`displace`] adds seeded relief, and [`skin`] binds points
//! to bones. `field`, `grid` and `contour` turn solids into one surface, `web`
//! is a mesh that can be edited, and `remesh` evens it out.
pub(in crate::kernel) mod apart;
mod blend;
mod contour;
mod displace;
mod erode;
mod field;
mod grain;
mod grid;
mod noise;
mod quadric;
mod reduce;
mod region;
mod remesh;
pub mod skin;
mod subdivide;
mod thin;
mod web;
pub(in crate::kernel) mod wrap;

pub use blend::blend;
pub use displace::{Rough, displace};
pub(in crate::kernel) use erode::erode;
#[cfg(test)]
pub(in crate::kernel) use erode::EVEN;
pub use grain::flow;
pub(in crate::kernel) use grain::{sorted, square};
pub use reduce::reduce;
pub use subdivide::subdivide;

#[cfg(test)]
mod compare;
#[cfg(test)]
mod size_tests;
#[cfg(test)]
mod tests;
