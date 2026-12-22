//! Unit and live GPU render + readback tests for Phase 1 programmable custom
//! materials, 32 KiB uniform parameter buffer (`@binding(16)`), tangent-space
//! bump normals, `Masked` coverage & shadow cutouts, `Translucent` blending,
//! procedural stdlib + `MaterialFunction` + multi-texture `oe_sample`, 60 Hz
//! zero-recompile parameter updates, and headless GPU material baking.

use super::*;
use crate::materials::custom::{CustomMaterials, CustomShaderSpec};
use std::collections::BTreeMap;
use world::materials::{
    BlendMode, FnParam, MaterialAsset, MaterialFunction, MaterialInstance, ParamKind, ParamSpec,
    ParamValue, WgslType,
};
use world::{MaterialOverride, Presentation};

fn wait_gpu<F: std::future::Future>(d: Option<&wgpu::Device>, f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let waker = std::task::Waker::noop();
    let mut cx = std::task::Context::from_waker(waker);
    loop {
        if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        if let Some(dev) = d {
            let _ = dev.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(std::time::Duration::from_millis(4)),
            });
        } else {
            std::thread::yield_now();
        }
    }
}

fn request_test_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    use wgpu as w;
    let instance = w::Instance::default();
    let adapter = wait_gpu(
        None,
        instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }),
    )
    .ok()?;
    wait_gpu(
        None,
        adapter.request_device(&w::DeviceDescriptor {
            label: Some("custom material GPU test"),
            ..Default::default()
        }),
    )
    .ok()
}

fn ortho_camera() -> crate::rig::View {
    let eye = vec3(0.0, 0.0, 5.0);
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    // Reverse-Z orthographic projection covering X in [-1, 1], Y in [-1, 1].
    // Map near (z_view = -0.1) -> 1.0, far (z_view = -10.0) -> 0.0.
    let near = 0.1_f32;
    let far = 10.0_f32;
    let mut proj = Mat4::orthographic_rh(-1.0, 1.0, -1.0, 1.0, near, far);
    // Flip Z for Reverse-Z: z_ndc = (far + z_view) / (far - near)
    proj.z_axis.z = 1.0 / (far - near);
    proj.w_axis.z = far / (far - near);
    crate::rig::View {
        eye,
        clip: proj * view,
        px: 64.0,
        compact: false,
    }
}

fn flat_project() -> Project {
    let mut project = world::fixtures::example();
    project.game.terrain = Some(world::Terrain::default());
    project
}

fn init_state(project: &Project) -> world::State {
    if project.scene.entities.iter().any(|e| e.components.camera.is_some()) {
        let nav = world::Navigation::cook(project);
        return world::State::start(project, &nav, 1, 0).unwrap();
    }
    let mut with_cam = project.clone();
    with_cam.scene.entities.push(world::Entity {
        id: "__test_camera".into(),
        name: "Test Camera".into(),
        parent: None,
        tags: vec![],
        components: world::Components {
            transform: world::Transform::at(0.0, 0.0, 5.0),
            camera: Some(world::Camera {
                target: [0.0, 0.0, 0.0],
                fov: 50.0,
                grade: None,
                optics: None,
                near_meters: None,
                far_meters: None,
                viewmodel_fov: None,
                viewmodel_near_meters: None,
                viewmodel: None,
            }),
            ..Default::default()
        },
    });
    let nav = world::Navigation::cook(&with_cam);
    world::State::start(&with_cam, &nav, 1, 0).unwrap()
}

fn scalar_spec(default: f32) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Scalar,
        default: ParamValue::Scalar(default),
        min: None,
        max: None,
        description: None,
    }
}

fn color_spec(hex: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Color,
        default: ParamValue::Text(hex.into()),
        min: None,
        max: None,
        description: None,
    }
}

fn surface_spec(id: &str) -> ParamSpec {
    ParamSpec {
        kind: ParamKind::Surface,
        default: ParamValue::Text(id.into()),
        min: None,
        max: None,
        description: None,
    }
}

struct TestLayer<'a> {
    rgb: &'a [u8],
    orm: &'a [u8],
}

struct CustomGpuHarness {
    d: wgpu::Device,
    q: wgpu::Queue,
    size: u32,
    spec: CustomShaderSpec,
    solid_depth_pipe: wgpu::RenderPipeline,
    coverage_pipe: wgpu::RenderPipeline,
    shadow_pipe: wgpu::RenderPipeline,
    model_pipe: wgpu::RenderPipeline,
    transparent_pipe: wgpu::RenderPipeline,
    color_tex: wgpu::Texture,
    motion_tex: wgpu::Texture,
    depth_tex: wgpu::Texture,
    shadow_depth_tex: wgpu::Texture,
    frame_buf: wgpu::Buffer,
    vbuf: wgpu::Buffer,
    idx_buf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    inst_ids: wgpu::Buffer,
    bind_solid_depth: wgpu::BindGroup,
    bind_coverage: wgpu::BindGroup,
    bind_shadow: wgpu::BindGroup,
    bind_model: wgpu::BindGroup,
    bind_transparent: wgpu::BindGroup,
    bind_refract: wgpu::BindGroup,
}

impl CustomGpuHarness {
    fn new(
        d: wgpu::Device,
        q: wgpu::Queue,
        project: &Project,
        custom: &CustomMaterials,
        vertices: &[ModelVertex],
        indices: &[u32],
        size: u32,
        edge: u32,
        layers: &[TestLayer<'_>],
        max_instances: usize,
    ) -> Self {
        use crate::gpu::{buf, empty, group, sample, tex, upload};
        use wgpu as w;

        let spec = CustomShaderSpec::from_project(project);
        let raw_main = spec.apply(include_str!("shaders/main.wgsl").to_owned());
        let src = crate::materials::link_virtual(crate::materials::link(raw_main, false), false);
        let linked = crate::gpu::shader_source::link(&src, true);
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("custom material test shader"),
            source: w::ShaderSource::Wgsl(linked.into()),
        });

        let formats = [w::TextureFormat::Rgba16Float, w::TextureFormat::Rgba16Float];
        let solid_depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
        let coverage_pipe = crate::gpu::raster(&d, &module, "visual", Some("coverage"), &formats, true);
        let shadow_pipe = crate::gpu::raster(&d, &module, "visual_near", Some("visual_cutout"), &[], true);
        let model_pipe = crate::gpu::forward_surface(
            &d,
            &module,
            "visual",
            "model_surface",
            &formats,
            crate::gpu::ForwardFeatures::default(),
        );
        let transparent_pipe = crate::gpu::forward_surface(
            &d,
            &module,
            "visual",
            "transparent",
            &formats,
            crate::gpu::ForwardFeatures::default(),
        );

