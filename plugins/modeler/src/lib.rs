//! `pe-modeler`: agents describe an object as a recipe, and it becomes a model
//! with named parts, joints, textures and colliders.
//!
//! One crate with two halves:
//!
//! - [`kernel`] turns a recipe into a closed, checked and textured model and
//!   writes it as a glb. It knows nothing of the engine: no project, no
//!   scene, no files. `DESIGN.md` is its contract.
//! - Everything else is behind the feature `author`: the commands
//!   `model.build` and `model.inspect` with their history, pictures,
//!   comparison, merging and placement in a scene.
//!
//! The engine, the importer and every crate that only the commands need are
//! optional and come with `author`. Without it this crate is the kernel alone,
//! so a kernel that reaches for the engine does not compile:
//!
//! ```sh
//! cargo test -p pe-modeler                             # the kernel
//! cargo test -p pe-modeler --features author           # and the commands
//! ```
//!
//! Beside `src` are `recipes`, which ship as examples together with the
//! function list `API.md`, `library` with the parts that every recipe can use,
//! and `examples` and `tests`, which use the kernel only.
pub mod kernel;

#[cfg(feature = "author")]
pub mod author;
#[cfg(feature = "author")]
mod bake;
#[cfg(feature = "author")]
mod build;
#[cfg(feature = "author")]
mod changes;
#[cfg(feature = "author")]
mod diff;
#[cfg(feature = "author")]
mod drive;
#[cfg(feature = "author")]
mod export;
#[cfg(feature = "author")]
mod game;
#[cfg(feature = "author")]
mod graft;
#[cfg(feature = "author")]
pub mod guide;
#[cfg(feature = "author")]
pub mod images;
#[cfg(feature = "author")]
mod inspect;
#[cfg(feature = "author")]
mod item;
#[cfg(feature = "author")]
mod kitchen;
#[cfg(feature = "author")]
mod levels;
#[cfg(feature = "author")]
mod lint;
#[cfg(feature = "author")]
pub mod merge;
#[cfg(feature = "author")]
pub mod mesh;
#[cfg(feature = "author")]
mod outline;
#[cfg(feature = "author")]
mod own;
#[cfg(feature = "author")]
mod parts;
#[cfg(feature = "author")]
mod photo;
#[cfg(feature = "author")]
mod pictures;
#[cfg(feature = "author")]
mod place;
#[cfg(feature = "author")]
mod progress;
#[cfg(feature = "author")]
mod raw;
#[cfg(feature = "author")]
mod record;
#[cfg(feature = "author")]
mod reference;
#[cfg(feature = "author")]
mod shared;
#[cfg(feature = "author")]
pub mod shelf;
#[cfg(feature = "author")]
mod sides;
#[cfg(feature = "author")]
mod skin;
#[cfg(feature = "author")]
mod stash;

#[cfg(all(test, feature = "author"))]
mod again_tests;
#[cfg(all(test, feature = "author"))]
mod bake_tests;
#[cfg(all(test, feature = "author"))]
mod cheap_tests;
#[cfg(all(test, feature = "author"))]
mod shell_tests;
#[cfg(all(test, feature = "author"))]
mod drive_tests;
#[cfg(all(test, feature = "author"))]
mod game_tests;
#[cfg(all(test, feature = "author"))]
mod import_tests;
#[cfg(all(test, feature = "author"))]
mod joint_tests;
#[cfg(all(test, feature = "author"))]
mod keep_tests;
#[cfg(all(test, feature = "author"))]
mod level_tests;
#[cfg(all(test, feature = "author"))]
mod library_tests;
#[cfg(all(test, feature = "author"))]
mod merge_tests;
#[cfg(all(test, feature = "author"))]
mod place_tests;
#[cfg(all(test, feature = "author"))]
mod reach_tests;
#[cfg(all(test, feature = "author"))]
mod record_tests;
#[cfg(all(test, feature = "author"))]
mod shared_tests;
#[cfg(all(test, feature = "author"))]
mod tests;
#[cfg(all(test, feature = "author"))]
mod weight_tests;

#[cfg(feature = "author")]
use kitchen::*;
#[cfg(feature = "author")]
pub use {author::register_all, bake::bake, build::build, export::export, inspect::inspect, levels::{compare, levels}, parts::parts, photo::camera, raw::mesh as mesh_from_lists};
