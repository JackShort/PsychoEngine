//! Unit and live GPU render + readback tests for Phase 1 programmable custom
//! materials, growing parameter table (`@binding(16)`), tangent-space
//! bump normals, `Masked` coverage & shadow cutouts, `Translucent` blending,
//! procedural stdlib + `MaterialFunction` + multi-texture `oe_sample`, 60 Hz
//! zero-recompile parameter updates, and headless GPU material baking.

use super::*;
use crate::materials::custom::CustomMaterials;
use std::collections::BTreeMap;
use world::materials::{
    BlendMode, FnParam, MasterBindingUsage, MaterialAsset, MaterialFunction, MaterialInstance,
    ParamKind, ParamSpec, ParamValue, WgslType, compile_master_shader, master_indices,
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

struct HarnessMaster {
    bindings: MasterBindingUsage,
    solid_depth_pipe: wgpu::RenderPipeline,
    coverage_pipe: wgpu::RenderPipeline,
    shadow_pipe: wgpu::RenderPipeline,
    model_pipe: wgpu::RenderPipeline,
    transparent_pipe: wgpu::RenderPipeline,
    bind_solid_depth: wgpu::BindGroup,
    bind_coverage: wgpu::BindGroup,
    bind_shadow: wgpu::BindGroup,
    bind_model: wgpu::BindGroup,
    bind_transparent: wgpu::BindGroup,
    bind_refract: wgpu::BindGroup,
}

struct CustomGpuHarness {
    d: wgpu::Device,
    q: wgpu::Queue,
    size: u32,
    masters: BTreeMap<u32, HarnessMaster>,
    color_tex: wgpu::Texture,
    motion_tex: wgpu::Texture,
    depth_tex: wgpu::Texture,
    shadow_depth_tex: wgpu::Texture,
    frame_buf: wgpu::Buffer,
    vbuf: wgpu::Buffer,
    idx_buf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    inst_ids: wgpu::Buffer,
}

impl CustomGpuHarness {
    #[allow(clippy::too_many_arguments)]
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

        let base_main = crate::materials::link_virtual(
            crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
            false,
        );
        let formats = [w::TextureFormat::Rgba16Float, w::TextureFormat::Rgba16Float];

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

        let mut surfaces_data = vec![[0.0f32; 4]; art::material::MAX_LAYERS];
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
        let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
        let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
        let frame_buf = empty(
            &d,
            "cm frame",
            B::UNIFORM | B::COPY_DST,
            std::mem::size_of::<crate::lighting::Frame>(),
        );

        let (vertices, indices) = art::visual::pack::card(vertices, indices);
        let vbuf = upload(&d, "cm verts", B::STORAGE, &vertices);
        let idx_buf = upload(&d, "cm indices", B::INDEX, &indices);
        let cap = max_instances.max(8);
        let ibuf = empty(&d, "cm inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>() * cap);
        let ids: Vec<u32> = (0..cap as u32).collect();
        let inst_ids = upload(&d, "cm ids", B::VERTEX, &ids);

        let dummy_scene = make_1x1(w::TextureFormat::Rgba16Float, 1, None);
        let dummy_depth = make_1x1(crate::gpu::DEPTH, 1, None);

        let build_master = |label: &str, src: &str, disable_deriv: bool, bu: MasterBindingUsage| {
            let linked = crate::gpu::shader_source::link_custom(src, true, disable_deriv);
            let module = d.create_shader_module(w::ShaderModuleDescriptor {
                label: Some(label),
                source: w::ShaderSource::Wgsl(linked.into()),
            });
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

            let mut solid_depth_entries = vec![
                buf(0, &frame_buf),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf), buf(60, &vbuf),
            ];
            if bu.vertex_uses_params {
                solid_depth_entries.push(buf(16, &custom.buffer));
            }
            let bind_solid_depth = group(&d, &solid_depth_pipe, &solid_depth_entries);

            let mk_mask = |pipe: &w::RenderPipeline| {
                let mut list = vec![
                    buf(0, &frame_buf),
                    sample(9, &tile_sampler),
                    tex(10, &mat_rgb),
                    buf(12, &surfaces_buf),
                    buf(14, &joints_buf),
                    buf(15, &ibuf),
                    buf(26, &deltas_buf), buf(60, &vbuf),
                ];
                if bu.mask_uses_orm {
                    list.push(tex(11, &mat_orm));
                }
                if bu.vertex_uses_params || bu.mask_uses_params {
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
                    buf(26, &deltas_buf), buf(60, &vbuf),
                ];
                if bu.surface_uses_params || bu.vertex_uses_params {
                    list.push(buf(16, &custom.buffer));
                }
                group(&d, pipe, &list)
            };
            let bind_model = mk_fwd(&model_pipe);
            let bind_transparent = mk_fwd(&transparent_pipe);
            let bind_refract = d.create_bind_group(&w::BindGroupDescriptor {
                label: Some("cm refract"),
                layout: &transparent_pipe.get_bind_group_layout(1),
                entries: &[tex(0, &dummy_scene), tex(1, &dummy_depth), sample(2, &tile_sampler)],
            });

            HarnessMaster {
                bindings: bu,
                solid_depth_pipe,
                coverage_pipe,
                shadow_pipe,
                model_pipe,
                transparent_pipe,
                bind_solid_depth,
                bind_coverage,
                bind_shadow,
                bind_model,
                bind_transparent,
                bind_refract,
            }
        };

        let mut masters = BTreeMap::new();
        masters.insert(0, build_master("cm base", &base_main, false, MasterBindingUsage::default()));
        for (name, master_id) in master_indices(project) {
            let compiled = compile_master_shader(project, &name).expect("compile_master_shader");
            let src = compiled.apply_to_main(&base_main);
            let disable_deriv = compiled.has_surface || compiled.has_mask;
            masters.insert(
                master_id,
                build_master(&format!("cm {name}"), &src, disable_deriv, compiled.bindings),
            );
        }

        Self {
            d,
            q,
            size,
            masters,
            color_tex,
            motion_tex,
            depth_tex,
            shadow_depth_tex,
            frame_buf,
            vbuf,
            idx_buf,
            ibuf,
            inst_ids,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene(
        &self,
        cam: &crate::rig::View,
        sun_dir: Vec3,
        debug_mode: u32,
        instances: &[Object],
        solid_draws: &[(Range<u32>, Range<u32>, u32)],
        masked_draws: &[(Range<u32>, Range<u32>, u32)],
        transparent_draws: &[(Range<u32>, Range<u32>, u32)],
    ) -> Vec<[f32; 4]> {
        self.render_scene_at(cam, sun_dir, debug_mode, 0.0, instances, solid_draws, masked_draws, transparent_draws)
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene_at(
        &self,
        cam: &crate::rig::View,
        sun_dir: Vec3,
        debug_mode: u32,
        seconds: f32,
        instances: &[Object],
        solid_draws: &[(Range<u32>, Range<u32>, u32)],
        masked_draws: &[(Range<u32>, Range<u32>, u32)],
        transparent_draws: &[(Range<u32>, Range<u32>, u32)],
    ) -> Vec<[f32; 4]> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        let mut fr = crate::lighting::Frame::default();
        fr.clip = cam.clip;
        fr.previous = cam.clip;
        fr.eye = cam.eye.extend(seconds);
        fr.view = Vec3::NEG_Z.extend(seconds);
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
                pass.set_vertex_buffer(0, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst, master) in solid_draws {
                    let hm = &self.masters[master];
                    pass.set_pipeline(&hm.solid_depth_pipe);
                    pass.set_bind_group(0, &hm.bind_solid_depth, &[]);
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
            if !masked_draws.is_empty() {
                pass.set_vertex_buffer(0, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst, master) in masked_draws {
                    let hm = &self.masters[master];
                    pass.set_pipeline(&hm.coverage_pipe);
                    pass.set_bind_group(0, &hm.bind_coverage, &[]);
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
        }
        // Pass 2: Forward opaque + transparent shading (per-Master pipelines).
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
                pass.set_vertex_buffer(0, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst, master) in solid_draws.iter().chain(masked_draws.iter()) {
                    let hm = &self.masters[master];
                    pass.set_pipeline(&hm.model_pipe);
                    pass.set_bind_group(0, &hm.bind_model, &[]);
                    pass.draw_indexed(idx.clone(), 0, inst.clone());
                }
            }
            if !transparent_draws.is_empty() {
                pass.set_vertex_buffer(0, self.inst_ids.slice(..));
                pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
                for (idx, inst, master) in transparent_draws {
                    let hm = &self.masters[master];
                    pass.set_pipeline(&hm.transparent_pipe);
                    pass.set_bind_group(0, &hm.bind_transparent, &[]);
                    pass.set_bind_group(1, &hm.bind_refract, &[]);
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
        draws: &[(Range<u32>, Range<u32>, u32)],
    ) -> Vec<f32> {
        self.render_shadow_depth_at(0.0, instances, draws)
    }

    fn render_shadow_depth_at(
        &self,
        seconds: f32,
        instances: &[Object],
        draws: &[(Range<u32>, Range<u32>, u32)],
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
        fr.eye = vec4(0.0, 0.0, 5.0, seconds);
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
            pass.set_vertex_buffer(0, self.inst_ids.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst, master) in draws {
                let hm = &self.masters[master];
                pass.set_pipeline(&hm.shadow_pipe);
                pass.set_bind_group(0, &hm.bind_shadow, &[]);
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

fn collect_draws(batch: &Batch, masked: Option<bool>) -> Vec<(Range<u32>, Range<u32>, u32)> {
    batch
        .draws
        .iter()
        .filter(|d| masked.is_none_or(|m| d.masked == m))
        .map(|d| (d.indices.clone(), d.instances.clone(), d.custom_master))
        .collect()
}

/// 1. 12 distinct programmable custom materials + 24 `MaterialInstance`s rendered
/// in a single GPU frame with 24 distinct verified pixel colors, exercising all 3
/// static resolution sources (`piece.material.material_ref`, `Visual.material`,
/// `Visual.materials`).
#[test]
fn gpu_12_masters_and_24_instances_render_distinct_verified_colors_in_one_frame() {
    let Some((d, q)) = crate::test_card::device() else {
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
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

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
    let _ = custom.upload(&d, &q);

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
    let Some((d, q)) = crate::test_card::device() else {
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
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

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
    let _ = custom.upload(&d, &q);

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
    let Some((d, q)) = crate::test_card::device() else {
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
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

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
    let _ = custom.upload(&d, &q);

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
    let Some((d, q)) = crate::test_card::device() else {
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
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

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
    let _ = custom.upload(&d, &q);

    let solid = collect_draws(&plan.opaque, Some(false));
    let trans = collect_draws(&plan.transparent, None);
    assert_eq!(solid.len(), 1);
    assert_eq!(trans.len(), 2, "Translucent custom materials must route to transparent pass");
    for (_, inst_range, _) in &trans {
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
    let Some((d, q)) = crate::test_card::device() else {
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
        _ => crate::materials::custom::UNBOUND_SURFACE_SLOT,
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
    let _ = custom.upload(&d, &q);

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
        gpu.masters[&1].bindings.mask_uses_orm,
        "material calling oe_sample without separate mask must set mask_uses_orm"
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
                custom.data()[plan.instances[0].custom_mat[1] as usize],
            );
        }
    }
    assert!(
        max_r - min_r > 0.15 && max_g - min_g > 0.15,
        "procedural noise/fbm/voronoi/loop blend must vary spatially: R=[{min_r:.3},{max_r:.3}] G=[{min_g:.3},{max_g:.3}]"
    );
}

/// A card that plays a sheet through a surface parameter counts toward that sheet's
/// streaming, whether its material names the sheet or the actor does.
#[test]
fn surface_params_count_toward_the_demand_of_their_layers() {
    let Some((d, _q)) = crate::test_card::device() else {
        return;
    };
    let mut project = flat_project();
    let asset = |v: serde_json::Value| serde_json::from_value(v).unwrap();
    project.assets.insert(
        "quad".into(),
        asset(json!({"format": "model", "digest": "cmsheet", "source": "quad.glb", "license": "fixture"})),
    );
    for id in ["smoke", "fire", "idle"] {
        project.assets.insert(
            id.into(),
            asset(json!({"format": "surface", "digest": id, "source": format!("{id}.png"), "license": "fixture"})),
        );
    }
    project.materials.insert(
        "film".into(),
        MaterialAsset {
            blend: BlendMode::Translucent,
            params: BTreeMap::from([("fade".into(), scalar_spec(1.0)), ("sheet".into(), surface_spec("smoke"))]),
            surface: Some("var o = oe_surface(p); o.base = oe_sample(params.sheet, p.uv).base; return o;".into()),
            ..Default::default()
        },
    );
    let mut stream = Stream::default();
    let quad = push_quad(&mut stream, -0.5, -0.5, 0.5, 0.5, 0.0);
    let mut manifest = Manifest::default();
    for (slot, id) in ["smoke", "fire", "idle"].into_iter().enumerate() {
        manifest.materials.push(art::material::Layer { id: id.into(), slot: slot as u32, ..Default::default() });
    }
    manifest.visuals.models.push(Model { source: "quad".into(), pieces: vec![quad], ..Default::default() });
    manifest.visuals.slots = vec![0];
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [{
            "id": "card",
            "name": "Card",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Visual": {"kind": "model", "asset": "quad", "material": "film"}
            }
        }]
    }))
    .unwrap();

    let slot = |id: &str| match id {
        "smoke" => 0,
        "fire" => 1,
        "idle" => 2,
        _ => crate::materials::custom::UNBOUND_SURFACE_SLOT,
    };
    let mut custom = CustomMaterials::new(&d, &project);
    custom.begin_frame_with(&project, &init_state(&project), 1.0, slot);
    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(&manifest.visuals, &cam, 0.0, true, false, 32, None, Some(&mut custom), |_| None);
    let seen = plan.demand.translucent_scores[..3].to_vec();
    assert!(seen[0] > 0.1 && seen[1] == 0.0 && seen[2] == 0.0, "{seen:?}");
    assert_eq!(plan.demand.scores[0], seen[0]);

    // An actor's own sheet takes the place of the material's.
    let [_, base, ..] = plan.instances[0].custom_mat;
    let own = BTreeMap::from([("sheet".to_string(), world::materials::ParamValue::Text("fire".into()))]);
    let [master, other, ..] = custom.resolve_slot("film", Some(&own), slot).unwrap();
    assert_ne!(base, other);
    assert_eq!(custom.surfaces(master, other).collect::<Vec<_>>(), [1]);
    assert_eq!(custom.surfaces(master, base).collect::<Vec<_>>(), [0]);
    // A slot without parameters names no layer.
    assert_eq!(custom.surfaces(master, 0).count(), 0);
}

/// Cards with values of their own rest like any other actor. Whatever changes, hides or comes back,
/// each shows its own values, as a planner does that works all of them out anew, and the table keeps its size.
#[test]
fn values_of_an_actor_stay_in_their_rows_while_it_rests() {
    let Some((d, _q)) = crate::test_card::device() else {
        return;
    };
    const CARDS: usize = 40;
    let mut project = flat_project();
    let asset = json!({"format": "model", "digest": "cmown", "source": "quad.glb", "license": "fixture"});
    project.assets.insert("quad".into(), serde_json::from_value(asset).unwrap());
    project.materials.insert(
        "film".into(),
        MaterialAsset {
            blend: BlendMode::Translucent,
            params: BTreeMap::from([("fade".into(), scalar_spec(1.0)), ("age".into(), scalar_spec(0.0))]),
            surface: Some("var o = oe_surface(p); o.opacity = params.fade*params.age; return o;".into()),
            ..Default::default()
        },
    );
    let mut stream = Stream::default();
    let quad = push_quad(&mut stream, -0.5, -0.5, 0.5, 0.5, 0.0);
    let mut manifest = Manifest::default();
    manifest.visuals.models.push(Model { source: "quad".into(), pieces: vec![quad], ..Default::default() });
    manifest.visuals.slots = vec![0; CARDS];
    let entities: Vec<_> = (0..CARDS)
        .map(|i| json!({"id": format!("c{i}"), "name": "Card", "components": {"Driver": {}, "Visual": {"kind": "model", "asset": "quad", "material": "film"}}}))
        .collect();
    project.scene = serde_json::from_value(json!({"schema": 1, "scene": project.game.scene, "entities": entities})).unwrap();
    // The first three never rest, the next few change or hide now and then, and two each look the same.
    let age = |i: usize, frame: usize| match i {
        0..3 => (i * 1000 + frame) as f32,
        3..10 => (i * 1000 + frame / (i + 3)) as f32,
        _ => (i / 2) as f32,
    };
    let hidden = |i: usize, frame: usize| i % 7 == 5 && frame / 6 % 2 == 1;
    let state = |id: &str, frame: usize| {
        let i: usize = id[1..].parse().unwrap();
        let own = MaterialOverride { params: BTreeMap::from([("age".into(), ParamValue::Scalar(age(i, frame)))]), ..Default::default() };
        Presentation {
            translation: [i as f32 * 0.02, 0., 0.],
            visible: !hidden(i, frame),
            materials: BTreeMap::from([("*".to_string(), own)]).into(),
            ..Default::default()
        }
    };
    let none = |_: &str| crate::materials::custom::UNBOUND_SURFACE_SLOT;
    let mut tables = [CustomMaterials::new(&d, &project), CustomMaterials::new(&d, &project)];
    let mut plans = [Planner::new(&project, &manifest, &mut stream).unwrap(), Planner::new(&project, &manifest, &mut stream).unwrap()];
    let start = init_state(&project);
    let mut size = 0;
    for frame in 0..120 {
        // The material itself changes once, and with it what is under the values of the cards.
        if frame == 70 {
            project.materials.get_mut("film").unwrap().params.insert("fade".into(), scalar_spec(0.5));
            tables.iter_mut().for_each(|t| t.refresh(&project));
        }
        plans[1].forget();
        let shown = [0, 1].map(|k| {
            let (plan, custom) = (&mut plans[k], &mut tables[k]);
            custom.begin_frame_with(&project, &start, 1.0, none);
            plan.extract_with_custom(&manifest.visuals, &ortho_camera(), 0.0, frame == 0, false, 4096, None, Some(custom), |id| Some(state(id, frame)));
            let data = custom.data();
            let mut rows: Vec<_> = plan.instances.iter().map(|o| (o.current.map(|r| r.to_array().map(f32::to_bits)), data[o.custom_mat[1] as usize])).collect();
            // Those who cast a shadow come once more.
            rows.sort_by_key(|r| r.0);
            rows.dedup();
            rows
        });
        assert_eq!(shown[0], shown[1], "frame {frame}");
        let fade = if frame < 70 { 1. } else { 0.5 };
        let mut wanted: Vec<_> = (0..CARDS).filter(|&i| !hidden(i, frame)).map(|i| [age(i, frame), fade]).collect();
        let mut found: Vec<_> = shown[0].iter().map(|(_, row)| [row[0], row[1]]).collect();
        wanted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        found.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(found, wanted, "frame {frame}");
        // The rows that nothing shows any more serve others.
        match frame {
            60 => size = tables[0].data().len(),
            61.. => assert!(tables[0].data().len() <= size + 4, "{} rows in frame {frame} after {size}", tables[0].data().len()),
            _ => {}
        }
    }
    // Those at rest are drawn from what was kept, without the loop that works them out.
    let changing = |i: usize| i < 10 || i % 7 == 5;
    assert!(plans[0].left() <= (0..CARDS).filter(|&i| changing(i)).count(), "{}", plans[0].left());
}

/// 6. 60 Hz named-param update (`State::named_material_params` + per-actor
/// `MaterialOverride.params`) changes rendered pixel color with ZERO shader recompilation.
#[test]
fn gpu_60hz_named_param_update_changes_pixels_without_shader_recompilation() {
    let Some((d, q)) = crate::test_card::device() else {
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
        custom.begin_frame_with(&project, state, alpha, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);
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
        let _ = custom.upload(&gpu.d, &gpu.q);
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
            materials: b_mats.into(),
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
    let Some((d, q)) = crate::test_card::device() else {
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
    let Some((d, _q)) = crate::test_card::device() else {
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
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);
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

// =============================================================================
// Phase 2 Live GPU Tests & Per-Master Compile-Time Benchmark
// =============================================================================

#[cfg(not(target_arch = "wasm32"))]
fn headless_quad_fixture(
    materials: BTreeMap<String, MaterialAsset>,
    instances: BTreeMap<String, MaterialInstance>,
    quads: &[(&str, [f32; 4], f32, &str)], // (entity_id, [x0,y0,x1,y1], z, material_id)
) -> (Project, String, Vec<u8>, Vec<u8>) {
    let mut stream = Stream::default();
    let pieces = quads.iter().map(|&(id, [x0, y0, x1, y1], z, material)| (id, push_quad(&mut stream, x0, y0, x1, y1, z), material)).collect();
    headless_piece_fixture(materials, instances, stream, pieces)
}

fn headless_piece_fixture(
    materials: BTreeMap<String, MaterialAsset>,
    instances: BTreeMap<String, MaterialInstance>,
    stream: Stream,
    pieces: Vec<(&str, Piece, &str)>, // (entity_id, piece, material_id)
) -> (Project, String, Vec<u8>, Vec<u8>) {
    let mut manifest = Manifest {
        version: 1,
        ..Default::default()
    };
    manifest.labels.insert(2000, "camera".into());
    let mut entities = vec![json!({
        "id": "camera",
        "name": "Camera",
        "components": {
            "Transform": {"translation": [0, 0, 4]},
            "Camera": {"target": [0, 0, 0], "fov": 50}
        }
    })];
    for (idx, (eid, piece, mat_id)) in pieces.into_iter().enumerate() {
        manifest.visuals.models.push(Model {
            source: "quad".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(idx as u32);
        manifest.labels.insert(2001 + idx as u32, eid.into());
        entities.push(json!({
            "id": eid,
            "name": eid,
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Driver": {},
                "Visual": {"kind": "model", "asset": "quad", "material": mat_id}
            }
        }));
    }
    let geo = art::scene::Geometry {
        visuals: stream,
        ..Default::default()
    };
    let (page, base) = geo.encode(0, "base.bin", 0);
    manifest.pages.push(page);
    let manifest_text = serde_json::to_string(&manifest).unwrap();

    let mut project = world::fixtures::example();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = Some(world::Terrain::default());
    project.game.play = Some(world::Play::default());
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "p2quad",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials = materials;
    project.material_instances = instances;
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": entities,
    }))
    .unwrap();
    let src = "return {step(f){return {state:{t:f.tick}}}}";
    project.scripts.insert(project.game.rules.clone(), src.into());
    let code = world::cook_rules(src).unwrap();
    (project, manifest_text, base, code)
}

/// Phase 2A-1: WPO live GPU render test.
/// Verifies:
/// - Forward pass pixels visibly shift upward (+0.5m) vs un-displaced control
/// - `visual_depth` (`solid_depth`) matches `visual` (`model_surface`) under `CompareFunction::Equal`
/// - Shadow depth (`visual_near`) shifts identically with WPO displacement
/// - Advancing `seconds` updates WPO displacement, moves rendered pixels & shadow, and invalidates shadow stamp
/// - End-to-end `Renderer::open_headless` draws WPO cleanly without validation errors.
#[test]
fn gpu_wpo_vertex_displacement_renders_passes_equal_depth_shifts_shadow_and_animates() {
    let Some((d, q)) = crate::test_card::device() else {
        return;
    };

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmwpo",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials.insert(
        "wpo_lift".into(),
        MaterialAsset {
            max_displacement_m: Some(1.0),
            params: BTreeMap::from([("lift".into(), scalar_spec(0.5))]),
            vertex: Some(
                "var o = oe_vertex(v);\nlet dy = params.lift + 0.25 * sin(v.seconds * 3.14159265);\no.offset = vec3f(0.0, dy, 0.0);\nreturn o;"
                    .into(),
            ),
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.95, 0.15, 0.85); o.emission = o.base; return o;".into(),
            ),
            ..Default::default()
        },
    );
    project.materials.insert(
        "static_ctrl".into(),
        MaterialAsset {
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.15, 0.90, 0.30); o.emission = o.base; return o;".into(),
            ),
            ..Default::default()
        },
    );

    let mut stream = Stream::default();
    // Left quad = static control in y=[-0.35, 0.35]; Right quad = WPO-displaced quad at identical rest y=[-0.35, 0.35].
    let ctrl_piece = push_quad(&mut stream, -0.85, -0.35, -0.15, 0.35, 0.0);
    let wpo_piece = push_quad(&mut stream, 0.15, -0.35, 0.85, 0.35, 0.0);
    let mut manifest = Manifest::default();
    for (slot, piece) in [ctrl_piece, wpo_piece].into_iter().enumerate() {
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
            {"id": "ctrl", "name": "Ctrl", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "quad", "material": "static_ctrl"}}},
            {"id": "wpo", "name": "Wpo", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "quad", "material": "wpo_lift"}}}
        ]
    }))
    .unwrap();

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    plan.shadow_keys = Some(Vec::new());
    let cam = ortho_camera();
    plan.wind_clock = 0.0;
    plan.extract_with_custom(&manifest.visuals, &cam, 0.0, true, false, 32, None, Some(&mut custom), |_| None);
    let _ = custom.upload(&d, &q);

    // Verify WPO flag bit 4 (16), max_displacement in lane 3, and shadow routing.
    let wpo_master_id = custom.master_ids["wpo_lift"];
    let wpo_inst = plan
        .instances
        .iter()
        .find(|o| o.custom_mat[0] == wpo_master_id)
        .expect("wpo instance");
    assert_ne!(wpo_inst.custom_mat[2] & 16, 0, "WPO has_vertex bit 4 must be set");
    assert!((f32::from_bits(wpo_inst.custom_mat[3]) - 1.0).abs() < 1e-5, "maxDisplacementMeters must pack in custom_mat[3]");
    assert_eq!(plan.shadow.custom_ranges.len(), 1, "WPO caster must route to custom shadow range");
    assert_eq!(plan.shadow.custom_ranges[0].master, wpo_master_id);
    assert!(!plan.shadow.custom_ranges[0].masked, "Opaque WPO caster must use depth-only shadow_opaque");
    let stamp_t0 = plan.shadow_keys.as_ref().unwrap()[1].stamp;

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
    let solid = collect_draws(&plan.opaque, Some(false));
    let shadow_draws = collect_draws(&plan.shadow, None);

    // Helper mapping world y in [-1, 1] -> pixel row (top = +1 -> y=0, bottom = -1 -> y=size-1).
    let py_of = |wy: f32| (((1.0 - wy) * 0.5) * size as f32).clamp(0.0, (size - 1) as f32) as u32;
    let x_ctrl = size / 4;     // x = -0.5
    let x_wpo = size * 3 / 4;  // x = +0.5

    // Frame 1 (seconds = 0.0 -> dy = +0.5 -> shifted y in [0.15, 0.85]).
    let px_t0 = gpu.render_scene_at(&cam, Vec3::Z, 7, 0.0, &plan.instances, &solid, &[], &[]);
    let ctrl_rest = gpu.px(&px_t0, x_ctrl, py_of(-0.20));
    let ctrl_high = gpu.px(&px_t0, x_ctrl, py_of(0.55));
    let wpo_rest_vacated = gpu.px(&px_t0, x_wpo, py_of(-0.20));
    let wpo_shifted_hit = gpu.px(&px_t0, x_wpo, py_of(0.55));
    assert!(ctrl_rest[1] > 0.7, "control quad must cover rest y=-0.20: {ctrl_rest:?}");
    assert!(ctrl_high[1] < 0.01, "control quad must NOT cover y=+0.55: {ctrl_high:?}");
    assert!(
        wpo_rest_vacated[0] < 0.01 && wpo_rest_vacated[2] < 0.01,
        "WPO quad must have shifted UP out of y=-0.20: {wpo_rest_vacated:?}"
    );
    assert!(
        wpo_shifted_hit[0] > 0.85 && wpo_shifted_hit[2] > 0.75,
        "WPO quad must render at shifted y=+0.55 and pass visual_depth CompareFunction::Equal: {wpo_shifted_hit:?}"
    );

    // Shadow depth at t = 0.0 must also shift upward to cover y = +0.55 and vacate y = -0.20.
    let sh_t0 = gpu.render_shadow_depth_at(0.0, &plan.instances, &shadow_draws);
    assert!(gpu.depth_px(&sh_t0, x_wpo, py_of(0.55)) < 0.99, "WPO shadow must cover shifted y=+0.55");
    assert!((gpu.depth_px(&sh_t0, x_wpo, py_of(-0.20)) - 1.0).abs() < 1e-5, "WPO shadow must vacate y=-0.20");

    // Frame 2 (seconds = 0.5 -> sin(pi/2)=1 -> dy = +0.75 -> shifted y in [0.40, 1.10]).
    plan.wind_clock = 0.5;
    plan.extract_with_custom(&manifest.visuals, &cam, 0.5, false, false, 32, None, Some(&mut custom), |_| None);
    let stamp_t1 = plan.shadow_keys.as_ref().unwrap()[1].stamp;
    assert_ne!(stamp_t0, stamp_t1, "advancing seconds must invalidate WPO shadow caster stamp");

    let px_t1 = gpu.render_scene_at(&cam, Vec3::Z, 7, 0.5, &plan.instances, &solid, &[], &[]);
    let wpo_mid_t0 = gpu.px(&px_t0, x_wpo, py_of(0.25));
    let wpo_mid_t1 = gpu.px(&px_t1, x_wpo, py_of(0.25));
    let wpo_top_t1 = gpu.px(&px_t1, x_wpo, py_of(0.90));
    assert!(wpo_mid_t0[0] > 0.85, "at t=0.0 y=+0.25 must be inside [0.15,0.85]: {wpo_mid_t0:?}");
    assert!(wpo_mid_t1[0] < 0.01, "at t=0.5 y=+0.25 must be vacated ([0.40,1.10]): {wpo_mid_t1:?}");
    assert!(wpo_top_t1[0] > 0.85, "at t=0.5 y=+0.90 must be covered: {wpo_top_t1:?}");

    let sh_t1 = gpu.render_shadow_depth_at(0.5, &plan.instances, &shadow_draws);
    assert!((gpu.depth_px(&sh_t1, x_wpo, py_of(0.25)) - 1.0).abs() < 1e-5, "at t=0.5 shadow at y=+0.25 must vacate");
    assert!(gpu.depth_px(&sh_t1, x_wpo, py_of(0.90)) < 0.99, "at t=0.5 shadow at y=+0.90 must be cast");

    // Reuse only the rest row. Each live clock must change depth even
    // when the object, the program and every mesh range stay the same.
    let retained = |plan: &Planner| {
        let part = &plan.roots.iter().find(|r| r.id == "wpo").unwrap().parts[0];
        part.rest.as_ref().unwrap().rows[0].prepared.as_ref().unwrap().clone()
    };
    // Repeated displacement is classified as a moving caster after
    // the first few submissions and switches lists.
    let displaced = |plan: &Planner| {
        let keys = plan.shadow_keys.as_ref().unwrap();
        assert_eq!(keys.len() + plan.shadow_movers.len(), 2);
        keys.iter().skip(1).chain(&plan.shadow_movers).next().unwrap().stamp
    };
    let row = retained(&plan);
    let static_key = plan.shadow_keys.as_ref().unwrap()[0].stamp;
    let mut previous = stamp_t1;
    for (seconds, wind, changed) in [(0.5, 0.5, false), (0.75, 0.5, true), (0.75, 1., true), (0.75, 1., false)] {
        plan.wind_clock = wind;
        plan.extract_with_custom(&manifest.visuals, &cam, seconds, false, false, 32, None, Some(&mut custom), |_| None);
        assert!(std::sync::Arc::ptr_eq(&retained(&plan), &row));
        let keys = plan.shadow_keys.as_ref().unwrap();
        assert_eq!(keys[0].stamp, static_key);
        assert_eq!(displaced(&plan) != previous, changed);
        previous = displaced(&plan);
    }
    project.materials.get_mut("wpo_lift").unwrap().params.insert("lift".into(), scalar_spec(0.25));
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);
    plan.extract_with_custom(&manifest.visuals, &cam, 0.75, false, false, 32, None, Some(&mut custom), |_| None);
    assert!(!std::sync::Arc::ptr_eq(&retained(&plan), &row));
    assert_ne!(displaced(&plan), previous);
    project.materials.get_mut("wpo_lift").unwrap().params.insert("lift".into(), scalar_spec(0.5));

    // End-to-end live Renderer check with WPO.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (p, manifest_text, base, code) = headless_quad_fixture(
            project.materials.clone(),
            BTreeMap::new(),
            &[("wpo", [-0.6, -0.3, 0.6, 0.3], 0.0, "wpo_lift")],
        );
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let mut r = crate::Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            64,
            64,
            1.0,
            false,
            None,
            None,
            None,
            crate::Level { base, coarse: None },
        )
        .unwrap();
        assert!(r.draw(&game, r#"{"eye":[0,0.4,4],"target":[0,0.4,0],"fov":45,"seconds":0.0}"#).unwrap());
        let img0 = crate::render::native::wait(Some(&r.device), r.linear_pixels(0, 0, 64, 64)).unwrap();
        assert!(r.draw(&game, r#"{"eye":[0,0.4,4],"target":[0,0.4,0],"fov":45,"seconds":0.5}"#).unwrap());
        let img1 = crate::render::native::wait(Some(&r.device), r.linear_pixels(0, 0, 64, 64)).unwrap();
        let diff: f32 = img0.iter().zip(&img1).map(|(a, b)| (a - b).abs()).sum();
        assert!(diff > 5.0, "advancing seconds in full Renderer must visibly move WPO pixels (diff={diff})");
    }
}

/// Phase 2A-2: Selective per-Master hot-reload, LRU 0 ms undo cache hit,
/// parameter-only zero-compile fast path, and exact `report()["customMaterials"]` contract.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_selective_hot_reload_and_lru_undo_and_param_fast_path() {
    let mut mats = BTreeMap::new();
    mats.insert(
        "master_a".into(),
        MaterialAsset {
            unlit: true,
            params: BTreeMap::from([("tint".into(), color_spec("#ff2222"))]),
            surface: Some("var o = oe_surface(p); o.base = params.tint; return o;".into()),
            ..Default::default()
        },
    );
    let master_b_orig = "var o = oe_surface(p); o.base = params.tint * 0.95; return o;".to_string();
    mats.insert(
        "master_b".into(),
        MaterialAsset {
            unlit: true,
            params: BTreeMap::from([("tint".into(), color_spec("#2244ff"))]),
            surface: Some(master_b_orig.clone()),
            ..Default::default()
        },
    );
    let mut insts = BTreeMap::new();
    insts.insert(
        "inst_a".into(),
        MaterialInstance {
            parent: "master_a".into(),
            params: BTreeMap::from([("tint".into(), ParamValue::Text("#ff3333".into()))]),
            ..Default::default()
        },
    );
    insts.insert(
        "inst_b".into(),
        MaterialInstance {
            parent: "master_b".into(),
            params: BTreeMap::from([("tint".into(), ParamValue::Text("#2266ff".into()))]),
            ..Default::default()
        },
    );

    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        insts,
        &[
            ("left", [-1.2, -0.6, -0.1, 0.6], 0.0, "inst_a"),
            ("right", [0.1, -0.6, 1.2, 0.6], 0.0, "inst_b"),
        ],
    );
    let make_game = |p: &Project| crate::Game::new(&serde_json::to_string(p).unwrap(), &code).unwrap();
    let g1 = make_game(&project);
    let mut renderer = crate::Renderer::open_headless(
        &g1,
        &manifest_text,
        false,
        64,
        48,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless");

    let draw_opts = r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#;
    assert!(renderer.draw(&g1, draw_opts).expect("initial draw"));

    // Verify exact report()["customMaterials"] schema.
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    let cm = &rep["customMaterials"];
    assert_eq!(cm["activeMasters"], 2);
    assert_eq!(cm["cachedEntries"], 2);
    assert!(cm["totalPipelines"].as_u64().unwrap() >= 2);
    assert!(cm["masters"].as_array().unwrap().len() == 2);
    for m in cm["masters"].as_array().unwrap() {
        assert_eq!(m["digest"].as_str().unwrap().len(), 64);
        assert!(m["pipelineCount"].as_u64().unwrap() >= 1);
        assert!(m.get("hasSurface").is_some());
        assert!(m.get("hasMask").is_some());
        assert!(m.get("hasVertex").is_some());
        assert!(m.get("maxDisplacementMeters").is_some());
        assert!(m.get("compileMs").is_some());
        assert!(m.get("cacheHit").is_some());
        assert!(m.get("dxilHits").is_some());
        assert!(m.get("dxilMisses").is_some());
        assert!(m.get("dxilCompileMs").is_some());
    }

    // 1. Edit ONLY Master B's WGSL -> basePipelinesRebuilt=false, compiled=1, cached=1 (Master A hit!).
    project.materials.get_mut("master_b").unwrap().surface =
        Some("var o = oe_surface(p); o.base = params.tint * 0.5 + vec3f(0.0, 0.4, 0.0); return o;".into());
    let g2 = make_game(&project);
    let r_edit: Value = serde_json::from_str(
        &renderer.replace_materials_now(&g2, &manifest_text, &[]).expect("edit master_b"),
    )
    .unwrap();
    assert_eq!(r_edit["ok"], true);
    assert_eq!(r_edit["basePipelinesRebuilt"], false);
    assert_eq!(r_edit["pipelinesRebuilt"], true);
    assert_eq!(r_edit["customMastersCompiled"], 1);
    assert_eq!(r_edit["customMastersCached"], 1);
    assert_eq!(r_edit["texturesReused"], true);
    assert!(r_edit["customMaterials"]["cachedEntries"].as_u64().unwrap() == 3);
    assert!(renderer.draw(&g2, draw_opts).expect("draw after edit"));

    // 2. Revert Master B's WGSL -> 0 ms LRU undo cache hit (compiled=0, cached=2)!
    project.materials.get_mut("master_b").unwrap().surface = Some(master_b_orig);
    let g3 = make_game(&project);
    let r_undo: Value = serde_json::from_str(
        &renderer.replace_materials_now(&g3, &manifest_text, &[]).expect("revert master_b"),
    )
    .unwrap();
    assert_eq!(r_undo["ok"], true);
    assert_eq!(r_undo["basePipelinesRebuilt"], false);
    assert_eq!(r_undo["pipelinesRebuilt"], false);
    assert_eq!(r_undo["customMastersCompiled"], 0);
    assert_eq!(r_undo["customMastersCached"], 2);
    assert_eq!(r_undo["customCompileMs"].as_f64().unwrap(), 0.0);
    assert!(renderer.draw(&g3, draw_opts).expect("draw after LRU undo"));

    // 3. Edit ONLY a MaterialInstance param -> 0 compiles, uniform upload only!
    project
        .material_instances
        .get_mut("inst_b")
        .unwrap()
        .params
        .insert("tint".into(), ParamValue::Text("#00ff66".into()));
    let g4 = make_game(&project);
    let r_param: Value = serde_json::from_str(
        &renderer.replace_materials_now(&g4, &manifest_text, &[]).expect("edit inst_b param"),
    )
    .unwrap();
    assert_eq!(r_param["ok"], true);
    assert_eq!(r_param["pipelinesRebuilt"], false);
    assert_eq!(r_param["basePipelinesRebuilt"], false);
    assert_eq!(r_param["customMastersCompiled"], 0);
    assert_eq!(r_param["customMastersCached"], 2);
    assert!(renderer.draw(&g4, draw_opts).expect("draw after param tweak"));
}

/// Phase 2A-3: Zero-param custom Masters (surface-only, vertex-only WPO,
/// mask-only, and vertex+mask) compile and render with ZERO wgpu bind-group
/// layout validation errors across normal, shadow, and ID passes.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_zero_param_custom_masters_surface_vertex_and_masked() {
    let mut mats = BTreeMap::new();
    mats.insert(
        "zp_surface".into(),
        MaterialAsset {
            unlit: true,
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.9, 0.2, 0.2); return o;".into()),
            ..Default::default()
        },
    );
    mats.insert(
        "zp_vertex".into(),
        MaterialAsset {
            max_displacement_m: Some(0.4),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.15 * sin(v.seconds + v.position.x), 0.0); return o;".into()),
            ..Default::default()
        },
    );
    mats.insert(
        "zp_masked".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            mask: Some("return select(0.0, 1.0, p.uv.x < 0.5);".into()),
            ..Default::default()
        },
    );
    mats.insert(
        "zp_wpo_masked".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            max_displacement_m: Some(0.4),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.1, 0.0); return o;".into()),
            mask: Some("return select(0.0, 1.0, p.uv.y < 0.5);".into()),
            ..Default::default()
        },
    );

    let (project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("q0", [-1.4, -0.5, -0.8, 0.5], 0.0, "zp_surface"),
            ("q1", [-0.6, -0.5, 0.0, 0.5], 0.0, "zp_vertex"),
            ("q2", [0.1, -0.5, 0.7, 0.5], 0.0, "zp_masked"),
            ("q3", [0.8, -0.5, 1.4, 0.5], 0.0, "zp_wpo_masked"),
        ],
    );
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        64,
        48,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless zero-param masters");

    // Normal lit + shadow pass
    assert!(renderer.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#).expect("zero-param draw"));
    // Object-ID debug pass (exercises coverage[1] / id_coverage on all zero-param masters!)
    assert!(renderer.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50,"debug":4}"#).expect("zero-param id draw"));
    // Wait on device to flush any async validation callback.
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    assert_eq!(rep["customMaterials"]["activeMasters"], 4);
}