        let mk_rt = |label: &str, format: w::TextureFormat, usage: w::TextureUsages| {
            d.create_texture(&w::TextureDescriptor {
                label: Some(label),
                size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let color_tex = mk_rt(
            "cm color",
            w::TextureFormat::Rgba16Float,
            w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        );
        let motion_tex = mk_rt("cm motion", w::TextureFormat::Rgba16Float, w::TextureUsages::RENDER_ATTACHMENT);
        let depth_tex = mk_rt(
            "cm depth",
            crate::gpu::DEPTH,
            w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        );
        let shadow_depth_tex = mk_rt(
            "cm shadow",
            crate::gpu::DEPTH,
            w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        );

        let make_1x1 = |format: w::TextureFormat, count: u32, px: Option<&[u8]>| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: Some("cm dummy"),
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: count },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if let Some(bytes) = px {
                for l in 0..count {
                    q.write_texture(
                        w::TexelCopyTextureInfo {
                            texture: &t,
                            mip_level: 0,
                            origin: w::Origin3d { x: 0, y: 0, z: l },
                            aspect: w::TextureAspect::All,
                        },
                        bytes,
                        w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
                        w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    );
                }
            }
            t.create_view(&w::TextureViewDescriptor {
                dimension: Some(if count > 1 {
                    w::TextureViewDimension::D2Array
                } else {
                    w::TextureViewDimension::D2
                }),
                ..Default::default()
            })
        };

        let white = [255u8, 255, 255, 255];
        let sun_pair = make_1x1(w::TextureFormat::Depth32Float, 4, None);
        let sun_distant = make_1x1(w::TextureFormat::Depth32Float, 2, None);
        let local_depth = make_1x1(w::TextureFormat::Depth32Float, 2, None);
        let noise_view = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
        let sky_view = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&[64, 96, 140, 255]));
        let local_rad = d
            .create_texture(&w::TextureDescriptor {
                label: Some("cm cube"),
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
            })
            .create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::CubeArray),
                ..Default::default()
            });
        let light_profiles = make_1x1(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let cloud_shadow = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

        let layer_count = layers.len().max(2) as u32;
        let mk_mat_arr = |is_orm: bool| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: Some(if is_orm { "cm orm" } else { "cm rgb" }),
                size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: layer_count },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            for (slot, data) in layers.iter().enumerate() {
                let bytes = if is_orm { data.orm } else { data.rgb };
                q.write_texture(
                    w::TexelCopyTextureInfo {
                        texture: &t,
                        mip_level: 0,
                        origin: w::Origin3d { x: 0, y: 0, z: slot as u32 },
                        aspect: w::TextureAspect::All,
                    },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(edge * 4), rows_per_image: Some(edge) },
                    w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
                );
            }
            t.create_view(&w::TextureViewDescriptor {
                dimension: Some(w::TextureViewDimension::D2Array),
                ..Default::default()
            })
        };
        let mat_rgb = mk_mat_arr(false);
        let mat_orm = mk_mat_arr(true);

        let mut surfaces_data = [[0.0f32; 4]; art::material::MAX_LAYERS];
        for slot in 0..layers.len() {
            surfaces_data[slot] = [edge as f32, 0.0, 0.0, edge as f32];
        }
        let surfaces_buf = upload(&d, "cm surfaces", B::UNIFORM, &surfaces_data);

        let tile_sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            address_mode_u: w::AddressMode::Repeat,
            address_mode_v: w::AddressMode::Repeat,
            ..Default::default()
        });
        let shadow_sampler = d.create_sampler(&w::SamplerDescriptor {
            compare: Some(w::CompareFunction::GreaterEqual),
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });

        let storage_zero = |bytes: usize| empty(&d, "cm zero storage", B::STORAGE, bytes);
        let uniform_zero = |bytes: usize| empty(&d, "cm zero uniform", B::UNIFORM, bytes);
        let probes_buf = storage_zero(256);
        let lights_buf = storage_zero(256);
        let clusters_buf = storage_zero(256);
        let nodes_buf = storage_zero(256);
        let joints_buf = upload(
            &d,
            "cm joints",
            B::STORAGE,
            &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }],
        );
        let deltas_buf = upload(&d, "cm deltas", B::STORAGE, &[0u32; 4]);
        let lamp_book_buf = uniform_zero(192 * 16 + 512 * 80);
        let lamp_tables_buf = uniform_zero(576 * 16 + 8 * 16);
        let frame_buf = empty(
            &d,
            "cm frame",
            B::UNIFORM | B::COPY_DST,
            std::mem::size_of::<crate::lighting::Frame>(),
        );

        let vbuf = upload(&d, "cm verts", B::VERTEX, vertices);
        let idx_buf = upload(&d, "cm indices", B::INDEX, indices);
        let cap = max_instances.max(8);
        let ibuf = empty(&d, "cm inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>() * cap);
        let ids: Vec<u32> = (0..cap as u32).collect();
        let inst_ids = upload(&d, "cm ids", B::VERTEX, &ids);

        let bind_solid_depth = group(
            &d,
            &solid_depth_pipe,
            &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf)],
        );

        let mk_mask = |pipe: &w::RenderPipeline| {
            let mut list = vec![
                buf(0, &frame_buf),
                sample(9, &tile_sampler),
                tex(10, &mat_rgb),
                buf(12, &surfaces_buf),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf),
            ];
            if spec.mask_needs_orm() {
                list.push(tex(11, &mat_orm));
            }
            if spec.mask_needs_params() {
                list.push(buf(16, &custom.buffer));
            }
            group(&d, pipe, &list)
        };
        let bind_coverage = mk_mask(&coverage_pipe);
        let bind_shadow = mk_mask(&shadow_pipe);

        let mk_fwd = |pipe: &w::RenderPipeline| {
            let mut list = vec![
                buf(0, &frame_buf),
                tex(39, &sun_pair),
                sample(3, &shadow_sampler),
                tex(37, &sun_distant),
                buf(28, &lights_buf),
                buf(29, &clusters_buf),
                buf(6, &probes_buf),
                tex(8, &noise_view),
                sample(9, &tile_sampler),
                tex(10, &mat_rgb),
                tex(11, &mat_orm),
                buf(12, &surfaces_buf),
                buf(13, &nodes_buf),
                tex(22, &sky_view),
                sample(23, &tile_sampler),
                tex(32, &local_rad),
                tex(33, &local_depth),
                buf(44, &lamp_book_buf),
                tex(45, &light_profiles),
                buf(46, &lamp_tables_buf),
                tex(47, &cloud_shadow),
                sample(34, &shadow_sampler),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf),
            ];
            if spec.surface_needs_params() {
                list.push(buf(16, &custom.buffer));
            }
            group(&d, pipe, &list)
        };
        let bind_model = mk_fwd(&model_pipe);
        let bind_transparent = mk_fwd(&transparent_pipe);

        let dummy_scene = make_1x1(w::TextureFormat::Rgba16Float, 1, None);
        let dummy_depth = make_1x1(crate::gpu::DEPTH, 1, None);
        let bind_refract = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("cm refract"),
            layout: &transparent_pipe.get_bind_group_layout(1),
            entries: &[tex(0, &dummy_scene), tex(1, &dummy_depth), sample(2, &tile_sampler)],
        });

        Self {
            d,
            q,
            size,
            spec,
            solid_depth_pipe,
            coverage_pipe,
            shadow_pipe,
            model_pipe,
            transparent_pipe,
            color_tex,
            motion_tex,
            depth_tex,
            shadow_depth_tex,
            frame_buf,
            vbuf,
            idx_buf,
            ibuf,
            inst_ids,
            bind_solid_depth,
            bind_coverage,
            bind_shadow,
            bind_model,
            bind_transparent,
            bind_refract,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene(
        &self,
        cam: &crate::rig::View,
        sun_dir: Vec3,
        debug_mode: u32,
        instances: &[Object],
        solid_draws: &[(Range<u32>, Range<u32>)],
        masked_draws: &[(Range<u32>, Range<u32>)],
        transparent_draws: &[(Range<u32>, Range<u32>)],
    ) -> Vec<[f32; 4]> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        let mut fr = crate::lighting::Frame::default();
        fr.clip = cam.clip;
        fr.previous = cam.clip;
        fr.eye = cam.eye.extend(0.0);
        fr.view = Vec3::NEG_Z.extend(0.0);
        fr.screen = vec4(self.size as f32, self.size as f32, 1.0, 0.0);
        fr.lens = vec4(self.size as f32, 0.0, 0.0, 1.0);
        fr.sun = sun_dir.normalize().extend(1.0);
        fr.sun_near = Mat4::from_translation(vec3(10.0, 10.0, 10.0));
        fr.sun_far = Mat4::from_translation(vec3(10.0, 10.0, 10.0));
        fr.direct = vec4(6.0, 6.0, 6.0, 1.0);
        fr.zenith = vec4(0.2, 0.2, 0.2, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.settings = [0, 0, debug_mode, 0];
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];

        self.q.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fr));
        if !instances.is_empty() {
            self.q.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(instances));
        }

        let color_view = self.color_tex.create_view(&Default::default());
        let motion_view = self.motion_tex.create_view(&Default::default());
        let depth_view = self.depth_tex.create_view(&Default::default());

        let mut enc = self.d.create_command_encoder(&Default::default());
        // Pass 1: Reverse-Z prepass (solid_depth for solid opaque, coverage for masked opaque).
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("cm depth/coverage"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                    Some(w::RenderPassColorAttachment {
                        view: &motion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Clear(0.0), store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !solid_draws.is_empty() {
                pass.set_pipeline(&self.solid_depth_pipe);
                pass.set_bind_group(0, &self.bind_solid_depth, &[]);
                pass.set_vertex_buffer(0, self.vbuf.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst) in solid_draws {
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
            if !masked_draws.is_empty() {
                pass.set_pipeline(&self.coverage_pipe);
                pass.set_bind_group(0, &self.bind_coverage, &[]);
                pass.set_vertex_buffer(0, self.vbuf.slice(..));
                pass.set_vertex_buffer(1, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst) in masked_draws {
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
        }
        // Pass 2: Forward opaque + transparent shading.
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("cm forward"),
                color_attachments: &[
                    Some(w::RenderPassColorAttachment {
                        view: &color_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                    Some(w::RenderPassColorAttachment {
                        view: &motion_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: w::Operations { load: w::LoadOp::Clear(w::Color::BLACK), store: w::StoreOp::Store },
                    }),
                ],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Load, store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            if !solid_draws.is_empty() || !masked_draws.is_empty() {
                pass.set_pipeline(&self.model_pipe);
                pass.set_bind_group(0, &self.bind_model, &[]);
                pass.set_vertex_buffer(0, self.vbuf.slice(..));
                pass.set_vertex_buffer(1, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst) in solid_draws.iter().chain(masked_draws.iter()) {
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
            if !transparent_draws.is_empty() {
                pass.set_pipeline(&self.transparent_pipe);
                pass.set_bind_group(0, &self.bind_transparent, &[]);
                pass.set_bind_group(1, &self.bind_refract, &[]);
                pass.set_vertex_buffer(0, self.vbuf.slice(..));
                pass.set_vertex_buffer(1, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst) in transparent_draws {
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
        }

        let row_bytes = (self.size * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(
            &self.d,
            "cm readback",
            B::COPY_DST | B::MAP_READ,
            (row_bytes * self.size) as usize,
        );
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture: &self.color_tex,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(self.size),
                },
            },
            w::Extent3d { width: self.size, height: self.size, depth_or_array_layers: 1 },
        );
        self.q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait_gpu(
            Some(&self.d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut pixels = Vec::with_capacity((self.size * self.size) as usize);
        for y in 0..self.size as usize {
            let row: &[[u16; 4]] = bytemuck::cast_slice(
                &data[y * row_bytes as usize..y * row_bytes as usize + self.size as usize * 8],
            );
            for &[r, g, b, a] in row {
                pixels.push([
                    half::f16::from_bits(r).to_f32(),
                    half::f16::from_bits(g).to_f32(),
                    half::f16::from_bits(b).to_f32(),
                    half::f16::from_bits(a).to_f32(),
                ]);
            }
        }
        drop(data);
        staging.unmap();
        pixels
    }

    fn render_shadow_depth(
        &self,
        instances: &[Object],
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Vec<f32> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        let view = Mat4::look_at_rh(vec3(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::orthographic_rh(-1.0, 1.0, -1.0, 1.0, 0.1, 10.0);
        let mut fr = crate::lighting::Frame::default();
        fr.sun_near = proj * view;
        fr.sun = vec4(0.0, 0.0, 1.0, 1.0);
        self.q.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fr));
        if !instances.is_empty() {
            self.q.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(instances));
        }

        let shadow_view = self.shadow_depth_tex.create_view(&Default::default());
        let mut enc = self.d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("cm shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &shadow_view,
                    depth_ops: Some(w::Operations { load: w::LoadOp::Clear(1.0), store: w::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.shadow_pipe);
            pass.set_bind_group(0, &self.bind_shadow, &[]);
            pass.set_vertex_buffer(0, self.vbuf.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }

        let row_bytes = (self.size * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(
            &self.d,
            "cm shadow read",
            B::COPY_DST | B::MAP_READ,
            (row_bytes * self.size) as usize,
        );
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo {
                texture: &self.shadow_depth_tex,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::DepthOnly,
            },
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(self.size),
                },
            },
            w::Extent3d { width: self.size, height: self.size, depth_or_array_layers: 1 },
        );
        self.q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait_gpu(
            Some(&self.d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut depths = Vec::with_capacity((self.size * self.size) as usize);
        for y in 0..self.size as usize {
            let row: &[f32] = bytemuck::cast_slice(
                &data[y * row_bytes as usize..y * row_bytes as usize + self.size as usize * 4],
            );
            depths.extend_from_slice(row);
        }
        drop(data);
        staging.unmap();
        depths
    }

    fn px(&self, pixels: &[[f32; 4]], x: u32, y: u32) -> [f32; 4] {
        pixels[(y * self.size + x) as usize]
    }

    fn depth_px(&self, depths: &[f32], x: u32, y: u32) -> f32 {
        depths[(y * self.size + x) as usize]
    }
}

fn push_quad(stream: &mut Stream, x0: f32, y0: f32, x1: f32, y1: f32, z: f32) -> Piece {
    let v0 = stream.vertices.len() as u32;
    let first = stream.indices.len();
    stream.vertices.extend([
        ModelVertex::new(vec3(x0, y0, z), Vec3::Z, vec2(0.0, 1.0)),
        ModelVertex::new(vec3(x1, y0, z), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(x1, y1, z), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(x0, y1, z), Vec3::Z, vec2(0.0, 0.0)),
    ]);
    stream.indices.extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
    let mut piece = Piece::measure(stream, first).unwrap();
    piece.material = Finish {
        color: [1.0, 1.0, 1.0, 1.0],
        roughness: 0.7,
        metallic: 0.0,
        ..Default::default()
    };
    piece
}

fn collect_draws(batch: &Batch, masked: Option<bool>) -> Vec<(Range<u32>, Range<u32>)> {
    batch
        .draws
        .iter()
        .filter(|d| masked.is_none_or(|m| d.masked == m))
        .map(|d| (d.indices.clone(), d.instances.clone()))
        .collect()
}

/// 1. 12 distinct programmable custom materials + 24 `MaterialInstance`s rendered
/// in a single GPU frame with 24 distinct verified pixel colors, exercising all 3
/// static resolution sources (`piece.material.material_ref`, `Visual.material`,
/// `Visual.materials`).
#[test]
fn gpu_12_masters_and_24_instances_render_distinct_verified_colors_in_one_frame() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cm12",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );

    // 12 distinct programmable masters (`m00`..`m11`) and 24 MaterialInstances (`inst_00`..`inst_23`).
    let mut expected_rgb: Vec<[f32; 3]> = Vec::new();
    for m in 0..12usize {
        let mid = format!("m{m:02}");
        let mut params = BTreeMap::new();
        params.insert("tint".into(), color_spec("#ffffff"));
        params.insert("boost".into(), scalar_spec(1.0));
        // Each master adds a distinct small channel signature so all 12 masters have distinct WGSL.
        let bias = format!("{:.4}", (m as f32) * 0.005);
        project.materials.insert(
            mid.clone(),
            MaterialAsset {
                params,
                surface: Some(format!(
                    "var o = oe_surface(p); o.base = clamp(params.tint * params.boost + vec3f({bias}, 0.0, 0.0), vec3f(0.0), vec3f(1.0)); return o;"
                )),
                ..Default::default()
            },
        );
        for sub in 0..2usize {
            let idx = m * 2 + sub;
            let r_u8 = ((idx % 6) * 42 + 24).min(250) as u8;
            let g_u8 = (((idx / 6) * 64 + 32) % 255) as u8;
            let b_u8 = (((idx * 37) % 200) + 40).min(250) as u8;
            let hex = format!("#{r_u8:02x}{g_u8:02x}{b_u8:02x}");
            let lin = world::visual::parse_hex_color(&hex).unwrap();
            let boost = if sub == 0 { 0.9 } else { 1.0 };
            let exp = [
                (lin[0] * boost + (m as f32) * 0.005).clamp(0.0, 1.0),
                (lin[1] * boost).clamp(0.0, 1.0),
                (lin[2] * boost).clamp(0.0, 1.0),
            ];
            expected_rgb.push(exp);
            project.material_instances.insert(
                format!("inst_{idx:02}"),
                MaterialInstance {
                    parent: mid.clone(),
                    params: BTreeMap::from([
                        ("tint".into(), ParamValue::Text(hex)),
                        ("boost".into(), ParamValue::Scalar(boost)),
                    ]),
                    ..Default::default()
                },
            );
        }
    }

    // Build 24 quads in a 6×4 grid covering [-1, 1]^2.
    let mut stream = Stream::default();
    let mut manifest = Manifest::default();
    let mut entities = Vec::new();
    let cols = 6u32;
    let rows_n = 4u32;
    for idx in 0..24u32 {
        let col = idx % cols;
        let row = idx / cols;
        let x0 = -1.0 + (col as f32) * (2.0 / cols as f32) + 0.02;
        let x1 = -1.0 + ((col + 1) as f32) * (2.0 / cols as f32) - 0.02;
        let y1 = 1.0 - (row as f32) * (2.0 / rows_n as f32) - 0.02;
        let y0 = 1.0 - ((row + 1) as f32) * (2.0 / rows_n as f32) + 0.02;
        let mut piece = push_quad(&mut stream, x0, y0, x1, y1, 0.0);
        piece.material_name = Some("panel".into());
        let inst_id = format!("inst_{idx:02}");

        // Exercise all 3 static material sources across the 24 tiles:
        // - idx % 3 == 0: imported piece `material_ref`
        // - idx % 3 == 1: `Visual.material`
        // - idx % 3 == 2: `Visual.materials` per-slot map
        let vis = match idx % 3 {
            0 => {
                piece.material.material_ref = Some(inst_id);
                json!({"kind": "model", "asset": "quad"})
            }
            1 => json!({"kind": "model", "asset": "quad", "material": inst_id}),
            _ => json!({"kind": "model", "asset": "quad", "materials": {"panel": inst_id}}),
        };
        manifest.visuals.models.push(Model {
            source: "quad".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(idx);
        entities.push(json!({
            "id": format!("tile_{idx:02}"),
            "name": format!("Tile {idx}"),
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Visual": vis
            }
        }));
    }
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": entities,
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    assert!(custom.enabled);
    assert_eq!(custom.master_ids.len(), 12);

    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| 248);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(
        &manifest.visuals,
        &cam,
        0.0,
        true,
        false,
        64,
        None,
        Some(&mut custom),
        |_| None,
    );
    custom.upload(&q);

    let size = 120u32;
    let white4 = [255u8; 4 * 4];
    let orm4 = [128u8, 128, 180, 0].repeat(4);
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[TestLayer { rgb: &white4, orm: &orm4 }],
        64,
    );
    let solid = collect_draws(&plan.opaque, Some(false));
    assert_eq!(
        solid.len(),
        24,
        "opaque_total={} masked={} transparent={} culled={} hidden={} submitted={}",
        plan.opaque.draws.len(),
        collect_draws(&plan.opaque, Some(true)).len(),
        plan.transparent.draws.len(),
        plan.stats.culled,
        plan.stats.hidden,
        plan.stats.submitted,
    );
    // debug_mode = 7 outputs exact surface `base` linear RGB.
    let pixels = gpu.render_scene(&cam, Vec3::Z, 7, &plan.instances, &solid, &[], &[]);

    let mut sampled: Vec<[f32; 3]> = Vec::new();
    for idx in 0..24u32 {
        let col = idx % cols;
        let row = idx / cols;
        let px_x = (col * (size / cols)) + (size / cols) / 2;
        let px_y = (row * (size / rows_n)) + (size / rows_n) / 2;
        let got = gpu.px(&pixels, px_x, px_y);
        let exp = expected_rgb[idx as usize];
        for c in 0..3 {
            assert!(
                (got[c] - exp[c]).abs() < 0.025,
                "tile {idx} channel {c}: expected {:.4}, got {:.4} (full={got:?})",
                exp[c],
                got[c]
            );
        }
        sampled.push([got[0], got[1], got[2]]);
    }
    // Verify all 24 rendered tile colors are pairwise distinct.
    for i in 0..24 {
        for j in (i + 1)..24 {
            let diff = (sampled[i][0] - sampled[j][0]).abs()
                + (sampled[i][1] - sampled[j][1]).abs()
                + (sampled[i][2] - sampled[j][2]).abs();
            assert!(
                diff > 0.008,
                "tiles {i} and {j} collapsed to identical color: {:?} vs {:?}",
                sampled[i],
                sampled[j]
            );
        }
    }
}

/// 2. Custom tangent-space bump normal (`oe_bump_height`) shifts `debug_mode = 5`
/// shading normals and directional sun lighting (`debug_mode = 1`).
#[test]
fn gpu_custom_bump_normal_shifts_debug_normal_and_sun_shading() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmbump",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials.insert(
        "slope_bump".into(),
        MaterialAsset {
            params: BTreeMap::from([("strength".into(), scalar_spec(0.0))]),
            surface: Some(
                r#"var o = oe_surface(p);
o.base = vec3f(0.6, 0.6, 0.6);
o.roughness = 0.85;
o.metallic = 0.0;
o.normal_tangent = oe_bump_height(p.uv.x, p.uv, params.strength);
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );
    project.material_instances.insert(
        "flat_inst".into(),
        MaterialInstance {
            parent: "slope_bump".into(),
            params: BTreeMap::from([("strength".into(), ParamValue::Scalar(0.0))]),
            ..Default::default()
        },
    );
    project.material_instances.insert(
        "pos_bump".into(),
        MaterialInstance {
            parent: "slope_bump".into(),
            params: BTreeMap::from([("strength".into(), ParamValue::Scalar(1.2))]),
            ..Default::default()
        },
    );
    project.material_instances.insert(
        "neg_bump".into(),
        MaterialInstance {
            parent: "slope_bump".into(),
            params: BTreeMap::from([("strength".into(), ParamValue::Scalar(-1.2))]),
            ..Default::default()
        },
    );

    let mut stream = Stream::default();
    let mut manifest = Manifest::default();
    // 3 vertical strips: left = flat, center = +bump, right = -bump.
    let strips = [
        ("flat_inst", -0.95_f32, -0.35_f32),
        ("pos_bump", -0.30, 0.30),
        ("neg_bump", 0.35, 0.95),
    ];
    let mut entities = Vec::new();
    for (idx, &(inst_id, x0, x1)) in strips.iter().enumerate() {
        let piece = push_quad(&mut stream, x0, -0.9, x1, 0.9, 0.0);
        manifest.visuals.models.push(Model {
            source: "quad".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(idx as u32);
        entities.push(json!({
            "id": format!("strip_{idx}"),
            "name": format!("Strip {idx}"),
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Visual": {"kind": "model", "asset": "quad", "material": inst_id}
            }
        }));
    }
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": entities,
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| 248);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(
        &manifest.visuals,
        &cam,
        0.0,
        true,
        false,
        32,
        None,
        Some(&mut custom),
        |_| None,
    );
    custom.upload(&q);

    let size = 96u32;
    let white4 = [255u8; 4 * 4];
    let orm4 = [128u8, 128, 200, 0].repeat(4);
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[TestLayer { rgb: &white4, orm: &orm4 }],
        16,
    );
    let solid = collect_draws(&plan.opaque, Some(false));
    let sun = vec3(0.75, 0.0, 0.66).normalize();

    // debug_mode = 5 outputs `0.5 + 0.5 * n`.
    let normals = gpu.render_scene(&cam, sun, 5, &plan.instances, &solid, &[], &[]);
    let n_flat = gpu.px(&normals, size / 6, size / 2);
    let n_pos = gpu.px(&normals, size / 2, size / 2);
    let n_neg = gpu.px(&normals, size * 5 / 6, size / 2);

    assert!(
        (n_flat[0] - 0.5).abs() < 0.02 && (n_flat[2] - 1.0).abs() < 0.02,
        "flat strip should have +Z normal: {n_flat:?}"
    );
    assert!(
        (n_pos[0] - 0.5).abs() > 0.15 && (n_neg[0] - 0.5).abs() > 0.15,
        "bumped normals must strongly tilt in X: pos={n_pos:?} neg={n_neg:?}"
    );
    assert!(
        (n_pos[0] - 0.5) * (n_neg[0] - 0.5) < 0.0,
        "+strength and -strength bumps must tilt in opposite X directions: pos={n_pos:?} neg={n_neg:?}"
    );

    // debug_mode = 1 outputs direct sun lighting.
    let direct = gpu.render_scene(&cam, sun, 1, &plan.instances, &solid, &[], &[]);
    let d_pos = gpu.px(&direct, size / 2, size / 2)[0];
    let d_neg = gpu.px(&direct, size * 5 / 6, size / 2)[0];
    assert!(
        (d_pos - d_neg).abs() > 0.2,
        "opposite bump tilts must produce significantly different directional sun shading: pos={d_pos} neg={d_neg}"
    );
}

/// 3. Custom `Masked` cutout discards pixels in `coverage` AND casts patterned
/// shadows in `visual_cutout`.
#[test]
fn gpu_custom_masked_cutout_discards_coverage_and_casts_patterned_shadow() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmmask",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    // Keep left half (u < 0.5) solid, discard right half (u >= 0.5).
    project.materials.insert(
        "half_mask".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            two_sided: true,
            params: BTreeMap::from([("split".into(), scalar_spec(0.5))]),
            mask: Some("return select(0.0, 1.0, p.uv.x < params.split);".into()),
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.2, 0.9, 0.3); return o;".into(),
            ),
            ..Default::default()
        },
    );

    let mut stream = Stream::default();
    let piece = push_quad(&mut stream, -0.9, -0.9, 0.9, 0.9, 0.0);
    let mut manifest = Manifest::default();
    manifest.visuals.models.push(Model {
        source: "quad".into(),
        pieces: vec![piece],
        ..Default::default()
    });
    manifest.visuals.slots.push(0);
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [{
            "id": "grate",
            "name": "Grate",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Visual": {"kind": "model", "asset": "quad", "material": "half_mask"}
            }
        }]
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| 248);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(
        &manifest.visuals,
        &cam,
        0.0,
        true,
        false,
        32,
        None,
        Some(&mut custom),
        |_| None,
    );
    custom.upload(&q);

    // Must route exclusively to masked coverage (never solid_depth).
    let solid = collect_draws(&plan.opaque, Some(false));
    let masked = collect_draws(&plan.opaque, Some(true));
    assert!(solid.is_empty(), "Masked custom material must NOT enter solid_depth");
    assert_eq!(masked.len(), 1, "Masked custom material must route to coverage pass");
    let inst = plan.instances[masked[0].1.start as usize];
    assert_ne!(inst.custom_mat[0], 0);
    assert_ne!(inst.custom_mat[2] & 2, 0, "has_mask bit 1 must be set");
    assert!((inst.glow.w - 0.5).abs() < 1e-5, "cutoff must be 0.5");

    let size = 64u32;
    let white4 = [255u8; 4 * 4];
    let orm4 = [128u8, 128, 200, 0].repeat(4);
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[TestLayer { rgb: &white4, orm: &orm4 }],
        16,
    );

    let pixels = gpu.render_scene(&cam, Vec3::Z, 7, &plan.instances, &[], &masked, &[]);
    let left_px = gpu.px(&pixels, size / 4, size / 2);
    let right_px = gpu.px(&pixels, size * 3 / 4, size / 2);
    assert!(
        left_px[1] > 0.8,
        "kept half (u < 0.5) must pass coverage and shade green: {left_px:?}"
    );
    assert!(
        right_px[0] < 0.01 && right_px[1] < 0.01 && right_px[2] < 0.01,
        "masked half (u >= 0.5) must be discarded in coverage: {right_px:?}"
    );

    let shadow_draws = collect_draws(&plan.shadow, None);
    assert_eq!(shadow_draws.len(), 1);
    let shadow_z = gpu.render_shadow_depth(&plan.instances, &shadow_draws);
    let z_left = gpu.depth_px(&shadow_z, size / 4, size / 2);
    let z_right = gpu.depth_px(&shadow_z, size * 3 / 4, size / 2);
    assert!(
        z_left < 0.99,
        "kept half must cast shadow depth (< 1.0), got {z_left}"
    );
    assert!(
        (z_right - 1.0).abs() < 1e-5,
        "masked half must discard in visual_cutout shadow pass (depth == 1.0), got {z_right}"
    );
}

