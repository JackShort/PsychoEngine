//! The programs of the temporal resolve, which turns the pictures of several
//! frames into one as fine as the display.
//!
//! Making a finer picture than the input and smoothing one that is as fine are
//! different work, and so is keeping apart what a player holds before the eye. One
//! program for all of it carries the work of the others over every output pixel,
//! so each job has its own.
use crate::gpu::{Bind, HDR};
use wgpu as w;

pub struct Temporal {
    layout: w::BindGroupLayout,
    programs: [w::RenderPipeline; 4],
}
impl Temporal {
    pub fn new(d: &w::Device, module: &w::ShaderModule) -> Self {
        let entry = |binding, ty| w::BindGroupLayoutEntry { binding, visibility: w::ShaderStages::FRAGMENT, ty, count: None };
        let picture = |binding| {
            entry(binding, w::BindingType::Texture {
                sample_type: w::TextureSampleType::Float { filterable: true },
                view_dimension: w::TextureViewDimension::D2,
                multisampled: false,
            })
        };
        let buffer = |binding, ty| entry(binding, w::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None });
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("temporal"),
            entries: &[
                buffer(0, w::BufferBindingType::Uniform),
                picture(1),
                picture(2),
                entry(4, w::BindingType::Sampler(w::SamplerBindingType::Filtering)),
                picture(5),
                buffer(15, w::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let bound = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("temporal"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let programs = std::array::from_fn(|n| {
            let (upscaling, holding) = (n & 1 != 0, n & 2 != 0);
            let bound = bound.clone();
            crate::gpu::render(d, module, format!("temporal {upscaling} {holding}"), move |d, module| {
                d.create_render_pipeline(&w::RenderPipelineDescriptor {
                    label: Some("temporal"),
                    layout: Some(&bound),
                    vertex: w::VertexState { module, entry_point: Some("fullscreen"), compilation_options: Default::default(), buffers: &[] },
                    primitive: Default::default(),
                    depth_stencil: None,
                    multisample: Default::default(),
                    fragment: Some(w::FragmentState {
                        module,
                        entry_point: Some("temporal"),
                        compilation_options: w::PipelineCompilationOptions {
                            constants: &[("upscaling", f64::from(u8::from(upscaling))), ("holding", f64::from(u8::from(holding)))],
                            ..Default::default()
                        },
                        targets: &[Some(HDR.into())],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
        });
        Self { layout, programs }
    }
    /// The program for an input of `scale` times the size of the picture.
    /// `holding` is whether anything in the scene is drawn before the eye.
    pub fn of(&self, scale: f32, holding: bool) -> &w::RenderPipeline {
        &self.programs[usize::from(scale < 0.99) | usize::from(holding) << 1]
    }
}
impl Bind for Temporal {
    fn layout(&self) -> w::BindGroupLayout {
        self.layout.clone()
    }
}