/// Phase 2A-4: Back-to-front translucent interleaving across DIFFERENT custom
/// translucent Masters (Red M1 behind Blue M2 behind Red M1).
/// Proves transparent draws are strictly sorted back-to-front and NEVER grouped
/// by `custom_master` out of depth order, and each Master binds its own `@group(1)` refract group.
#[test]
fn gpu_back_to_front_translucent_interleaving_across_custom_masters() {
    let Some((d, q)) = crate::test_card::device() else {
        return;
    };

    let mut mats = BTreeMap::new();
    mats.insert(
        "trans_red".into(),
        MaterialAsset {
            blend: BlendMode::Translucent,
            two_sided: true,
            unlit: true,
            surface: Some("var o = oe_surface(p); o.base = vec3f(1.0, 0.0, 0.0); o.opacity = 0.5; return o;".into()),
            ..Default::default()
        },
    );
    mats.insert(
        "trans_blue".into(),
        MaterialAsset {
            blend: BlendMode::Translucent,
            two_sided: true,
            unlit: true,
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.0, 0.0, 1.0); o.opacity = 0.5; return o;".into()),
            ..Default::default()
        },
    );

    let mut project = flat_project();
    project.assets.insert(
        "quad".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "cmorder",
            "source": "quad.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    project.materials = mats.clone();

    let mut stream = Stream::default();
    // 3 overlapping full quads: far red (-0.6), mid blue (0.0), near red (+0.6).
    let q_far = push_quad(&mut stream, -0.8, -0.8, 0.8, 0.8, -0.6);
    let q_mid = push_quad(&mut stream, -0.8, -0.8, 0.8, 0.8, 0.0);
    let q_near = push_quad(&mut stream, -0.8, -0.8, 0.8, 0.8, 0.6);
    let mut manifest = Manifest::default();
    for (slot, piece) in [q_far, q_mid, q_near].into_iter().enumerate() {
        manifest.visuals.models.push(Model {
            source: "quad".into(),
            pieces: vec![piece],
            ..Default::default()
        });
        manifest.visuals.slots.push(slot as u32);
    }
    // Intentionally insert entities in non-sorted order (near, far, mid) to prove sorting works.
    project.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": project.game.scene,
        "entities": [
            {"id": "near_red", "name": "NearRed", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "quad", "material": "trans_red"}}},
            {"id": "far_red", "name": "FarRed", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "quad", "material": "trans_red"}}},
            {"id": "mid_blue", "name": "MidBlue", "components": {"Transform": {"translation": [0, 0, 0]}, "Visual": {"kind": "model", "asset": "quad", "material": "trans_blue"}}}
        ]
    }))
    .unwrap();
    // Map slots cleanly: near_red -> slot 2 (+0.6), far_red -> slot 0 (-0.6), mid_blue -> slot 1 (0.0).
    manifest.visuals.slots = vec![2, 0, 1];

    let mut custom = CustomMaterials::new(&d, &project);
    let state = init_state(&project);
    custom.begin_frame_with(&project, &state, 1.0, |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);

    let mut plan = Planner::new(&project, &manifest, &mut stream).unwrap();
    let cam = ortho_camera();
    plan.extract_with_custom(&manifest.visuals, &cam, 0.0, true, false, 32, None, Some(&mut custom), |_| None);
    let _ = custom.upload(&d, &q);

    let red_id = custom.master_ids["trans_red"];
    let blue_id = custom.master_ids["trans_blue"];
    let trans = collect_draws(&plan.transparent, None);
    let order: Vec<u32> = trans.iter().map(|d| d.2).collect();
    assert_eq!(
        order,
        vec![red_id, blue_id, red_id],
        "transparent batch MUST preserve strict back-to-front interleaved order [red, blue, red], never grouped!"
    );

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
    let pixels = gpu.render_scene(&cam, Vec3::Z, 0, &plan.instances, &[], &[], &trans);
    let center = gpu.px(&pixels, size / 2, size / 2);
    // Exact over-black compositing:
    //   After Far Red (0.5): (0.5, 0, 0)
    //   After Mid Blue (0.5): (0.25, 0, 0.5)
    //   After Near Red (0.5): (0.625, 0, 0.25)
    assert!(
        (center[0] - 0.625).abs() < 0.06 && (center[2] - 0.25).abs() < 0.06 && center[0] > center[2] * 2.0,
        "expected back-to-front composited RGB ~= (0.625, 0, 0.25), got {center:?}"
    );

    // Also verify end-to-end inside full `Renderer::open_headless` (testing per-Master @group(1) refract)!
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (p, manifest_text, base, code) = headless_quad_fixture(
            mats,
            BTreeMap::new(),
            &[
                ("far_red", [-1.2, -1.2, 1.2, 1.2], -0.6, "trans_red"),
                ("mid_blue", [-1.2, -1.2, 1.2, 1.2], 0.0, "trans_blue"),
                ("near_red", [-1.2, -1.2, 1.2, 1.2], 0.6, "trans_red"),
            ],
        );
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let mut r = crate::Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            64,
            64,
            1.0,
            false,
            None,
            None,
            None,
            crate::Level { base, coarse: None },
        )
        .unwrap();
        assert!(r.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#).unwrap());
        let rgb = crate::render::native::wait(Some(&r.device), r.linear_pixels(32, 32, 1, 1)).unwrap();
        // Sky behind quads adds small neutral haze, but Red > Blue strongly (whereas wrong Red-then-Blue order gives Blue > Red).
        assert!(
            rgb[0] > rgb[2] + 0.25,
            "full Renderer back-to-front translucent interleaving must keep Near Red dominating Blue: {rgb:?}"
        );
    }
}

