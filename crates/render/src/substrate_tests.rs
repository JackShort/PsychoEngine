//! Unit and real Metal/wgpu GPU tests for Wave 3A: Composable Material Slabs
//! (layered coats and sheen), procedural/height/slope blend masks, self-shadowed
//! steep POM, and opt-in normal-aligned micro-displacement.
use super::*;
use std::collections::BTreeMap;
use world::shading::{BlendMask, BlendMaskMode, CoatSlab, Family, Shading, SheenSlab};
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

fn front_camera() -> crate::rig::View {
    camera_at(0.0)
}

fn camera_at(x: f32) -> crate::rig::View {
    let eye = vec3(x, 0.0, 4.0);
    let view = Mat4::look_at_rh(eye, vec3(x, 0.0, 0.0), Vec3::Y);
    let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
    crate::rig::View {
        eye,
        clip: proj * view,
        px: 64.0,
        compact: false,
    }
}

fn single_quad_project(shading: Option<Shading>) -> (Project, Manifest, Stream) {
    let mut stream = Stream::default();
    let v0 = stream.vertices.len() as u32;
    stream.vertices.extend([
        ModelVertex::new(vec3(-1.0, -1.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(1.0, -1.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(1.0, 1.0, 0.0), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(-1.0, 1.0, 0.0), Vec3::Z, vec2(0.0, 1.0)),
    ]);
    stream.indices.extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
    let mut piece = Piece::measure(&stream, 0).unwrap();
    piece.material = Finish {
        color: [0.6, 0.6, 0.6, 1.0],
        roughness: 0.75,
        metallic: 0.0,
        shading,
        ..Default::default()
    };
    piece.material_name = Some("body".into());

    let mut manifest = Manifest::default();
    manifest.visuals.models.push(Model {
        source: "panel".into(),
        pieces: vec![piece],
        ..Default::default()
    });
    manifest.visuals.slots.push(0);

    let mut p = world::fixtures::example();
    p.assets.insert(
        "panel".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "sub3a",
            "source": "panel.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [{
            "id": "panel",
            "name": "Panel",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Driver": {},
                "Visual": {"kind": "model", "asset": "panel"}
            }
        }]
    }))
    .unwrap();
    (p, manifest, stream)
}

#[test]
fn planner_packs_composable_slabs_runtime_overrides_and_displacement_bounds() {
    assert_eq!(std::mem::size_of::<Object>(), 192);

    // 1. Static Substrate shading (coat + sheen + blend mask + displacement) packs into `morphs.rows`.
    let shading = Shading {
        family: Family::Fabric,
        weight: 0.6,
        roughness: 0.5,
        ior: 1.5,
        coat: Some(CoatSlab {
            weight: 0.9,
            roughness: 0.08,
            ior: 1.7,
            tint: Some([1.0, 0.25, 0.25]),
            normal_scale: Some(0.2),
        }),
        sheen: Some(SheenSlab {
            weight: 0.5,
            roughness: 0.4,
            color: [0.9, 0.8, 0.5],
        }),
        blend_mask: Some(BlendMask {
            mode: BlendMaskMode::HeightSlope,
            contrast: 0.8,
            slope_bias: 0.5,
            slope_sharpness: 0.85,
            height_bias: -0.1,
        }),
        displacement_scale: Some(0.12),
        displacement_frequency: Some(5.0),
        ..Default::default()
    };
    let (p, manifest, mut stream) = single_quad_project(Some(shading));
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(
        &manifest.visuals,
        &front_camera(),
        0.0,
        true,
        false,
        32,
        None,
        |_| Some(Presentation::default()),
    );
    assert_eq!(plan.opaque.draws.len(), 1);
    assert_eq!(plan.stats.morph_parts, 0, "slab-only pieces must not inflate morph_parts");
    assert_eq!(plan.stats.slab_rows, 2, "unmorphed slab piece writes header + slab row");
    assert_eq!(plan.morphs.rows.len(), 2);
    let obj = plan.instances[plan.opaque.draws[0].instances.start as usize];
    assert_eq!(obj.meta[3] >> 8, 1, "meta[3] points to 1-based slab header row");
    assert_eq!(plan.morphs.rows[0], [0, 0, 0x8000_0000 | 2, 0]);
    assert_eq!(plan.morphs.rows[1], shading.pack_slab());
    // The box for bounce light stays where the surface is.
    assert!(plan.proxies[0].max[2] < 0.02, "{:?}", plan.proxies[0].max);

    // 2. Runtime MaterialOverride dynamically activates coat & sheen on a plain Standard piece.
    let (p2, manifest2, mut stream2) = single_quad_project(None);
    let mut plan2 = Planner::new(&p2, &manifest2, &mut stream2).unwrap();
    // The box for culling grows by the 0.12 m: a little out of view the displaced
    // quad is still drawn, and the plain one is not.
    for (plan, visuals, drawn) in [(&mut plan, &manifest.visuals, 1), (&mut plan2, &manifest2.visuals, 0)] {
        plan.extract(visuals, &camera_at(3.45), 0.0, true, false, 32, None, |_| Some(Presentation::default()));
        assert_eq!(plan.opaque.draws.len(), drawn);
    }
    let mut mats = BTreeMap::new();
    mats.insert(
        "body".into(),
        MaterialOverride {
            coat_weight: Some(0.8),
            coat_roughness: Some(0.1),
            sheen_weight: Some(0.6),
            sheen_roughness: Some(0.35),
            ..Default::default()
        },
    );
    plan2.extract(
        &manifest2.visuals,
        &front_camera(),
        0.0,
        true,
        false,
        32,
        None,
        |id| (id == "panel").then(|| Presentation { materials: mats.clone().into(), ..Default::default() }),
    );
    assert_eq!(plan2.stats.slab_rows, 2);
    let slab_row = plan2.morphs.rows[1];
    assert_ne!(slab_row[0] & 255, 0, "runtime coatWeight must pack into slab.x");
    assert_ne!(slab_row[1] & 255, 0, "runtime sheenWeight must pack into slab.y");
}