/// 4. Custom `Translucent` material outputs partial alpha in the `transparent` pass.
#[test]
fn gpu_custom_translucent_material_blends_partial_alpha() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmtrans",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials.insert(
        "solid_bg".into(),
        MaterialAsset {
            unlit: true,
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.0, 0.0, 1.0); return o;".into()),
            ..Default::default()
        },
    );
    project.materials.insert(
        "glass_veil".into(),
        MaterialAsset {
            blend: BlendMode::Translucent,
            two_sided: true,
            unlit: true,
            params: BTreeMap::from([("alpha".into(), scalar_spec(0.35))]),
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(1.0, 0.0, 0.0); o.opacity = params.alpha; return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );
    project.material_instances.insert(
        "veil_low".into(),
        MaterialInstance {
            parent: "glass_veil".into(),
            params: BTreeMap::from([("alpha".into(), ParamValue::Scalar(0.30))]),
            ..Default::default()
        },
    );
    project.material_instances.insert(
        "veil_high".into(),
        MaterialInstance {
            parent: "glass_veil".into(),
            params: BTreeMap::from([("alpha".into(), ParamValue::Scalar(0.80))]),
            ..Default::default()
        },
    );

    let mut stream = Stream::default();
    let bg_piece = push_quad(&mut stream, -0.95, -0.95, 0.95, 0.95, -0.2);
    let left_veil = push_quad(&mut stream, -0.9, -0.9, -0.05, 0.9, 0.2);
    let right_veil = push_quad(&mut stream, 0.05, -0.9, 0.9, 0.9, 0.2);
    let mut manifest = Manifest::default();
    for (slot, piece) in [bg_piece, left_veil, right_veil].into_iter().enumerate() {
        manifest.visuals.models.push(Model {
            source: "quad".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(slot as u32);
    }
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [
            {"id": "bg", "name": "BG", "components": {"Transform": {"translation": [0,0,0]}, "Visual": {"kind": "model", "asset": "quad", "material": "solid_bg"}}},
            {"id": "v0", "name": "V0", "components": {"Transform": {"translation": [0,0,0]}, "Visual": {"kind": "model", "asset": "quad", "material": "veil_low"}}},
            {"id": "v1", "name": "V1", "components": {"Transform": {"translation": [0,0,0]}, "Visual": {"kind": "model", "asset": "quad", "material": "veil_high"}}}
        ]
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| 248);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(
        &manifest.visuals,
        &cam,
        0.0,
        true,
        false,
        32,
        None,
        Some(&mut custom),
        |_| None,
    );
    custom.upload(&q);

    let solid = collect_draws(&plan.opaque, Some(false));
    let trans = collect_draws(&plan.transparent, None);
    assert_eq!(solid.len(), 1);
    assert_eq!(trans.len(), 2, "Translucent custom materials must route to transparent pass");
    for (_, inst_range) in &trans {
        assert_ne!(plan.instances[inst_range.start as usize].custom_mat[2] & 8, 0);
    }

    let size = 64u32;
    let white4 = [255u8; 4 * 4];
    let orm4 = [128u8, 128, 200, 0].repeat(4);
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[TestLayer { rgb: &white4, orm: &orm4 }],
        16,
    );

    // debug_mode = 0 uses full lit + unlit emission with alpha blending over opaque backdrop.
    let pixels = gpu.render_scene(&cam, Vec3::Z, 0, &plan.instances, &solid, &[], &trans);
    let low = gpu.px(&pixels, size / 4, size / 2);
    let high = gpu.px(&pixels, size * 3 / 4, size / 2);
    assert!(
        low[0] > 0.15 && low[2] > 0.45 && low[0] < low[2],
        "alpha=0.30 red veil over blue bg must blend cleanly: {low:?}"
    );
    assert!(
        high[0] > 0.6 && high[2] > 0.05 && high[0] > low[0] + 0.3 && high[2] < low[2] - 0.3,
        "alpha=0.80 veil must show much more red and less blue than alpha=0.30: low={low:?} high={high:?}"
    );
}

