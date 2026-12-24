//! Unit and real Metal GPU verification for dynamic per-instance material overrides.
use super::*;
use std::collections::BTreeMap;
use world::{MaterialOverride, Presentation};

fn two_piece_catalog_and_stream(
    hands_tex: Option<u32>,
    cloth_tex: Option<u32>,
    viewmodel: bool,
) -> (Project, Manifest, Stream) {
    let mut stream = Stream::default();
    // Piece 0 ("hands"): left half quad in XY plane [-2..0, -2..2, 0] facing +Z.
    let v0 = stream.vertices.len() as u32;
    stream.vertices.extend([
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0.1, 0.1)),
        ModelVertex::new(vec3(0.0, -2.0, 0.0), Vec3::Z, vec2(0.3, 0.1)),
        ModelVertex::new(vec3(0.0, 2.0, 0.0), Vec3::Z, vec2(0.3, 0.3)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0.1, 0.3)),
    ]);
    let first0 = stream.indices.len() as u32;
    stream
        .indices
        .extend([v0, v0 + 1, v0 + 2, v0, v0 + 2, v0 + 3]);
    let mut hands = Piece::measure(&stream, first0 as usize).unwrap();
    hands.material = Finish {
        color: [0.5, 0.5, 0.5, 1.0],
        roughness: 0.85,
        metallic: 0.0,
        texture: hands_tex,
        ..Default::default()
    };
    hands.material_name = Some("hands".into());

    // Piece 1 ("cloth"): right half quad in XY plane [0..2, -2..2, 0] facing +Z.
    let v1 = stream.vertices.len() as u32;
    stream.vertices.extend([
        ModelVertex::new(vec3(0.0, -2.0, 0.0), Vec3::Z, vec2(0.1, 0.1)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(0.3, 0.1)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(0.3, 0.3)),
        ModelVertex::new(vec3(0.0, 2.0, 0.0), Vec3::Z, vec2(0.1, 0.3)),
    ]);
    let first1 = stream.indices.len() as u32;
    stream
        .indices
        .extend([v1, v1 + 1, v1 + 2, v1, v1 + 2, v1 + 3]);
    let mut cloth = Piece::measure(&stream, first1 as usize).unwrap();
    cloth.material = Finish {
        color: [0.5, 0.5, 0.5, 1.0],
        roughness: 0.85,
        metallic: 0.0,
        texture: cloth_tex,
        ..Default::default()
    };
    cloth.material_name = Some("cloth".into());

    let mut manifest = Manifest::default();
    if let Some(slot) = hands_tex.or(cloth_tex) {
        manifest.materials.push(material::Layer {
            id: "quad-albedo".into(),
            slot,
            flags: material::MODEL,
            ..Default::default()
        });
    }
    manifest.visuals.models.push(Model {
        source: "hero".into(),
        pieces: vec![hands, cloth],
        ..Default::default()
    });
    manifest.visuals.slots.push(0);

    let mut p = world::fixtures::example();
    p.assets.insert(
        "hero".into(),
        serde_json::from_value(json!({
            "format": "model",
            "digest": "abc",
            "source": "hero.glb",
            "license": "fixture"
        }))
        .unwrap(),
    );
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [{
            "id": "hero",
            "name": "Hero",
            "components": {
                "Transform": {"translation": [0, 0, 0]},
                "Driver": {},
                "Visual": {"kind": "model", "asset": "hero", "viewmodel": viewmodel}
            }
        }]
    }))
    .unwrap();
    (p, manifest, stream)
}

fn front_camera() -> crate::rig::View {
    let eye = vec3(0.0, 0.0, 4.0);
    let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
    let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
    crate::rig::View {
        eye,
        clip: proj * view,
        px: 64.0,
        compact: false,
    }
}

