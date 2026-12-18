//! Assemble exactly the same WGSL for browser pipelines and offline checks.
//! Native light adapters include code shared with installed GPU extensions.
use world::extension_gpu::illumination::{NATIVE_LOCAL, NATIVE_SUN};

pub fn link(src: &str, lighting: bool) -> String {
    link_with_f16(src, lighting, false)
}

pub fn link_with_f16(src: &str, lighting: bool, f16: bool) -> String {
    let prec = if f16 {
        "enable f16;\nalias hp = f16;\nalias hp2 = vec2<f16>;\nalias hp3 = vec3<f16>;\nalias hp4 = vec4<f16>;"
    } else {
        "alias hp = f32;\nalias hp2 = vec2f;\nalias hp3 = vec3f;\nalias hp4 = vec4f;"
    };
    let (local, sun) = if lighting {
        (NATIVE_LOCAL, NATIVE_SUN)
    } else {
        ("", "")
    };
    [prec, include_str!("shaders/global.wgsl"), local, sun, src].join("\n")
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