/// 5. `oe_noise2`/`oe_fbm2`/`oe_voronoi2` + constant-bound `for` loop +
/// `MaterialFunction` + `oe_sample` multi-texture sampling.
#[test]
fn gpu_stdlib_noise_voronoi_loop_function_and_multi_texture_oe_sample() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmstdlib",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    for surf in ["tex_red", "tex_green"] {
        project.assets.insert(
            surf.into(),
            serde_json::from_value(json!({
                "format": "surface",
                "digest": surf,
                "source": format!("{surf}.png"),
                "license": "fixture"
            }))
            .unwrap(),
        );
    }

    project.material_functions.insert(
        "procedural_blend_weight".into(),
        MaterialFunction {
            params: vec![
                FnParam { name: "uv".into(), ty: WgslType::Vec2f },
                FnParam { name: "freq".into(), ty: WgslType::F32 },
            ],
            returns: WgslType::F32,
            body: r#"var acc = 0.0;
for (var k = 0u; k < 4u; k += 1u) {
    let f = freq * (1.0 + f32(k) * 0.5);
    acc += oe_noise2(uv * f) * 0.25;
}
let fbm = oe_fbm2(uv * freq, 3u);
let vor = oe_voronoi2(uv * (freq * 0.8));
return clamp(acc * 0.4 + fbm * 0.35 + vor.x * 0.35, 0.0, 1.0);"#
                .into(),
            description: None,
        },
    );
    project.materials.insert(
        "multi_tex_proc".into(),
        MaterialAsset {
            params: BTreeMap::from([
                ("surf_a".into(), surface_spec("tex_red")),
                ("surf_b".into(), surface_spec("tex_green")),
                ("freq".into(), scalar_spec(4.0)),
            ]),
            functions: vec!["procedural_blend_weight".into()],
            surface: Some(
                r#"var o = oe_surface(p);
let sa = oe_sample(params.surf_a, p.uv);
let sb = oe_sample(params.surf_b, p.uv);
let w = procedural_blend_weight(p.uv, params.freq);
o.base = mix(sa.base, sb.base, w);
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );

    // Validate through Wave 1 Naga validator as well!
    let report = world::materials::validate_project_materials(&project).unwrap();
    assert!(report.is_object());

    let mut stream = Stream::default();
    let piece = push_quad(&mut stream, -0.95, -0.95, 0.95, 0.95, 0.0);
    let mut manifest = Manifest::default();
    manifest.materials.push(art::material::Layer {
        id: "tex_red".into(),
        slot: 0,
        ..Default::default()
    });
    manifest.materials.push(art::material::Layer {
        id: "tex_green".into(),
        slot: 1,
        ..Default::default()
    });
    manifest.visuals.models.push(Model {
        source: "quad".into(),
        pieces: vec![piece],
        ..Default::default()
    });
    manifest.visuals.slots.push(0);
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [{
            "id": "proc_panel",
            "name": "ProcPanel",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Visual": {"kind": "model", "asset": "quad", "material": "multi_tex_proc"}
            }
        }]
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |id| match id {
        "tex_red" => 0,
        "tex_green" => 1,
        _ => 248,
    });

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(
        &manifest.visuals,
        &cam,
        0.0,
        true,
        false,
        32,
        None,
        Some(&mut custom),
        |_| None,
    );
    custom.upload(&q);

    let red_px = [255u8, 0, 0, 255].repeat(4);
    let green_px = [0u8, 255, 0, 255].repeat(4);
    let orm_px = [128u8, 128, 200, 0].repeat(4);
    let size = 64u32;
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[
            TestLayer { rgb: &red_px, orm: &orm_px },
            TestLayer { rgb: &green_px, orm: &orm_px },
        ],
        16,
    );
    assert!(
        gpu.spec.mask_needs_orm(),
        "material calling oe_sample without separate mask must set mask_needs_orm"
    );

    let solid = collect_draws(&plan.opaque, Some(false));
    let pixels = gpu.render_scene(&cam, Vec3::Z, 7, &plan.instances, &solid, &[], &[]);

    let mut min_r = f32::MAX;
    let mut max_r = f32::MIN;
    let mut min_g = f32::MAX;
    let mut max_g = f32::MIN;
    for y in 12..(size - 12) {
        for x in 12..(size - 12) {
            let p = gpu.px(&pixels, x, y);
            min_r = min_r.min(p[0]);
            max_r = max_r.max(p[0]);
            min_g = min_g.min(p[1]);
            max_g = max_g.max(p[1]);
            // Blended purely between red (1,0,0) and green (0,1,0): R + G ~= 1, B ~= 0.
            assert!(
                (p[0] + p[1] - 1.0).abs() < 0.05 && p[2] < 0.02,
                "multi-texture mix out of red/green span at ({x},{y}): {p:?}; center={:?}; top={:?}; cm={:?}; data1={:?}",
                gpu.px(&pixels, size / 2, size / 2),
                gpu.px(&pixels, 12, 12),
                plan.instances[0].custom_mat,
                custom.data()[1],
            );
        }
    }
    assert!(
        max_r - min_r > 0.15 && max_g - min_g > 0.15,
        "procedural noise/fbm/voronoi/loop blend must vary spatially: R=[{min_r:.3},{max_r:.3}] G=[{min_g:.3},{max_g:.3}]"
    );
}