#[derive(Clone, Copy)]
enum PipeKind {
    Model,
    Coat,
    Deep,
    Living,
}

struct SubstrateGpu {
    d: wgpu::Device,
    q: wgpu::Queue,
    size: u32,
    depth_pipe: wgpu::RenderPipeline,
    shadow_pipe: wgpu::RenderPipeline,
    model_pipe: wgpu::RenderPipeline,
    coat_pipe: wgpu::RenderPipeline,
    deep_pipe: wgpu::RenderPipeline,
    living_pipe: wgpu::RenderPipeline,
    color_tex: wgpu::Texture,
    motion_tex: wgpu::Texture,
    depth_tex: wgpu::Texture,
    shadow_depth_tex: wgpu::Texture,
    frame_buf: wgpu::Buffer,
    vbuf: wgpu::Buffer,
    idx_buf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    inst_ids: wgpu::Buffer,
    deltas_buf: wgpu::Buffer,
    bind_depth: wgpu::BindGroup,
    bind_shadow: wgpu::BindGroup,
    bind_model: wgpu::BindGroup,
    bind_coat: wgpu::BindGroup,
    bind_deep: wgpu::BindGroup,
    bind_living: wgpu::BindGroup,
}

struct LayerUpload<'a> {
    rgb: &'a [u8],
    orm: &'a [u8],
}

impl SubstrateGpu {
    fn new(
        vertices: &[ModelVertex],
        indices: &[u32],
        edge: u32,
        layers: &[LayerUpload<'_>],
        links: &[(usize, [u32; 2])],
    ) -> Option<Self> {
        use crate::gpu::{buf, empty, group, sample, tex, upload};
        use wgpu as w;

        let (d, q) = crate::test_card::device()?;

        let size = 64u32;
        let src = crate::materials::link_virtual(
            crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
            false,
        );
        let linked = crate::gpu::shader_source::link(&src, true);
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("substrate test shader"),
            source: w::ShaderSource::Wgsl(linked.into()),
        });
        let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
        let depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
        let shadow_pipe = crate::gpu::raster(&d, &module, "visual_near", Some("visual_cutout"), &[], true);
        let model_pipe = crate::gpu::forward_surface(&d, &module, "visual", "model_surface", &formats, crate::gpu::ForwardFeatures::default());
        let coat_pipe = crate::gpu::forward_surface(&d, &module, "visual", "coat_surface", &formats, crate::gpu::ForwardFeatures::default());
        let deep_pipe = crate::gpu::forward_surface(&d, &module, "visual", "deep_surface", &formats, crate::gpu::ForwardFeatures::default());
        let living_pipe = crate::gpu::forward_surface(&d, &module, "visual", "living_surface", &formats, crate::gpu::ForwardFeatures::default());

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
        let color_tex = mk_rt("sub color", w::TextureFormat::Rgba32Float, w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC);
        let motion_tex = mk_rt("sub motion", w::TextureFormat::Rgba16Float, w::TextureUsages::RENDER_ATTACHMENT);
        let depth_tex = mk_rt("sub depth", crate::gpu::DEPTH, w::TextureUsages::RENDER_ATTACHMENT);
        let shadow_depth_tex = mk_rt("sub shadow", crate::gpu::DEPTH, w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC);