/// `oe_depth_fade` reads the opaque scene behind a transparent surface in the full renderer.
/// Three cards stand 0.1, 0.5 and 1.4 m in front of a wall and fade over 1 m. A fourth has
/// only the sky behind it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_translucent_surface_fades_near_the_opaque_scene() {
    let plain = |blend, surface: &str| MaterialAsset {
        blend,
        two_sided: true,
        unlit: true,
        surface: Some(surface.into()),
        ..Default::default()
    };
    let black = plain(BlendMode::Opaque, "var o = oe_surface(p); o.base = vec3f(0.0); return o;");
    let white = "var o = oe_surface(p); o.base = vec3f(1.0); o.opacity = ";
    let draw = |opacity: &str, refraction: bool| {
        let mut mats = BTreeMap::new();
        mats.insert("wall".into(), black.clone());
        mats.insert("smoke".into(), plain(BlendMode::Translucent, &format!("{white}{opacity}; return o;")));
        let (p, manifest_text, base, code) = headless_quad_fixture(
            mats,
            BTreeMap::new(),
            &[
                ("wall", [-3., -0.6, 3., 3.], 0., "wall"),
                ("touching", [-1.2, 0.2, -0.6, 0.8], 0.1, "smoke"),
                ("near", [-0.3, 0.2, 0.3, 0.8], 0.5, "smoke"),
                ("clear", [0.4, 0.2, 0.9, 0.8], 1.4, "smoke"),
                ("sky", [-0.3, -1.6, 0.3, -1.], 0.5, "smoke"),
            ],
        );
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let mut r = crate::Renderer::open_headless(
            &game,
            &manifest_text,
            false,
            128,
            128,
            1.0,
            false,
            None,
            None,
            None,
            crate::Level { base, coarse: None },
        )
        .unwrap();
        let camera = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"shading":{"refraction":refraction}});
        assert!(r.draw(&game, &camera.to_string()).unwrap());
        // Where a point of the plane at `z` lands in the frame.
        let read = |x: f32, y: f32, z: f32| {
            let scale = 64. / ((4. - z) * 25f32.to_radians().tan());
            let at = |v: f32| (64. + v * scale) as u32;
            crate::render::native::wait(Some(&r.device), r.linear_pixels(at(x), at(-y), 1, 1)).unwrap()[1]
        };
        [read(-0.9, 0.5, 0.1), read(0., 0.5, 0.5), read(0.65, 0.5, 1.4), read(0., -1.3, 0.5)]
    };
    for refraction in [true, false] {
        let lit = draw("oe_depth_fade(1.0)", refraction);
        println!("fading {lit:?}");
        assert!((lit[0] / lit[2] - 0.1).abs() < 0.03, "{lit:?}");
        assert!((lit[1] / lit[2] - 0.5).abs() < 0.04, "{lit:?}");
        assert!((lit[3] / lit[2] - 1.).abs() < 0.05, "{lit:?}");
    }
    let lit = draw("1.0", true);
    println!("solid {lit:?}");
    assert!(lit[..3].iter().all(|v| (v / lit[2] - 1.).abs() < 0.03), "{lit:?}");
}

/// A layer that lies on a surface gives the surface its colour, roughness and glow by its opacity
/// before that is lit: the picture is that of an opaque surface with the mixed values, and close
/// to that of an ordinary translucent layer, which is lit on its own. What stands in front hides it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_a_layer_on_a_surface_is_lit_with_it() {
    #[derive(PartialEq, Clone, Copy, Debug)]
    enum How {
        Layer,
        Translucent,
        Mixed,
    }
    // One that covers the wall, one half, one that also glows, and one behind the post.
    let cards = [("full", -1.2, 1., 0.), ("half", -0.5, 0.5, 0.), ("glowing", 0.2, 0.5, 0.8), ("hidden", 0.8, 1., 0.)];
    let draw = |how: How| {
        let mut mats = BTreeMap::new();
        let mut add = |name: &str, blend, body: &str| {
            let surface = Some(format!("var o = oe_surface(p); {body} return o;"));
            mats.insert(name.to_string(), MaterialAsset { blend, on_surface: blend == BlendMode::Translucent && how == How::Layer, two_sided: true, surface, ..Default::default() });
        };
        // The last scene has no cards: its wall holds the mixed values itself.
        let mut wall = "o.base = vec3f(0.42, 0.2, 0.1); o.roughness = 0.5; o.emission = vec3f(0.0);".to_string();
        let mut quads = vec![("wall", [-3., -0.6, 3., 3.], 0., "wall"), ("post", [0.75, 0.1, 1.3, 0.9], 0.3, "post")];
        for (name, x, opacity, glow) in cards {
            if how == How::Mixed {
                wall += &format!(
                    "if p.position.x > {x:.2} && p.position.x < {:.2} && p.position.y > 0.2 && p.position.y < 0.8 {{ let k = {opacity:.2}; o.base = mix(o.base, vec3f(0.1, 0.32, 0.6), k); o.roughness = mix(o.roughness, 0.8, k); o.emission = vec3f(0.0, {glow:.2}, 0.0) * k; }} ",
                    x + 0.5
                );
            } else {
                add(name, BlendMode::Translucent, &format!("o.base = vec3f(0.1, 0.32, 0.6); o.roughness = 0.8; o.emission = vec3f(0.0, {glow:.2}, 0.0); o.opacity = {opacity:.2};"));
                quads.push((name, [x, 0.2, x + 0.5, 0.8], 0.01, name));
            }
        }
        add("wall", BlendMode::Opaque, &wall);
        add("post", BlendMode::Opaque, "o.base = vec3f(0.05); o.roughness = 0.8;");
        let (p, manifest_text, base, code) = headless_quad_fixture(mats, BTreeMap::new(), &quads);
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let level = crate::Level { base, coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, level).unwrap();
        assert!(r.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#).unwrap());
        let report: serde_json::Value = serde_json::from_str(&r.report()).unwrap();
        let visuals = &report["geometry"]["visuals"];
        let on = if how == How::Layer { 4 } else { 0 };
        assert_eq!(visuals["partsOnSurfaces"], on, "{how:?}");
        [-0.95, -0.25, 0.45, 0.98, 0.1].map(|x: f32| {
            // Halfway up the cards. The last one is bare wall.
            let scale = 64. / (4. * 25f32.to_radians().tan());
            let at = |v: f32| (64. + v * scale) as u32;
            let read = crate::render::native::wait(Some(&r.device), r.linear_pixels(at(x), at(-0.5), 1, 1)).unwrap();
            [read[0], read[1], read[2]]
        })
    };
    let [layer, apart, mixed] = [How::Layer, How::Translucent, How::Mixed].map(draw);
    println!("layer {layer:?}\napart {apart:?}\nmixed {mixed:?}");
    for (i, (a, b)) in layer.iter().zip(&mixed).enumerate() {
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).abs() < 0.004 + 0.02 * y, "card {i} differs from an opaque surface of the mixed values: {a:?} {b:?}");
        }
    }
    for (i, (a, b)) in layer.iter().zip(&apart).enumerate() {
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).abs() < 0.01 + 0.06 * y, "card {i} differs from a translucent layer: {a:?} {b:?}");
        }
    }
    // The cards do differ from the wall, or all of this would say nothing.
    assert!(layer[0][2] > layer[4][2] * 2. && layer[1][2] > layer[4][2] * 1.4 && layer[2][1] > layer[1][1] * 1.3, "{layer:?}");
}

