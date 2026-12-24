use super::*;
use crate::rig::View;
use serde_json::{Value, json};
use world::Presentation;

fn project(entities: Value) -> Project {
    let mut p = world::fixtures::example();
    p.game.terrain = Some(world::Terrain::default());
    p.scene.entities = serde_json::from_value(entities).unwrap();
    p
}

fn triangle(manifest: &mut Manifest, stream: &mut Stream, name: &str) {
    let first = stream.indices.len();
    for pos in [Vec3::NEG_X, Vec3::X, Vec3::Y] {
        stream.indices.push(stream.vertices.len() as u32);
        stream
            .vertices
            .push(ModelVertex::new(pos, Vec3::Z, Vec2::ZERO));
    }
    manifest.visuals.models.push(Model {
        source: name.into(),
        pieces: vec![Piece::measure(stream, first).unwrap()],
        ..Default::default()
    });
}

fn wide_camera() -> View {
    View {
        eye: vec3(0., 0., 10.),
        clip: Mat4::from_scale(Vec3::splat(0.05)),
        px: 700.,
        compact: false,
    }
}

#[test]
fn viewmodel_splits_batches_excludes_shadows_gi_and_supports_group_inheritance() {
    let p = project(json!([
        {
            "id": "wall",
            "name": "Wall",
            "components": {
                "Visual": { "kind": "box", "translation": [0, 0, -2] }
            }
        },
        {
            "id": "fp_rig",
            "name": "FirstPersonRig",
            "components": {
                "Visual": {
                    "kind": "group",
                    "viewmodel": true,
                    "parts": [
                        { "kind": "box", "translation": [0.2, -0.1, -0.5] },
                        { "kind": "box", "translation": [0.2, -0.05, -0.45], "opacity": 0.35 },
                        { "kind": "box", "translation": [0.1, -0.15, -0.4], "viewmodelShadow": true },
                        { "kind": "box", "translation": [-0.1, -0.15, -0.4], "viewmodelShadow": true, "castsShadow": false },
                        { "kind": "box", "translation": [0.0, -0.2, -0.35], "shading": { "family": "skin", "weight": 0.8 } }
                    ]
                }
            }
        },
        {
            "id": "wrist_watch",
            "name": "WristWatch",
            "components": {
                "Visual": {
                    "kind": "group",
                    "parts": [
                        { "kind": "box", "viewmodel": true, "translation": [-0.2, -0.2, -0.4] }
                    ]
                }
            }
        }
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    // 1 wall + 5 fp_rig parts + 1 wrist_watch part = 7 slots
    manifest.visuals.slots = vec![0; 7];
    // Mark slot 0 as clustered to prove viewmodel parts bypass world cluster cuts.
    manifest.pages.push(scene::Page {
        id: 0,
        visual_vertices: 3,
        visual_indices: 3,
        ..Default::default()
    });
    manifest.pages.push(scene::Page {
        id: 32,
        visual_vertices: 6,
        visual_indices: 6,
        ..Default::default()
    });
    manifest.visuals.hierarchy.push(art::refinement::Group {
        slot: 0,
        piece: 0,
        materials: vec![],
        roots: 1,
        pixels: 1.25,
        nodes: vec![
            art::refinement::Node {
                min: [-1., -1., -1.],
                max: [1., 1., 1.],
                error: 0.5,
                geometry: [0, 0, 3],
                children: [1, 2],
            },
            art::refinement::Node {
                min: [-1., -1., -1.],
                max: [0., 1., 1.],
                error: 0.0,
                geometry: [32, 0, 3],
                children: [0, 0],
            },
            art::refinement::Node {
                min: [0., -1., -1.],
                max: [1., 1., 1.],
                error: 0.0,
                geometry: [32, 3, 3],
                children: [0, 0],
            },
        ],
        ..Default::default()
    });
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    assert!(plan.has_viewmodels);
    // Wall uses the cluster job; none of the viewmodel parts should bind a cluster job.
    assert_eq!(plan.roots[0].parts[0].cluster_jobs.len(), 1);
    assert!(plan.roots[0].parts[0].cluster_jobs[0].is_some());
    for root in &plan.roots[1..] {
        for part in &root.parts {
            assert!(part.viewmodel);
            assert!(part.cluster_jobs.is_empty());
        }
    }

    plan.extract(&manifest.visuals, &wide_camera(), 0., true, false, 64, None, |_| None);

    // World opaque has only the wall (via cluster job); viewmodel opaque has 5 parts (4 plain + 1 skin).
    assert!(plan.opaque.draws.is_empty());
    assert_eq!(plan.stats.cut_programs[Program::Plain as usize], 1);
    assert_eq!(plan.stats.viewmodel_opaque, 5);
    assert_eq!(plan.stats.viewmodel_transparent, 1);
    assert!(plan.transparent.draws.is_empty());
    assert_eq!(plan.viewmodel_transparent.draws.len(), 1);
    assert_eq!(plan.viewmodel_opaque.of(Program::Plain).len(), 1);
    assert_eq!(plan.viewmodel_opaque.of(Program::Living).len(), 1);

    // Viewmodel skin must NOT trigger world screen-space skin diffusion.
    assert_eq!(plan.stats.flesh, 0.0);
    // Viewmodel transparent must NOT trigger world refraction copy.
    assert_eq!(plan.stats.refractive, 0);

    // Only the wall and the single viewmodelShadow:true + castsShadow:true part cast world shadows.
    assert_eq!(plan.stats.shadow, 2);

    // Only the wall contributes a world GI proxy; all viewmodel parts are excluded.
    assert_eq!(plan.proxies.len(), 1);
}

#[test]
fn viewmodel_frustum_culling_respects_tight_near_clip_independent_fov_and_view_toggle() {
    // Place two tiny viewmodel pieces relative to eye at origin looking down -Z:
    //  - tip at z = -0.025 (closer than world 0.07 m near plane, inside viewmodel 0.01 m near plane)
    //  - side at x = 0.55, z = -1.0 (~28.8 deg off-axis: outside world 40 deg FOV, inside viewmodel 75 deg FOV)
    let p = project(json!([
        {
            "id": "gun_tip",
            "name": "GunTip",
            "components": {
                "Driver": {},
                "Visual": { "kind": "box", "viewmodel": true, "size": [0.005, 0.005, 0.005] }
            }
        },
        {
            "id": "hand_side",
            "name": "HandSide",
            "components": {
                "Driver": {},
                "Visual": { "kind": "box", "viewmodel": true, "size": [0.01, 0.01, 0.01] }
            }
        }
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    // Small unit-ish triangle scaled by Visual.size
    let first = stream.indices.len();
    for pos in [vec3(-0.5, -0.5, 0.), vec3(0.5, -0.5, 0.), vec3(0., 0.5, 0.)] {
        stream.indices.push(stream.vertices.len() as u32);
        stream
            .vertices
            .push(ModelVertex::new(pos, Vec3::Z, Vec2::ZERO));
    }
    manifest.visuals.models.push(Model {
        source: "box".into(),
        pieces: vec![Piece::measure(&stream, first).unwrap()],
        ..Default::default()
    });
    manifest.visuals.slots = vec![0, 0];

    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    let eye = Vec3::ZERO;
    let cam_view = Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y);
    let world_proj = crate::lens::perspective_reverse_z(40f32.to_radians(), 1.0, 0.07, 490.0);
    let world_view = View {
        eye,
        clip: world_proj * cam_view,
        px: 500.0,
        compact: false,
    };
    let (vm_proj, vm_px, _, _) =
        crate::lens::viewmodel_projection(40.0, None, Some(75.0), Some(0.01), 720.0, 720.0);
    let vm_view = View {
        eye,
        clip: vm_proj * cam_view,
        px: vm_px,
        compact: false,
    };

    let poses = |id: &str| -> Option<Presentation> {
        let translation = match id {
            "gun_tip" => [0.0, 0.0, -0.025],
            "hand_side" => [0.55, 0.0, -1.0],
            _ => return None,
        };
        Some(Presentation {
            translation,
            ..Default::default()
        })
    };

    // With explicit viewmodel view enabled, BOTH pieces survive viewmodel frustum culling
    // even though the world 40 deg / 0.07 m near frustum would cull them.
    let mut arr = [vm_view; crate::lens::MAX_VIEWS];
    arr[0] = vm_view;
    plan.viewmodel_sight = ViewmodelSight::Explicit(arr, 1);
    plan.extract(&manifest.visuals, &world_view, 0., true, false, 16, None, poses);
    assert_eq!(plan.stats.viewmodel_opaque, 2);
    assert_eq!(plan.viewmodel_opaque.draws.len(), 1);
    assert_eq!(plan.viewmodel_opaque.draws[0].instances.len(), 2);

    // With viewmodels disabled on all active views (len == 0), zero viewmodel draws are submitted.
    plan.viewmodel_sight = ViewmodelSight::Explicit(arr, 0);
    plan.extract(&manifest.visuals, &world_view, 0., false, false, 16, None, poses);
    assert_eq!(plan.stats.viewmodel_opaque, 0);
    assert!(plan.viewmodel_opaque.draws.is_empty());
    assert!(plan.viewmodel_transparent.draws.is_empty());
}

#[test]
fn build_viewmodel_frame_preserves_world_lighting_and_isolates_projection_motion_and_decals() {
    let eye = vec3(1.0, 1.7, 2.0);
    let view0 = Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y);
    let world_proj = crate::lens::perspective_reverse_z(90f32.to_radians(), 16. / 9., 0.07, 490.0);
    let (vm_proj0, vm_px0, vm_near, vm_far) =
        crate::lens::viewmodel_projection(90.0, None, Some(60.0), Some(0.01), 1280.0, 720.0);
    let base = crate::lighting::Frame {
        clip: world_proj * view0,
        previous: world_proj * view0,
        eye: eye.extend(1.5),
        sun: vec4(0.3, 0.8, 0.5, 1.0),
        direct: vec4(4.0, 3.8, 3.5, 1.0),
        storm: vec4(0.0, 0.0, 0.6, 0.0),
        shading: [0x1234, 1, 128, 256],
        refraction: vec4(6.0, 0.005, 0.03, 0.75),
        decal: [2, 10, 500, 12],
        ..Default::default()
    };

    // Frame 0 (reset): previous equals current clip.
    let (vf0, clip0) = crate::render::build_viewmodel_frame(
        &base,
        view0,
        vm_proj0,
        vm_px0,
        vm_near,
        vm_far,
        vec2(0.001, -0.001),
        eye,
        true,
        None,
    );
    assert_eq!(vf0.clip, clip0);
    assert_eq!(vf0.previous, clip0);
    assert_ne!(vf0.clip, base.clip);
    assert_eq!(vf0.shading[1], crate::lighting::VIEWMODEL_PASS);
    assert_eq!(vf0.refraction, Vec4::ZERO);
    // World decals disabled on viewmodels, while relief link base offset (decal[2]) stays intact!
    assert_eq!(vf0.decal, [2, 10, 500, 0]);
    assert_eq!(vf0.sun, base.sun);
    assert_eq!(vf0.direct, base.direct);
    assert_eq!(vf0.storm, base.storm);
    assert!((vf0.clip_planes.x - 0.01).abs() < 1e-6);
    assert!((vf0.lens.x - vm_px0).abs() < 1e-3);

    // Frame 1 (no reset, camera rotated and ADS FOV narrowed to 50 deg): previous tracks frame 0 clip.
    let view1 = Mat4::look_to_rh(eye, vec3(0.2, 0.0, -1.0).normalize(), Vec3::Y);
    let (vm_proj1, vm_px1, _, _) =
        crate::lens::viewmodel_projection(50.0, None, Some(50.0), Some(0.01), 1280.0, 720.0);
    let (vf1, clip1) = crate::render::build_viewmodel_frame(
        &base,
        view1,
        vm_proj1,
        vm_px1,
        vm_near,
        vm_far,
        vec2(-0.001, 0.001),
        eye,
        false,
        Some(clip0),
    );
    assert_eq!(vf1.clip, clip1);
    assert_eq!(vf1.previous, clip0);
    assert_ne!(clip1, clip0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn gpu_viewmodel_pass_prevents_wall_clipping_self_occludes_scales_with_fov_and_excludes_dof() {
    use crate::gpu::{buf, empty, group, sample, tex, upload};
    use std::future::Future;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use wgpu as w;

    struct Dummy;
    impl Wake for Dummy {
        fn wake(self: Arc<Self>) {}
    }
    fn wait<F: Future>(dev: Option<&w::Device>, fut: F) -> F::Output {
        let waker = Waker::from(Arc::new(Dummy));
        let mut cx = Context::from_waker(&waker);
        let mut fut = std::pin::pin!(fut);
        loop {
            if let Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(d) = dev {
                let _ = d.poll(w::PollType::Poll);
            }
            std::thread::yield_now();
        }
    }

    let instance = w::Instance::default();
    let Some(adapter) = wait(
        None,
        instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            ..Default::default()
        }),
    )
    .ok() else {
        return;
    };
    let Ok((d, q)) = wait(
        None,
        adapter.request_device(&w::DeviceDescriptor {
            label: Some("viewmodel GPU test"),
            ..Default::default()
        }),
    ) else {
        return;
    };

    // Compile the exact production forward (`main.wgsl`) and image-formation (`screen.wgsl`) shaders.
    let fwd_src = crate::materials::link_virtual(
        crate::materials::link(include_str!("shaders/main.wgsl").to_owned(), false),
        false,
    );
    let fwd_mod = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("main.wgsl viewmodel test"),
        source: w::ShaderSource::Wgsl(crate::gpu::shader_source::link(&fwd_src, true).into()),
    });
    let post_mod = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("screen.wgsl viewmodel test"),
        source: w::ShaderSource::Wgsl(
            crate::gpu::shader_source::link(&crate::gpu::shader_source::image_formation(), false).into(),
        ),
    });

    let formats = [crate::gpu::HDR, crate::gpu::HDR];
    let depth_pipe = crate::gpu::raster(&d, &fwd_mod, "visual_depth", Some("solid_depth"), &formats, true);
    let color_pipe = crate::gpu::forward_surface(
        &d,
        &fwd_mod,
        "visual",
        "model_surface",
        &formats,
        crate::gpu::ForwardFeatures::default(),
    );
    let dof_pre_pipe = crate::gpu::screen(&d, &post_mod, "dof_prefilter", crate::gpu::HDR);

    let size = 64u32;
    let color_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("vm test hdr"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::HDR,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let motion_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("vm test motion"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::HDR,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let world_depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("vm test world depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::DEPTH,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let vm_depth_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("vm test viewmodel depth"),
        size: w::Extent3d { width: size, height: size, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::DEPTH,
        usage: w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let dof_tex = d.create_texture(&w::TextureDescriptor {
        label: Some("vm test dof coc"),
        size: w::Extent3d { width: size / 2, height: size / 2, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: crate::gpu::HDR,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });

    let make_tex = |fmt: w::TextureFormat, layers: u32, fill: Option<&[u8]>| {
        let t = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: layers },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: fmt,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        if let Some(bytes) = fill {
            for layer in 0..layers {
                q.write_texture(
                    w::TexelCopyTextureInfo {
                        texture: &t,
                        mip_level: 0,
                        origin: w::Origin3d { x: 0, y: 0, z: layer },
                        aspect: w::TextureAspect::All,
                    },
                    bytes,
                    w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes.len() as u32), rows_per_image: Some(1) },
                    w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                );
            }
        }
        let dim = if layers > 1 { w::TextureViewDimension::D2Array } else { w::TextureViewDimension::D2 };
        t.create_view(&w::TextureViewDescriptor { dimension: Some(dim), ..Default::default() })
    };

    let sun_pair = make_tex(w::TextureFormat::Depth32Float, 4, None);
    let sun_distant = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let local_depth = make_tex(w::TextureFormat::Depth32Float, 2, None);
    let white = [255u8, 255, 255, 255];
    let noise_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&white));
    let mat_rgb = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let mat_orm = make_tex(w::TextureFormat::Rgba8Unorm, 2, Some(&white));
    let sky_view = make_tex(w::TextureFormat::Rgba8Unorm, 1, Some(&[48, 64, 96, 255]));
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

    let linear_sampler = d.create_sampler(&w::SamplerDescriptor {
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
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
    let joints_buf = upload(&d, "joints", B::STORAGE, &[Joint { current: Mat4::IDENTITY, previous: Mat4::IDENTITY }]);
    let deltas_buf = upload(&d, "deltas", B::STORAGE, &[0u32; 4]);
    let surfaces_buf = uniform_zero(art::material::MAX_LAYERS * 16);
    let lamp_book_buf = uniform_zero(crate::shadows::BOOK_BYTES);
    let lamp_tables_buf = uniform_zero(crate::shadows::TABLE_BYTES);
    let world_frame_buf = empty(&d, "world frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());
    let vm_frame_buf = empty(&d, "vm frame", B::UNIFORM | B::COPY_DST, std::mem::size_of::<crate::lighting::Frame>());

    // Unit quad in XY plane facing +Z ([-0.5, +0.5]).
    let verts = [
        ModelVertex::new(vec3(-0.5, -0.5, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(0.5, -0.5, 0.0), Vec3::Z, vec2(1., 0.)),
        ModelVertex::new(vec3(0.5, 0.5, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-0.5, -0.5, 0.0), Vec3::Z, vec2(0., 0.)),
        ModelVertex::new(vec3(0.5, 0.5, 0.0), Vec3::Z, vec2(1., 1.)),
        ModelVertex::new(vec3(-0.5, 0.5, 0.0), Vec3::Z, vec2(0., 1.)),
    ];
    let vbuf = upload(&d, "unit quad", B::VERTEX, &verts);
    let id_buf = upload(&d, "inst ids", B::VERTEX, &[0u32, 1, 2, 3]);
    let world_ibuf = empty(&d, "world inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>() * 4);
    let vm_ibuf = empty(&d, "vm inst", B::STORAGE | B::COPY_DST, std::mem::size_of::<Object>() * 4);

    let make_forward_bg = |frame_buf: &Buffer, inst_buf: &Buffer| {
        group(
            &d,
            &color_pipe,
            &[
                buf(0, frame_buf),
                tex(39, &sun_pair),
                sample(3, &shadow_sampler),
                tex(37, &sun_distant),
                buf(28, &lights_buf),
                buf(29, &clusters_buf),
                buf(6, &probes_buf),
                tex(8, &noise_view),
                sample(9, &linear_sampler),
                tex(10, &mat_rgb),
                tex(11, &mat_orm),
                buf(12, &surfaces_buf),
                buf(13, &nodes_buf),
                tex(22, &sky_view),
                sample(23, &linear_sampler),
                tex(32, &local_rad),
                tex(33, &local_depth),
                buf(44, &lamp_book_buf),
                tex(45, &light_profiles),
                buf(46, &lamp_tables_buf),
                tex(47, &cloud_shadow),
                sample(34, &shadow_sampler),
                buf(14, &joints_buf),
                buf(15, inst_buf),
                buf(26, &deltas_buf),
            ],
        )
    };
    let world_depth_bg = group(&d, &depth_pipe, &[buf(0, &world_frame_buf), buf(14, &joints_buf), buf(15, &world_ibuf), buf(26, &deltas_buf)]);
    let world_color_bg = make_forward_bg(&world_frame_buf, &world_ibuf);
    let vm_depth_bg = group(&d, &depth_pipe, &[buf(0, &vm_frame_buf), buf(14, &joints_buf), buf(15, &vm_ibuf), buf(26, &deltas_buf)]);
    let vm_color_bg = make_forward_bg(&vm_frame_buf, &vm_ibuf);

    let color_view = color_tex.create_view(&Default::default());
    let motion_view = motion_tex.create_view(&Default::default());
    let world_depth_view = world_depth_tex.create_view(&Default::default());
    let vm_depth_view = vm_depth_tex.create_view(&Default::default());
    let dof_view = dof_tex.create_view(&Default::default());
    let dof_pre_bg = group(&d, &dof_pre_pipe, &[buf(0, &world_frame_buf), tex(1, &color_view), sample(4, &linear_sampler)]);

    let read_rgba16 = |tex: &w::Texture, w_px: u32, h_px: u32| -> Vec<[f32; 4]> {
        let pitch = (w_px * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = empty(&d, "readback", B::COPY_DST | B::MAP_READ, (pitch * h_px) as usize);
        let mut enc = d.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            w::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: w::Origin3d::ZERO, aspect: w::TextureAspect::All },
            w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: Some(h_px) } },
            w::Extent3d { width: w_px, height: h_px, depth_or_array_layers: 1 },
        );
        q.submit([enc.finish()]);
        let slice = staging.slice(..);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        slice.map_async(w::MapMode::Read, move |r| *slot.lock().unwrap() = Some(r));
        wait(
            Some(&d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = slice.get_mapped_range().unwrap();
        let mut pixels = Vec::with_capacity((w_px * h_px) as usize);
        for row in data.chunks_exact(pitch as usize) {
            for px in row[..(w_px * 8) as usize].chunks_exact(8) {
                let f = |i: usize| half::f16::from_le_bytes([px[i], px[i + 1]]).to_f32();
                pixels.push([f(0), f(2), f(4), f(6)]);
            }
        }
        drop(data);
        staging.unmap();
        pixels
    };

    let make_obj = |m: Mat4, color: Vec3| {
        let (meta2, meta3, cm2) = pack_material_slots(NO_LAYER, NO_LAYER, 0, 0, 0);
        Object {
            current: rows(m),
            previous: rows(m),
            tint: color.extend(1.0),
            glow: Vec4::ZERO,
            response: vec4(0.85, 0.0, 1.0, 0.0),
            meta: [pack_tag_wetness(2001, 1.0), 0, meta2, meta3],
            uv_xform: vec4(1.0, 1.0, 0.0, 0.0),
            custom_mat: [0, 0, cm2, 0],
        }
    };

    let eye = Vec3::ZERO;
    let cam_view = Mat4::look_to_rh(eye, Vec3::NEG_Z, Vec3::Y);
    let world_proj = crate::lens::perspective_reverse_z(75f32.to_radians(), 1.0, 0.07, 490.0);

    let run_scene = |vm_fov: f32, world_objs: &[Object], vm_objs: &[Object]| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let mut wf = crate::lighting::Frame::default();
        wf.clip = world_proj * cam_view;
        wf.previous = wf.clip;
        wf.eye = eye.extend(0.0);
        wf.view = vec4(0.0, 0.0, -20.0, 0.0);
        wf.screen = vec4(size as f32, size as f32, size as f32, size as f32);
        wf.lens = vec4(size as f32, 0.0, 0.0, 1.0);
        wf.clip_planes = vec4(0.07, 490.0, 0.07f32.recip(), 490.0f32.recip());
        // Strong sun from +Z (behind eye, shining straight onto +Z facing quads).
        wf.sun = vec3(0.0, 0.1, 0.995).normalize().extend(1.0);
        wf.direct = vec4(5.0, 5.0, 5.0, 1.0);
        wf.zenith = vec4(0.05, 0.05, 0.05, 1.0);
        wf.sky = vec4(1.0, 0.0, 0.0, 0.0);
        wf.grid0 = vec4(1000.0, 1000.0, 1000.0, 10.0);
        wf.dims0 = [2, 2, 2, 0];
        // Strong shallow DoF focused at 20 m so any near world object at 0.35 m has huge negative CoC.
        wf.optics = world::grading::Optics {
            focus_meters: 20.0,
            aperture: 1.4,
            sensor_height_mm: 24.0,
            max_radius_px: 12.0,
            blades: 0,
            shutter_angle: 0.0,
        }
        .compile(75.0, size as f32)
        .unwrap();

        let (vm_proj, vm_px, vm_near, vm_far) =
            crate::lens::viewmodel_projection(75.0, None, Some(vm_fov), Some(0.01), size as f32, size as f32);
        let (vf, _) = crate::render::build_viewmodel_frame(
            &wf, cam_view, vm_proj, vm_px, vm_near, vm_far, Vec2::ZERO, eye, true, None,
        );

        q.write_buffer(&world_frame_buf, 0, bytemuck::bytes_of(&wf));
        q.write_buffer(&vm_frame_buf, 0, bytemuck::bytes_of(&vf));
        if !world_objs.is_empty() {
            q.write_buffer(&world_ibuf, 0, bytemuck::cast_slice(world_objs));
        }
        if !vm_objs.is_empty() {
            q.write_buffer(&vm_ibuf, 0, bytemuck::cast_slice(vm_objs));
        }

        let mut enc = d.create_command_encoder(&Default::default());
        // 1. World pass into color_tex + world_depth_tex.
        {
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("world pass"),
                color_attachments: &[
                    crate::gpu::attach(&color_view, false),
                    crate::gpu::attach(&motion_view, false),
                ],
                depth_stencil_attachment: crate::gpu::z_attach_scene(&world_depth_view),
                ..Default::default()
            });
            if !world_objs.is_empty() {
                let n = world_objs.len() as u32;
                pass.set_pipeline(&depth_pipe);
                pass.set_bind_group(0, &world_depth_bg, &[]);
                pass.set_vertex_buffer(0, vbuf.slice(..));
                pass.draw(0..6, 0..n);

                pass.set_pipeline(&color_pipe);
                pass.set_bind_group(0, &world_color_bg, &[]);
                pass.set_vertex_buffer(1, id_buf.slice(..));
                pass.draw(0..6, 0..n);
            }
        }
        // 2. Viewmodel pass into same color_tex (LoadOp::Load) + isolated vm_depth_tex (cleared to 0.0).
        if !vm_objs.is_empty() {
            let n = vm_objs.len() as u32;
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("viewmodel pass"),
                color_attachments: &[
                    crate::gpu::attach(&color_view, true),
                    crate::gpu::attach(&motion_view, true),
                ],
                depth_stencil_attachment: crate::gpu::z_attach_scene(&vm_depth_view),
                ..Default::default()
            });
            pass.set_pipeline(&depth_pipe);
            pass.set_bind_group(0, &vm_depth_bg, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.draw(0..6, 0..n);

            pass.set_pipeline(&color_pipe);
            pass.set_bind_group(0, &vm_color_bg, &[]);
            pass.set_vertex_buffer(1, id_buf.slice(..));
            pass.draw(0..6, 0..n);
        }
        // 3. DoF prefilter reading color_tex (where viewmodel pixels carry negative distance in .a).
        crate::gpu::quad(&mut enc, "dof prefilter", &dof_pre_pipe, &dof_pre_bg, &dof_view, None);
        q.submit([enc.finish()]);
        (read_rgba16(&color_tex, size, size), read_rgba16(&dof_tex, size / 2, size / 2))
    };

    let px_at = |buf: &[[f32; 4]], w_px: u32, x: u32, y: u32| buf[(y * w_px + x) as usize];

    // TEST 1 & 2: Anti-wall-clipping + Viewmodel self-occlusion + DoF exclusion.
    // Solid RED world wall sits at z = -0.35 m covering the whole viewport.
    // GREEN viewmodel quad sits BEHIND the wall at z = -0.60 m (world space).
    // Smaller BLUE viewmodel quad sits at z = -0.45 m (still behind the wall, in front of green).
    let wall = make_obj(Mat4::from_translation(vec3(0., 0., -0.35)) * Mat4::from_scale(vec3(4., 4., 1.)), vec3(1., 0.05, 0.05));
    let vm_back_green = make_obj(Mat4::from_translation(vec3(0., 0., -0.60)) * Mat4::from_scale(vec3(0.45, 0.45, 1.)), vec3(0.05, 1., 0.05));
    let vm_front_blue = make_obj(Mat4::from_translation(vec3(0., 0., -0.45)) * Mat4::from_scale(vec3(0.16, 0.16, 1.)), vec3(0.05, 0.05, 1.));

    let (hdr, dof) = run_scene(60.0, &[wall], &[vm_back_green, vm_front_blue]);
    let center = px_at(&hdr, size, size / 2, size / 2);
    let ring_green = px_at(&hdr, size, size / 2 + 14, size / 2);
    let corner_wall = px_at(&hdr, size, 2, 2);

    // Center is covered by BLUE viewmodel (front) over GREEN viewmodel (back) over RED wall (closer in world space!):
    assert!(center[2] > center[1] * 4.0 && center[2] > center[0] * 4.0, "center must be blue (self-occlusion + no wall clip): {center:?}");
    assert!(center[3] < -0.40 && center[3] > -0.50, "center viewmodel alpha must encode -0.45 m, got {}", center[3]);

    // Ring is covered by GREEN viewmodel (z = -0.60 m) behind RED wall (z = -0.35 m):
    assert!(ring_green[1] > ring_green[0] * 4.0 && ring_green[1] > ring_green[2] * 4.0, "green viewmodel must render in front of closer world wall: {ring_green:?}");
    assert!(ring_green[3] < -0.55 && ring_green[3] > -0.65, "green viewmodel alpha must encode -0.60 m, got {}", ring_green[3]);

    // Corner shows the RED world wall with positive alpha:
    assert!(corner_wall[0] > corner_wall[1] * 4.0 && corner_wall[3] >= 0.0, "corner must show world wall: {corner_wall:?}");

    // DoF prefilter: center viewmodel block must emit zero CoC (excluded from world DoF), while wall block emits strong negative CoC.
    let dof_center = px_at(&dof, size / 2, size / 4, size / 4);
    let dof_corner = px_at(&dof, size / 2, 1, 1);
    assert!(dof_center[3].abs() < 1e-4, "viewmodel pixel must have zero DoF CoC, got {}", dof_center[3]);
    assert!(dof_corner[3] < -1.0, "near world wall must still emit strong negative DoF CoC, got {}", dof_corner[3]);

    // TEST 3: Independent viewmodelFov scales viewmodel projected size independently of world FOV.
    let vm_unit = make_obj(Mat4::from_translation(vec3(0., 0., -1.0)) * Mat4::from_scale(vec3(0.4, 0.4, 1.)), vec3(0.2, 0.9, 0.2));
    let (hdr_narrow, _) = run_scene(45.0, &[], &[vm_unit]);
    let (hdr_wide, _) = run_scene(90.0, &[], &[vm_unit]);
    let count_vm = |img: &[[f32; 4]]| img.iter().filter(|p| p[3] < 0.0).count();
    let px_narrow = count_vm(&hdr_narrow);
    let px_wide = count_vm(&hdr_wide);
    assert!(
        px_narrow > px_wide * 3,
        "narrower viewmodelFov (45 deg) must project much larger than 90 deg: narrow={px_narrow} wide={px_wide}"
    );

    // TEST 4: Real world-space PBR sun illumination on viewmodels.
    let vm_lit = make_obj(Mat4::from_translation(vec3(0., 0., -0.5)) * Mat4::from_scale(vec3(0.6, 0.6, 1.)), vec3(0.8, 0.8, 0.8));
    let vm_away = make_obj(
        Mat4::from_translation(vec3(0., 0., -0.5)) * Mat4::from_rotation_y(std::f32::consts::PI) * Mat4::from_scale(vec3(0.6, 0.6, 1.)),
        vec3(0.8, 0.8, 0.8),
    );
    let (hdr_lit, _) = run_scene(60.0, &[], &[vm_lit]);
    let (hdr_away, _) = run_scene(60.0, &[], &[vm_away]);
    let lit_px = px_at(&hdr_lit, size, size / 2, size / 2);
    let away_px = px_at(&hdr_away, size, size / 2, size / 2);
    assert!(
        lit_px[0] > away_px[0] * 5.0 && lit_px[0] > 0.5,
        "sun-facing viewmodel must be strongly lit in world space: lit={lit_px:?} away={away_px:?}"
    );
}

