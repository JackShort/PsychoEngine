//! Render plugin entry point for `pe-vehicles`.
//!
//! Vehicles render through PsychoEngine's core entity mesh/transform pipeline
//! rather than custom GPU passes or WGSL shaders, so `register_render()` is a
//! clean zero-allocation no-op allowing target binaries (`pe`, `player`,
//! `desktop`) to invoke `pe_vehicles::register_all()` uniformly.

use ::render::plugin::RenderStage;

/// Render stages registered by `pe-vehicles` (none; zero GPU allocation).
pub const STAGES: &[RenderStage] = &[];

/// Register `VehiclesPlugin` render hooks (no-op: vehicles use core mesh rendering).
pub fn register_render() {}