/// A dense surface looks alike whatever stands behind it: the air, the clouds and the ambient
/// occlusion of the opaque scene stop at it. A black card hangs 4 m from the eye in thick fog,
/// before a wall with a deep notch on one side and nothing on the other. A clear card shows the
/// same scene as no card.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_translucent_surface_takes_the_air_before_itself() {
    let plain = |blend, surface: &str| MaterialAsset {
        blend,
        two_sided: true,
        unlit: true,
        surface: Some(surface.into()),
        ..Default::default()
    };
    let draw = |opacity: &str, refraction: bool| {
        let mut mats = BTreeMap::new();
        mats.insert("wall".into(), plain(BlendMode::Opaque, "var o = oe_surface(p); o.base = vec3f(0.4); return o;"));
        let smoke = format!("var o = oe_surface(p); o.base = vec3f(0.0); o.opacity = {opacity}; return o;");
        mats.insert("smoke".into(), plain(BlendMode::Translucent, &smoke));
        let (p, manifest_text, base, code) = headless_quad_fixture(
            mats,
            BTreeMap::new(),
            &[
                ("wall", [-40., -40., 0., 40.], -20., "wall"),
                ("step", [-3., -40., -1.6, 40.], -19., "wall"),
                ("smoke", [-1., -1., 1., 1.], 0., "smoke"),
            ],
        );
        let mut p = serde_json::to_value(&p).unwrap();
        p["game"]["environment"]["atmosphere"]["volumes"] = json!([{
            "id": "mist", "kind": "mist", "center": [0, 0, -6], "radii": [60, 60, 14], "density": 0.15,
            "scale": 8, "erosion": 0, "seed": 1, "albedo": [0.8, 0.8, 0.8], "velocity": [0, 0, 0]
        }]);
        let game = crate::Game::new(&p.to_string(), &code).unwrap();
        let level = crate::Level { base, coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, level).unwrap();
        let camera = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"fog":0.05,"shading":{"refraction":refraction}});
        for _ in 0..16 {
            assert!(r.draw(&game, &camera.to_string()).unwrap());
        }
        // The mean of a patch, because the mist has some grain of its own.
        let read = |x0: f32, x1: f32| {
            let scale = 64. / (4. * 25f32.to_radians().tan());
            let at = |v: f32| (64. + v * scale) as u32;
            let (x, y, w, h) = (at(x0), at(-0.7), at(x1) - at(x0), at(0.7) - at(-0.7));
            let lit = crate::render::native::wait(Some(&r.device), r.resolved_pixels(x, y, w, h)).unwrap();
            lit.iter().skip(1).step_by(3).sum::<f32>() / (w * h) as f32
        };
        // Before the wall, before its step, before the sky, and the wall and sky beside the card.
        [read(-0.9, -0.6), read(-0.5, -0.3), read(0.3, 0.9), read(-1.5, -1.1), read(1.1, 1.5)]
    };
    for refraction in [true, false] {
        let lit = draw("1.0", refraction);
        println!("dense {lit:?}");
        assert!(lit[0] > 0. && lit[0] < lit[3] * 0.75, "the fog before the card is thinner than before the wall: {lit:?}");
        assert!((lit[1] / lit[0] - 1.).abs() < 0.03 && (lit[2] / lit[0] - 1.).abs() < 0.03, "{lit:?}");
        let clear = draw("0.0", refraction);
        println!("clear {clear:?}");
        assert!((clear[0] / clear[3] - 1.).abs() < 0.1 && (clear[2] / clear[4] - 1.).abs() < 0.1, "{clear:?}");
    }
}

/// Fog lies over a see-through card, and `noFog` leaves the card as it is without fog. The wall
/// below it stays in the fog. Without a sun the air is dark and only dims them, by about a hundredth.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_a_material_can_stay_out_of_the_fog() {
    let draw = |unlit: bool, no_fog: bool, fog: f32| {
        let card = |blend, no_fog| MaterialAsset {
            blend,
            no_fog,
            two_sided: true,
            unlit,
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.0); o.emission = vec3f(0.5); return o;".into()),
            ..Default::default()
        };
        let mats = BTreeMap::from([
            ("smoke".to_string(), card(BlendMode::Translucent, no_fog)),
            ("wall".to_string(), card(BlendMode::Opaque, false)),
        ]);
        let quads = [("smoke", [-1., 0., 0., 1.], 0., "smoke"), ("wall", [-1., -1., 0., 0.], 0., "wall")];
        let (p, manifest_text, base, code) = headless_quad_fixture(mats, BTreeMap::new(), &quads);
        // Sunlight in the air before the card is no fog over it.
        let mut p = serde_json::to_value(&p).unwrap();
        p["game"]["environment"]["sunStrength"] = json!(0);
        let game = crate::Game::new(&p.to_string(), &code).unwrap();
        let level = crate::Level { base, coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, level).unwrap();
        let camera = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"fog":fog});
        for _ in 0..16 {
            assert!(r.draw(&game, &camera.to_string()).unwrap());
        }
        [40, 72].map(|y| {
            let lit = crate::render::native::wait(Some(&r.device), r.resolved_pixels(40, y, 16, 16)).unwrap();
            lit.iter().sum::<f32>() / lit.len() as f32
        })
    };
    for unlit in [true, false] {
        let [clear, veiled, kept] = [draw(unlit, false, 0.), draw(unlit, false, 1.), draw(unlit, true, 1.)];
        println!("unlit {unlit}: without fog {clear:?}, in fog {veiled:?}, left out {kept:?}");
        assert!(veiled[0] / clear[0] < 0.994 && veiled[1] / clear[1] < 0.994, "no fog to stay out of");
        assert!((kept[0] / clear[0] - 1.).abs() < 0.001, "the fog lies over the card");
        assert!((kept[1] / veiled[1] - 1.).abs() < 0.001, "the wall left the fog too");
    }
}

/// `oe_bend_scene` shifts the opaque scene seen through a clear surface, by metres at that surface.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_translucent_surface_bends_the_opaque_scene() {
    let plain = |blend, surface: &str| MaterialAsset {
        blend,
        two_sided: true,
        unlit: true,
        surface: Some(surface.into()),
        ..Default::default()
    };
    let draw = |bend: &str, refraction: bool| {
        let mut mats = BTreeMap::new();
        mats.insert("wall".into(), plain(BlendMode::Opaque, "var o = oe_surface(p); o.base = vec3f(0.0); return o;"));
        mats.insert("stripe".into(), plain(BlendMode::Opaque, "var o = oe_surface(p); o.base = vec3f(1.0); return o;"));
        mats.insert(
            "wave".into(),
            plain(BlendMode::Translucent, &format!("var o = oe_surface(p); {bend} o.opacity = 0.0; return o;")),
        );
        let (p, manifest_text, base, code) = headless_quad_fixture(
            mats,
            BTreeMap::new(),
            &[
                ("wall", [-3., -3., 3., 3.], 0., "wall"),
                ("stripe", [0.45, -1., 0.7, 1.], 0.01, "stripe"),
                ("wave", [-0.4, -0.4, 0.4, 0.4], 0.5, "wave"),
            ],
        );
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let level = crate::Level { base, coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, level).unwrap();
        let camera = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"shading":{"refraction":refraction}});
        assert!(r.draw(&game, &camera.to_string()).unwrap());
        let read = |x: f32, z: f32| {
            let scale = 64. / ((4. - z) * 25f32.to_radians().tan());
            crate::render::native::wait(Some(&r.device), r.linear_pixels((64. + x * scale) as u32, 64, 1, 1)).unwrap()[1]
        };
        [read(0., 0.5), read(-0.3, 0.5), read(0.57, 0.01)]
    };
    // Half a metre at the wave is 0.57 m at the wall, which is where the stripe stands.
    let [middle, side, stripe] = draw("oe_bend_scene(vec2f(0.5, 0.0));", true);
    println!("bent {middle} {side} {stripe}");
    assert!((middle / stripe - 1.).abs() < 0.05 && side < stripe * 0.05, "{middle} {side} {stripe}");
    for (bend, refraction) in [("oe_bend_scene(vec2f(0.0));", true), ("oe_bend_scene(vec2f(0.5, 0.0));", false)] {
        let [middle, side, stripe] = draw(bend, refraction);
        assert!(middle < stripe * 0.05 && side < stripe * 0.05, "{middle} {side} {stripe}");
    }
}

/// A bending surface shifts the smoke behind it together with the scene behind the smoke, and a
/// second one shifts what the first made of it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_translucent_surface_bends_the_smoke_behind_it() {
    let draw = |waves: usize, bend: f32, closed: bool| {
        let mut mats = BTreeMap::new();
        let mut add = |name: &str, blend, body: &str| {
            let surface = Some(format!("var o = oe_surface(p); {body} return o;"));
            mats.insert(name.to_string(), MaterialAsset { blend, two_sided: name != "wave", unlit: true, surface, ..Default::default() });
        };
        // Bright stripes that would show through as light and dark ghosts, behind smoke that hides them.
        add("wall", BlendMode::Opaque, "o.base = vec3f(select(0.0, 1.0, fract(p.position.x * 2.0) > 0.5));");
        add("smoke", BlendMode::Translucent, "o.base = vec3f(select(0.1, 0.4, p.position.x > 0.0)); o.opacity = 1.0;");
        add("wave", BlendMode::Translucent, &format!("oe_bend_scene(vec2f({bend:.3}, 0.0)); o.opacity = 0.0;"));
        let mut quads = vec![("wall", [-3., -3., 3., 3.], 0., "wall"), ("smoke", [-2., -2., 2., 2.], 0.3, "smoke")];
        quads.extend([("near", [-1., -1., 1., 1.], 0.5, "wave"), ("nearer", [-1., -1., 1., 1.], 0.6, "wave")].into_iter().take(waves));
        let mut stream = Stream::default();
        let mut pieces: Vec<_> = quads.iter().map(|&(id, [x0, y0, x1, y1], z, material)| (id, push_quad(&mut stream, x0, y0, x1, y1, z), material)).collect();
        if closed {
            // The far side of a shell, drawn after the near one of the same piece.
            let first = pieces.last().unwrap().1.first as usize;
            let far = stream.vertices.len() as u32;
            stream.vertices.extend([(-1., -1.), (-1., 1.), (1., 1.), (1., -1.)].map(|(x, y)| ModelVertex::new(vec3(x, y, 0.4), -Vec3::Z, vec2(x * 0.5 + 0.5, 0.5 - y * 0.5))));
            stream.indices.extend([0, 1, 2, 0, 2, 3].map(|i| far + i));
            let shell = Piece::measure(&stream, first).unwrap();
            let near = &mut pieces.last_mut().unwrap().1;
            *near = Piece { material: near.material.clone(), ..shell };
        }
        let (p, manifest_text, base, code) = headless_piece_fixture(mats, BTreeMap::new(), stream, pieces);
        let game = crate::Game::new(&serde_json::to_string(&p).unwrap(), &code).unwrap();
        let level = crate::Level { base, coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, level).unwrap();
        assert!(r.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50,"shading":{"refraction":true}}"#).unwrap());
        // Above the grass, which grows along the middle.
        let row = crate::render::native::wait(Some(&r.device), r.linear_pixels(40, 40, 48, 1)).unwrap();
        row.chunks(3).map(|p| p[1]).collect::<Vec<f32>>()
    };
    let still = draw(1, 0., false);
    let (dark, light) = (still[0], still[47]);
    assert!(light > dark * 2., "{dark} {light}");
    // The edge in the smoke stands at the middle of the row. A shift to the right brings it left.
    let edge = |row: &[f32]| {
        for v in row {
            assert!((v / dark - 1.).abs() < 0.05 || (v / light - 1.).abs() < 0.05 || (*v > dark && *v < light), "the wall shows through: {row:?}");
        }
        row.iter().position(|v| *v > (dark + light) * 0.5).unwrap()
    };
    let [none, one, two, shell] = [edge(&still), edge(&draw(1, 0.2, false)), edge(&draw(2, 0.2, false)), edge(&draw(1, 0.2, true))];
    // A fifth of a metre is 7.8 pixels at the first wave and 8.1 at the second.
    println!("edge {none} {one} {two} {shell}");
    // Both sides of a shell read one copy. Only the near one may shift it.
    assert_eq!(shell, one);
    assert!(none.abs_diff(24) <= 1 && (none - one).abs_diff(8) <= 1 && (none - two).abs_diff(16) <= 2, "{none} {one} {two}");
}

/// Phase 2A-5: >64 distinct programmable Masters (68 Masters) compile and
/// render cleanly with no 64-material cap.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_over_64_programmable_masters_supported_without_cap() {
    let mut mats = BTreeMap::new();
    for i in 0..68usize {
        let r = format!("{:.3}", ((i % 17) as f32 + 1.0) / 18.0);
        let g = format!("{:.3}", ((i / 17) as f32 + 1.0) / 5.0);
        mats.insert(
            format!("master_{i:02}"),
            MaterialAsset {
                unlit: true,
                surface: Some(format!(
                    "var o = oe_surface(p); o.base = vec3f({r}, {g}, 0.25); return o;"
                )),
                ..Default::default()
            },
        );
    }
    let (project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[("q", [-0.5, -0.5, 0.5, 0.5], 0.0, "master_67")],
    );
    assert_eq!(master_indices(&project).len(), 68);
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        32,
        32,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless with 68 programmable masters");
    assert!(renderer.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#).unwrap());
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    assert_eq!(rep["customMaterials"]["activeMasters"], 68);
    assert_eq!(rep["customMaterials"]["masters"].as_array().unwrap().len(), 68);
    let cm_runtime = CustomMaterials::new(&renderer.device, &project);
    assert_eq!(cm_runtime.master_ids.len(), 68);
}

