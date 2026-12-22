//! Assemble exactly the same WGSL for browser pipelines and offline checks.
//! Native light adapters include code shared with installed GPU extensions.
use world::extension_gpu::illumination::{NATIVE_LOCAL, NATIVE_SUN};

pub fn link(src: &str, lighting: bool) -> String {
    link_with_f16(src, lighting, false)
}

pub fn link_with_f16(src: &str, lighting: bool, f16: bool) -> String {
    link_inner(src, lighting, f16, false)
}

/// Link a per-Master custom material shader. `disable_derivative_uniformity` is
/// triggered explicitly when the Master defines `surface` or `mask` hooks (never
/// by scanning for `oe_mat_params` so base shaders stay strict).
#[allow(dead_code)]
pub fn link_custom(src: &str, lighting: bool, disable_derivative_uniformity: bool) -> String {
    link_inner(src, lighting, false, disable_derivative_uniformity)
}

fn link_inner(src: &str, lighting: bool, f16: bool, disable_derivative_uniformity: bool) -> String {
    let diag = if disable_derivative_uniformity {
        "diagnostic(off, derivative_uniformity);\n"
    } else {
        ""
    };
    let prec = if f16 {
        format!("enable f16;\n{diag}alias hp = f16;\nalias hp2 = vec2<f16>;\nalias hp3 = vec3<f16>;\nalias hp4 = vec4<f16>;")
    } else {
        format!("{diag}alias hp = f32;\nalias hp2 = vec2f;\nalias hp3 = vec3f;\nalias hp4 = vec4f;")
    };
    let (local, sun, trace) = if lighting {
        (NATIVE_LOCAL, NATIVE_SUN, include_str!("shaders/trace.wgsl"))
    } else {
        ("", "", "")
    };
    [prec.as_str(), include_str!("shaders/global.wgsl"), local, sun, trace, src].join("\n")
}

/// `link(src, true)` with traced rays through the adapter's ray queries in
/// place of the software walk: see shaders/trace_native.wgsl.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn link_ray_query(src: &str) -> String {
    link_ray_query_custom(src, false)
}

/// `link_custom(src, true, disable_derivative_uniformity)` with hardware ray queries.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn link_ray_query_custom(src: &str, disable_derivative_uniformity: bool) -> String {
    let walk = "fn mesh_trace(o:vec3f";
    let code = link_custom(src, true, disable_derivative_uniformity);
    assert_eq!(code.matches(walk).count(), 1, "one software walk to replace");
    ["enable wgpu_ray_query;", &code.replace(walk, "fn mesh_trace_walk(o:vec3f"), include_str!("shaders/trace_native.wgsl")].join("\n")
}

/// particles.wgsl for a scene with an emitter lit by the scene, whose particles read the lamps.
pub fn scene_lit_particles() -> String {
    let none = "fn dust_lamps(p:vec3f)->vec3f{return vec3f(0.);}";
    let src = include_str!("shaders/particles.wgsl");
    assert_eq!(src.matches(none).count(), 1, "one lamp function to replace");
    link(&src.replace(none, include_str!("shaders/particle_lamps.wgsl")), true)
}

pub fn image_formation() -> String {
    let screen = include_str!("shaders/screen.wgsl");
    #[cfg(fault = "lightning_solid_wash")]
    let screen_owned = screen.replace(
        "if f.storm.y>0. && !solid {",
        "if f.storm.y>0. {",
    );
    #[cfg(fault = "lightning_solid_wash")]
    let screen = screen_owned.as_str();
    [
        NATIVE_LOCAL,
        include_str!("shaders/air.wgsl"),
        screen,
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
    fn ray_query_probe_shader_parses_and_validates() {
        validate_wgsl("probes.wgsl with ray queries", &link_ray_query(include_str!("shaders/probes.wgsl")));
    }

    #[test]
    fn reference_shader_parses_and_validates() {
        let source = [include_str!("shaders/probes.wgsl"), include_str!("shaders/reference.wgsl")].join("\n");
        validate_wgsl("reference.wgsl", &link(&source, true));
    }

    #[test]
    fn all_reverse_z_scene_shaders_parse_and_validate() {
        validate_wgsl("main.wgsl", &link(include_str!("shaders/main.wgsl"), true));
        validate_wgsl("image_formation", &link(&image_formation(), false));
        validate_wgsl("particles.wgsl", &link(include_str!("shaders/particles.wgsl"), false));
        validate_wgsl("particles.wgsl with lamps", &scene_lit_particles());
        validate_wgsl("emission.wgsl", &link(include_str!("shaders/emission.wgsl"), false));
        validate_wgsl("clouds.wgsl", &link(include_str!("shaders/clouds.wgsl"), false));
        validate_wgsl("visibility.wgsl", &link(include_str!("shaders/visibility.wgsl"), false));
        validate_wgsl("refinement.wgsl", &link(include_str!("shaders/refinement.wgsl"), false));
        validate_wgsl("vis_raster.wgsl", &link(include_str!("shaders/vis_raster.wgsl"), false));
        validate_wgsl("diagnostic_overlay.wgsl", &link(include_str!("shaders/diagnostic_overlay.wgsl"), false));
        validate_wgsl("far_field.wgsl", include_str!("shaders/far_field.wgsl"));
        validate_wgsl("debug_draw.wgsl", include_str!("shaders/debug_draw.wgsl"));
        let ui = [include_str!("shaders/ui.wgsl"), include_str!("shaders/ui-surface.wgsl")].join("\n");
        validate_wgsl("ui + ui-surface.wgsl", &ui);
        let diag = [include_str!("shaders/main.wgsl"), include_str!("shaders/diagnostics.wgsl")].join("\n");
        validate_wgsl("diagnostics.wgsl", &link(&diag, true));
    }
}