#[test]
fn object_layout_is_192_bytes_and_override_priority_merges_cleanly() {
    assert_eq!(std::mem::size_of::<Object>(), 192);

    let mut map = BTreeMap::new();
    map.insert(
        "*".into(),
        MaterialOverride {
            wetness: Some(0.3),
            roughness: Some(0.7),
            metallic: Some(0.1),
            ..Default::default()
        },
    );
    map.insert(
        "0".into(),
        MaterialOverride {
            roughness: Some(0.4),
            uv_offset: Some([0.2, 0.3]),
            ..Default::default()
        },
    );
    map.insert(
        "hands".into(),
        MaterialOverride {
            tint: Some([0.9, 0.1, 0.1]),
            wetness: Some(0.95),
            ..Default::default()
        },
    );

    // Piece 0 ("hands"): "*" -> "0" -> "hands"
    let r0 = resolve_material_override(&map, 0, Some("hands")).unwrap();
    assert_eq!(r0.tint, Some([0.9, 0.1, 0.1]));
    assert_eq!(r0.wetness, Some(0.95));
    assert_eq!(r0.roughness, Some(0.4));
    assert_eq!(r0.metallic, Some(0.1));
    assert_eq!(r0.uv_offset, Some([0.2, 0.3]));

    // Piece 1 ("cloth"): only "*" matches
    let r1 = resolve_material_override(&map, 1, Some("cloth")).unwrap();
    assert_eq!(r1.tint, None);
    assert_eq!(r1.wetness, Some(0.3));
    assert_eq!(r1.roughness, Some(0.7));
    assert_eq!(r1.metallic, Some(0.1));
    assert_eq!(r1.uv_offset, None);
}

#[test]
fn planner_extract_applies_independent_piece_overrides_opacity_routing_and_viewmodel() {
    // 1. World actor: override only "hands", route "cloth" to transparent via opacity < 1.
    let (p, manifest, mut stream) = two_piece_catalog_and_stream(None, None, false);
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();

    let mut materials = BTreeMap::new();
    materials.insert(
        "hands".into(),
        MaterialOverride {
            tint: Some([0.8, 0.2, 0.1]),
            emission_color: Some([0.0, 0.5, 1.0]),
            emission: Some(2.0),
            roughness: Some(0.25),
            metallic: Some(0.6),
            wetness: Some(0.9),
            uv_offset: Some([0.25, -0.5]),
            uv_scale: Some([2.0, 3.0]),
            ..Default::default()
        },
    );
    materials.insert(
        "cloth".into(),
        MaterialOverride {
            opacity: Some(0.5),
            ..Default::default()
        },
    );
    let pose = Presentation {
        materials,
        ..Default::default()
    };

    plan.extract(
        &manifest.visuals,
        &front_camera(),
        0.0,
        true,
        false,
        32,
        None,
        |id| (id == "hero").then(|| pose.clone()),
    );

    assert_eq!(plan.opaque.draws.len(), 1, "hands must stay opaque");
    assert_eq!(plan.transparent.draws.len(), 1, "cloth with opacity 0.5 must route to transparent");

    let hands_obj = plan.instances[plan.opaque.draws[0].instances.start as usize];
    let cloth_obj = plan.instances[plan.transparent.draws[0].instances.start as usize];

    assert!((hands_obj.tint - vec4(0.4, 0.1, 0.05, 1.0)).length() < 1e-5);
    assert!((hands_obj.glow - vec4(0.0, 1.0, 2.0, 0.0)).length() < 1e-5);
    assert!((hands_obj.response.x - 0.25).abs() < 1e-5);
    assert!((hands_obj.response.y - 0.6).abs() < 1e-5);
    assert_eq!(hands_obj.uv_xform, vec4(2.0, 3.0, 0.25, -0.5));
    let hands_wet_byte = 1.0 - (hands_obj.meta[0] >> 24) as f32 / 255.0;
    assert!((hands_wet_byte - 0.9).abs() < 0.01, "hands wetness packed in meta[0]: {hands_wet_byte}");
    let hands_flags = hands_obj.meta[1] >> 20;
    assert_ne!(hands_flags & MAT_WETNESS_DIRECT, 0, "per-slot wetness defaults to direct wetness");
    assert_ne!(hands_flags & MAT_ROUGH_OVERRIDE, 0, "per-slot roughness sets rough override flag");
    assert_ne!(hands_flags & MAT_METAL_OVERRIDE, 0, "per-slot metallic sets metal override flag");

    // Cloth kept base tint, roughness, metallic, uv_xform, and default non-direct wetness flags.
    assert!((cloth_obj.tint - vec4(0.5, 0.5, 0.5, 0.5)).length() < 1e-5);
    assert_eq!(cloth_obj.glow, Vec4::ZERO);
    assert!((cloth_obj.response.x - 0.85).abs() < 1e-5);
    assert!((cloth_obj.response.y - 0.0).abs() < 1e-5);
    assert_eq!(cloth_obj.uv_xform, vec4(1.0, 1.0, 0.0, 0.0));
    assert_eq!(cloth_obj.meta[1] >> 20, 0);

    // 2. Viewmodel actor: hands stay in viewmodel_opaque, cloth with opacity 0.5 routes to viewmodel_transparent.
    let (vp, vmanifest, mut vstream) = two_piece_catalog_and_stream(None, None, true);
    let mut vplan = Planner::new(&vp, &vmanifest, &mut vstream).unwrap();
    vplan.extract(
        &vmanifest.visuals,
        &front_camera(),
        0.0,
        true,
        false,
        32,
        None,
        |id| (id == "hero").then(|| pose.clone()),
    );
    assert_eq!(vplan.viewmodel_opaque.draws.len(), 1);
    assert_eq!(vplan.viewmodel_transparent.draws.len(), 1);
    let vm_hands = vplan.instances[vplan.viewmodel_opaque.draws[0].instances.start as usize];
    assert_ne!((vm_hands.meta[1] >> 20) & MAT_WETNESS_DIRECT, 0);
    assert_eq!(vm_hands.uv_xform, vec4(2.0, 3.0, 0.25, -0.5));
}