/// Phase 2A-6: Per-Master pipeline compile-time measurement benchmark.
/// Measures cold vs warm cache hit across 1, 5, and 10 distinct Masters
/// (covering opaque, masked, translucent, and WPO) on a real GPU device, plus
/// selective 1-of-10 hot-reload and 0 ms LRU undo, printing exact ms/master and
/// pipelines/master for Windows first-launch budgeting.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn measure_per_master_pipeline_compile_time() {
    use std::time::Instant;

    let make_archetype_master = |idx: usize, salt: usize| -> (String, MaterialAsset) {
        let name = format!("bench_m{idx:02}");
        let k = format!("{:.4}", (idx as f32 + 1.0) * 0.03 + (salt as f32) * 0.001);
        let asset = match idx % 4 {
            0 => MaterialAsset {
                // Opaque surface-only (1 pipeline)
                params: BTreeMap::from([("tint".into(), color_spec("#dd6644"))]),
                surface: Some(format!(
                    "var o = oe_surface(p); let n = oe_fbm2(p.uv * 4.0 + vec2f({k}), 3u); o.base = params.tint * (0.6 + 0.4 * n); return o;"
                )),
                ..Default::default()
            },
            1 => MaterialAsset {
                // Masked (5 pipelines: solid, coverage[0..2], shadow_cutout[0..2])
                blend: BlendMode::Masked,
                cutoff: Some(0.5),
                params: BTreeMap::from([("cut".into(), scalar_spec(0.4))]),
                mask: Some(format!("return step(params.cut, oe_noise2(p.uv * 6.0 + vec2f({k})));")),
                surface: Some(format!(
                    "var o = oe_surface(p); o.base = vec3f(0.2, 0.75, 0.35 + {k}); return o;"
                )),
                ..Default::default()
            },
            2 => MaterialAsset {
                // Translucent (1 pipeline: blend)
                blend: BlendMode::Translucent,
                two_sided: true,
                params: BTreeMap::from([("alpha".into(), scalar_spec(0.5))]),
                surface: Some(format!(
                    "var o = oe_surface(p); o.base = vec3f(0.25 + {k}, 0.5, 0.95); o.opacity = params.alpha; return o;"
                )),
                ..Default::default()
            },
            _ => MaterialAsset {
                // Opaque WPO (5 pipelines: solid, solid_coverage, coverage[1], shadow_opaque[0..2])
                max_displacement_m: Some(0.5),
                params: BTreeMap::from([("amp".into(), scalar_spec(0.2))]),
                vertex: Some(format!(
                    "var o = oe_vertex(v); o.offset = vec3f(0.0, sin(v.position.x * 2.0 + v.seconds + {k}) * params.amp, 0.0); return o;"
                )),
                surface: Some(format!(
                    "var o = oe_surface(p); o.base = vec3f(0.8, 0.4 + {k}, 0.2); return o;"
                )),
                ..Default::default()
            },
        };
        (name, asset)
    };

    // Open one warm headless Renderer (base pipelines already compiled) so we measure
    // pure per-Master compilation via `replace_materials_now` cleanly.
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        BTreeMap::new(),
        BTreeMap::new(),
        &[("q", [-0.5, -0.5, 0.5, 0.5], 0.0, "bench_m00")],
    );
    // Start with 0 custom materials (remove material ref for initial open).
    project.scene.entities[1].components.visual.as_mut().unwrap().material = None;
    let make_game = |p: &Project| crate::Game::new(&serde_json::to_string(p).unwrap(), &code).unwrap();
    let g0 = make_game(&project);
    let mut renderer = crate::Renderer::open_headless(
        &g0,
        &manifest_text,
        false,
        64,
        48,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless bench");
    let dev_rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    let backend = dev_rep["device"]["backend"].as_str().unwrap_or("unknown");
    let gpu_name = dev_rep["device"]["name"].as_str().unwrap_or("unknown");

    eprintln!("\n=== Per-Master Pipeline Compile-Time Benchmark ({backend} / {gpu_name}) ===");
    eprintln!(
        "{:<24} {:>7} {:>9} {:>10} {:>10} {:>10} {:>8}",
        "Scenario", "Masters", "Pipelines", "Wall (ms)", "ms/Master", "ms/Pipe", "Cached"
    );

    let mut salt = 1usize;
    for count in [1usize, 5, 10] {
        // Cold compile: brand-new WGSL fingerprints for all `count` Masters.
        project.materials.clear();
        for i in 0..count {
            let (name, asset) = make_archetype_master(i, salt);
            project.materials.insert(name, asset);
        }
        salt += 100;
        let g_cold = make_game(&project);
        let t0 = Instant::now();
        let cold: Value = serde_json::from_str(
            &renderer.replace_materials_now(&g_cold, &manifest_text, &[]).unwrap(),
        )
        .unwrap();
        let wall_cold = t0.elapsed().as_secs_f64() * 1000.0;
        let total_pipes = cold["customMaterials"]["totalPipelines"].as_u64().unwrap() as usize;
        assert_eq!(cold["basePipelinesRebuilt"], false);
        assert_eq!(cold["customMastersCompiled"], count as u64);
        assert_eq!(cold["customMastersCached"], 0);
        eprintln!(
            "{:<24} {:>7} {:>9} {:>10.2} {:>10.2} {:>10.2} {:>8}",
            format!("Cold ({count} masters)"),
            count,
            total_pipes,
            wall_cold,
            wall_cold / count as f64,
            wall_cold / total_pipes.max(1) as f64,
            0
        );

        // Warm cache hit: identical Masters reconciled again (0 ms).
        let t1 = Instant::now();
        let warm: Value = serde_json::from_str(
            &renderer.replace_materials_now(&g_cold, &manifest_text, &[]).unwrap(),
        )
        .unwrap();
        let wall_warm = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(warm["customMastersCompiled"], 0);
        assert_eq!(warm["customMastersCached"], count as u64);
        eprintln!(
            "{:<24} {:>7} {:>9} {:>10.2} {:>10.2} {:>10.2} {:>8}",
            format!("Warm cache ({count})"),
            count,
            total_pipes,
            wall_warm,
            wall_warm / count as f64,
            0.0,
            count
        );
    }

    // Selective 1-of-10 edit (WPO Master #3) + 0 ms LRU undo!
    let prev_m3 = project.materials["bench_m03"].clone();
    let (_, edited_m3) = make_archetype_master(3, salt + 999);
    project.materials.insert("bench_m03".into(), edited_m3);
    let g_edit = make_game(&project);
    let t_edit = Instant::now();
    let edit_res: Value = serde_json::from_str(
        &renderer.replace_materials_now(&g_edit, &manifest_text, &[]).unwrap(),
    )
    .unwrap();
    let wall_edit = t_edit.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(edit_res["basePipelinesRebuilt"], false);
    assert_eq!(edit_res["customMastersCompiled"], 1);
    assert_eq!(edit_res["customMastersCached"], 9);
    let m3_pipes = edit_res["customMaterials"]["masters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "bench_m03")
        .unwrap()["pipelineCount"]
        .as_u64()
        .unwrap() as usize;
    eprintln!(
        "{:<24} {:>7} {:>9} {:>10.2} {:>10.2} {:>10.2} {:>8}",
        "Hot-reload 1/10 (WPO)",
        1,
        m3_pipes,
        wall_edit,
        wall_edit,
        wall_edit / m3_pipes.max(1) as f64,
        9
    );

    // Undo WPO edit -> 0 ms LRU hit across all 10 Masters.
    project.materials.insert("bench_m03".into(), prev_m3);
    let g_undo = make_game(&project);
    let t_undo = Instant::now();
    let undo_res: Value = serde_json::from_str(
        &renderer.replace_materials_now(&g_undo, &manifest_text, &[]).unwrap(),
    )
    .unwrap();
    let wall_undo = t_undo.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(undo_res["customMastersCompiled"], 0);
    assert_eq!(undo_res["customMastersCached"], 10);
    assert_eq!(undo_res["customCompileMs"].as_f64().unwrap(), 0.0);
    eprintln!(
        "{:<24} {:>7} {:>9} {:>10.2} {:>10.2} {:>10.2} {:>8}",
        "LRU undo 1/10 (0 ms)",
        10,
        undo_res["customMaterials"]["totalPipelines"].as_u64().unwrap(),
        wall_undo,
        0.0,
        0.0,
        10
    );
    // Only Direct3D 12 has one, and only in a program that exports DxcCreateInstance.
    eprintln!("DXIL cache: {}", undo_res["customMaterials"]["dxilCache"]);
    eprintln!("================================================================================\n");
}

/// Phase 3A-1: Live deferred thin G-buffer (`2 × Rgba32Uint` = 32 B/sample) +
/// unified `custom_resolve` rendering across opaque PBR (albedo + bump + coat +
/// sheen + emission), masked cutout, WPO displacement, and true `unlit: true`
/// zero-specular parity (black unlit stays truly dark under bright sun/sky,
/// emissive unlit renders exact unshaded color).
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_phase3_deferred_gbuf_pbr_masked_wpo_and_unlit_zero_specular_parity() {
    let mut mats = BTreeMap::new();
    mats.insert(
        "p3_pbr".into(),
        MaterialAsset {
            surface: Some(
                r#"var o = oe_surface(p);
o.base = vec3f(0.85, 0.22, 0.14);
o.roughness = 0.25;
o.metallic = 0.0;
o.coat_weight = 0.9;
o.coat_roughness = 0.08;
o.sheen_weight = 0.4;
o.sheen_roughness = 0.5;
o.normal_tangent = oe_bump_height(sin(p.uv.x * 12.56637), p.uv, 0.55);
o.emission = vec3f(0.06, 0.01, 0.01);
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );
    mats.insert(
        "p3_masked".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            two_sided: true,
            mask: Some("return select(0.0, 1.0, p.uv.x < 0.5);".into()),
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.12, 0.85, 0.22); o.emission = vec3f(0.12, 0.85, 0.22); return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );
    mats.insert(
        "p3_wpo".into(),
        MaterialAsset {
            max_displacement_m: Some(1.0),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.55, 0.0); return o;".into()),
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.15, 0.35, 0.95); o.emission = vec3f(0.15, 0.35, 0.95); return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );
    mats.insert(
        "p3_unlit_black".into(),
        MaterialAsset {
            unlit: true,
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.0); o.emission = vec3f(0.0); o.roughness = 0.05; return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );
    mats.insert(
        "p3_unlit_emissive".into(),
        MaterialAsset {
            unlit: true,
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.0); o.emission = vec3f(0.92, 0.61, 0.14); return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );

    // Arrange 5 columns across x in [-2.0, 2.0] above the y=0 terrain plane, viewed from z = 4.5.
    let (project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("q_pbr", [-2.0, 0.20, -1.3, 1.20], 0.0, "p3_pbr"),
            ("q_mask", [-1.15, 0.20, -0.45, 1.20], 0.0, "p3_masked"),
            ("q_wpo", [-0.30, 0.15, 0.35, 0.75], 0.0, "p3_wpo"),
            ("q_black", [0.50, 0.20, 1.20, 1.20], 0.0, "p3_unlit_black"),
            ("q_emit", [1.35, 0.20, 2.05, 1.20], 0.0, "p3_unlit_emissive"),
        ],
    );
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let w = 160u32;
    let h = 96u32;
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        w,
        h,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless phase3 deferred");

    // Draw lit frame with bright sun pointing straight at the quads.
    let cam_opts = r#"{"eye":[0,0.70,4.5],"target":[0,0.70,0],"fov":50,"sun":[0.2,0.5,0.85]}"#;
    assert!(renderer.draw(&game, cam_opts).expect("phase3 lit draw"));

    // 1. Verify Phase 3 report()["customMaterials"], frame_graph(), and VRAM accounting.
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    let cm = &rep["customMaterials"];
    assert_eq!(cm["activeMasters"], 5);
    assert_eq!(cm["deferredOpaqueMasters"], 5);
    assert_eq!(cm["deferredResolveReady"], true);
    for m in cm["masters"].as_array().unwrap() {
        assert_eq!(
            m["path"], "deferred",
            "opaque/masked Plain custom master {} must use deferred path: {m}",
            m["id"]
        );
        assert!(m["gbufPipelines"].as_u64().unwrap() >= 1, "expected gbuf pipelines: {m}");
        assert_eq!(
            m["forwardPipelines"], 0,
            "deferred master {} must compile ZERO forward main.wgsl pipelines: {m}",
            m["id"]
        );
        assert_eq!(m["pipelineCount"], m["gbufPipelines"]);
    }
    let fg: Value = serde_json::from_str(&renderer.frame_graph()).unwrap();
    let stages = fg["stages"].as_array().unwrap();
    assert!(
        stages.iter().any(|p| p["name"] == "customGbuf"),
        "frame_graph must record Pass::CustomGbuf: {stages:?}"
    );
    let textures = fg["textures"].as_array().unwrap();
    assert!(
        textures.iter().any(|r| r["id"] == "customGbuf0")
            && textures.iter().any(|r| r["id"] == "customGbuf1"),
        "frame_graph must declare customGbuf0 and customGbuf1 textures: {textures:?}"
    );
    let allocs = rep["allocations"].as_array().unwrap();
    let cg_alloc = allocs
        .iter()
        .find(|a| a["id"] == "customGbuf")
        .expect("allocations must report customGbuf");
    assert_eq!(
        cg_alloc["bytes"].as_u64().unwrap(),
        u64::from(w) * u64::from(h) * (32 + 21),
        "customGbuf must account for 32 B of surface and 21 B of light per pixel"
    );

    // 2. Read back linear HDR pixels and project world points to pixel coords.
    let px = crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(0, 0, w, h)).unwrap();
    let mat = renderer.matrix();
    let clip = Mat4::from_cols_slice(&mat);
    let project_px = |wx: f32, wy: f32| -> (usize, usize) {
        let p = clip * vec4(wx, wy, 0.0, 1.0);
        let ndc = p.truncate() / p.w;
        let u = (ndc.x * 0.5 + 0.5).clamp(0.0, 0.9999);
        let v = (0.5 - ndc.y * 0.5).clamp(0.0, 0.9999);
        ((u * w as f32) as usize, (v * h as f32) as usize)
    };
    let sample_world = |wx: f32, wy: f32| -> [f32; 3] {
        let (ix, iy) = project_px(wx, wy);
        let base = (iy * w as usize + ix) * 3;
        [px[base], px[base + 1], px[base + 2]]
    };

    // 2a. Verify exact 256-bit thin G-buffer payload (normal, base/AO, ORM, coat+sheen, flags)
    // directly from the GPU Rgba32Uint targets on both PBR and unlit quads.
    let (pbr_x, pbr_y) = project_px(-1.65, 0.70);
    let (pbr_g0, pbr_g1) = renderer.test_read_custom_gbuf_pixel(pbr_x as u32, pbr_y as u32);
    assert_ne!(pbr_g0[0], 0, "PBR custom_gbuf0.x (z_bits) must be non-zero");
    assert_ne!(pbr_g0[2], 0, "PBR custom_gbuf0.z (base+ao) must be non-zero");
    assert_eq!(pbr_g0[3] & 0xff, 64, "PBR custom_gbuf0.w rough=0.25 must pack to 64");
    assert_eq!(
        pbr_g1[2], 0x8066_14e6,
        "PBR custom_gbuf1.z must pack coat(0.9,0.08)+sheen(0.4,0.5) as 0x806614e6, got {:#010x}",
        pbr_g1[2]
    );
    assert_eq!(
        pbr_g1[3] >> 24,
        8 | 16 | 32,
        "PBR custom_gbuf1.w flags must be CGBUF_ALLOW_LIGHT|CGBUF_HAS_COAT|CGBUF_HAS_SHEEN (0x38), got {:#04x}",
        pbr_g1[3] >> 24
    );
    let (blk_x, blk_y) = project_px(0.85, 0.70);
    let (blk_g0, blk_g1) = renderer.test_read_custom_gbuf_pixel(blk_x as u32, blk_y as u32);
    assert_ne!(blk_g0[0], 0, "unlit black custom_gbuf0.x (z_bits) must be non-zero");
    assert_ne!(
        (blk_g1[3] >> 24) & 1,
        0,
        "unlit black custom_gbuf1.w must set CGBUF_UNLIT bit, got flags={:#04x}",
        blk_g1[3] >> 24
    );

    // PBR quad: bright reddish diffuse + white clearcoat (0.9) + white sheen (0.4) + emission.
    let pbr = sample_world(-1.65, 0.70);
    assert!(
        pbr[0] > 0.35 && pbr[0] > pbr[1] * 1.1 && pbr[0] > pbr[2] * 1.3,
        "deferred PBR quad must render lit reddish clearcoat/sheen surface: {pbr:?}"
    );

    // Masked quad: left half (uv.x < 0.5) green, right half discarded to sky!
    let mask_left = sample_world(-0.98, 0.70);
    let mask_right = sample_world(-0.62, 0.70);
    assert!(
        mask_left[1] > 0.20 && mask_left[1] > mask_left[0] * 1.4,
        "deferred masked quad left half must render green: {mask_left:?}"
    );
    assert!(
        (mask_right[1] - mask_left[1]).abs() > 0.12 || mask_right[2] > mask_right[1] * 0.9,
        "deferred masked quad right half must discard to sky: left={mask_left:?} right={mask_right:?}"
    );

    // WPO quad: rest y in [0.15, 0.75] shifted +0.55 -> [0.70, 1.30].
    let wpo_shifted = sample_world(0.02, 1.05);
    let wpo_vacated = sample_world(0.02, 0.35);
    assert!(
        wpo_shifted[2] > 0.45 && wpo_shifted[2] > wpo_shifted[0] * 1.5,
        "deferred WPO quad must render blue at shifted y=1.05: {wpo_shifted:?}"
    );
    assert!(
        (wpo_vacated[2] - wpo_shifted[2]).abs() > 0.25 || wpo_vacated[0] > wpo_shifted[0],
        "deferred WPO quad must vacate rest y=0.35: shifted={wpo_shifted:?} vacated={wpo_vacated:?}"
    );

    // Unlit black under bright sun/sky: ZERO dielectric Fresnel specular leak!
    let unlit_black = sample_world(0.85, 0.70);
    assert!(
        unlit_black[0] < 0.04 && unlit_black[1] < 0.04 && unlit_black[2] < 0.04,
        "deferred unlit black surface must have ZERO Fresnel specular leak under bright sun/sky: {unlit_black:?}"
    );

    // Unlit emissive: exact unshaded RGB (0.92, 0.61, 0.14)!
    let unlit_emit = sample_world(1.70, 0.70);
    assert!(
        (unlit_emit[0] - 0.92).abs() < 0.06
            && (unlit_emit[1] - 0.61).abs() < 0.06
            && (unlit_emit[2] - 0.14).abs() < 0.06,
        "deferred unlit emissive must render exact unshaded RGB ~(0.92, 0.61, 0.14), got {unlit_emit:?}"
    );

    // 3. Verify debug=5 (world normal view: 0.5 + 0.5 * n) shows bump normal variation across PBR quad.
    let norm_opts = r#"{"eye":[0,0.70,4.5],"target":[0,0.70,0],"fov":50,"debug":5}"#;
    assert!(renderer.draw(&game, norm_opts).expect("phase3 debug=5 normals draw"));
    let n_px = crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(0, 0, w, h)).unwrap();
    let n_samples: Vec<[f32; 3]> = (-19..=-14)
        .map(|k| {
            let (ix, iy) = project_px(k as f32 * 0.1, 0.70);
            let b = (iy * w as usize + ix) * 3;
            [n_px[b], n_px[b + 1], n_px[b + 2]]
        })
        .collect();
    let n_x_min = n_samples.iter().map(|s| s[0]).fold(f32::INFINITY, f32::min);
    let n_x_max = n_samples.iter().map(|s| s[0]).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        n_x_max - n_x_min > 0.08,
        "deferred custom_gbuf bump normal must vary across PBR quad in debug=5: {n_samples:?}"
    );

    // 4. Verify debug=4 (object IDs) runs cleanly without validation errors.
    let id_opts = r#"{"eye":[0,0.70,4.5],"target":[0,0.70,0],"fov":50,"debug":4}"#;
    assert!(renderer.draw(&game, id_opts).expect("phase3 debug=4 id draw"));
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
}

/// Phase 3A-2: Environment-invariance test proving cached deferred custom
/// Masters do NOT recompile (`compiled == 0`) when `ForwardFeatures`,
/// `ray_queries`, `rtt`, or `signals.{normals, scatter, indirect}` change.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_phase3_deferred_masters_invariant_to_lighting_env_changes() {
    let mut mats = BTreeMap::new();
    for (id, rgb) in [
        ("inv_pbr_a", "vec3f(0.8, 0.2, 0.2)"),
        ("inv_pbr_b", "vec3f(0.2, 0.8, 0.2)"),
        ("inv_unlit_c", "vec3f(0.2, 0.3, 0.9)"),
    ] {
        mats.insert(
            id.into(),
            MaterialAsset {
                unlit: id == "inv_unlit_c",
                surface: Some(format!("var o = oe_surface(p); o.base = {rgb}; return o;")),
                ..Default::default()
            },
        );
    }
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("a", [-1.2, -0.5, -0.5, 0.5], 0.0, "inv_pbr_a"),
            ("b", [-0.35, -0.5, 0.35, 0.5], 0.0, "inv_pbr_b"),
            ("c", [0.5, -0.5, 1.2, 0.5], 0.0, "inv_unlit_c"),
        ],
    );
    let make_game = |p: &Project| crate::Game::new(&serde_json::to_string(p).unwrap(), &code).unwrap();
    let game = make_game(&project);
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        64,
        48,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless env invariance");
    assert!(renderer.draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50}"#).unwrap());

    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    assert_eq!(rep["customMaterials"]["deferredOpaqueMasters"], 3);
    assert_eq!(rep["customMaterials"]["deferredResolveReady"], true);

    // Flip ForwardFeatures, ray_queries, rtt, and signals.{normals, scatter, indirect}:
    // EVERY transition must be a 0-compile, 0.0 ms cache hit across all 3 deferred Masters!
    for (label, f_fwd, f_rq, f_rtt, f_sig) in [
        ("ForwardFeatures", true, false, false, false),
        ("ray_queries", false, true, false, false),
        ("rtt", false, false, true, false),
        ("signals.{normals,scatter,indirect}", false, false, false, true),
        ("all lighting/env flags combined", true, true, true, true),
    ] {
        let (compiled, cached, compile_ms) = renderer.test_reconcile_custom_env(f_fwd, f_rq, f_rtt, f_sig);
        assert_eq!(
            compiled, 0,
            "deferred opaque Masters must NOT recompile when {label} changes (compiled={compiled})"
        );
        assert_eq!(cached, 3, "all 3 deferred Masters must hit cache on {label}");
        assert_eq!(compile_ms, 0.0, "0.0 ms compile expected on {label}");
    }

    // Also add masked + WPO deferred Masters and prove ForwardFeatures + ray_queries + rtt
    // changes still compile 0 Masters!
    project.materials.insert(
        "inv_masked".into(),
        MaterialAsset {
            blend: BlendMode::Masked,
            cutoff: Some(0.5),
            mask: Some("return select(0.0, 1.0, p.uv.x < 0.5);".into()),
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.4, 0.9, 0.4); return o;".into()),
            ..Default::default()
        },
    );
    project.materials.insert(
        "inv_wpo".into(),
        MaterialAsset {
            max_displacement_m: Some(0.5),
            vertex: Some("var o = oe_vertex(v); o.offset = vec3f(0.0, 0.1 * sin(v.seconds), 0.0); return o;".into()),
            surface: Some("var o = oe_surface(p); o.base = vec3f(0.9, 0.6, 0.2); return o;".into()),
            ..Default::default()
        },
    );
    let g2 = make_game(&project);
    let r2: Value = serde_json::from_str(&renderer.replace_materials_now(&g2, &manifest_text, &[]).unwrap()).unwrap();
    assert_eq!(r2["customMastersCompiled"], 2);
    assert_eq!(r2["customMastersCached"], 3);

    let (compiled, cached, compile_ms) = renderer.test_reconcile_custom_env(true, true, true, false);
    assert_eq!(compiled, 0, "masked + WPO deferred Masters must NOT recompile on ForwardFeatures/ray_queries/rtt changes");
    assert_eq!(cached, 5);
    assert_eq!(compile_ms, 0.0);
}