        let make_1x1 = |format: w::TextureFormat, count: u32, px: Option<&[u8]>| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: Some("sub dummy"),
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
                        w::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: w::Origin3d { x: 0, y: 0, z: l }, aspect: w::TextureAspect::All },
                        bytes,
                        w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
                        w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    );
                }
            }
            t.create_view(&w::TextureViewDescriptor {
                dimension: Some(if count > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 }),
                ..Default::default()
            })
        };

        let white = [255u8, 255, 255, 255];
        let sun_pair = make_1x1(w::TextureFormat::Depth32Float, 4, None);
        let sun_distant = make_1x1(w::TextureFormat::Depth32Float, 2, None);
        let local_depth = make_1x1(w::TextureFormat::Depth32Float, 2, None);
        let noise_view = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
        let sky_view = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&[80, 110, 155, 255]));
        let local_rad = d
            .create_texture(&w::TextureDescriptor {
                label: Some("sub cube"),
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: Some(w::TextureViewDimension::CubeArray),
            })
            .create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::CubeArray), ..Default::default() });
        let light_profiles = make_1x1(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let cloud_shadow = make_1x1(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

        let layer_count = layers.len().max(2) as u32;
        let mk_mat_arr = |is_orm: bool| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: Some(if is_orm { "sub orm" } else { "sub rgb" }),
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
                    w::TexelCopyTextureInfo { texture: &t, mip_level: 0, origin: w::Origin3d { x: 0, y: 0, z: slot as u32 }, aspect: w::TextureAspect::All },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(edge * 4), rows_per_image: Some(edge) },
                    w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
                );
            }
            t.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() })
        };
        let mat_rgb = mk_mat_arr(false);
        let mat_orm = mk_mat_arr(true);

        let mut surfaces_data = vec![[0.0f32; 4]; art::material::MAX_LAYERS];
        for slot in 0..layers.len() {
            surfaces_data[slot] = [edge as f32, 0.0, 0.0, edge as f32];
        }
        let surfaces_buf = upload(&d, "sub surfaces", B::UNIFORM, &surfaces_data);

        let mut cluster_words = vec![0u32; crate::lighting::clusters::WORDS + crate::decals::WORDS];
        let link_base = crate::lighting::clusters::WORDS + crate::decals::GRID_WORDS + crate::decals::MAX * crate::decals::ROW_WORDS;
        for &(slot, words) in links {
            let at = link_base + slot * art::material::relief::LINK_WORDS_PER_LAYER;
            cluster_words[at] = words[0];
            cluster_words[at + 1] = words[1];
        }
        let clusters_buf = upload(&d, "sub clusters", B::STORAGE, &cluster_words);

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

        let storage_zero = |bytes: usize| empty(&d, "sub zero storage", B::STORAGE, bytes);
        let uniform_zero = |bytes: usize| empty(&d, "sub zero uniform", B::UNIFORM, bytes);
        let probes_buf = storage_zero(256);
        let lights_buf = storage_zero(256);
        let nodes_buf = storage_zero(256);
        let joints_buf = upload(&d, "sub joints", B::STORAGE, &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
        let deltas_buf = empty(&d, "sub deltas", B::STORAGE | B::COPY_DST, 64 * 16);
        let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
        let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
        let frame_buf = empty(&d, "sub frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

        let (vertices, indices) = art::visual::pack::card(vertices, indices);
        let vbuf = upload(&d, "sub verts", B::STORAGE, &vertices);
        let idx_buf = upload(&d, "sub indices", B::INDEX, &indices);
        let ibuf = empty(&d, "sub inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>() * 8);
        let inst_ids = upload(&d, "sub ids", B::VERTEX, &[0u32, 1, 2, 3, 4, 5, 6, 7]);

        let bind_depth = group(&d, &depth_pipe, &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf), buf(60, &vbuf)]);
        let bind_shadow = group(
            &d,
            &shadow_pipe,
            &[
                buf(0, &frame_buf),
                sample(9, &tile_sampler),
                tex(10, &mat_rgb),
                buf(12, &surfaces_buf),
                buf(14, &joints_buf),
                buf(15, &ibuf),
                buf(26, &deltas_buf), buf(60, &vbuf),
            ],
        );
        let mk_fwd = |pipe: &w::RenderPipeline| {
            group(
                &d,
                pipe,
                &[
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
                ],
            )
        };
        let bind_model = mk_fwd(&model_pipe);
        let bind_coat = mk_fwd(&coat_pipe);
        let bind_deep = mk_fwd(&deep_pipe);
        let bind_living = mk_fwd(&living_pipe);

        Some(Self {
            d,
            q,
            size,
            depth_pipe,
            shadow_pipe,
            model_pipe,
            coat_pipe,
            deep_pipe,
            living_pipe,
            color_tex,
            motion_tex,
            depth_tex,
            shadow_depth_tex,
            frame_buf,
            vbuf,
            idx_buf,
            ibuf,
            inst_ids,
            deltas_buf,
            bind_depth,
            bind_shadow,
            bind_model,
            bind_coat,
            bind_deep,
            bind_living,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn render(
        &self,
        pipe: PipeKind,
        eye: Vec3,
        target: Vec3,
        sun_dir: Vec3,
        debug_mode: u32,
        instances: &[Object],
        delta_rows: &[[u32; 4]],
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Vec<[f32; 4]> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
        let clip = proj * view;

        let mut fr = crate::lighting::Frame::default();
        fr.clip = clip;
        fr.previous = clip;
        fr.eye = eye.extend(0.0);
        fr.view = (target - eye).normalize().extend(0.0);
        fr.screen = vec4(self.size as f32, self.size as f32, 1.0, 0.0);
        // Lens focal length in pixels for parallax reach calculations.
        let focal_px = (self.size as f32) * 0.5 / (std::f32::consts::FRAC_PI_6).tan();
        fr.lens = vec4(focal_px, 0.0, 0.0, 1.0);
        fr.sun = sun_dir.normalize().extend(1.0);
        fr.direct = vec4(6.0, 6.0, 6.0, 1.0);
        fr.zenith = vec4(0.3, 0.35, 0.45, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.storm = Vec4::ZERO;
        fr.shading = [
            crate::quality::OCCLUSION_MAPS | crate::quality::PARALLAX | crate::quality::LAYER_BLEND,
            0,
            0,
            0,
        ];
        fr.decal = [
            crate::decals::LEVELS as u32,
            crate::lighting::clusters::WORDS as u32,
            (crate::lighting::clusters::WORDS + crate::decals::GRID_WORDS) as u32,
            0,
        ];
        fr.settings = [0, 0, debug_mode, 0];
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];
        self.q.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fr));
        self.q.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(instances));
        if !delta_rows.is_empty() {
            self.q.write_buffer(&self.deltas_buf, 0, bytemuck::cast_slice(delta_rows));
        }

        let color_view = self.color_tex.create_view(&Default::default());
        let motion_view = self.motion_tex.create_view(&Default::default());
        let depth_view = self.depth_tex.create_view(&Default::default());
        let mut enc = self.d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("sub depth"),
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
            pass.set_pipeline(&self.depth_pipe);
            pass.set_bind_group(0, &self.bind_depth, &[]);
            pass.set_vertex_buffer(0, self.inst_ids.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("sub color"),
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
            let (p, bg) = match pipe {
                PipeKind::Model => (&self.model_pipe, &self.bind_model),
                PipeKind::Coat => (&self.coat_pipe, &self.bind_coat),
                PipeKind::Deep => (&self.deep_pipe, &self.bind_deep),
                PipeKind::Living => (&self.living_pipe, &self.bind_living),
            };
            pass.set_pipeline(p);
            pass.set_bind_group(0, bg, &[]);
            pass.set_vertex_buffer(0, self.inst_ids.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }

        let row_bytes = (self.size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&self.d, "sub readback", B::COPY_DST | B::MAP_READ, (row_bytes * self.size) as usize);
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: &self.color_tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(self.size) },
            },
            w::Extent3d { width: self.size, height: self.size, depth_or_array_layers: 1 },
        );
        self.q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait_gpu(Some(&self.d), std::future::poll_fn(|_| match done.lock().unwrap().take() { Some(r) => Poll::Ready(r), None => Poll::Pending })).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut pixels = Vec::with_capacity((self.size * self.size) as usize);
        for y in 0..self.size as usize {
            let row: &[[f32; 4]] = bytemuck::cast_slice(&data[y * row_bytes as usize..y * row_bytes as usize + self.size as usize * 16]);
            pixels.extend_from_slice(row);
        }
        drop(data);
        staging.unmap();
        pixels
    }

    fn render_shadow_center(
        &self,
        instances: &[Object],
        delta_rows: &[[u32; 4]],
        draws: &[(Range<u32>, Range<u32>)],
    ) -> f32 {
        self.render_shadow_row(instances, delta_rows, draws)[self.size as usize / 2]
    }

    fn render_shadow_row(
        &self,
        instances: &[Object],
        delta_rows: &[[u32; 4]],
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Vec<f32> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        // Forward-Z orthographic shadow camera looking from +Z toward the origin.
        let view = Mat4::look_at_rh(vec3(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::orthographic_rh(-2.0, 2.0, -2.0, 2.0, 0.1, 10.0);
        let mut fr = crate::lighting::Frame::default();
        fr.sun_near = proj * view;
        fr.sun = vec4(0.0, 0.0, 1.0, 1.0);
        self.q.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fr));
        self.q.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(instances));
        if !delta_rows.is_empty() {
            self.q.write_buffer(&self.deltas_buf, 0, bytemuck::cast_slice(delta_rows));
        }

        let shadow_view = self.shadow_depth_tex.create_view(&Default::default());
        let mut enc = self.d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("sub shadow"),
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
            pass.set_vertex_buffer(0, self.inst_ids.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }
        let row_bytes = (self.size * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&self.d, "sub shadow read", B::COPY_DST | B::MAP_READ, (row_bytes * self.size) as usize);
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: &self.shadow_depth_tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::DepthOnly },
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row_bytes), rows_per_image: Some(self.size) },
            },
            w::Extent3d { width: self.size, height: self.size, depth_or_array_layers: 1 },
        );
        self.q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait_gpu(Some(&self.d), std::future::poll_fn(|_| match done.lock().unwrap().take() { Some(r) => Poll::Ready(r), None => Poll::Pending })).unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mid = (self.size / 2) as usize;
        let row: &[f32] = bytemuck::cast_slice(&data[mid * row_bytes as usize..mid * row_bytes as usize + self.size as usize * 4]);
        let z = row.to_vec();
        drop(data);
        staging.unmap();
        z
    }

    fn px(&self, pixels: &[[f32; 4]], x: u32, y: u32) -> [f32; 4] {
        pixels[(y * self.size + x) as usize]
    }
}