struct GpuHarness {
    d: wgpu::Device,
    q: wgpu::Queue,
    size: u32,
    depth_pipe: wgpu::RenderPipeline,
    color_pipe: wgpu::RenderPipeline,
    color_tex: wgpu::Texture,
    motion_tex: wgpu::Texture,
    depth_tex: wgpu::Texture,
    frame_buf: wgpu::Buffer,
    vbuf: wgpu::Buffer,
    ibuf: wgpu::Buffer,
    idx_buf: wgpu::Buffer,
    inst_ids: wgpu::Buffer,
    bind_depth: wgpu::BindGroup,
    bind_color: wgpu::BindGroup,
}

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

impl GpuHarness {
    fn new(
        vertices: &[ModelVertex],
        indices: &[u32],
        quadrant_texture: bool,
    ) -> Option<Self> {
        use crate::gpu::{buf, empty, group, sample, tex, upload};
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
        let (d, q) = wait_gpu(
            None,
            adapter.request_device(&w::DeviceDescriptor {
                label: Some("material override GPU test"),
                ..Default::default()
            }),
        )
        .ok()?;

        let size = 64u32;
        let src = crate::materials::link_virtual(
            crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
            false,
        );
        let linked = crate::gpu::shader_source::link(&src, true);
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("mat override test"),
            source: w::ShaderSource::Wgsl(linked.into()),
        });
        let formats = [w::TextureFormat::Rgba32Float, w::TextureFormat::Rgba16Float];
        let depth_pipe = crate::gpu::raster(&d, &module, "visual_depth", Some("solid_depth"), &formats, true);
        let color_pipe = crate::gpu::forward_surface(
            &d,
            &module,
            "visual",
            "model_surface",
            &formats,
            crate::gpu::ForwardFeatures::default(),
        );

        let color_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("mo color"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba32Float,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let motion_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("mo motion"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba16Float,
            usage: w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let depth_tex = d.create_texture(&w::TextureDescriptor {
            label: Some("mo depth"),
            size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: crate::gpu::DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });

        let make_tex = |format: w::TextureFormat, layers: u32, data: Option<&[u8]>| {
            let t = d.create_texture(&w::TextureDescriptor {
                label: Some("mo dummy"),
                size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            if let Some(px) = data {
                for l in 0..layers {
                    q.write_texture(
                        w::TexelCopyTextureInfo {
                            texture: &t,
                            mip_level: 0,
                            origin: w::Origin3d { x: 0, y: 0, z: l },
                            aspect: w::TextureAspect::All,
                        },
                        px,
                        w::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(4),
                            rows_per_image: Some(1),
                        },
                        w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                    );
                }
            }
            t.create_view(&w::TextureViewDescriptor {
                dimension: Some(if layers > 1 {
                    w::TextureViewDimension::D2Array
                } else {
                    w::TextureViewDimension::D2
                }),
                ..Default::default()
            })
        };

        let sun_pair = make_tex(w::TextureFormat::Depth32Float, 4, None);
        let sun_distant = make_tex(w::TextureFormat::Depth32Float, 2, None);
        let local_depth = make_tex(w::TextureFormat::Depth32Float, 2, None);
        let white = [255u8, 255, 255, 255];
        let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
        let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&[64, 96, 140, 255]));
        let local_rad = d
            .create_texture(&w::TextureDescriptor {
                label: Some("local_rad_cube"),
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
        let light_profiles = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
        let cloud_shadow = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));

        // Optional 4-quadrant 8x8 color texture in layer 0:
        //   u < 0.5, v < 0.5 => RED    (255, 0, 0)
        //   u >= 0.5, v < 0.5 => GREEN (0, 255, 0)
        //   u < 0.5, v >= 0.5 => BLUE  (0, 0, 255)
        //   u >= 0.5, v >= 0.5 => YELLOW (255, 255, 0)
        let (mat_rgb, mat_orm, surfaces_buf) = if quadrant_texture {
            let edge = 8u32;
            let mut rgb_px = vec![0u8; (edge * edge * 4) as usize];
            let mut orm_px = vec![0u8; (edge * edge * 4) as usize];
            for y in 0..edge {
                for x in 0..edge {
                    let i = ((y * edge + x) * 4) as usize;
                    let color = match (x >= edge / 2, y >= edge / 2) {
                        (false, false) => [255, 0, 0, 255],
                        (true, false) => [0, 255, 0, 255],
                        (false, true) => [0, 0, 255, 255],
                        (true, true) => [255, 255, 0, 255],
                    };
                    rgb_px[i..i + 4].copy_from_slice(&color);
                    // Neutral normal (128, 128), roughness = 1.0 (255), metallic = 1.0 (255).
                    orm_px[i..i + 4].copy_from_slice(&[128, 128, 255, 255]);
                }
            }
            let make_arr = |px: &[u8]| {
                let t = d.create_texture(&w::TextureDescriptor {
                    label: Some("mo quad arr"),
                    size: w::Extent3d { width: edge, height: edge, depth_or_array_layers: 2 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: w::TextureDimension::D2,
                    format: w::TextureFormat::Rgba8Unorm,
                    usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                });
                for l in 0..2 {
                    q.write_texture(
                        w::TexelCopyTextureInfo {
                            texture: &t,
                            mip_level: 0,
                            origin: w::Origin3d { x: 0, y: 0, z: l },
                            aspect: w::TextureAspect::All,
                        },
                        px,
                        w::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(edge * 4),
                            rows_per_image: Some(edge),
                        },
                        w::Extent3d { width: edge, height: edge, depth_or_array_layers: 1 },
                    );
                }
                t.create_view(&w::TextureViewDescriptor {
                    dimension: Some(w::TextureViewDimension::D2Array),
                    ..Default::default()
                })
            };
            let mut layers = vec![[0.0f32; 4]; art::material::MAX_LAYERS];
            // Layer 0 loaded: x > 0 (loaded), y = min mip 0, z = flags 0, w = edge.
            layers[0] = [1.0, 0.0, 0.0, edge as f32];
            (
                make_arr(&rgb_px),
                make_arr(&orm_px),
                upload(&d, "surfaces", B::UNIFORM, &layers),
            )
        } else {
            (
                make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white)),
                make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&[128, 128, 255, 255])),
                empty(&d, "surfaces", B::UNIFORM, art::material::MAX_LAYERS * 16),
            )
        };

        let tile_sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Nearest,
            min_filter: w::FilterMode::Nearest,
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

        let storage_zero = |bytes: usize| empty(&d, "zero storage", B::STORAGE, bytes);
        let uniform_zero = |bytes: usize| empty(&d, "zero uniform", B::UNIFORM, bytes);
        let probes_buf = storage_zero(256);
        let lights_buf = storage_zero(256);
        let clusters_buf = storage_zero(256);
        let nodes_buf = storage_zero(256);
        let joints_buf = upload(
            &d,
            "joints",
            B::STORAGE,
            &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }],
        );
        let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
        let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
        let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
        let frame_buf = empty(
            &d,
            "frame",
            B::UNIFORM | B::COPY_DST,
            std::mem::size_of::<crate::lighting::Frame>(),
        );

        let vbuf = upload(&d, "mo verts", B::VERTEX, vertices);
        let idx_buf = upload(&d, "mo indices", B::INDEX, indices);
        let ibuf = empty(
            &d,
            "mo inst",
            B::STORAGE | B::COPY_DST,
            std::mem::size_of::<Object>() * 8,
        );
        let inst_ids = upload(&d, "mo inst ids", B::VERTEX, &[0u32, 1, 2, 3, 4, 5, 6, 7]);

        let bind_depth = group(
            &d,
            &depth_pipe,
            &[buf(0, &frame_buf), buf(14, &joints_buf), buf(15, &ibuf), buf(26, &deltas_buf)],
        );
        let bind_color = group(
            &d,
            &color_pipe,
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
                buf(26, &deltas_buf),
            ],
        );

        Some(Self {
            d,
            q,
            size,
            depth_pipe,
            color_pipe,
            color_tex,
            motion_tex,
            depth_tex,
            frame_buf,
            vbuf,
            ibuf,
            idx_buf,
            inst_ids,
            bind_depth,
            bind_color,
        })
    }

    fn render(
        &self,
        storm_wetness: f32,
        debug_mode: u32,
        instances: &[Object],
        draws: &[(Range<u32>, Range<u32>)],
    ) -> Vec<[f32; 4]> {
        use crate::gpu::empty;
        use std::sync::{Arc, Mutex};
        use std::task::Poll;
        use wgpu as w;

        let eye = vec3(0.0, 0.0, 4.0);
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let proj = crate::lens::perspective_reverse_z(std::f32::consts::FRAC_PI_3, 1.0, 0.1, 100.0);
        let clip = proj * view;

        let mut fr = crate::lighting::Frame::default();
        fr.clip = clip;
        fr.previous = clip;
        fr.eye = eye.extend(0.0);
        fr.view = vec4(0., 0., -1., 0.);
        fr.screen = vec4(self.size as f32, self.size as f32, 1.0, 0.0);
        fr.lens = vec4(self.size as f32, 0.1, 100.0, 1.0);
        let sun_dir = vec3(0.15, 0.15, 0.977).normalize();
        fr.sun = sun_dir.extend(1.0);
        fr.direct = vec4(6.0, 6.0, 6.0, 1.0);
        fr.zenith = vec4(0.25, 0.3, 0.4, 1.0);
        fr.sky = vec4(1.0, 0.0, 0.0, 0.0);
        fr.storm = vec4(0.0, 0.0, storm_wetness, 0.0);
        fr.settings = [0, 0, debug_mode, 0];
        fr.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        fr.dims0 = [2, 2, 2, 0];
        self.q.write_buffer(&self.frame_buf, 0, bytemuck::bytes_of(&fr));
        self.q.write_buffer(&self.ibuf, 0, bytemuck::cast_slice(instances));

        let color_view = self.color_tex.create_view(&Default::default());
        let motion_view = self.motion_tex.create_view(&Default::default());
        let depth_view = self.depth_tex.create_view(&Default::default());
        let mut enc = self.d.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("mo depth"),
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
            pass.set_vertex_buffer(0, self.vbuf.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("mo color"),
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
            pass.set_pipeline(&self.color_pipe);
            pass.set_bind_group(0, &self.bind_color, &[]);
            pass.set_vertex_buffer(0, self.vbuf.slice(..));
            pass.set_vertex_buffer(1, self.inst_ids.slice(..));
            pass.set_index_buffer(self.idx_buf.slice(..), w::IndexFormat::Uint32);
            for (idx, inst) in draws {
                pass.draw_indexed(idx.clone(), 0, inst.clone());
            }
        }

        let row_bytes = (self.size * 16).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(
            &self.d,
            "mo readback",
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
            let row: &[[f32; 4]] = bytemuck::cast_slice(
                &data[y * row_bytes as usize..y * row_bytes as usize + self.size as usize * 16],
            );
            pixels.extend_from_slice(row);
        }
        drop(data);
        staging.unmap();
        pixels
    }

    fn pixel(&self, pixels: &[[f32; 4]], x: u32, y: u32) -> [f32; 4] {
        pixels[(y * self.size + x) as usize]
    }
}