/// A model with a cluster hierarchy whose material is a program. Its cut is
/// drawn by the pipelines of the program, both from the thin G-buffer and
/// forward, instead of falling back to the coarse foundation.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_material_programs_shade_clustered_models() {
    let glow = |rgb: &str, mask: Option<&str>| MaterialAsset {
        unlit: true,
        blend: if mask.is_some() { BlendMode::Masked } else { BlendMode::Opaque },
        surface: Some(format!("var o = oe_surface(p); o.base = vec3f(0.0); o.emission = vec3f({rgb}); return o;")),
        mask: mask.map(Into::into),
        ..Default::default()
    };
    let mats = BTreeMap::from([
        ("red".to_string(), glow("0.95, 0.10, 0.12", None)),
        // Opens the right half of its quad.
        ("green".to_string(), glow("0.10, 0.95, 0.12", Some("return select(0.0, 1.0, p.uv.x < 0.5);"))),
    ]);
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("right", [-19.8, -0.4, -18.4, 1.2], 0.0, "green"),
            ("left", [8.4, -0.4, 9.8, 1.2], 0.0, "red"),
            // Whole pieces of the same looks.
            ("left_whole", [-1.6, -1.6, -0.2, -0.5], 0.0, "red"),
            ("right_whole", [0.2, -1.6, 1.6, -0.5], 0.0, "green"),
        ],
    );
    // Each stands elsewhere than its model does, so a pass that reads the
    // placement of another draw misses the picture.
    for (id, x) in [("left", -10.), ("right", 20.)] {
        let entity = project.scene.entities.iter_mut().find(|e| e.id == id).unwrap();
        entity.components.transform = serde_json::from_value(json!({"translation": [x, 0, 0]})).unwrap();
    }
    let mut manifest: Manifest = serde_json::from_str(&manifest_text).unwrap();
    // The detail pages never arrive, so each cut is its resident root.
    for slot in 0..2 {
        let page = 32 + slot;
        manifest.pages.push(art::scene::Page { id: page, visual_vertices: 6, visual_indices: 6, ..Default::default() });
        let piece = &manifest.visuals.models[slot as usize].pieces[0];
        let node = |error, geometry, children| art::refinement::Node { min: piece.min, max: piece.max, error, geometry, children };
        manifest.visuals.hierarchy.push(art::refinement::Group {
            slot,
            piece: 0,
            materials: vec![],
            roots: 1,
            pixels: 1.25,
            nodes: vec![
                node(0.5, [0, piece.first, piece.count], [1, 2]),
                node(0., [page, 0, 3], [0, 0]),
                node(0., [page, 3, 3], [0, 0]),
            ],
            ..Default::default()
        });
    }
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &serde_json::to_string(&manifest).unwrap(),
        false,
        64,
        64,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless clustered programs");
    for _ in 0..3 {
        assert!(renderer.draw(&game, r#"{"eye":[0,0,4.0],"target":[0,0,0],"fov":50}"#).expect("clustered draw"));
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    }
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    let visuals = &rep["geometry"]["visuals"];
    assert_eq!(visuals["refinement"]["commands"], 2, "{visuals}");
    assert_eq!(visuals["refinement"]["latest"]["indices"], 12, "both cuts are drawn: {}", visuals["refinement"]);
    let at = |x, y| crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(x, y, 1, 1)).unwrap();
    for y in [26, 50] {
    let (red, green, open) = (at(17, y), at(40, y), at(54, y));
    assert!(red[0] > 0.5 && red[0] > red[1] * 3., "the G-buffer program shades its cut, got {red:?}");
    assert!(green[1] > 0.5 && green[1] > green[0] * 3., "the masked program shades its cut, got {green:?}");
    assert!(open[1] < 0.4, "the mask opens its cut, got {open:?}");
    }
}

/// Geometry that draws once, with a note per pixel, gives the picture that drawing it twice gives:
/// at an angle, with slopes of all that a material may take slopes of, for whole pieces, for
/// triangles smaller than a pixel, for a cut, for parts that each follow one joint, and beside
/// pieces with holes, which draw twice.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_geometry_that_draws_once_looks_the_same() {
    let lit = |body: &str| MaterialAsset { two_sided: true, surface: Some(format!("var o = oe_surface(p); {body} return o;")), ..Default::default() };
    let mats = BTreeMap::from([
        ("plain".to_string(), lit("o.base = vec3f(0.6, 0.2, 0.1);")),
        // Stripes that fade by their width on the screen, and a normal from slopes of a height.
        // Direct3D gives two of four pixels the slope of a neighbour unless a material asks for the
        // fine kind. Drawing once always has the exact one.
        ("lines".to_string(), lit("let q = p.uv * 40.0; let w = fwidthFine(q); let e = smoothstep(vec2f(0.0), w * 1.5, abs(fract(q) - 0.5)); o.base = vec3f(e, 0.3) * 0.8;")),
        ("bumps".to_string(), lit("let h = sin(p.position.x * 9.0) * cos(p.position.y * 7.0) * 0.05; let a = dpdxFine(p.position); let b = dpdyFine(p.position); let g = cross(b, p.normal) * dpdxFine(h) + cross(p.normal, a) * dpdyFine(h); let d = dot(a, cross(b, p.normal)); o.normal_world = normalize(abs(d) * p.normal - sign(d) * g); o.base = vec3f(0.5); o.roughness = 0.3;")),
        ("holes".to_string(), MaterialAsset { blend: BlendMode::Masked, two_sided: true, mask: Some("return select(0.0, 1.0, fract(p.uv.x * 4.0) < 0.5);".into()), ..lit("o.base = vec3f(0.1, 0.5, 0.2);") }),
    ]);
    let mut stream = Stream::default();
    let mut wave = |x0: f32, y0: f32, size: f32, n: u32, z: f32| {
        let (v0, first) = (stream.vertices.len() as u32, stream.indices.len());
        let (row, step) = (n + 1, size / n as f32);
        for j in 0..row {
            for i in 0..row {
                let (x, y) = (x0 + i as f32 * step, y0 + j as f32 * step);
                let (h, slope) = ((x * 5.).sin() * 0.08, (x * 5.).cos() * 0.4);
                stream.vertices.push(ModelVertex::new(vec3(x, y, z + h), vec3(-slope, 0., 1.).normalize(), vec2(i as f32, (n - j) as f32) / n as f32));
            }
        }
        for j in 0..n {
            for i in 0..n {
                let a = v0 + j * row + i;
                stream.indices.extend([a, a + 1, a + row + 1, a, a + row + 1, a + row]);
            }
        }
        let mut piece = Piece::measure(&stream, first).unwrap();
        piece.material = Finish { color: [1.; 4], roughness: 0.7, metallic: 0., ..Default::default() };
        piece
    };
    let mut pieces = vec![
        ("cut", wave(-0.4, 0.3, 1.2, 8, 0.5), "bumps"),
        ("floor", wave(-3., -3., 6., 6, 0.), "lines"),
        ("fine", wave(-1.7, -0.9, 1.2, 90, 0.4), "bumps"),
        ("coarse", wave(0.3, -1.2, 1.3, 1, 0.7), "plain"),
        ("open", wave(-1.5, 0.4, 0.9, 1, 0.6), "holes"),
    ];
    // Two halves, a joint each.
    let mut hinge = wave(0.9, 0.7, 0.5, 5, 0.);
    let half = wave(0.9, 0.2, 0.5, 5, 0.);
    hinge.count += half.count;
    hinge.min = Vec3::from(hinge.min).min(half.min.into()).to_array();
    hinge.max = Vec3::from(hinge.max).max(half.max.into()).to_array();
    (hinge.skin, hinge.one_joint) = (Some(0), true);
    let second = half.first;
    pieces.push(("hinge", hinge, "bumps"));
    for &i in &stream.indices[second as usize..] {
        stream.vertices[i as usize].joints[0] = 1;
    }
    let (mut project, manifest_text, base, code) = headless_piece_fixture(mats, BTreeMap::new(), stream, pieces);
    project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
    let mut manifest: Manifest = serde_json::from_str(&manifest_text).unwrap();
    let turned = |x: f32, z: f32| art::visual::Node {
        matrix: Some(Mat4::from_rotation_translation(Quat::from_rotation_x(x), vec3(0.1, 0., z)).to_cols_array()),
        ..Default::default()
    };
    let rig = &mut manifest.visuals.models[5].rig;
    rig.nodes = vec![turned(0.3, 0.6), turned(-0.2, 0.9)];
    rig.skins.push(art::visual::Skin { joints: vec![0, 1], inverse: vec![Mat4::IDENTITY.to_cols_array(); 2] });
    let piece = &manifest.visuals.models[0].pieces[0];
    manifest.pages.push(art::scene::Page { id: 32, visual_vertices: 81, visual_indices: piece.count, ..Default::default() });
    let node = |error, geometry, children| art::refinement::Node { min: piece.min, max: piece.max, error, geometry, children };
    let half = piece.count / 2;
    let nodes = vec![node(0.5, [0, piece.first, piece.count], [1, 2]), node(0., [32, 0, half], [0, 0]), node(0., [32, half, half], [0, 0])];
    manifest.visuals.hierarchy.push(art::refinement::Group { slot: 0, piece: 0, materials: vec![], roots: 1, pixels: 1.25, nodes, ..Default::default() });
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let manifest = serde_json::to_string(&manifest).unwrap();
    const SIZE: u32 = 192;
    let draw = |once: bool, gi: u32| {
        // A mirrored ray meets the next bump or misses it, and the least change of a slope decides.
        let view = format!(r#"{{"eye":[2.2,1.4,3.0],"target":[-0.1,-0.1,0.3],"fov":46,"gi":{gi},"jitter":false,"shading":{{"meshTracing":false}}}}"#);
        crate::notes::OFF.set(!once);
        let level = crate::Level { base: base.clone(), coarse: None };
        let mut r = crate::Renderer::open_headless(&game, &manifest, false, SIZE, SIZE, 1.0, false, None, None, None, level).unwrap();
        for _ in 0..4 {
            assert!(r.draw(&game, &view).unwrap());
            let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
        }
        assert_eq!(r.test_noting(), once && crate::notes::served(&r.device));
        let gbuf: Vec<_> = (0..SIZE).step_by(24).flat_map(|y| (0..SIZE).step_by(24).map(move |x| (x, y))).map(|(x, y)| r.test_read_custom_gbuf_pixel(x, y)).collect();
        let color = crate::render::native::wait(Some(&r.device), r.linear_pixels(0, 0, SIZE, SIZE)).unwrap();
        crate::notes::OFF.set(false);
        (gbuf, color)
    };
    // Without bounced light the picture shows the materials themselves, which have to agree. With it
    // come reflections and occlusion that the screen's own depth and normals make. There, how rough
    // the normals make a pixel comes from the pixels beside it, and where triangles are smaller than
    // those, each way guesses that differently. Neither is nearer to a finer picture. A few pixels at
    // the edge of a reflection can then lie on its other side.
    for (gi, slightly, none_beyond, most_beyond) in [(3, 0.002, 0.05, 0), (0, 0.03, 0.2, 20)] {
        let [(gbuf, once), (gbuf_twice, twice)] = [true, false].map(|once| draw(once, gi));
        let covered = |g: &[([u32; 4], [u32; 4])]| g.iter().map(|g| g.0 != [0; 4]).collect::<Vec<_>>();
        assert_eq!(covered(&gbuf), covered(&gbuf_twice));
        assert!(covered(&gbuf).iter().filter(|c| **c).count() > 40, "the materials cover the picture");
        let mut off: Vec<(f32, usize)> =
            once.chunks(3).zip(twice.chunks(3)).enumerate().map(|(i, (a, b))| (a.iter().zip(b).map(|(x, y)| (x - y).abs() / (0.05 + y.abs())).fold(0., f32::max), i)).collect();
        off.sort_by(|a, b| b.0.total_cmp(&a.0));
        let beyond = |by: f32| off.iter().filter(|o| o.0 > by).count();
        println!("gi {gi}, beyond 1 %: {}, 5 %: {}, 20 %: {} of {}", beyond(0.01), beyond(0.05), beyond(0.2), off.len());
        for &(by, i) in &off[..6] {
            let (x, y) = (i as u32 % SIZE, i as u32 / SIZE);
            println!("{x},{y}: {by:.3} {:?} {:?}", &once[i * 3..i * 3 + 3], &twice[i * 3..i * 3 + 3]);
        }
        assert!(beyond(0.01) as f32 <= off.len() as f32 * slightly, "{} of {} pixels differ with gi {gi}", beyond(0.01), off.len());
        assert!(beyond(none_beyond) <= most_beyond, "{} pixels are far off with gi {gi}", beyond(none_beyond));
    }
}

/// The pieces of models that stand behind others are left out of a frame, and
/// no frame may show it: at rest, after a cut, in a fast turn, and with a new
/// size of the window.
#[test]
fn gpu_leaving_out_hidden_pieces_changes_no_pixel() {
    let plain = MaterialAsset { shading: Some(serde_json::from_value(json!({"family": "standard", "weight": 0., "roughness": 0.5})).unwrap()), ..Default::default() };
    // One ball of 28,800 triangles stands behind the wall 48 times, and beside it six times.
    let mut stream = Stream::default();
    let wall = push_quad(&mut stream, -3., -3., 3., 3., 0.);
    let (v0, first) = (stream.vertices.len() as u32, stream.indices.len());
    const N: u32 = 120;
    for a in 0..=N {
        for b in 0..=N {
            let (up, round) = (a as f32 / N as f32 * PI, b as f32 / N as f32 * TAU);
            let n = vec3(up.sin() * round.cos(), up.cos(), -up.sin() * round.sin());
            stream.vertices.push(ModelVertex::new(n * 0.4, n, vec2(b as f32, a as f32) / N as f32));
            if a < N && b < N {
                let at = v0 + a * (N + 1) + b;
                stream.indices.extend([at, at + N + 1, at + 1, at + 1, at + N + 1, at + N + 2]);
            }
        }
    }
    let mut ball = Piece::measure(&stream, first).unwrap();
    ball.material = Finish { color: [0.8, 0.5, 0.3, 1.0], roughness: 0.5, ..Default::default() };
    let (mut project, manifest_text, base, code) =
        headless_piece_fixture(BTreeMap::from([("plain".to_string(), plain)]), BTreeMap::new(), stream, vec![("wall", wall, "plain"), ("ball", ball, "plain")]);
    project.game.terrain = serde_json::from_value(json!({"form": "void"})).unwrap();
    let mut manifest: Manifest = serde_json::from_str(&manifest_text).unwrap();
    let places = (0..47).map(|i| [(i % 4) as f32 - 1.5, (i / 4 % 4) as f32 - 1.5, -1. - (i / 16) as f32]).chain((0..6).map(|i| [if i < 3 { -4. } else { 4. }, (i % 3) as f32 - 1., -1.]));
    for (i, at) in places.enumerate() {
        manifest.visuals.slots.push(1);
        manifest.labels.insert(3000 + i as u32, format!("ball{i}"));
        let mut entity = serde_json::to_value(project.scene.entities.iter().find(|e| e.id == "ball").unwrap()).unwrap();
        (entity["id"], entity["name"], entity["components"]["Transform"]) = (json!(format!("ball{i}")), json!(format!("ball{i}")), json!({"translation": at}));
        project.scene.entities.push(serde_json::from_value(entity).unwrap());
    }
    let manifest_text = serde_json::to_string(&manifest).unwrap();
    // Air behind the wall is left out too and starts anew where it comes into sight.
    for fog in [0., 0.6] {
        project.game.environment.fog = fog;
        let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let mut shots = vec![];
        for hide in [false, true] {
            let level = crate::Level { base: base.clone(), coarse: None };
            let mut r = crate::Renderer::open_headless(&game, &manifest_text, false, 96, 96, 1.0, false, None, None, None, level).expect("open_headless");
            let (mut frames, mut least, mut late) = (vec![], u64::MAX, 0);
            for n in 0..120 {
                let (eye, target) = match n {
                    // Around the side, where the wall hides nothing, and back again.
                    60..70 => ([9., 1., 2.], [0., 0., -2.]),
                    // Once around in 14 frames.
                    80..94 => {
                        let turn = (n - 80) as f32 / 14. * TAU;
                        ([0., 0.5, 5.], [5. * turn.sin(), 0.5, 5. - 5. * turn.cos()])
                    }
                    // Close past the wall in long steps, so that whole balls come into sight at once.
                    100..120 => {
                        let x = (n - 110) as f32 * 1.1;
                        ([x, 0., 2.], [x, 0., -20.])
                    }
                    _ => ([0., 0.5, 5.], [0., 0., 0.]),
                };
                if n == 96 {
                    r.resize(144, 80, 1., None, None);
                }
                let view = json!({"eye": eye, "target": target, "fov": 70, "sun": [0.3, 0.5, 0.8], "strength": 3, "jitter": false, "clusterDepth": hide});
                assert!(r.draw(&game, &view.to_string()).expect("draw"));
                let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
                let report: Value = serde_json::from_str(&r.report()).unwrap();
                let behind = report.pointer("/geometry/visuals/behind").unwrap_or_else(|| panic!("no report of hidden pieces: {:?}", report.as_object().unwrap().keys())).clone();
                assert!(hide || behind["active"] == false, "{behind}");
                if n > 100 {
                    late += behind["late"].as_u64().unwrap();
                }
                if (40..60).contains(&n) {
                    least = least.min(behind["triangles"].as_u64().unwrap());
                }
                let [width, height] = if n < 96 { [96, 96] } else { [144, 80] };
                frames.push(crate::render::native::wait(Some(&r.device), r.resolved_pixels(0, 0, width, height)).unwrap());
            }
            if hide {
                assert!(least > 1_000_000, "{least} triangles were left out at rest");
                assert!(late > 0, "nothing came into sight");
            }
            shots.push(frames);
        }
        let [all, some] = &shots[..] else { unreachable!() };
        for (n, (a, b)) in all.iter().zip(some).enumerate() {
            let most = a.iter().zip(b).map(|(a, b)| (a - b).abs() / (a + 0.01)).fold(0., f32::max);
            let wrong = a.chunks(3).zip(b.chunks(3)).filter(|(a, b)| a != b).count();
            assert!(if fog == 0. { wrong == 0 } else { most < 0.02 }, "{wrong} pixels differ in frame {n} by up to {most} with {fog} of fog");
            assert!(a.iter().any(|v| *v > 0.01), "frame {n} is black");
        }
    }
}