fn slab_rows_for(shading: Shading) -> (u32, Vec<[u32; 4]>) {
    if !shading.has_slab() {
        return (0, vec![[0; 4]; 2]);
    }
    let rows = vec![[0, 0, 0x8000_0000 | 2, 0], shading.pack_slab()];
    (1u32 << 8, rows)
}

#[test]
fn gpu_solid_vertex_data_does_not_stipple_shadows() {
    let mut verts = Vec::new();
    let mut indices = Vec::new();
    for alpha in [0, 1, 2, 128, 255] {
        let base = verts.len() as u32;
        for (x, y) in [(-2., -2.), (2., -2.), (2., 2.), (-2., 2.)] {
            let mut v = ModelVertex::new(vec3(x, y, 0.), Vec3::Z, vec2(0.5, 0.5));
            v.color[3] = alpha;
            verts.push(v);
        }
        indices.extend([0, 1, 2, 0, 2, 3].map(|i| i + base));
    }
    let Some(gpu) = SubstrateGpu::new(
        &verts, &indices, 2, &[LayerUpload { rgb: &[255; 16], orm: &[128; 16] }], &[],
    ) else {
        return;
    };

    // Read across the quad. A single correct texel would not catch stippling.
    let covered = |quad: u32, tint, cutoff, blend, family| {
        let shading = Shading { family, ..Default::default() };
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, shading.packed() << 8, 0, 0);
        let obj = Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: vec4(1., 1., 1., tint),
            glow: vec4(0., 0., 0., cutoff),
            response: vec4(0.85, 0., 1., blend),
            meta: [pack_tag_wetness(2001, 0.), 0, meta2, meta3],
            uv_xform: vec4(1., 1., 0., 0.),
            custom_mat: [0, 0, cm2, 0],
        };
        let row = gpu.render_shadow_row(&[obj], &[], &[(quad * 6..quad * 6 + 6, 0..1)]);
        row.into_iter().filter(|&z| z < 1.).count()
    };
    let full = gpu.size as usize;
    let solid = |q| covered(q, 1., 0., 0., Family::Standard);
    assert_eq!([solid(0), solid(1), solid(2), solid(3), solid(4)], [0, 0, full, full, full]);
    assert_eq!(covered(3, 1., 0.6, 0., Family::Standard), 0);
    assert_eq!(covered(3, 1., 0.4, 0., Family::Standard), full);
    assert!((1..full).contains(&covered(4, 0.5, 0., 0., Family::Standard)));
    assert!((1..full).contains(&covered(3, 1., 0., 1., Family::Standard)));
    assert_eq!(covered(3, 1., 0., 0., Family::Glass), full / 2);
}