#[test]
fn gpu_per_piece_overrides_isolate_hands_from_cloth_on_single_actor() {
    let (p, manifest, mut stream) = two_piece_catalog_and_stream(None, None, false);
    let Some(gpu) = GpuHarness::new(&stream.vertices, &stream.indices, false) else {
        return;
    };
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();

    let extract_and_render = |plan: &mut Planner, pose: &Presentation, debug_mode: u32| {
        plan.extract(
            &manifest.visuals,
            &front_camera(),
            0.0,
            true,
            false,
            32,
            None,
            |id| (id == "hero").then(|| pose.clone()),
        );
        let draws: Vec<_> = plan
            .opaque
            .draws
            .iter()
            .map(|d| (d.indices.clone(), d.instances.clone()))
            .collect();
        gpu.render(0.0, debug_mode, &plan.instances, &draws)
    };

    // Sample points well inside piece 0 ("hands", left half) and piece 1 ("cloth", right half).
    let (lx, rx, cy) = (gpu.size / 4, (gpu.size * 3) / 4, gpu.size / 2);

    // 1. Baseline with no overrides: left ("hands") and right ("cloth") render identical grey.
    let base_pose = Presentation::default();
    let base_albedo = extract_and_render(&mut plan, &base_pose, 7);
    let base_lit = extract_and_render(&mut plan, &base_pose, 0);
    let base_rm = extract_and_render(&mut plan, &base_pose, 15);
    let base_hands_a = gpu.pixel(&base_albedo, lx, cy);
    let base_cloth_a = gpu.pixel(&base_albedo, rx, cy);
    let base_cloth_lit = gpu.pixel(&base_lit, rx, cy);
    let base_cloth_rm = gpu.pixel(&base_rm, rx, cy);
    assert!((base_hands_a[0] - 0.5).abs() < 1e-4, "baseline hands albedo {base_hands_a:?}");
    assert!((base_cloth_a[0] - 0.5).abs() < 1e-4, "baseline cloth albedo {base_cloth_a:?}");

    // 2. Apply bloody/wet/glossy/glowing runtime override to "hands" ONLY.
    let mut mats = BTreeMap::new();
    mats.insert(
        "hands".into(),
        MaterialOverride {
            tint: Some([1.0, 0.1, 0.1]),
            emission_color: Some([0.0, 0.6, 0.1]),
            emission: Some(2.0),
            roughness: Some(0.2),
            metallic: Some(0.4),
            wetness: Some(0.9),
            ..Default::default()
        },
    );
    let mod_pose = Presentation {
        materials: mats,
        ..Default::default()
    };

    let mod_albedo = extract_and_render(&mut plan, &mod_pose, 7);
    let mod_glow = extract_and_render(&mut plan, &mod_pose, 10);
    let mod_rm = extract_and_render(&mut plan, &mod_pose, 15);
    let mod_lit = extract_and_render(&mut plan, &mod_pose, 0);

    let hands_a = gpu.pixel(&mod_albedo, lx, cy);
    let cloth_a = gpu.pixel(&mod_albedo, rx, cy);
    let hands_g = gpu.pixel(&mod_glow, lx, cy);
    let cloth_g = gpu.pixel(&mod_glow, rx, cy);
    let hands_rm = gpu.pixel(&mod_rm, lx, cy);
    let cloth_rm = gpu.pixel(&mod_rm, rx, cy);
    let hands_lit = gpu.pixel(&mod_lit, lx, cy);
    let cloth_lit = gpu.pixel(&mod_lit, rx, cy);

    // Hands: red-tinted AND darkened by wetness 0.9: 0.5 * 1.0 * (1 - 0.19*0.9) = 0.4145, green = 0.5 * 0.1 * 0.829 = 0.04145.
    assert!((hands_a[0] - 0.5 * (1.0 - 0.19 * 0.9)).abs() < 2e-3, "hands albedo R {hands_a:?}");
    assert!(hands_a[0] > hands_a[1] * 8.0, "hands should be strongly red-tinted: {hands_a:?}");
    // Hands glow channel: emission_color * emission = (0.0, 1.2, 0.2).
    assert!((hands_g[1] - 1.2).abs() < 2e-3 && (hands_g[2] - 0.2).abs() < 2e-3, "hands glow {hands_g:?}");
    // Hands metallic = 0.4, roughness < cloth roughness (overridden to 0.2 then further smoothed by wetness).
    assert!((hands_rm[1] - 0.4).abs() < 0.01, "hands metallic {hands_rm:?}");
    assert!(hands_rm[0] < 0.2, "hands wet+low roughness {hands_rm:?}");
    assert!((hands_lit[1] - cloth_lit[1]).abs() > 0.3, "hands final lit must visibly differ: {hands_lit:?} vs {cloth_lit:?}");

    // Sibling piece ("cloth") MUST remain completely unaffected in every channel!
    assert!((cloth_a[0] - base_cloth_a[0]).abs() < 1e-5 && (cloth_a[1] - base_cloth_a[1]).abs() < 1e-5, "cloth albedo drifted: {cloth_a:?}");
    assert!(cloth_g[0].abs() < 1e-5 && cloth_g[1].abs() < 1e-5 && cloth_g[2].abs() < 1e-5, "cloth glow must be 0: {cloth_g:?}");
    assert!((cloth_rm[0] - base_cloth_rm[0]).abs() < 1e-5 && (cloth_rm[1] - base_cloth_rm[1]).abs() < 1e-5, "cloth rough/metal drifted: {cloth_rm:?}");
    assert!((cloth_lit[0] - base_cloth_lit[0]).abs() < 1e-5 && (cloth_lit[1] - base_cloth_lit[1]).abs() < 1e-5, "cloth final lit drifted: {cloth_lit:?}");
}

