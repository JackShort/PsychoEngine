//! Light under skin near the camera. The opaque pass writes diffuse light on
//! skin to its own attachment, and one screen pass spreads it with the
//! diffusion profile before any transparent surface draws. Skin whose
//! scattering spans under a pixel never reaches the pass: its surface shader
//! holds the same profile integrated over curvature.
use crate::gpu::{buf, group, shader, tex, HDR};
use art::visual::skin::{MEAN_RADII, SHAPE, TAPS, taps};
use wgpu as w;

/// Mean red radius in pixels where the screen pass starts to carry the
/// scattering, and where it carries all of it. The shaders hold the same.
pub const NEAR: [f32; 2] = [0.75, 2.];
/// Widest tap in pixels.
pub const LIMIT: f32 = 48.;

/// Mean red radius in pixels of skin with a scattering `weight`, `distance`
/// metres along the view axis, through a lens of `focal` pixels.
pub fn reach(weight: f32, focal: f32, distance: f32) -> f32 {
    let level = (weight * 7.).round().clamp(1., 7.);
    MEAN_RADII * SHAPE[0] * level / 7. * focal / distance.max(1e-3)
}
pub fn source() -> String {
    let rows = taps().map(|[r, turn]| format!("vec2f({r:.5},{turn:.5})")).join(",");
    let table = format!("const SKIN_COUNT={TAPS}u;\nconst SKIN_TAPS=array<vec2f,{TAPS}>({rows});");
    include_str!("shaders/skin.wgsl").replace("/*SKIN_TAPS*/", &table)
}
/// The pass adds what scattering changes to the opaque colour and leaves
/// that target's alpha, the ambient share, alone.
pub fn pipeline(d: &w::Device) -> w::RenderPipeline {
    crate::gpu::render(d, &shader(d, "skin diffusion", &source(), false), "skin diffusion".into(), create)
}
fn create(d: &w::Device, module: &w::ShaderModule) -> w::RenderPipeline {
    let add = w::BlendComponent { src_factor: w::BlendFactor::One, dst_factor: w::BlendFactor::One, operation: w::BlendOperation::Add };
    d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("skin diffusion"),
        layout: None,
        vertex: w::VertexState { module, entry_point: Some("fullscreen"), compilation_options: Default::default(), buffers: &[] },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module,
            entry_point: Some("skin_diffusion"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState { format: HDR, blend: Some(w::BlendState { color: add, alpha: add }), write_mask: w::ColorWrites::COLOR })],
        }),
        multiview_mask: None,
        cache: None,
    })
}
pub fn bind(d: &w::Device, pipeline: &w::RenderPipeline, uniform: &w::Buffer, light: &w::TextureView, depth: &w::TextureView) -> w::BindGroup {
    group(d, pipeline, &[buf(0, uniform), tex(1, light), tex(2, depth)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(source: &str, name: &str) -> Vec<f32> {
        let start = source.find(&format!("const {name}=")).unwrap_or_else(|| panic!("{name}"));
        let line = source[start..].lines().next().unwrap();
        let inner = line.split_once('(').map_or(line.split_once('=').unwrap().1, |(_, rest)| rest);
        inner.trim_end_matches([';', ')']).split(',').map(|v| v.trim().trim_end_matches('.').parse().unwrap()).collect()
    }

    #[test]
    fn the_shaders_hold_the_profile_the_cooker_tests() {
        let surface = include_str!("shaders/main.wgsl");
        let filter = source();
        for text in [surface, filter.as_str()] {
            assert_eq!(constant(text, "SKIN_SHAPE"), SHAPE);
            assert_eq!(constant(text, "SKIN_NEAR"), NEAR);
        }
        assert_eq!(constant(&filter, "SKIN_LIMIT"), [LIMIT]);
        assert!(filter.contains(&format!("const SKIN_COUNT={TAPS}u;")) && !filter.contains("/*SKIN_TAPS*/"));
        // The response to curvature, the thickness byte and the share that
        // crosses thin skin, as art::visual::skin writes them.
        for line in [
            "let w=1.65*k*inverseSqrt(1.+4.4*k*k)+1e-5;",
            "return .5*(x+sqrt(x*x+w2))/(sqrt(1.+w2)+w2*asinh(1./w));",
            "return select(1.,.0005*exp2((step-1.)/18.),step>0.);",
            "return .25*exp(-metres/shape)+.75*exp(-metres/(3.*shape));",
            "smoothstep(SKIN_NEAR.x,SKIN_NEAR.y,2.5*px)",
        ] {
            assert!(surface.contains(line), "{line}");
        }
        assert!(filter.contains("smoothstep(SKIN_NEAR.x,SKIN_NEAR.y,2.5*whole.x*scale)"));
        assert_eq!(MEAN_RADII, 2.5);
    }

    #[test]
    fn skin_at_a_distance_stays_out_of_the_screen_pass() {
        // A 1080 line frame through a 35 degree lens.
        let focal = 540. / 17.5f32.to_radians().tan();
        assert!(reach(1., focal, 0.5) > NEAR[1]);
        assert!(reach(1., focal, 4.) < NEAR[0]);
        assert!(reach(0.1, focal, 1.) < reach(1., focal, 1.) / 6.);
        assert_eq!(reach(0., focal, 1.), reach(1. / 7., focal, 1.));
    }
}
