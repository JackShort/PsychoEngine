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
    let (local, sun, trace) = if lighting {
        (NATIVE_LOCAL, NATIVE_SUN, include_str!("shaders/trace.wgsl"))
    } else {
        ("", "", "")
    };
    [prec, include_str!("shaders/global.wgsl"), local, sun, trace, src].join("\n")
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

#[cfg(test)]
mod live_shader_tests {
    use super::*;

    fn validate_wgsl(name: &str, wgsl: &str) {
        let module = naga::front::wgsl::parse_str(wgsl)
            .unwrap_or_else(|e| panic!("{name} WGSL parse error:\n{}", e.emit_to_string(wgsl)));
        let mut validator = naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        );
        validator
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name} WGSL validation error:\n{}", e.emit_to_string(wgsl)));
    }

    #[test]
    fn live_diagnostic_shaders_parse_and_validate() {
        let present = include_str!("shaders/diagnostic_live_present.wgsl");
        validate_wgsl("diagnostic_live_present.wgsl", present);
        let forward = [
            include_str!("shaders/main.wgsl"),
            include_str!("shaders/diagnostic_live.wgsl"),
        ]
        .join("\n");
        let linked = link(&forward, true);
        validate_wgsl("diagnostic_live.wgsl", &linked);
    }

    #[test]
    fn reference_shader_parses_and_validates() {
        let source = [include_str!("shaders/probes.wgsl"), include_str!("shaders/reference.wgsl")].join("\n");
        validate_wgsl("reference.wgsl", &link(&source, true));
    }
}