#[test]
fn gpu_dynamic_wetness_darkens_and_boosts_specular_in_dry_room_and_dries_in_rain() {
    let verts = [
        ModelVertex::new(vec3(-2.0, -2.0, 0.0), Vec3::Z, vec2(0.0, 0.0)),
        ModelVertex::new(vec3(2.0, -2.0, 0.0), Vec3::Z, vec2(1.0, 0.0)),
        ModelVertex::new(vec3(2.0, 2.0, 0.0), Vec3::Z, vec2(1.0, 1.0)),
        ModelVertex::new(vec3(-2.0, 2.0, 0.0), Vec3::Z, vec2(0.0, 1.0)),
    ];
    let indices = [0u32, 1, 2, 0, 2, 3];
    let Some(gpu) = GpuHarness::new(&verts, &indices, false) else {
        return;
    };
    let mid = gpu.size / 2;
    let render_center = |storm_wetness: f32, dynamic_wetness: f32, debug_mode: u32| -> [f32; 4] {
        let (wet_val, mat_flags) = if dynamic_wetness >= 0.0 {
            (dynamic_wetness, pack_material_flags(None, None, Some(true), None, None))
        } else {
            (1.0, 0)
        };
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, 0, 0, 0);
        let inst = Object {
            current: rows(Mat4::IDENTITY),
            previous: rows(Mat4::IDENTITY),
            tint: vec4(0.5, 0.5, 0.5, 1.0),
            glow: Vec4::ZERO,
            response: vec4(0.92, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(2010, wet_val), pack_joints_material(0, mat_flags), meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        };
        let px = gpu.render(storm_wetness, debug_mode, &[inst], &[(0..6, 0..1)]);
        gpu.pixel(&px, mid, mid)
    };

    // 1. Completely dry scene (f.storm.z == 0.0): dynamic wetness 0.9 darkens albedo and spikes specular.
    let dry_base = render_center(0.0, -1.0, 7);
    let wet_indoor_base = render_center(0.0, 0.9, 7);
    let dry_spec = render_center(0.0, -1.0, 3);
    let wet_indoor_spec = render_center(0.0, 0.9, 3);

    assert!((dry_base[0] - 0.5).abs() < 1e-4, "dry base {dry_base:?}");
    assert!(
        (wet_indoor_base[0] - 0.5 * (1.0 - 0.19 * 0.9)).abs() < 2e-3,
        "indoor dynamic wetness darkening mismatch: {wet_indoor_base:?}"
    );
    assert!(
        wet_indoor_spec[0] > dry_spec[0] * 3.0,
        "indoor dynamic wetness must spike specular sheen: dry={} wet={}",
        dry_spec[0],
        wet_indoor_spec[0]
    );

    // 2. Heavy rain (f.storm.z == 0.9): dynamic wetness 0.0 dries the surface back to exact dry room output.
    let rain_natural_base = render_center(0.9, -1.0, 7);
    let rain_dried_base = render_center(0.9, 0.0, 7);
    let rain_dried_spec = render_center(0.9, 0.0, 3);
    assert!(
        (rain_natural_base[0] - wet_indoor_base[0]).abs() < 1e-3,
        "natural rain 0.9 and dynamic wetness 0.9 must agree: {rain_natural_base:?} vs {wet_indoor_base:?}"
    );
    assert!(
        (rain_dried_base[0] - dry_base[0]).abs() < 1e-5,
        "dynamic wetness 0.0 in rain must match dry base: {rain_dried_base:?} vs {dry_base:?}"
    );
    assert!(
        (rain_dried_spec[0] - dry_spec[0]).abs() < 1e-5,
        "dynamic wetness 0.0 in rain must match dry spec: {rain_dried_spec:?} vs {dry_spec:?}"
    );
}