#[test]
fn gpu_coat_over_fabric_and_standard_reflects_grazing_specular_and_attenuates_base() {
    let verts = [
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0.0, 1.0)),
    ];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let white_4 = [255u8; 4 * 4];
    let orm_4 = [128u8, 128, 255, 0].repeat(4);
    let Some(gpu) = SubstrateGpu::new(
        &verts,
        &indices,
        2,
        &[LayerUpload { rgb: &white_4, orm: &orm_4 }],
        &[],
    ) else {
        return;
    };

    let make_obj = |shading: Shading, meta_hi: u32| {
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, shading.packed() << 8, meta_hi, 0);
        Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: vec4(0.8, 0.8, 0.8, 1.0),
            glow: Vec4::ZERO,
            response: vec4(0.85, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(2001, 0.0), 0, meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        }
    };

    // Grazing view from (+3.4, 0, 0.9) looking at origin; sun on mirror reflection side (-3.4, 0, 0.9).
    let eye = vec3(3.4, 0.0, 0.9);
    let sun = vec3(-3.4, 0.0, 0.9).normalize();
    let draws = [(0..6u32, 0..1u32)];

    let fabric_bare = Shading { family: Family::Fabric, weight: 0.7, roughness: 0.6, ..Default::default() };
    let fabric_coated = Shading {
        coat: Some(CoatSlab { weight: 1.0, roughness: 0.08, ior: 1.8, tint: None, normal_scale: Some(0.0) }),
        ..fabric_bare
    };
    let fabric_tinted_coat = Shading {
        coat: Some(CoatSlab { weight: 1.0, roughness: 0.08, ior: 1.8, tint: Some([1.0, 0.09, 0.09]), normal_scale: Some(0.0) }),
        ..fabric_bare
    };

    let (m0, r0) = slab_rows_for(fabric_bare);
    let (m1, r1) = slab_rows_for(fabric_coated);
    let (m2, r2) = slab_rows_for(fabric_tinted_coat);

    let spec_bare = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, sun, 3, &[make_obj(fabric_bare, m0)], &r0, &draws), 32, 32);
    let spec_coat = gpu.px(&gpu.render(PipeKind::Coat, eye, Vec3::ZERO, sun, 3, &[make_obj(fabric_coated, m1)], &r1, &draws), 32, 32);
    let dir_bare = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, sun, 1, &[make_obj(fabric_bare, m0)], &r0, &draws), 32, 32);
    let dir_coat = gpu.px(&gpu.render(PipeKind::Coat, eye, Vec3::ZERO, sun, 1, &[make_obj(fabric_coated, m1)], &r1, &draws), 32, 32);
    let dir_tinted = gpu.px(&gpu.render(PipeKind::Coat, eye, Vec3::ZERO, sun, 1, &[make_obj(fabric_tinted_coat, m2)], &r2, &draws), 32, 32);

    assert!(spec_coat[0].is_finite() && dir_coat[0].is_finite() && dir_tinted[1].is_finite());
    assert!(
        spec_coat[0] > spec_bare[0] * 1.5,
        "composed coat over fabric must boost grazing specular: bare={spec_bare:?} coat={spec_coat:?}"
    );
    assert!(
        dir_coat[0] < dir_bare[0] * 0.85,
        "coat Fresnel transmittance (1 - F_coat) must attenuate underlying diffuse at grazing: bare={dir_bare:?} coat={dir_coat:?}"
    );
    assert!(
        dir_tinted[1] < dir_coat[1] * 0.25 && dir_tinted[0] > dir_coat[0] * 0.85,
        "red lacquer coat tint must selectively attenuate green diffuse beneath coat: untinted={dir_coat:?} tinted={dir_tinted:?}"
    );

    // SheenSlab over Standard adds grazing Charlie retro-reflective fuzz while
    // attenuating base diffuse energy-conservingly. Charlie NDF peaks when the
    // half-vector H is grazing (retro-reflection: sun on same side as eye).
    let retro_sun = eye.normalize();
    let std_bare = Shading::default();
    let std_sheen = Shading {
        sheen: Some(SheenSlab { weight: 1.0, roughness: 0.45, color: [0.2, 0.9, 1.0] }),
        ..Default::default()
    };
    let (ms0, rs0) = slab_rows_for(std_bare);
    let (ms1, rs1) = slab_rows_for(std_sheen);
    let s_dir_bare = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, retro_sun, 1, &[make_obj(std_bare, ms0)], &rs0, &draws), 32, 32);
    let s_dir_sheen = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, retro_sun, 1, &[make_obj(std_sheen, ms1)], &rs1, &draws), 32, 32);
    let s_spec_bare = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, retro_sun, 3, &[make_obj(std_bare, ms0)], &rs0, &draws), 32, 32);
    let s_spec_sheen = gpu.px(&gpu.render(PipeKind::Model, eye, Vec3::ZERO, retro_sun, 3, &[make_obj(std_sheen, ms1)], &rs1, &draws), 32, 32);
    assert!(
        s_dir_sheen[0] < s_dir_bare[0] * 0.9,
        "sheen slab must attenuate underlying diffuse energy-conservingly: bare={s_dir_bare:?} sheen={s_dir_sheen:?}"
    );
    assert!(
        s_spec_sheen[2] > s_spec_bare[2] * 1.5 && s_spec_sheen[2] > s_spec_sheen[0] * 2.0,
        "cyan sheen slab must add blue-channel grazing Charlie fuzz specular: bare={s_spec_bare:?} sheen={s_spec_sheen:?}"
    );

    // CoatSlab also composes cleanly over Skin on `living_surface`.
    let skin_bare = Shading { family: Family::Skin, weight: 0.8, ..Default::default() };
    let skin_coated = Shading {
        coat: Some(CoatSlab { weight: 1.0, roughness: 0.08, ior: 1.6, tint: None, normal_scale: None }),
        ..skin_bare
    };
    let (ml0, rl0) = slab_rows_for(skin_bare);
    let (ml1, rl1) = slab_rows_for(skin_coated);
    let skin_spec_bare = gpu.px(&gpu.render(PipeKind::Living, eye, Vec3::ZERO, sun, 3, &[make_obj(skin_bare, ml0)], &rl0, &draws), 32, 32);
    let skin_spec_coat = gpu.px(&gpu.render(PipeKind::Living, eye, Vec3::ZERO, sun, 3, &[make_obj(skin_coated, ml1)], &rl1, &draws), 32, 32);
    assert!(
        skin_spec_coat[0] > skin_spec_bare[0] * 1.3,
        "composed coat over skin on living_surface must reflect grazing coat specular: bare={skin_spec_bare:?} coat={skin_spec_coat:?}"
    );
}