/// Skin and hair ask for the sun in a program of their own. What stands in the
/// sun must darken them as it darkens a plain wall, on every backend.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_the_sun_casts_shadows_on_skin_and_hair() {
    for family in ["standard", "skin", "hair"] {
        let asset = |family: &str| MaterialAsset {
            shading: Some(serde_json::from_value(json!({"family": family, "weight": 0.8, "roughness": 0.5})).unwrap()),
            ..Default::default()
        };
        let (mut project, manifest_text, base, code) = headless_quad_fixture(
            BTreeMap::from([("wall".to_string(), asset(family)), ("plain".to_string(), asset("standard"))]),
            BTreeMap::new(),
            &[("blocker", [-0.4, -0.4, 0.4, 0.4], 1.0, "plain"), ("wall", [-3., -3., 3., 3.], 0.0, "wall")],
        );
        project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
        let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let mut renderer =
            crate::Renderer::open_headless(&game, &manifest_text, false, 64, 64, 1.0, false, None, None, None, crate::Level { base, coarse: None })
                .expect("open_headless skin and hair");
        for _ in 0..12 {
            let view = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"sun":[0,0.6,0.8],"strength":3,"jitter":false});
            assert!(renderer.draw(&game, &view.to_string()).expect("draw"));
            let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        }
        // Beside the shadow of the blocker, then in its middle.
        let [open, shaded] = [(12, 45), (32, 45)]
            .map(|(x, y)| crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(x, y, 1, 1)).unwrap()[1]);
        println!("{family}: {open} in the sun, {shaded} in the shadow");
        assert!(open > 2. * shaded, "{family}: {open} in the sun, {shaded} in the shadow");
    }
}

/// Two layers of smoke that only cast shadows hang between a wall and the sun. Each takes half of
/// the light, evenly and without grain, and none from a plate that hangs between the smoke and
/// the sun. No other shadow map holds them.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_smoke_that_only_casts_a_shadow_takes_its_share_of_the_sun() {
    let smoke = MaterialAsset {
        blend: BlendMode::Translucent,
        unlit: true,
        two_sided: true,
        surface: Some("var o = oe_surface(p); o.opacity = 0.5 * oe_depth_fade(0.5); return o;".into()),
        ..Default::default()
    };
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        BTreeMap::from([("smoke".to_string(), smoke), ("plain".to_string(), MaterialAsset::default())]),
        BTreeMap::new(),
        &[
            ("near", [-0.4, -0.4, 0.4, 0.4], 1.0, "smoke"),
            ("far", [-0.4, -0.4, 0.4, 0.4], 1.1, "smoke"),
            ("plate", [-0.15, 0.9, 0.15, 1.2], 2.4, "plain"),
            ("wall", [-3., -3., 3., 3.], 0.0, "plain"),
        ],
    );
    project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
    for e in &mut project.scene.entities {
        let Some(v) = &mut e.components.visual else { continue };
        v.shadow_only = matches!(e.id.as_str(), "near" | "far");
        v.casts_shadow = e.id != "plate";
    }
    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let mut renderer = crate::Renderer::open_headless(&game, &manifest_text, false, 64, 64, 1.0, false, None, None, None, crate::Level { base, coarse: None })
        .expect("open_headless smoke");
    for _ in 0..4 {
        let view = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"sun":[0,0.6,0.8],"strength":3,"jitter":false});
        assert!(renderer.draw(&game, &view.to_string()).expect("draw"));
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
    }
    let shown = renderer.diagnostic_frame_now(&game, r#"{"passes":["shadow","airVisibility"]}"#).unwrap();
    // Half floats, of which none is negative.
    let light = |pass: &str, x: usize, y: usize, channel: usize| {
        let p = &shown.buffers[pass][(y * 64 + x) * 8 + channel * 2..];
        let h = u16::from_le_bytes([p[0], p[1]]);
        if h == 0 { 0. } else { (1. + f32::from(h & 1023) / 1024.) * 2f32.powi(i32::from(h >> 10 & 31) - 15) }
    };
    let taken = (28..36).map(|x| light("airVisibility", x, 45, 1)).collect::<Vec<_>>();
    let [open, plate] = [(8, 45), (32, 10)].map(|(x, y)| light("airVisibility", x, y, 1));
    let map = light("shadow", 32, 45, 0);
    let [lit, shaded, high] = [(8, 45), (32, 45), (32, 10)]
        .map(|(x, y)| crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(x, y, 1, 1)).unwrap()[1]);
    println!("in the picture {lit} in the sun, {shaded} behind the smoke, {high} above it");
    println!("behind the smoke {taken:?}, beside it {open}, above it {plate}; the maps of solid things say {map}");
    assert!(taken.iter().all(|t| (t - 0.25).abs() < 0.02), "two halves leave a quarter: {taken:?}");
    assert!(open > 0.99 && plate > 0.97, "beside the smoke {open}, above it {plate}");
    assert!(map > 0.99, "the smoke is in no other map: {map}");
    assert!(shaded < 0.6 * lit && high > 0.9 * lit, "{lit} in the sun, {shaded} behind the smoke, {high} above it");
}

/// The relief of a normal map bends the light on hair, but not the disk whose samples
/// ask how much hair the sun has to pass. It once took a sixth of the light from hair
/// that nothing shades.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_the_relief_on_hair_takes_no_sun_from_it() {
    let [flat, rough] = [0f32, 1.].map(|relief| {
        let bend = format!("normalize(vec3f({relief:?} * sin(p.uv.x * 300.0), {relief:?} * sin(p.uv.y * 260.0), 1.0))");
        let hair = MaterialAsset {
            shading: Some(serde_json::from_value(json!({"family": "hair", "weight": 0.8, "roughness": 0.5})).unwrap()),
            surface: Some(format!("var o = oe_surface(p); o.base = vec3f(0.05); o.normal_tangent = {bend}; return o;")),
            ..Default::default()
        };
        // The blocker hangs over the picture and its shadow reaches into it.
        let (mut project, manifest_text, base, code) = headless_quad_fixture(
            BTreeMap::from([("wall".to_string(), hair), ("plain".to_string(), MaterialAsset::default())]),
            BTreeMap::new(),
            &[("blocker", [-0.5, 0.5, 0.5, 0.9], 0.1, "plain"), ("wall", [-1., -1., 1., 1.], 0.0, "wall")],
        );
        project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
        let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let mut renderer =
            crate::Renderer::open_headless(&game, &manifest_text, false, 128, 128, 1.0, false, None, None, None, crate::Level { base, coarse: None })
                .expect("open_headless hair");
        for _ in 0..12 {
            let view = json!({"eye":[0,0,1],"target":[0,0.4,0],"fov":30,"sun":[0,0.6,0.8],"strength":3,"jitter":false});
            assert!(renderer.draw(&game, &view.to_string()).expect("draw"));
            let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let shown = renderer.diagnostic_frame_now(&game, r#"{"passes":["shadow"]}"#).unwrap();
        // Half floats. None of them is negative or too small to matter.
        let light = |p: &[u8]| {
            let h = u16::from_le_bytes([p[0], p[1]]);
            (1. + f32::from(h & 1023) / 1024.) * 2f32.powi(i32::from(h >> 10 & 31) - 15)
        };
        shown.buffers["shadow"].chunks_exact(8).map(light).collect::<Vec<_>>()
    });
    let lit = flat.iter().zip(&rough).filter(|(a, _)| **a > 0.999).map(|(_, b)| *b).collect::<Vec<_>>();
    let least = lit.iter().copied().fold(1f32, f32::min);
    let mean = lit.iter().sum::<f32>() / lit.len() as f32;
    let shaded = flat.iter().filter(|v| **v < 0.5).count();
    let off = (flat.iter().zip(&rough).map(|(a, b)| (a - b).powi(2)).sum::<f32>() / flat.len() as f32).sqrt();
    println!("{} pixels in the sun hold {mean} of the light, the darkest {least}; {shaded} lie in the shadow; all are off by {off}", lit.len());
    assert!(lit.len() > 4000 && shaded > 1000, "{} pixels in the sun, {shaded} in the shadow", lit.len());
    assert!(mean > 0.99, "relief takes sunlight from hair: {mean} is left");
}

/// A clustered model whose coarse root is a closed square and whose detail is
/// two bars with a gap between them. Once the detail is on the card, light
/// falls through the gap that the camera sees, also with the camera and the
/// scene at rest, when the shadow maps keep their depth.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_shadows_follow_the_detail_that_the_camera_draws() {
    // The sun, or a lamp in its place.
    for (custom, lamp) in [(false, false), (true, false), (false, true), (true, true)] {
        let mats = BTreeMap::from([(
            "white".to_string(),
            MaterialAsset { surface: Some("var o = oe_surface(p); o.base = vec3f(0.8); return o;".into()), ..Default::default() },
        )]);
        let (mut project, manifest_text, base, code) = headless_quad_fixture(
            mats,
            BTreeMap::new(),
            &[("blocker", [9.0, -1.2, 11.0, 1.2], 1.0, "white"), ("wall", [-3., -3., 3., 3.], 0.0, "white")],
        );
        project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
        for e in &mut project.scene.entities {
            if e.id == "blocker" {
                // Away from the origin, so another object's placement shows.
                e.components.transform = serde_json::from_value(json!({"translation": [-10, 0, 0]})).unwrap();
            }
            if let Some(v) = e.components.visual.as_mut().filter(|_| !custom) {
                v.material = None;
            }
        }
        if lamp {
            let lamp = json!({"id":"lamp","name":"Lamp","components":{"Transform":{"translation":[0,3.6,4.8]},"Light":{"color":"#ffffff","radius":9,"lumens":400000,"shadow":"map"}}});
            project.scene.entities.push(serde_json::from_value(lamp).unwrap());
        }
        let mut manifest: Manifest = serde_json::from_str(&manifest_text).unwrap();
        let piece = &manifest.visuals.models[0].pieces[0];
        let (min, max, first, count) = (piece.min, piece.max, piece.first, piece.count);
        let mut detail = Stream::default();
        for x in [9.25, 10.55] {
            push_quad(&mut detail, x, -1.2, x + 0.2, 1.2, 1.0);
        }
        let (page, bytes) = art::scene::Geometry { visuals: detail, ..Default::default() }.encode(32, "bars.bin", 0);
        manifest.pages.push(page);
        let node = |error, geometry, children| art::refinement::Node { min, max, error, geometry, children };
        manifest.visuals.hierarchy.push(art::refinement::Group {
            slot: 0,
            piece: 0,
            roots: 1,
            pixels: 1.25,
            nodes: vec![node(0.6, [0, first, count], [1, 2]), node(0., [32, 0, 6], [0, 0]), node(0., [32, 6, 6], [0, 0])],
            ..Default::default()
        });
        let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        // A lamp's texels are as wide as the picture's pixels.
        let size = if lamp { 256 } else { 64 };
        let mut renderer =
            crate::Renderer::open_headless(&game, &serde_json::to_string(&manifest).unwrap(), false, size, size, 1.0, false, None, None, None, crate::Level { base, coarse: None })
                .expect("open_headless caster cut");
        let draw = |r: &mut crate::Renderer, frames| {
            for _ in 0..frames {
                let strength = if lamp { 0 } else { 3 };
                let view = json!({"eye":[0,0,4],"target":[0,0,0],"fov":50,"sun":[0,0.6,0.8],"strength":strength,"jitter":false});
                assert!(r.draw(&game, &view.to_string()).expect("draw"));
                let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
            }
        };
        let at = |r: &crate::Renderer, x, y| crate::render::native::wait(Some(&r.device), r.linear_pixels(x, y, 1, 1)).unwrap()[1];
        let cut = |r: &crate::Renderer| serde_json::from_str::<Value>(&r.report()).unwrap()["geometry"]["visuals"]["refinement"]["casters"].clone();

        let faces = |r: &crate::Renderer| serde_json::from_str::<Value>(&r.report()).unwrap()["localShadows"].clone();
        // The wall under the gap, then in the shadow of a bar.
        let spots = if lamp { [(128, 248), (184, 248)] } else { [(32, 44), (43, 44)] };

        // Without the page both draw the closed root, which hides its shadow.
        draw(&mut renderer, 12);
        assert_eq!(cut(&renderer)["triangles"], 2, "{}", cut(&renderer));
        // In the sun the root stands in front of that spot.
        let closed = if lamp { at(&renderer, spots[0].0, spots[0].1) } else { 0. };
        renderer.page(32, &bytes).unwrap();
        draw(&mut renderer, 1);
        assert!(renderer.settling(), "a still waits for the new detail");
        draw(&mut renderer, 12);
        let [open, shaded] = spots.map(|(x, y)| at(&renderer, x, y));
        assert!(open > 2. * shaded.max(closed), "custom {custom}, lamp {lamp}: light falls through the gap, got {open} against {shaded} and {closed} before: {} {}", cut(&renderer), faces(&renderer));
        let report = cut(&renderer);
        assert_eq!(report["triangles"], 4, "{report}");
        assert_eq!((report["unseenScale"].as_f64(), report["shedDraws"].as_u64()), (Some(4.), Some(0)), "{report}");
        // At rest nothing is cut again.
        draw(&mut renderer, 12);
        let rest = cut(&renderer);
        assert_eq!((&rest["turn"], &rest["drawn"]), (&report["turn"], &json!(false)), "{rest}");
        assert_eq!(rest["triangles"], 4, "the kept depth keeps its pages: {rest}");
        if lamp {
            let faces = faces(&renderer);
            assert!(faces["views"].as_u64().unwrap() > 0 && faces["cached"] == faces["views"] && faces["refreshed"] == 0, "{faces}");
        }
        assert!(!renderer.settling());
    }
}

/// The clusters of a model whose triangles are a few pixels go through the
/// compute rasterizer. It knows where a surface stands in the world and not
/// where in its model. A decal in the actor's own space must be there all the
/// same.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_local_decals_stay_on_fine_clustered_models() {
    let (mut project, manifest_text, _, code) = headless_quad_fixture(
        BTreeMap::new(),
        BTreeMap::new(),
        &[("marked", [0., 0., 1., 1.], 0.0, ""), ("bare", [0., 0., 1., 1.], 0.0, "")],
    );
    // Both models lie 10 m beside their actors.
    for (id, x) in [("marked", -11.), ("bare", -9.)] {
        let entity = project.scene.entities.iter_mut().find(|e| e.id == id).unwrap();
        entity.components.transform = serde_json::from_value(json!({"translation": [x, 0, 0]})).unwrap();
        entity.components.visual = serde_json::from_value(json!({"kind": "model", "asset": "quad"})).unwrap();
    }
    let mut manifest: Manifest = serde_json::from_str(&manifest_text).unwrap();
    // Plates of 512 triangles, whose roots are fine enough from where the
    // camera stands.
    let mut stream = Stream::default();
    for slot in 0..2u32 {
        let first = stream.indices.len();
        for (row, column) in (0..16).flat_map(|r| (0..16).map(move |c| (r as f32, c as f32))) {
            push_quad(&mut stream, 9.2 + column * 0.1, -0.8 + row * 0.1, 9.3 + column * 0.1, -0.7 + row * 0.1, 0.);
        }
        let mut piece = Piece::measure(&stream, first).unwrap();
        piece.material = Finish { color: [1.; 4], roughness: 0.7, metallic: 0., ..Default::default() };
        let page = 32 + slot;
        manifest.pages.push(art::scene::Page { id: page, visual_vertices: 2048, visual_indices: 3072, ..Default::default() });
        let node = |error, geometry, children| art::refinement::Node { min: piece.min, max: piece.max, error, geometry, children };
        manifest.visuals.hierarchy.push(art::refinement::Group {
            slot,
            piece: 0,
            materials: vec![],
            roots: 1,
            pixels: 1.25,
            nodes: vec![
                node(0.01, [0, piece.first, piece.count], [1, 2]),
                node(0., [page, 0, 1536], [0, 0]),
                node(0., [page, 1536, 1536], [0, 0]),
            ],
            ..Default::default()
        });
        manifest.visuals.models[slot as usize].pieces = vec![piece];
    }
    let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
    manifest.pages[0] = page;
    let manifest = serde_json::to_string(&manifest).unwrap();
    let mut game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    game.run.state.play.as_mut().unwrap().decals.items.insert(
        "mark".into(),
        world::RuntimeDecal {
            translation: [10., 0., 0.],
            // Projected along the plate's normal.
            rotation: [std::f32::consts::FRAC_1_SQRT_2, 0., 0., std::f32::consts::FRAC_1_SQRT_2],
            size: [4., 1., 4.],
            color: [0., 1., 0.],
            opacity: 1.,
            shape: "box".into(),
            edge: 0.05,
            roughness: None,
            metallic: None,
            normal: 1.,
            emission: 0.,
            texture: None,
            emissive: None,
            attach: Some("marked".into()),
            bone: None,
            target_only: true,
            local_space: true,
            born_tick: 0,
            ttl_ticks: None,
            fade_ticks: None,
            serial: 0,
        },
    );
    let look = |renderer: &mut crate::Renderer, game: &crate::Game, compute: bool| {
        let camera = json!({"eye": [0, 0, 5], "target": [0, 0, 0], "fov": 50, "shading": {"visBuffer": compute}}).to_string();
        for _ in 0..4 {
            assert!(renderer.draw(game, &camera).expect("fine draw"));
            let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let report: Value = serde_json::from_str(&renderer.report()).unwrap();
        let at = |x| crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(x, 32, 1, 1)).unwrap();
        // The plates are 22 pixels wide, a metre to each side of the middle.
        (at(50), at(78), report["shading"]["visBuffer"].clone())
    };
    let mut renderer =
        crate::Renderer::open_headless(&game, &manifest, false, 128, 64, 1.0, false, None, None, None, crate::Level { base, coarse: None })
            .expect("open_headless fine clusters");
    for compute in [false, true] {
        let (marked, bare, report) = look(&mut renderer, &game, compute);
        println!("marked {marked:?}, bare {bare:?}");
        assert!(marked[1] > 0.05 && marked[0] < 0.2 * marked[1], "the decal is missing: {marked:?}, {report}");
        assert!(bare[0] > 0.5 * bare[1], "the decal is on another actor: {bare:?}");
        if compute && report["supported"] == true {
            assert_eq!(report["swClusters"], 1, "only the marked actor leaves the compute rasterizer: {report}");
        }
    }
    // Without its decal the actor goes back.
    game.run.state.play.as_mut().unwrap().decals.items.clear();
    let (marked, _, report) = look(&mut renderer, &game, true);
    assert!(marked[0] > 0.5 * marked[1], "the decal is still there: {marked:?}");
    if report["supported"] == true {
        assert_eq!(report["swClusters"], 2, "{report}");
    }
}