/// 6. 60 Hz named-param update (`State::named_material_params` + per-actor
/// `MaterialOverride.params`) changes rendered pixel color with ZERO shader recompilation.
#[test]
fn gpu_60hz_named_param_update_changes_pixels_without_shader_recompilation() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = world::fixtures::example();
    project.game.play = Some(world::Play::default());
    project.game.terrain = Some(world::Terrain::default());
    project.kits.clear();
    project.game.requirements.clear();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cm60hz",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials.insert(
        "pulse".into(),
        MaterialAsset {
            params: BTreeMap::from([("tint".into(), color_spec("#ff0000"))]),
            surface: Some("var o = oe_surface(p); o.base = params.tint; return o;".into()),
            ..Default::default()
        },
    );

    let mut stream = Stream::default();
    let left_piece = push_quad(&mut stream, -0.95, -0.9, -0.05, 0.9, 0.0);
    let right_piece = push_quad(&mut stream, 0.05, -0.9, 0.95, 0.9, 0.0);
    let mut manifest = Manifest::default();
    manifest.visuals.models.push(Model {
        source: "quad".into(),
        pieces: vec![left_piece],
        ..Default::default()
    });
    manifest.visuals.models.push(Model {
        source: "quad".into(),
        pieces: vec![right_piece],
        ..Default::default()
    });
    manifest.visuals.slots.extend([0, 1]);

    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0, 0, 5]}, "Camera": {"target": [0, 0, 0], "fov": 45}}},
            {"id": "actor_a", "name": "A", "components": {"Transform": {"translation": [0, 0, 0]}, "Driver": {}, "Visual": {"kind": "model", "asset": "quad", "material": "pulse"}}},
            {"id": "actor_b", "name": "B", "components": {"Transform": {"translation": [0, 0, 0]}, "Driver": {}, "Visual": {"kind": "model", "asset": "quad", "material": "pulse"}}}
        ]
    }))
    .unwrap();

    let script = r##"return {step(f){
        if (f.tick === 1) return {materialParams: {pulse: {tint: "#ff0000"}}};
        if (f.tick === 2) return {materialParams: {pulse: {tint: "#00ff00"}}};
        return {};
    }}"##;
    project.scripts.insert(project.game.rules.clone(), script.into());
    let code = world::cook_rules(script).unwrap();
    let mut run = world::Run::new(&project, &code, 7, 0).unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let fp_before = custom.shader_fingerprint;
    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();

    let size = 64u32;
    let white4 = [255u8; 4 * 4];
    let orm4 = [128u8, 128, 200, 0].repeat(4);
    // Compile the GPU shader and pipelines ONCE — reused across all frames below.
    let gpu = CustomGpuHarness::new(
        d,
        q,
        &project,
        &custom,
        &stream.vertices,
        &stream.indices,
        size,
        2,
        &[TestLayer { rgb: &white4, orm: &orm4 }],
        16,
    );

    let mut render_at = |state: &world::State, alpha: f32, actor_b_override: Option<Presentation>| {
        custom.begin_frame_with(&project, state, alpha, |_| 248);
        plan.extract_with_custom(
            &manifest.visuals,
            &cam,
            0.0,
            true,
            false,
            32,
            None,
            Some(&mut custom),
            |id| {
                if id == "actor_b" {
                    actor_b_override.clone()
                } else {
                    None
                }
            },
        );
        custom.upload(&gpu.q);
        let solid = collect_draws(&plan.opaque, Some(false));
        gpu.render_scene(&cam, Vec3::Z, 7, &plan.instances, &solid, &[], &[])
    };

    // Tick 1: global named param = red (#ff0000).
    run.advance(1).unwrap();
    let px1 = render_at(&run.state, 1.0, None);
    let a1 = gpu.px(&px1, size / 4, size / 2);
    assert!(a1[0] > 0.95 && a1[1] < 0.02 && a1[2] < 0.02, "tick 1 should be red: {a1:?}");

    // Tick 2 at alpha = 0.5: smooth linear interpolation between red and green -> (0.5, 0.5, 0).
    run.advance(1).unwrap();
    let px_mid = render_at(&run.state, 0.5, None);
    let a_mid = gpu.px(&px_mid, size / 4, size / 2);
    assert!(
        (a_mid[0] - 0.5).abs() < 0.05 && (a_mid[1] - 0.5).abs() < 0.05 && a_mid[2] < 0.02,
        "tick 2 alpha=0.5 should interpolate halfway between red and green: {a_mid:?}"
    );

    // Tick 2 at alpha = 1.0 + per-actor `MaterialOverride.params` on actor_b = blue (#0000ff).
    let mut b_mats = BTreeMap::new();
    b_mats.insert(
        "*".into(),
        MaterialOverride {
            params: BTreeMap::from([("tint".into(), ParamValue::Text("#0000ff".into()))]),
            ..Default::default()
        },
    );
    let px2 = render_at(
        &run.state,
        1.0,
        Some(Presentation {
            materials: b_mats,
            ..Default::default()
        }),
    );
    let a2 = gpu.px(&px2, size / 4, size / 2);
    let b2 = gpu.px(&px2, size * 3 / 4, size / 2);
    assert!(a2[1] > 0.95 && a2[0] < 0.02 && a2[2] < 0.02, "tick 2 actor_a should be green: {a2:?}");
    assert!(b2[2] > 0.95 && b2[0] < 0.02 && b2[1] < 0.02, "actor_b MaterialOverride.params should be blue: {b2:?}");
    assert_eq!(custom.shader_fingerprint, fp_before, "zero shader recompilation occurred");
}

