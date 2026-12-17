//! Assemble exactly the same WGSL for browser pipelines and offline checks.
//! Native light adapters include code shared with installed GPU extensions.
use world::extension_gpu::illumination::{NATIVE_LOCAL, NATIVE_SUN};

pub fn link(src: &str, lighting: bool) -> String {
    let (local, sun) = if lighting {
        (NATIVE_LOCAL, NATIVE_SUN)
    } else {
        ("", "")
    };
    [include_str!("shaders/global.wgsl"), local, sun, src].join("\n")
}

pub fn image_formation() -> String {
    [
        NATIVE_LOCAL,
        include_str!("shaders/air.wgsl"),
        world::water::WGSL,
        include_str!("shaders/water.wgsl"),
        include_str!("shaders/screen.wgsl"),
    ]
    .join("\n")
}
