//! Headless authoring, durable history, packaging and local runners.
/// Effective engine version: `PSYCHOENGINE_BUILD_VERSION` when stamped at build
/// time, otherwise `CARGO_PKG_VERSION`.
pub const VERSION: &str = env!("PSYCHOENGINE_VERSION");

pub mod browser;
pub mod project;
pub mod pack;
pub mod desktop;
pub mod collection;
pub mod change;
pub mod error;
pub mod source;
pub mod store;
pub mod author;
pub mod audit;
pub mod geometry;
pub mod navigation;
pub mod plugin;
pub mod plugins;
mod native_extensions;
pub mod packages;
pub mod levels;
pub mod animation;
pub mod audio;
pub mod npc;
pub mod registry;
pub mod toolset;
pub mod program;
mod preview;
pub mod reference;
pub mod topics;
pub mod dependencies;
pub mod library;
pub mod runner;
pub mod kit;
pub mod model;
pub mod media;
pub mod radiance;
pub mod grading;
pub mod image;
mod interface_layer;
pub mod fab;
pub mod assets;
pub mod materials;
pub mod surfaces;
pub mod ktx;
pub mod fbx;
pub mod prototype;
pub mod service;
pub mod transport;
pub mod mcp;
pub mod jobs;
pub mod cinema;
pub mod evidence;
pub mod live;
pub mod ui;

pub mod network;