/// 7. `material_bake::bake_material_with_device` bakes `procedural_brick` at
/// `64 × 64` with non-flat albedo, brick-vs-mortar roughness difference, and
/// perturbed tangent normals.
#[test]
fn gpu_material_baker_bakes_procedural_brick_albedo_roughness_and_normals() {
    let Some((d, q)) = request_test_device() else {
        return;
    };

    let mut project = world::fixtures::example();
    project.material_functions = world::materials::presets::starter_functions();
    project.materials = world::materials::presets::starter_materials();

    let baked = crate::material_bake::bake_material_with_device(
        &d,
        &q,
        &project,
        "procedural_brick",
        &BTreeMap::new(),
        64,
        0.0,
        0.0,
        0.25,
    )
    .expect("bake procedural_brick");

    assert_eq!(baked.edge, 64);
    assert_eq!(baked.color_alpha.len(), 64 * 64 * 4);
    assert_eq!(baked.normal_orm.len(), 64 * 64 * 4);
    assert_eq!(baked.emission_ao.len(), 64 * 64 * 4);

    let mut brick_rough_sum = 0.0_f64;
    let mut brick_count = 0usize;
    let mut mortar_rough_sum = 0.0_f64;
    let mut mortar_count = 0usize;
    let mut brick_ao_sum = 0.0_f64;
    let mut mortar_ao_sum = 0.0_f64;
    let mut perturbed_normals = 0usize;
    let mut min_r = 255u8;
    let mut max_r = 0u8;

    for i in 0..(64 * 64) {
        let ca = &baked.color_alpha[i * 4..i * 4 + 4];
        let no = &baked.normal_orm[i * 4..i * 4 + 4];
        let ea = &baked.emission_ao[i * 4..i * 4 + 4];
        min_r = min_r.min(ca[0]);
        max_r = max_r.max(ca[0]);

        // Brick clay (#9b4432) has strongly higher R than B; mortar (#9a9389) is nearly neutral grey.
        if ca[0] > ca[2].saturating_add(45) {
            brick_rough_sum += f64::from(no[2]) / 255.0;
            brick_ao_sum += f64::from(ea[3]) / 255.0;
            brick_count += 1;
        } else if ca[0].abs_diff(ca[2]) <= 24 {
            mortar_rough_sum += f64::from(no[2]) / 255.0;
            mortar_ao_sum += f64::from(ea[3]) / 255.0;
            mortar_count += 1;
        }
        if no[0].abs_diff(128) >= 4 || no[1].abs_diff(128) >= 4 {
            perturbed_normals += 1;
        }
    }

    assert!(
        max_r - min_r > 40,
        "baked brick albedo must be non-flat (R range {min_r}..{max_r})"
    );
    assert!(
        brick_count > 1000 && mortar_count > 100,
        "expected both brick ({brick_count}) and mortar ({mortar_count}) pixels"
    );
    let mean_brick_rough = brick_rough_sum / brick_count as f64;
    let mean_mortar_rough = mortar_rough_sum / mortar_count as f64;
    assert!(
        mean_mortar_rough > mean_brick_rough + 0.08,
        "mortar roughness ({mean_mortar_rough:.3}) must exceed brick roughness ({mean_brick_rough:.3})"
    );
    let mean_brick_ao = brick_ao_sum / brick_count as f64;
    let mean_mortar_ao = mortar_ao_sum / mortar_count as f64;
    assert!(
        mean_brick_ao > mean_mortar_ao + 0.1,
        "brick AO ({mean_brick_ao:.3}) must exceed recessed mortar AO ({mean_mortar_ao:.3})"
    );
    assert!(
        perturbed_normals > 100,
        "oe_bump_height must produce perturbed tangent normals on mortar edges (got {perturbed_normals} pixels)"
    );
}