#[test]
fn gpu_uv_offset_and_scale_shift_texture_sampling() {
    let (p, manifest, mut stream) = two_piece_catalog_and_stream(Some(0), Some(0), false);
    let Some(gpu) = GpuHarness::new(&stream.vertices, &stream.indices, true) else {
        return;
    };
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let (lx, rx, cy) = (gpu.size / 4, (gpu.size * 3) / 4, gpu.size / 2);

    let sample_quads = |plan: &mut Planner, ov: Option<MaterialOverride>| -> ([f32; 4], [f32; 4]) {
        let mut mats = BTreeMap::new();
        if let Some(m) = ov {
            mats.insert("hands".into(), m);
        }
        let pose = Presentation {
            materials: mats,
            ..Default::default()
        };
        plan.extract(
            &manifest.visuals,
            &front_camera(),
            0.0,
            true,
            false,
            32,
            None,
            |id| (id == "hero").then(|| pose.clone()),
        );
        let draws: Vec<_> = plan
            .opaque
            .draws
            .iter()
            .map(|d| (d.indices.clone(), d.instances.clone()))
            .collect();
        let px = gpu.render(0.0, 7, &plan.instances, &draws);
        (gpu.pixel(&px, lx, cy), gpu.pixel(&px, rx, cy))
    };

    // Base UVs on both pieces sit in [0.1..0.3, 0.1..0.3] -> top-left RED quadrant (0.5 * red = 0.5, 0, 0).
    let (h0, c0) = sample_quads(&mut plan, None);
    assert!(h0[0] > 0.4 && h0[1] < 0.02 && h0[2] < 0.02, "baseline hands should be RED: {h0:?}");
    assert!(c0[0] > 0.4 && c0[1] < 0.02 && c0[2] < 0.02, "baseline cloth should be RED: {c0:?}");

    // uvOffset [+0.5, 0.0] on "hands" shifts U into [0.6..0.8] -> top-right GREEN quadrant; "cloth" stays RED!
    let (h1, c1) = sample_quads(
        &mut plan,
        Some(MaterialOverride {
            uv_offset: Some([0.5, 0.0]),
            ..Default::default()
        }),
    );
    assert!(h1[1] > 0.4 && h1[0] < 0.02 && h1[2] < 0.02, "uvOffset [+0.5, 0] must sample GREEN: {h1:?}");
    assert!(c1[0] > 0.4 && c1[1] < 0.02 && c1[2] < 0.02, "cloth must stay RED: {c1:?}");

    // uvOffset [0.0, +0.5] shifts V into [0.6..0.8] -> bottom-left BLUE quadrant.
    let (h2, _) = sample_quads(
        &mut plan,
        Some(MaterialOverride {
            uv_offset: Some([0.0, 0.5]),
            ..Default::default()
        }),
    );
    assert!(h2[2] > 0.4 && h2[0] < 0.02 && h2[1] < 0.02, "uvOffset [0, +0.5] must sample BLUE: {h2:?}");

    // uvScale [3.0, 3.0] maps center UV (0.2, 0.2) -> (0.6, 0.6) -> bottom-right YELLOW quadrant!
    let (h3, c3) = sample_quads(
        &mut plan,
        Some(MaterialOverride {
            uv_scale: Some([3.0, 3.0]),
            ..Default::default()
        }),
    );
    assert!(
        h3[0] > 0.4 && h3[1] > 0.4 && h3[2] < 0.02,
        "uvScale [3, 3] must sample YELLOW: {h3:?}"
    );
    assert!(c3[0] > 0.4 && c3[1] < 0.02 && c3[2] < 0.02, "cloth must stay RED: {c3:?}");
}