#[test]
fn gpu_height_contrast_slope_and_vertex_r_blend_masks_separate_regions() {
    // Two pairs of side-by-side quads:
    //   Pair A (indices 0..12, white vertex color):
    //     Left  [-2..0, -2..2, 0]: upward normal +Y (tests slope/heightSlope top)
    //     Right [ 0..2, -2..2, 0]: horizontal normal +Z (tests vertical wall & height split)
    //   Pair B (indices 12..24, vertex R encoded):
    //     Left  [-2..0, -2..2, 0]: vertex_r = 1.0 (white)
    //     Right [ 0..2, -2..2, 0]: vertex_r = 0.0 (cyan [0, 255, 255, 255], verifying VertexR bypasses albedo tint!)
    let left_white = [
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Y, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(0.0, -2.0, 0.0), Vec3::Y, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(0.0, 2.0, 0.0), Vec3::Y, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Y, vec2(0.0, 1.0)),
    ];
    let right_white = [
        ModelVertex::new(vec3(0.0, -2.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(0.0, 2.0, 0.0), Vec3::Z, vec2(0.0, 1.0)),
    ];
    let mut right_vr0 = right_white;
    for v in &mut right_vr0 {
        v.color = [0, 255, 255, 255]; // vertex R = 0
    }
    let mut verts = Vec::new();
    verts.extend_from_slice(&left_white);
    verts.extend_from_slice(&right_white);
    verts.extend_from_slice(&left_white);
    verts.extend_from_slice(&right_vr0);
    let indices = [
        0u32, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7,
        8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15,
    ];

    // Slot 0: primary RED; Slot 1: relief (AO=1, mask=0.5, height: left=0.05 valley, right=0.95 peak); Slot 2: secondary BLUE.
    let edge = 8u32;
    let n = (edge * edge) as usize;
    let mut red_rgb = vec![0u8; n * 4];
    let mut blue_rgb = vec![0u8; n * 4];
    let mut relief_rgb = vec![0u8; n * 4];
    let mut flat_orm = vec![0u8; n * 4];
    let mask_sqrt_half = (0.5f32.sqrt() * 255.0).round() as u8;
    for y in 0..edge {
        for x in 0..edge {
            let i = ((y * edge + x) * 4) as usize;
            red_rgb[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            blue_rgb[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
            let h_byte = if x < edge / 2 { 13u8 } else { 242u8 }; // 0.05 vs 0.95
            relief_rgb[i..i + 4].copy_from_slice(&[255, mask_sqrt_half, 255, h_byte]);
            flat_orm[i..i + 4].copy_from_slice(&[128, 128, 200, 0]);
        }
    }
    // 2-word link entry for slot 0: relief=1 (+1=2), second=2 (+1=3); word 1: height=0.
    let link0 = [2u32 | (3u32 << 16), 0];
    let Some(gpu) = SubstrateGpu::new(
        &verts,
        &indices,
        edge,
        &[
            LayerUpload { rgb: &red_rgb, orm: &flat_orm },
            LayerUpload { rgb: &relief_rgb, orm: &flat_orm },
            LayerUpload { rgb: &blue_rgb, orm: &flat_orm },
        ],
        &[(0, link0)],
    ) else {
        return;
    };

    let eye = vec3(0.0, 0.0, 4.0);
    let sun = vec3(0.0, 0.5, 0.866).normalize();
    let draws_white = [(0..12u32, 0..1u32)];
    let draws_vr = [(12..24u32, 0..1u32)];

    let render_base = |mask: BlendMask, layer_blend: Option<f32>, draws: &[(Range<u32>, Range<u32>)]| {
        let shading = Shading { blend_mask: Some(mask), ..Default::default() };
        let (meta_hi, rows_buf) = slab_rows_for(shading);
        let flags = pack_material_flags(None, None, None, layer_blend, None);
        let (meta2, meta3, cm2) = pack_material_slots(0, NO_LAYER, 0, meta_hi, 0);
        let inst = Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: Vec4::ONE,
            glow: Vec4::ZERO,
            response: vec4(0.5, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(2001, 0.0), pack_joints_material(0, flags), meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        };
        gpu.render(PipeKind::Deep, eye, Vec3::ZERO, sun, 7, &[inst], &rows_buf, draws)
    };

    // 1. Slope mode: left quad (+Y upward top) -> BLUE; right quad (+Z vertical wall) -> RED.
    let slope_img = render_base(
        BlendMask { mode: BlendMaskMode::Slope, contrast: 0.5, slope_bias: 0.5, slope_sharpness: 0.85, height_bias: 0.0 },
        None,
        &draws_white,
    );
    let top_px = gpu.px(&slope_img, 18, 32);
    let wall_px = gpu.px(&slope_img, 46, 32);
    assert!(
        top_px[2] > 0.9 && top_px[0] < 0.1 && wall_px[0] > 0.9 && wall_px[2] < 0.1,
        "slope blend mask must separate upward top (blue) from vertical wall (red): top={top_px:?} wall={wall_px:?}"
    );
    // Runtime layerBlend = 0.0 clears slope snow/moss cleanly back to primary RED.
    let slope_cleared = render_base(
        BlendMask { mode: BlendMaskMode::Slope, contrast: 0.5, slope_bias: 0.5, slope_sharpness: 0.85, height_bias: 0.0 },
        Some(0.0),
        &draws_white,
    );
    let top_cleared = gpu.px(&slope_cleared, 18, 32);
    assert!(top_cleared[0] > 0.9 && top_cleared[2] < 0.1, "layerBlend=0 must clear slope blend: {top_cleared:?}");

    // 2. Height-contrast mode: on the right quad (u in [0..1]), left strip is valley (BLUE), right strip is peak (RED).
    let height_img = render_base(
        BlendMask { mode: BlendMaskMode::Height, contrast: 0.85, ..Default::default() },
        None,
        &draws_white,
    );
    let valley_px = gpu.px(&height_img, 36, 32); // right quad, u ~ 0.2 -> h = 0.05
    let peak_px = gpu.px(&height_img, 54, 32);   // right quad, u ~ 0.8 -> h = 0.95
    assert!(
        valley_px[2] > 0.85 && peak_px[0] > 0.85,
        "height-contrast blend must fill valleys (blue) before ridges (red): valley={valley_px:?} peak={peak_px:?}"
    );

    // 3. HeightSlope mode: upward valley (left quad u~0.2) -> BLUE, upward peak (left quad u~0.8) -> RED, vertical wall valley (right quad u~0.2) -> RED.
    let hs_img = render_base(
        BlendMask { mode: BlendMaskMode::HeightSlope, contrast: 0.85, slope_bias: 0.5, slope_sharpness: 0.85, height_bias: 0.0 },
        None,
        &draws_white,
    );
    let hs_up_valley = gpu.px(&hs_img, 10, 32);
    let hs_up_peak = gpu.px(&hs_img, 26, 32);
    let hs_wall_valley = gpu.px(&hs_img, 36, 32);
    assert!(
        hs_up_valley[2] > 0.85 && hs_up_peak[0] > 0.85 && hs_wall_valley[0] > 0.85,
        "heightSlope must cover upward valleys while leaving upward peaks and vertical walls bare: up_v={hs_up_valley:?} up_p={hs_up_peak:?} wall_v={hs_wall_valley:?}"
    );

    // 4. VertexR mode: left quad (vertex R = 1) -> BLUE, right quad (vertex R = 0) -> pure RED (not cyan-tinted!).
    let vr_img = render_base(
        BlendMask { mode: BlendMaskMode::VertexR, contrast: 0.8, ..Default::default() },
        None,
        &draws_vr,
    );
    let vr_hi = gpu.px(&vr_img, 18, 32);
    let vr_lo = gpu.px(&vr_img, 46, 32);
    assert!(
        vr_hi[2] > 0.85 && vr_lo[0] > 0.85 && vr_lo[1] < 0.05,
        "vertexR blend must select secondary on R=1 and untinted primary red on R=0: hi={vr_hi:?} lo={vr_lo:?}"
    );
}

#[test]
fn gpu_self_shadowed_steep_pom_and_normal_aligned_micro_displacement() {
    // Part A: Self-shadowed steep POM on a 1 m stone-tile quad with a recessed
    // trench (left half, h=0.02) beside a steep 6 cm ridge wall (right half, h=1.0).
    let verts = [
        ModelVertex::new(vec3(-0.5, -0.5, 0.0), Vec3::Z, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(0.5, -0.5, 0.0), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(0.5, 0.5, 0.0), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(-0.5, 0.5, 0.0), Vec3::Z, vec2(0.0, 1.0)),
    ];
    let indices = [0u32, 1, 2, 0, 2, 3];

    let edge = 64u32;
    let n = (edge * edge) as usize;
    let mut albedo_rgb = vec![200u8; n * 4];
    let mut relief_rgb = vec![0u8; n * 4];
    let mut flat_orm = vec![0u8; n * 4];
    for y in 0..edge {
        for x in 0..edge {
            let i = ((y * edge + x) * 4) as usize;
            albedo_rgb[i + 3] = 255;
            // Raised ridge on x in [32..64) (height = 1.0), recessed trench on x in [0..32) (height = 0.02).
            let h_byte = if x >= edge / 2 { 255u8 } else { 5u8 };
            relief_rgb[i..i + 4].copy_from_slice(&[255, 0, 255, h_byte]);
            flat_orm[i..i + 4].copy_from_slice(&[128, 128, 200, 0]);
        }
    }
    // Relief slot 1 (+1 = 2), height = 0.06 m (240 steps of 0.25 mm) -> crisp relief self-shadowing.
    let link0 = [2u32, 240u32];
    let Some(gpu) = SubstrateGpu::new(
        &verts,
        &indices,
        edge,
        &[
            LayerUpload { rgb: &albedo_rgb, orm: &flat_orm },
            LayerUpload { rgb: &relief_rgb, orm: &flat_orm },
        ],
        &[(0, link0)],
    ) else {
        return;
    };

    let (meta2, meta3, cm2) = pack_material_slots(0, NO_LAYER, 0, 0, 0);
    let inst = Object {
        current: rows(Mat4::IDENTITY),
        previous: rows(Mat4::IDENTITY),
        tint: Vec4::ONE,
        glow: Vec4::ZERO,
        response: vec4(0.6, 0.0, 1.0, 0.0),
        meta: [pack_tag_wetness(2001, 0.0), 0, meta2, meta3],
        uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
        custom_mat: [0, 0, cm2, 0],
    };
    let eye = vec3(0.0, 0.0, 0.85);
    let draws = [(0..6u32, 0..1u32)];
    let zero_rows = [[0u32; 4]; 2];

    // Oblique sun from +X shining across the right ridge into the trench.
    let oblique_sun = vec3(0.92, 0.0, 0.39).normalize();
    let shade_oblique = gpu.render(PipeKind::Deep, eye, Vec3::ZERO, oblique_sun, 6, &[inst], &zero_rows, &draws);
    // Check no NaNs anywhere on the rendered image.
    assert!(shade_oblique.iter().all(|px| px.iter().all(|c| c.is_finite())));
    // Pixel right inside the trench beside the ridge (u slightly < 0.5) is deeply self-shadowed;
    // pixel on the raised plateau (u ~ 0.75) stays unshadowed (~1.0).
    let trench_shade = (22..32).map(|x| gpu.px(&shade_oblique, x, 32)[0]).fold(1.0f32, f32::min);
    let plateau_shade = gpu.px(&shade_oblique, 46, 32)[0];
    assert!(
        trench_shade < 0.45 && plateau_shade > 0.95,
        "oblique sun steep POM must self-shadow recessed trench beside ridge: trench_min={trench_shade} plateau={plateau_shade}"
    );

    // Oblique camera view (exercises full steep POM view-ray march + binary refinement + horizon shadow).
    let oblique_eye = vec3(-0.45, 0.0, 0.72);
    let shade_angled = gpu.render(PipeKind::Deep, oblique_eye, Vec3::ZERO, oblique_sun, 6, &[inst], &zero_rows, &draws);
    assert!(shade_angled.iter().all(|px| px.iter().all(|c| c.is_finite())));
    let angled_trench = (16..34).map(|x| gpu.px(&shade_angled, x, 32)[0]).fold(1.0f32, f32::min);
    assert!(
        angled_trench < 0.45,
        "angled view steep POM must also self-shadow recessed trench: angled_trench={angled_trench}"
    );

    // Overhead sun (+Z): trench is directly lit without false self-shadowing.
    let overhead_sun = vec3(0.0, 0.0, 1.0);
    let shade_overhead = gpu.render(PipeKind::Deep, eye, Vec3::ZERO, overhead_sun, 6, &[inst], &zero_rows, &draws);
    let trench_overhead = gpu.px(&shade_overhead, 29, 32)[0];
    assert!(
        trench_overhead > 0.9,
        "overhead sun must not falsely self-shadow recessed trench: {trench_overhead}"
    );

    // Part B: Opt-in normal-aligned micro-displacement moves world position, passes Equal
    // depth prepass cleanly, and shifts shadow map depth identically.
    let mut sub_verts = Vec::new();
    let mut sub_indices = Vec::new();
    let grid = 8u32;
    for gy in 0..=grid {
        for gx in 0..=grid {
            let u = gx as f32 / grid as f32;
            let v = gy as f32 / grid as f32;
            sub_verts.push(ModelVertex::new(vec3(u * 4.0 - 2.0, v * 4.0 - 2.0, 0.0), Vec3::Z, vec2(u, v)));
        }
    }
    for gy in 0..grid {
        for gx in 0..grid {
            let a = gy * (grid + 1) + gx;
            let b = a + 1;
            let c = a + grid + 1;
            let d = c + 1;
            sub_indices.extend([a, b, d, a, d, c]);
        }
    }
    let Some(disp_gpu) = SubstrateGpu::new(
        &sub_verts,
        &sub_indices,
        2,
        &[LayerUpload { rgb: &[255u8; 16], orm: &[128, 128, 200, 0].repeat(4) }],
        &[],
    ) else {
        return;
    };
    let sub_draws = [(0..sub_indices.len() as u32, 0..1u32)];
    let flat_shading = Shading::default();
    let disp_shading = Shading {
        displacement_scale: Some(0.18),
        displacement_frequency: Some(2.0),
        ..Default::default()
    };
    let (mf, rf) = slab_rows_for(flat_shading);
    let (md, rd) = slab_rows_for(disp_shading);
    let mk_disp_obj = |m_hi: u32| {
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, 0, m_hi, 0);
        Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: Vec4::ONE,
            glow: Vec4::ZERO,
            response: vec4(0.6, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(2001, 0.0), 0, meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        }
    };

    // Debug mode 9 outputs `v.p + 96.0`. Because color_pipe uses `Equal` depth compare
    // against `visual_depth`, non-black output also proves depth prepass matches bit-for-bit!
    let pos_flat = disp_gpu.px(&disp_gpu.render(PipeKind::Model, vec3(0.0, 0.0, 4.0), Vec3::ZERO, Vec3::Z, 9, &[mk_disp_obj(mf)], &rf, &sub_draws), 32, 32);
    let pos_disp = disp_gpu.px(&disp_gpu.render(PipeKind::Model, vec3(0.0, 0.0, 4.0), Vec3::ZERO, Vec3::Z, 9, &[mk_disp_obj(md)], &rd, &sub_draws), 32, 32);
    let z_flat = pos_flat[2] - 96.0;
    let z_disp = pos_disp[2] - 96.0;
    assert!(
        z_flat.abs() < 0.01 && z_disp > 0.04,
        "normal-aligned micro-displacement must offset surface along +Z and match Equal depth prepass: z_flat={z_flat} z_disp={z_disp}"
    );

    // Shadow depth (Forward-Z from +Z) must move closer (smaller Z) for the displaced surface!
    let shadow_flat = disp_gpu.render_shadow_center(&[mk_disp_obj(mf)], &rf, &sub_draws);
    let shadow_disp = disp_gpu.render_shadow_center(&[mk_disp_obj(md)], &rd, &sub_draws);
    assert!(
        shadow_disp < shadow_flat - 0.004,
        "displaced silhouette must shift shadow map depth closer to light: flat={shadow_flat} disp={shadow_disp}"
    );
}
