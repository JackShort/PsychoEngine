//! Shared native illumination WGSL shader snippets.

pub const NATIVE_LOCAL: &str = crate::wgsl!(
    "illumination/local.wgsl",
    "../../../render/src/shaders/sources.wgsl",
    "../../../render/src/shaders/trace_walk.wgsl"
);

pub const NATIVE_SUN: &str = crate::wgsl!(
    "illumination/sun.wgsl",
    "../../../render/src/shaders/light.wgsl",
    "../../../render/src/shaders/area.wgsl"
);
