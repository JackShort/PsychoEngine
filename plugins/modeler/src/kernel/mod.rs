//! Agent-driven modelling. A recipe program describes named parts, joints and
//! materials. The result is a pure function of the recipe and its parameters.
//!
//! The pipeline has four steps, each usable alone:
//! `recipe` runs a program and returns a [`doc::Doc`]. `eval` turns the
//! document into a [`model::Model`] of closed solids. `check` measures the
//! model and `preview` draws it. `glb` writes the interchange file that the
//! engine's ordinary importer reads.
//!
//! Conventions: metres, Y up, right-handed. The front of a model faces -Z and
//! its own right is +X. Recipes use degrees, and everything after `doc` uses
//! radians. See DESIGN.md.

pub mod bake;
pub mod bevel;
pub mod check;
pub mod coat;
pub mod compare;
pub mod csg;
pub mod doc;
pub mod edges;
pub mod eval;
pub mod eye;
pub mod fault;
pub mod finish;
pub mod follow;
pub mod glb;
pub mod keep;
pub mod levels;
pub mod lint;
pub mod mesh;
pub mod model;
pub mod organic;
pub mod parcel;
pub mod photo;
pub mod place;
pub mod preview;
pub mod profile;
pub mod reach;
pub mod recipe;
pub mod shade;
pub mod shading;
pub mod shapes;
pub mod solid;
pub mod unwrap;
pub mod weight;

pub use fault::{Fault, Result};
pub use solid::{Solid, Surface, SurfaceKind};