/// Phase 3A-3: RTT camera renders a deferred custom opaque Master via
/// `RttSlot::custom_gbuf` + `Pass::CustomGbuf` + `custom_resolve`, and the
/// in-world monitor quad displays the resulting bright red RTT feed cleanly.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_phase3_rtt_renders_deferred_custom_opaque_surface() {
    let mut mats = BTreeMap::new();
    mats.insert(
        "rtt_custom_red".into(),
        MaterialAsset {
            unlit: true,
            surface: Some(
                "var o = oe_surface(p); o.base = vec3f(0.0); o.emission = vec3f(0.95, 0.10, 0.12); return o;"
                    .into(),
            ),
            ..Default::default()
        },
    );

    // Target quad sits at x in [-1.2, 1.2], z = 0 (viewed ONLY by RTT camera).
    // Monitor quad sits 20 m to the right at x in [18.8, 21.2], z = 0 (viewed ONLY by main camera).
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("target_quad", [-1.2, -1.2, 1.2, 1.2], 0.0, "rtt_custom_red"),
            ("monitor_quad", [18.8, -1.2, 21.2, 1.2], 0.0, "rtt_custom_red"),
        ],
    );
    // Switch monitor_quad from the custom material to sampling the live RTT camera feed.
    let mon = project
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "monitor_quad")
        .unwrap();
    let mon_vis = mon.components.visual.as_mut().unwrap();
    mon_vis.material = None;
    mon_vis.render_target = Some("rtt_cam".into());
    // Add the secondary RenderTarget camera entity aimed directly at target_quad.
    project.scene.entities.push(
        serde_json::from_value(json!({
            "id": "rtt_cam",
            "name": "RTT Cam",
            "components": {
                "Transform": {"translation": [0.0, 0.0, 3.0]},
                "RenderTarget": {
                    "target": [0.0, 0.0, 0.0],
                    "fov": 50.0,
                    "mode": "optical",
                    "exposure": 1.0,
                    "size": [64, 64],
                    "every": 1,
                    "taa": false,
                    "active": true
                }
            }
        }))
        .unwrap(),
    );

    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        64,
        64,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless phase3 rtt");

    // Main camera looks strictly at monitor_quad at x=20 (never sees target_quad at x=0 directly).
    assert!(
        renderer
            .draw(&game, r#"{"eye":[20,0,3.0],"target":[20,0,0],"fov":50}"#)
            .expect("phase3 rtt draw")
    );
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());

    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    let cm = &rep["customMaterials"];
    assert_eq!(cm["deferredOpaqueMasters"], 1);
    assert_eq!(cm["deferredResolveReady"], true);
    assert_eq!(cm["masters"][0]["path"], "deferred");
    assert_eq!(cm["masters"][0]["forwardPipelines"], 0);
    assert_eq!(rep["renderTargets"]["populatedMask"], 1, "RTT slot 0 must be populated");
    assert_eq!(
        renderer.test_rtt_slot_custom_gbuf_bytes(0),
        64 * 64 * 32,
        "RttSlot 0 must lazily allocate exact 32 B/sample CustomGbufTargets"
    );

    // Center of monitor_quad in main view must display the bright red deferred custom quad from RTT!
    let center = crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(32, 32, 1, 1)).unwrap();
    assert!(
        center[0] > 0.55 && center[0] > center[1] * 3.0 && center[0] > center[2] * 3.0,
        "monitor quad sampling RTT slot 0 must show bright red deferred custom quad, got {center:?}"
    );
}

/// Phase 3 Follow-up Track A: Custom opaque first-person viewmodel (`Program::Plain`)
/// routes through `Targets.custom_gbuf` (reused after `Pass::Compose`, 0 extra VRAM)
/// and `custom_resolve` (`vm_resolve_groups` with `SHADE_VIEWMODEL`), compiling ZERO
/// forward `solid` `main.wgsl` pipelines while rendering cleanly over a closer world wall.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_phase3_deferred_custom_opaque_viewmodel_uses_thin_gbuf_without_forward_solid() {
    let mut mats = BTreeMap::new();
    mats.insert(
        "vm_deferred_master".into(),
        MaterialAsset {
            blend: BlendMode::Opaque,
            surface: Some(
                r#"var o = oe_surface(p);
let stripe = select(0.18, 1.0, fract(p.uv.x * 4.0) < 0.5);
o.base = vec3f(0.95, 0.65 * stripe, 0.06);
o.emission = vec3f(0.65, 0.45 * stripe, 0.03);
o.roughness = 0.28;
return o;"#
                    .into(),
            ),
            ..Default::default()
        },
    );

    // World backdrop wall sits at z = 3.2 (0.8 m in front of camera at z = 4.0) covering the full viewport.
    // Held custom opaque viewmodel quad sits at z = 2.6 (1.4 m from camera — behind the world wall in world Z!)
    // covering the center of the viewport so anti-wall-clipping and world preservation are both proven.
    let (mut project, manifest_text, base, code) = headless_quad_fixture(
        mats,
        BTreeMap::new(),
        &[
            ("world_wall", [-3.0, -3.0, 3.0, 3.0], 3.2, "vm_deferred_master"),
            ("vm_weapon", [-0.36, -0.36, 0.36, 0.36], 2.6, "vm_deferred_master"),
        ],
    );

    // Make world_wall a built-in bright blue backdrop (no custom material -> only viewmodel uses custom_gbuf!).
    let wall = project
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "world_wall")
        .unwrap();
    let wall_vis = wall.components.visual.as_mut().unwrap();
    wall_vis.material = None;
    wall_vis.color = "#1035e8".into();
    wall_vis.emission = 0.45;

    // Mark vm_weapon as a first-person viewmodel keeping the custom deferred Master Material.
    let vm = project
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "vm_weapon")
        .unwrap();
    vm.components.visual.as_mut().unwrap().viewmodel = true;

    let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
    let w = 96u32;
    let h = 96u32;
    let mut renderer = crate::Renderer::open_headless(
        &game,
        &manifest_text,
        false,
        w,
        h,
        1.0,
        false,
        None,
        None,
        None,
        crate::Level { base, coarse: None },
    )
    .expect("open_headless phase3 deferred viewmodel");

    let cam_opts = r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50,"sun":[0.2,0.4,0.9],"viewmodel":true,"viewmodelFov":50,"viewmodelNearMeters":0.05}"#;
    assert!(renderer.draw(&game, cam_opts).expect("phase3 deferred viewmodel draw"));
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());

    // 1. Report must show deferred path with ZERO forward main.wgsl pipelines and active viewmodel.
    let rep: Value = serde_json::from_str(&renderer.report()).unwrap();
    assert_eq!(rep["viewmodel"]["active"], true, "viewmodel must be active: {rep}");
    let cm = &rep["customMaterials"];
    assert_eq!(cm["activeMasters"], 1, "expected 1 active custom master: {cm}");
    assert_eq!(cm["deferredOpaqueMasters"], 1, "viewmodel master must be deferred: {cm}");
    assert_eq!(cm["deferredResolveReady"], true, "custom_resolve must be ready: {cm}");
    let m0 = &cm["masters"][0];
    assert_eq!(m0["id"], "vm_deferred_master");
    assert_eq!(m0["path"], "deferred", "custom opaque viewmodel must use deferred path: {m0}");
    assert!(m0["gbufPipelines"].as_u64().unwrap() >= 1, "expected gbuf pipelines >= 1: {m0}");
    assert_eq!(
        m0["forwardPipelines"], 0,
        "custom opaque viewmodel must compile ZERO forward main.wgsl pipelines: {m0}"
    );
    assert_eq!(m0["pipelineCount"], m0["gbufPipelines"]);

    // The thin G-buffer takes 32 B per pixel, and the light on it 21 B.
    let allocs = rep["allocations"].as_array().unwrap();
    let cg_alloc = allocs
        .iter()
        .find(|a| a["id"] == "customGbuf")
        .expect("customGbuf must be lazily allocated for deferred viewmodel");
    assert_eq!(
        cg_alloc["bytes"].as_u64().unwrap(),
        u64::from(w) * u64::from(h) * (32 + 21),
        "customGbuf must be 32 B of surface and 21 B of light per pixel"
    );

    // 2. Read back post-Compose + post-viewmodel RGBA16F water target.
    let rgba = renderer.test_read_water_rgba(0, 0, w, h);
    let px_at = |x: u32, y: u32| rgba[(y * w + x) as usize];

    // Center pixels on vm_weapon: vivid orange/amber custom material rendered IN FRONT of closer blue wall,
    // with negative alpha encoding -dist (~ -1.4 m) from SHADE_VIEWMODEL in custom_resolve.
    let center = px_at(w / 2, h / 2);
    assert!(
        center[0] > 0.50 && center[0] > center[2] * 3.0,
        "deferred custom viewmodel center must render bright warm custom color over closer blue wall: {center:?}"
    );
    assert!(
        center[3] < -1.0 && center[3] > -1.8,
        "custom_resolve with vm_resolve_groups must write negative viewmodel distance (~ -1.4 m) to alpha, got {}",
        center[3]
    );

    // Verify procedural stripe pattern across the center row of the viewmodel quad.
    let vm_row: Vec<[f32; 4]> = (w / 2 - 14..=w / 2 + 14).map(|x| px_at(x, h / 2)).collect();
    let g_min = vm_row.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
    let g_max = vm_row.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
    assert!(
        g_max - g_min > 0.15,
        "deferred custom viewmodel procedural stripe pattern must vary green channel across quad: g_min={g_min} g_max={g_max}"
    );

    // Corner pixels outside vm_weapon: blue world backdrop preserved completely intact with non-negative alpha!
    for (cx, cy) in [(4, 4), (w - 5, 4), (4, h - 5), (w - 5, h - 5)] {
        let bg = px_at(cx, cy);
        assert!(
            bg[2] > 0.20 && bg[2] > bg[0] * 2.5,
            "background blue world wall at ({cx},{cy}) must remain intact outside viewmodel: {bg:?}"
        );
        assert!(
            bg[3] >= 0.0,
            "background world pixel at ({cx},{cy}) must keep non-negative alpha (custom_resolve must discard non-viewmodel pixels): {bg:?}"
        );
    }

    // 3. Verify debug=5 (normals) and debug=4 (IDs) execute cleanly with zero validation errors.
    assert!(
        renderer
            .draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50,"debug":5,"viewmodel":true}"#)
            .expect("phase3 deferred viewmodel debug=5")
    );
    assert!(
        renderer
            .draw(&game, r#"{"eye":[0,0,4],"target":[0,0,0],"fov":50,"debug":4,"viewmodel":true}"#)
            .expect("phase3 deferred viewmodel debug=4")
    );
    let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
}

/// `conductor` takes the matte light from a metal wherever it is shaded: in the
/// forward pass and, for a master material, after the thin G-buffer. The
/// visibility buffer shades through the forward function with the same bits.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_a_conductor_scatters_nothing_on_the_forward_and_the_deferred_path() {
    let shading = world::shading::Shading { conductor: Some(true), ..Default::default() };
    let (w, h) = (96u32, 96u32);
    // One at a time in the same place, so that only the material differs.
    let seen = |own: bool, conductor: bool| -> [[f32; 3]; 2] {
        let metal = MaterialAsset {
            color: Some("#c0c0c0".into()),
            roughness: Some(0.6),
            metallic: Some(1.),
            shading: conductor.then_some(shading),
            surface: own.then(|| "return oe_surface(p);".into()),
            ..Default::default()
        };
        let (project, manifest, base, code) =
            headless_quad_fixture([("m".to_owned(), metal)].into(), BTreeMap::new(), &[("a", [-0.5, 0.2, 0.5, 1.2], 0., "m")]);
        let game = crate::Game::new(&serde_json::to_string(&project).unwrap(), &code).unwrap();
        let mut renderer =
            crate::Renderer::open_headless(&game, &manifest, false, w, h, 1., false, None, None, None, crate::Level { base, coarse: None }).unwrap();
        let shot = [0u32, 23].map(|debug| {
            let view = json!({"eye":[0,0.7,4.5],"target":[0,0.7,0],"fov":50,"sun":[0.2,0.5,0.85],"debug":debug}).to_string();
            assert!(renderer.draw(&game, &view).unwrap());
            let px = crate::render::native::wait(Some(&renderer.device), renderer.linear_pixels(0, 0, w, h)).unwrap();
            let first = ((h / 2 * w + w / 2) * 3) as usize;
            [px[first], px[first + 1], px[first + 2]]
        });
        let report: Value = serde_json::from_str(&renderer.report()).unwrap();
        let masters = report["customMaterials"]["masters"].as_array().cloned().unwrap_or_default();
        assert_eq!(masters.iter().filter(|m| m["path"] == "deferred").count(), usize::from(own), "{masters:?}");
        shot
    };
    let all = [(false, false), (false, true), (true, false), (true, true)].map(|(own, conductor)| seen(own, conductor));
    let lit = all.map(|c| c[0][0] * 0.2126 + c[0][1] * 0.7152 + c[0][2] * 0.0722);
    // Pass 23 holds the share of matte light a surface lost, over .698.
    let lost = all.map(|c| c[1][1]);
    println!("lit {lit:?} lost {lost:?}");
    assert!((lost[0] - 1.).abs() < 0.02 && (lost[2] - 1.).abs() < 0.02, "{lost:?}");
    assert!((lost[1] - 1. / 0.698).abs() < 0.02 && (lost[3] - 1. / 0.698).abs() < 0.02, "{lost:?}");
    assert!(lit[1] < lit[0] * 0.95 && lit[3] < lit[2] * 0.95, "{lit:?}");
    assert!((lit[1] - lit[3]).abs() < lit[1] * 0.05, "both paths look alike: {lit:?}");
}
/// A piece whose material has a program is kept while its actor rests, and its paint while it
/// moves. Both are made again when a parameter changes or its slot moves in the table.
#[test]
fn a_piece_with_a_program_is_kept_until_its_parameters_change() {
    use crate::visual::tests::{camera, handed_on};
    let Some((d, _)) = crate::test_card::device() else { return };
    let mut project = flat_project();
    let mut stream = Stream::default();
    let mut manifest = Manifest::default();
    for (at, name) in [(-0.95, "first"), (0.05, "second")] {
        project.assets.insert(
            name.into(),
            serde_json::from_value(json!({"format":"model","digest":name,"source":"quad.glb","license":"fixture"})).unwrap(),
        );
        project.materials.insert(
            name.into(),
            MaterialAsset {
                params: BTreeMap::from([("tint".into(), color_spec(if name == "first" { "#ff0000" } else { "#00ff00" }))]),
                surface: Some("var o = oe_surface(p); o.base = params.tint; return o;".into()),
                ..Default::default()
            },
        );
        let piece = push_quad(&mut stream, at, -0.9, at + 0.9, 0.9, 0.);
        manifest.visuals.models.push(Model { source: name.into(), pieces: vec![piece], ..Default::default() });
    }
    manifest.visuals.slots.extend([0, 1]);
    project.scene = serde_json::from_value(json!({
        "schema": 1, "scene": project.game.scene,
        "entities": [
            {"id":"a","name":"A","components":{"Transform":{"translation":[0,0,0]},"Driver":{},"Visual":{"kind":"model","asset":"first","material":"first"}}},
            {"id":"b","name":"B","components":{"Transform":{"translation":[0,0,0]},"Driver":{},"Visual":{"kind":"model","asset":"second","material":"second"}}}
        ]
    }))
    .unwrap();
    let state = init_state(&project);
    let mut custom = CustomMaterials::new(&d, &project);
    let [mut kept, mut anew] = [(); 2].map(|_| Planner::new(&project, &manifest, &mut stream).unwrap());
    let mut slots = vec![];
    let mut shown = Presentation::default();
    for frame in 0..56 {
        // From the 24th frame on both actors move.
        let moves = frame >= 24;
        shown.translation[0] = if moves { frame as f32 * 0.001 } else { 0. };
        // Rows of its own are given out once and stay.
        if frame == 48 {
            shown.materials = BTreeMap::from([("*".into(), world::MaterialOverride {
                params: BTreeMap::from([("tint".into(), color_spec("#00ffff").default)]),
                ..Default::default()
            })]).into();
        }
        match frame {
            8 | 32 => project.materials.get_mut("second").unwrap().params.insert("tint".into(), color_spec("#0000ff")),
            // Equal rows share a slot, so the second material moves to that of the first.
            16 | 40 => project.materials.get_mut("second").unwrap().params.insert("tint".into(), color_spec("#ff0000")),
            _ => None,
        };
        // An edit of a material reaches actors that rest and those that move.
        if frame == 4 || frame == 28 {
            project.materials.get_mut("first").unwrap().roughness = Some(if moves { 0.2 } else { 0.4 });
            for plan in [&mut kept, &mut anew] {
                plan.refresh_materials(&project, &manifest).unwrap();
            }
        }
        anew.forget();
        let before = custom.epoch();
        custom.begin_frame_with(&project, &state, 1., |_| crate::materials::custom::UNBOUND_SURFACE_SLOT);
        assert_eq!(custom.epoch() != before, [0, 8, 16, 32, 40].contains(&frame), "frame {frame}");
        for plan in [&mut kept, &mut anew] {
            plan.extract_with_custom(&manifest.visuals, &camera(), frame as f32, frame == 0, false, 32, None, Some(&mut custom), |_| {
                Some(shown.clone())
            });
        }
        assert_eq!(handed_on(&kept), handed_on(&anew), "frame {frame}");
        let ready = |p: &Planner| p.roots.iter().flat_map(|r| &r.parts).flat_map(|p| p.rest.iter().flat_map(|k| &k.rows)).filter(|r| r.ready).count();
        assert_eq!((ready(&kept), ready(&anew)), (if [0, 4].contains(&frame) || moves { 0 } else { 2 }, 0), "frame {frame}");
        let painted = |p: &Planner| p.roots.iter().flat_map(|r| &r.parts).map(|p| p.paints.known()).sum::<usize>();
        assert_eq!((painted(&kept), painted(&anew)), (if moves && frame != 28 && frame != 48 { 2 } else { 0 }, 0), "frame {frame}");
        slots.push(custom.resolve_slot("second", None, |_| 0).unwrap()[1]);
    }
    assert!(slots[8] == slots[0] && slots[16] != slots[8], "{slots:?}");
}