#[test]
fn shadow_only_parts_cast_without_appearing_or_bouncing_light() {
    let p = project(json!([
        {
            "id": "wall",
            "name": "Wall",
            "components": { "Visual": { "kind": "box", "translation": [0, 0, -2] } }
        },
        {
            "id": "caster",
            "name": "Caster",
            "components": {
                "Visual": {
                    "kind": "group",
                    "shadowOnly": true,
                    "parts": [
                        { "kind": "box", "translation": [0.2, 0.1, -1] },
                        { "kind": "box", "translation": [-0.2, 0.1, -1], "opacity": 0.35 }
                    ]
                }
            }
        }
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0; 3];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &wide_camera(), 0., true, false, 64, None, |_| None);
    let visible = plan.opaque.draws.len() + plan.stats.cut_programs.iter().sum::<usize>();
    assert_eq!(visible, 1, "only the wall is drawn");
    assert!(plan.transparent.draws.is_empty());
    assert_eq!(plan.proxies.len(), 1, "a caster gives no bounce light");
    assert_eq!(plan.stats.shadow, 3, "all three cast");
}

#[test]
fn receives_decals_reaches_every_nested_piece_and_the_shader() {
    let p = project(json!([
        {
            "id": "ground",
            "name": "Ground",
            "components": { "Visual": { "kind": "box", "translation": [0, 0, -2] } }
        },
        {
            "id": "walker",
            "name": "Walker",
            "components": {
                "Visual": {
                    "kind": "group",
                    "receivesDecals": false,
                    "parts": [{ "kind": "box", "translation": [0.2, 0.1, -1] }]
                }
            }
        }
    ]));
    let mut manifest = Manifest::default();
    let mut stream = Stream::default();
    triangle(&mut manifest, &mut stream, "box");
    manifest.visuals.slots = vec![0; 2];
    let mut plan = Planner::new(&p, &manifest, &mut stream).unwrap();
    plan.extract(&manifest.visuals, &wide_camera(), 0., true, false, 64, None, |_| None);
    // The walker stands to the right of the ground's middle
    assert!(plan.instances.len() >= 2);
    for o in &plan.instances {
        assert_eq!(o.custom_mat[2] & crate::visual::NO_DECALS != 0, o.current[0][3] > 0.1, "only the walker keeps decals off");
    }
    for source in [include_str!("shaders/main.wgsl"), include_str!("shaders/custom_gbuf.wgsl")] {
        assert!(source.contains(&format!("const NO_DECALS={}u;", crate::visual::NO_DECALS)));
        assert!(source.contains("(v.custom_mat.z&NO_DECALS)==0u"));
    }
}