/// Verifies terrain custom-material header `data[0]` population and
/// `Materials::terrain` resolving a programmable ground material without error.
#[test]
fn terrain_custom_material_header_and_materials_terrain_resolve_cleanly() {
    let Some((d, _q)) = request_test_device() else {
        return;
    };
    let mut project = world::fixtures::example();
    project.material_functions = world::materials::presets::starter_functions();
    project.materials = world::materials::presets::starter_materials();
    project.game.terrain = Some(world::Terrain {
        surfaces: Some(world::ground::Surfaces {
            ground: world::ground::Tile {
                material: "mossy_rock".into(),
                meters: 4.0,
            },
            trail: None,
            variation: None,
            rock: None,
            shore: None,
            cover: vec![],
        }),
        ..Default::default()
    });

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| 248);
    let hdr = custom.data()[0];
    let terrain_master_id = hdr[0].to_bits();
    let terrain_param_base = hdr[1].to_bits();
    assert_eq!(terrain_master_id, custom.master_ids["mossy_rock"]);
    assert!(terrain_param_base >= 1, "terrain param_base must point into data[1..]");

    let budgets = crate::tier::Tier::Standard.resolve(&project, 4096);
    let mats = crate::materials::Materials::new(&d, &[], false, &budgets).unwrap();
    let mut frame = crate::lighting::Frame::default();
    mats.terrain(&mut frame, project.game.terrain(), &project)
        .expect("procedural custom terrain ground material must not error");
    assert_eq!(frame.ground_layers[0][0], 0);
}
