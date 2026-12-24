//! Shared native illumination WGSL shader snippets.

pub const NATIVE_LOCAL: &str = concat!(
    include_str!("illumination/local.wgsl"),
    "\n",
    include_str!("../../../render/src/shaders/sources.wgsl"),
    "\n",
    include_str!("../../../render/src/shaders/trace_walk.wgsl")
);

pub const NATIVE_SUN: &str = concat!(
    include_str!("illumination/sun.wgsl"),
    "\n",
    include_str!("../../../render/src/shaders/light.wgsl"),
    "\n",
    include_str!("../../../render/src/shaders/area.wgsl")
);
