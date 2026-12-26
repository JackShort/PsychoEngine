//! Headless authoring, durable history, packaging and local runners.
// The schema of `Visual` is one `json!` with more than 128 steps.
#![recursion_limit = "256"]
/// Effective engine version: `PSYCHOENGINE_BUILD_VERSION` when stamped at build
/// time, otherwise `CARGO_PKG_VERSION`.
pub const VERSION: &str = env!("PSYCHOENGINE_VERSION");

pub mod browser;
mod browser_layers;
pub mod project;
pub mod pack;
pub mod desktop;
pub mod collection;
pub mod change;
pub mod checkpoint;
mod shelf;
#[cfg(windows)]
mod junction;
pub mod error;
pub mod source;
pub mod store;
mod pieces;
pub mod author;
pub mod ops;
pub mod audit;
pub mod plugin;
pub mod levels;
pub mod animation;
pub mod pose_binding;
pub mod audio;
pub mod registry;
pub mod toolset;
pub mod program;
pub mod path_trace;
pub mod preview;
pub mod last_words;
pub mod clip;
pub mod reference;
pub mod topics;
pub mod dependencies;
pub mod library;
pub mod runner;
pub mod kit;
pub mod importers;
pub mod media;
pub mod radiance;
pub mod grading;
pub mod image;
pub mod interface_layer;
pub mod provenance;
pub mod assets;
pub mod baked_light;
pub mod materials;
pub mod surfaces;
pub mod service;
pub mod transport;
pub mod mcp;
pub mod jobs;
pub mod evidence;
pub mod live;
pub mod ui;
