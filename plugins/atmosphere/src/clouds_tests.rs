//! Headless native WebGPU verification tests for planet-scale volumetric clouds:
//! 1. Zero-cost clear-sky fast path & Compact/Mobile tier VRAM budget.
//! 2. Deterministic, seamless, non-degenerate 3D/2D procedural LUT baking.
//! 3. Multi-altitude rendering (ground, inside-cloud fly-through, high-altitude,
//!    orbital 100 km) + true 3D depth occlusion without silhouette haloing.
//! 4. Volumetric cloud shadow map projection & `inject_medium` god-ray modulation.
//! 5. Procedural sky dome & 9-band SH coupling + temporal convergence + cut reset parity.
//! 6. Reverse-Z thin marking resolution, temporal silhouette coverage, and compose lightning isolation.
//! 7. `CloudHost` / `CloudPipelinesHandle` / `CloudSystemHandle` / `CloudTargetsHandle` trait contract.

use super::*;
use ::render::dome::Dome;
use ::render::gpu::{
    DEPTH, attach, empty, quad, screen, shader_f16, shader_source, tile_sampler, z_attach_scene,
    z_attach_shadow,
};
use glam::{Mat4, Vec2, Vec3, vec3};
use std::{
    future::Future,
    sync::{Arc, Mutex, OnceLock},
    task::{Context, Poll, Waker},
    time::Duration,
};
use world::climate::{Atmosphere, CloudShadows, Clouds, Weather};

/// Local lazy holder mirroring core `render::clouds::CloudPrograms`.
struct CloudPrograms {
    device: Device,
    made: OnceLock<CloudPipelines>,
}

impl CloudPrograms {
    fn new(d: &Device, at_once: bool) -> Self {
        let programs = Self {
            device: d.clone(),
            made: OnceLock::new(),
        };
        if at_once {
            let _ = programs.made.set(CloudPipelines::new(d));
        }
        programs
    }

    fn ready(&self) -> bool {
        self.made.get().is_some()
    }

    fn get_or_init(&self) -> &CloudPipelines {
        self.made.get_or_init(|| {
            ::render::pipeline_batch::together(&self.device, || CloudPipelines::new(&self.device))
        })
    }
}

impl std::ops::Deref for CloudPrograms {
    type Target = CloudPipelines;
    fn deref(&self) -> &CloudPipelines {
        self.get_or_init()
    }
}

/// Exact IEEE-754 binary16 -> f32 conversion (no external `half` dependency needed).
#[inline]
fn f16_bits_to_f32(bits: u16) -> f32 {
    let sign = (u32::from(bits) & 0x8000) << 16;
    let exp = (bits >> 10) & 0x1F;
    let mant = u32::from(bits & 0x03FF);
    let out = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let shift = mant.leading_zeros() - 21;
            let e = 127 - 14 - shift;
            let m = (mant << shift) & 0x03FF;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7F80_0000 | (mant << 13)
    } else {
        sign | ((u32::from(exp) + 112) << 23) | (mant << 13)
    };
    f32::from_bits(out)
}

/// Exact IEEE-754 f32 -> binary16 conversion with round-to-nearest-even.
#[inline]
fn f32_to_f16_bits(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xFF) as i32;
    let mant = bits & 0x007F_FFFF;
    if exp == 0xFF {
        return if mant == 0 {
            sign | 0x7C00
        } else {
            sign | 0x7E00 | ((mant >> 13) as u16)
        };
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 0x1F {
        return sign | 0x7C00;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = mant | 0x0080_0000;
        let shift = (14 - half_exp) as u32;
        let half_mant = m >> shift;
        let rem_mask = (1u32 << shift) - 1;
        let rem = m & rem_mask;
        let half_way = 1u32 << (shift - 1);
        let round = u32::from(rem > half_way || (rem == half_way && (half_mant & 1) != 0));
        return sign | ((half_mant + round) as u16);
    }
    let half_mant = mant >> 13;
    let rem = mant & 0x1FFF;
    let round = u32::from(rem > 0x1000 || (rem == 0x1000 && (half_mant & 1) != 0));
    let packed = ((half_exp as u32) << 10) + half_mant + round;
    sign | (packed as u16)
}

/// Right-handed WebGPU Reverse-Z perspective matrix mapping `[near, far]` to `[1, 0]`.
fn perspective_reverse_z(fov: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = (0.5 * fov).tan().recip();
    let inv = (far - near).recip();
    Mat4::from_cols(
        vec4(f / aspect, 0., 0., 0.),
        vec4(0., f, 0., 0.),
        vec4(0., 0., near * inv, -1.),
        vec4(0., 0., near * far * inv, 0.),
    )
}

/// Exact analytic inverse of `T(jitter) * proj * view` for Reverse-Z, plus the
/// unit-axial view-center ray direction.
fn inverse_clip_reverse_z(
    view: Mat4,
    proj: Mat4,
    jitter: Vec2,
    eye: Vec3,
    near: f32,
    far: f32,
) -> (Mat4, Vec3) {
    let right = view.row(0).truncate() / proj.x_axis.x;
    let up = view.row(1).truncate() / proj.y_axis.y;
    let direction =
        -view.row(2).truncate() + right * (proj.z_axis.x - jitter.x) + up * (proj.z_axis.y - jitter.y);
    let origin = eye.extend(1.);
    let inv_clip = Mat4::from_cols(
        right.extend(0.),
        up.extend(0.),
        origin * (near.recip() - far.recip()),
        direction.extend(0.) + origin * far.recip(),
    );
    (inv_clip, direction)
}

#[test]
fn f16_bit_conversion_is_exact_across_all_non_nan_encodings() {
    assert_eq!(f32_to_f16_bits(0.0), 0x0000);
    assert_eq!(f32_to_f16_bits(1.0), 0x3C00);
    assert_eq!(f16_bits_to_f32(0x3C00), 1.0);
    assert_eq!(f16_bits_to_f32(f32_to_f16_bits(10.0 + 1.0 / 128.0)), 10.0 + 1.0 / 128.0);
    for bits in 0u16..=u16::MAX {
        let exp = (bits >> 10) & 0x1F;
        let mant = bits & 0x03FF;
        if exp == 31 && mant != 0 {
            assert!(f16_bits_to_f32(bits).is_nan());
            continue;
        }
        let f = f16_bits_to_f32(bits);
        assert_eq!(
            f32_to_f16_bits(f),
            bits,
            "f16 roundtrip mismatch for 0x{bits:04x} (f32={f:?})"
        );
    }
}

fn wait<F: Future>(device: Option<&Device>, future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut task = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut task) {
            return value;
        }
        match device {
            Some(d) => {
                let _ = d.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            }
            None => std::thread::yield_now(),
        }
    }
}

fn gpu() -> Option<(Device, Queue)> {
    card_turn::take();
    let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = match wait(
        None,
        instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            ..Default::default()
        }),
    ) {
        Ok(adapter) => adapter,
        Err(e) => {
            crate::tests::without_gpu(e);
            return None;
        }
    };
    let info = adapter.get_info();
    eprintln!("[clouds_tests] using GPU adapter: {} ({:?})", info.name, info.backend);
    let opened = wait(
        None,
        render::broken_off::request_device(&adapter, &w::DeviceDescriptor {
            label: Some("volumetric cloud test device"),
            ..Default::default()
        }),
    );
    Some(opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}")))
}

fn read_buffer(d: &Device, buf: &Buffer) -> Vec<u8> {
    let state = Arc::new(Mutex::new(None));
    let slot = state.clone();
    buf.map_async(w::MapMode::Read, .., move |r| {
        *slot.lock().unwrap() = Some(r);
    });
    wait(
        Some(d),
        std::future::poll_fn(|_| match state.lock().unwrap().take() {
            Some(r) => Poll::Ready(r),
            None => Poll::Pending,
        }),
    )
    .expect("map staging buffer");
    let bytes = buf.slice(..).get_mapped_range().expect("mapped range").to_vec();
    buf.unmap();
    bytes
}

fn read_tex_2d_hdr(d: &Device, q: &Queue, tex: &w::Texture, w_px: u32, h_px: u32) -> Vec<[f32; 4]> {
    let pitch = (w_px * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = empty(
        d,
        "read2d hdr",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        (pitch * h_px) as usize,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &staging,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(h_px),
            },
        },
        w::Extent3d {
            width: w_px,
            height: h_px,
            depth_or_array_layers: 1,
        },
    );
    q.submit([cmd.finish()]);
    let raw = read_buffer(d, &staging);
    let mut out = Vec::with_capacity((w_px * h_px) as usize);
    for row in raw.chunks_exact(pitch as usize).take(h_px as usize) {
        for px in row[..(w_px * 8) as usize].chunks_exact(8) {
            out.push([
                f16_bits_to_f32(u16::from_le_bytes([px[0], px[1]])),
                f16_bits_to_f32(u16::from_le_bytes([px[2], px[3]])),
                f16_bits_to_f32(u16::from_le_bytes([px[4], px[5]])),
                f16_bits_to_f32(u16::from_le_bytes([px[6], px[7]])),
            ]);
        }
    }
    out
}

fn read_tex_3d_rgba8(d: &Device, q: &Queue, tex: &w::Texture, edge: u32) -> Vec<[u8; 4]> {
    let pitch = (edge * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = empty(
        d,
        "read3d rgba8",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        (pitch * edge * edge) as usize,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &staging,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(edge),
            },
        },
        w::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: edge,
        },
    );
    q.submit([cmd.finish()]);
    let raw = read_buffer(d, &staging);
    let mut out = Vec::with_capacity((edge * edge * edge) as usize);
    let slice_bytes = (pitch * edge) as usize;
    for z in 0..edge as usize {
        let slice = &raw[z * slice_bytes..(z + 1) * slice_bytes];
        for y in 0..edge as usize {
            let row = &slice[y * pitch as usize..y * pitch as usize + (edge * 4) as usize];
            for px in row.chunks_exact(4) {
                out.push([px[0], px[1], px[2], px[3]]);
            }
        }
    }
    out
}

fn read_tex_2d_rgba8(d: &Device, q: &Queue, tex: &w::Texture, edge: u32) -> Vec<[u8; 4]> {
    let pitch = (edge * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = empty(
        d,
        "read2d rgba8",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        (pitch * edge) as usize,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &staging,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(edge),
            },
        },
        w::Extent3d {
            width: edge,
            height: edge,
            depth_or_array_layers: 1,
        },
    );
    q.submit([cmd.finish()]);
    let raw = read_buffer(d, &staging);
    let mut out = Vec::with_capacity((edge * edge) as usize);
    for row in raw.chunks_exact(pitch as usize).take(edge as usize) {
        for px in row[..(edge * 4) as usize].chunks_exact(4) {
            out.push([px[0], px[1], px[2], px[3]]);
        }
    }
    out
}

fn read_tex_3d_hdr(d: &Device, q: &Queue, tex: &w::Texture, size: [u32; 3]) -> Vec<[f32; 4]> {
    let [sx, sy, sz] = size;
    let pitch = (sx * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
    let staging = empty(
        d,
        "read3d hdr",
        w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        (pitch * sy * sz) as usize,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    cmd.copy_texture_to_buffer(
        w::TexelCopyTextureInfo {
            texture: tex,
            mip_level: 0,
            origin: w::Origin3d::ZERO,
            aspect: w::TextureAspect::All,
        },
        w::TexelCopyBufferInfo {
            buffer: &staging,
            layout: w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(pitch),
                rows_per_image: Some(sy),
            },
        },
        w::Extent3d {
            width: sx,
            height: sy,
            depth_or_array_layers: sz,
        },
    );
    q.submit([cmd.finish()]);
    let raw = read_buffer(d, &staging);
    let mut out = Vec::with_capacity((sx * sy * sz) as usize);
    let slice_bytes = (pitch * sy) as usize;
    for z in 0..sz as usize {
        let slice = &raw[z * slice_bytes..(z + 1) * slice_bytes];
        for y in 0..sy as usize {
            let row = &slice[y * pitch as usize..y * pitch as usize + (sx * 8) as usize];
            for px in row.chunks_exact(8) {
                out.push([
                    f16_bits_to_f32(u16::from_le_bytes([px[0], px[1]])),
                    f16_bits_to_f32(u16::from_le_bytes([px[2], px[3]])),
                    f16_bits_to_f32(u16::from_le_bytes([px[4], px[5]])),
                    f16_bits_to_f32(u16::from_le_bytes([px[6], px[7]])),
                ]);
            }
        }
    }
    out
}

#[test]
fn cloud_noise_repeats_on_all_three_axes() {
    let s = tile_sampler();
    for mode in [s.address_mode_u, s.address_mode_v, s.address_mode_w] {
        assert_eq!(mode, w::AddressMode::Repeat);
    }
}

fn samplers(d: &Device) -> (w::Sampler, w::Sampler, w::Sampler) {
    let clamp = d.create_sampler(&w::SamplerDescriptor {
        label: Some("test clamp"),
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        ..Default::default()
    });
    let repeat = d.create_sampler(&tile_sampler());
    let cmp = d.create_sampler(&w::SamplerDescriptor {
        label: Some("test cmp"),
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        compare: Some(w::CompareFunction::LessEqual),
        ..Default::default()
    });
    (clamp, repeat, cmp)
}

/// Write a Depth32Float buffer via a portable render pass:
/// `left_z` for pixels with `x < split_x`, `right_z` for pixels with `x >= split_x`.
fn write_depth_split(
    d: &Device,
    q: &Queue,
    depth: &Image,
    split_x: f32,
    left_z: f32,
    right_z: f32,
) {
    let wgsl = format!(
        r#"
struct Out {{ @builtin(position) pos: vec4f }}
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {{
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return Out(vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0));
}}
@fragment fn fs(v: Out) -> @builtin(frag_depth) f32 {{
    return select({right_z:.8}, {left_z:.8}, v.pos.x < {split_x:.4});
}}
"#
    );
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("test depth writer"),
        source: w::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("test depth writer"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(w::CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    });
    let mut cmd = d.create_command_encoder(&Default::default());
    {
        let mut pass = cmd.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("write split depth"),
            color_attachments: &[],
            depth_stencil_attachment: z_attach_scene(&depth.view),
            ..Default::default()
        });
        pass.set_pipeline(&pipe);
        pass.draw(0..3, 0..1);
    }
    q.submit([cmd.finish()]);
}

fn cloudy_game(coverage: f32, cirrus: f32, seed: u32) -> world::Game {
    let mut game = world::fixtures::example().game;
    game.environment.sky = None;
    game.environment.clouds = coverage;
    game.environment.atmosphere = Some(Atmosphere {
        clouds: Some(Clouds {
            base_altitude: 1200.0,
            thickness: 2200.0,
            planet_radius: Some(6_371_000.0),
            coverage: Some(coverage),
            cloud_type: 0.65,
            density: 1.15,
            detail: 0.75,
            erosion: 0.50,
            curl: 0.45,
            anvil: 0.35,
            cirrus,
            cirrus_altitude: 9200.0,
            multi_scatter: 0.72,
            silver_lining: 0.62,
            wind: [18.0, 7.0],
            evolution: 0.25,
            seed,
            shadows: CloudShadows {
                strength: 0.90,
                reach: 2400.0,
            },
            enabled: Some(true),
        }),
        ..Default::default()
    });
    game
}

#[allow(clippy::too_many_arguments)]
fn build_frame(
    q: &Queue,
    dome: &mut Dome,
    env: &world::Environment,
    weather: &mut Weather,
    eye: Vec3,
    target: Vec3,
    prev_clip: Option<Mat4>,
    width: u32,
    height: u32,
    frame_idx: u32,
    reset: bool,
    compact: bool,
    shadow_res: u32,
) -> (Frame, ResolvedClouds) {
    let dir = (target - eye).normalize_or(Vec3::NEG_Z);
    let up = if dir.y.abs() > 0.999 {
        Vec3::NEG_Z
    } else {
        Vec3::Y
    };
    let view = Mat4::look_to_rh(eye, dir, up);
    let (near, far) = (0.1f32, 2000.0f32);
    let proj = perspective_reverse_z(55.0f32.to_radians(), width as f32 / height as f32, near, far);
    let clip = proj * view;
    let (inv_clip, camera_dir) = inverse_clip_reverse_z(view, proj, Vec2::ZERO, eye, near, far);
    let sky = dome.illuminate(q, env, weather, eye, frame_idx as f32 * 0.05, false);
    let mut f = Frame {
        clip,
        previous: prev_clip.unwrap_or(clip),
        inv_clip,
        eye: eye.extend(frame_idx as f32 * 0.05),
        view: target.extend(0.0),
        sun: sky.sun,
        weather: vec4(weather.wind, weather.clouds, weather.rain, env.water_y),
        grade: vec4(weather.fog, weather.exposure, 0.1, 0.4),
        screen: vec4(width as f32, height as f32, width as f32, height as f32),
        sky: Vec4::ZERO,
        sky_diffuse: dome.diffuse,
        zenith: Vec4::ONE,
        settings: [compact as u32, reset as u32, 0, 0],
        aux: vec4(0.0, 0.0, 0.0, 0.0),
        land: vec4(0.22, 0.28, 0.16, 0.0),
        clip_planes: vec4(near, far, near.recip(), far.recip()),
        camera_dir: camera_dir.extend(0.0),
        ..Default::default()
    };
    sky.bind(&mut f);
    f.atmosphere(env, weather);
    let rc = CloudSystem::setup_frame(
        &mut f,
        env,
        weather,
        target,
        sky.sun.truncate(),
        frame_idx,
        false,
        shadow_res,
    );
    (f, rc)
}

#[allow(clippy::too_many_arguments)]
fn run_diagnostic(
    d: &Device,
    q: &Queue,
    programs: &CloudPrograms,
    uniform: &Buffer,
    depth: &Image,
    targets: &CloudTargets,
    hist_idx: usize,
    width: u32,
    height: u32,
) -> Vec<[f32; 4]> {
    let out = Image::with_usage(
        d,
        "test cloud diag",
        width,
        height,
        HDR,
        w::TextureUsages::STORAGE_BINDING,
    );
    let bg = group(
        d,
        &programs.diagnostic,
        &[
            buf(0, uniform),
            tex(5, &depth.view),
            tex(8, targets.hist_view(hist_idx)),
            tex(9, targets.meta_view(hist_idx)),
            tex(10, &out.view),
        ],
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    dispatch(
        &mut cmd,
        "test cloud diagnostic",
        &programs.diagnostic,
        &bg,
        width.div_ceil(8),
        height.div_ceil(8),
        None,
    );
    q.submit([cmd.finish()]);
    read_tex_2d_hdr(d, q, &out.texture, width, height)
}

#[test]
fn clear_sky_zero_cost_and_compact_budget() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let programs = CloudPrograms::new(&d, false);
    let (clamp, repeat, _) = samplers(&d);

    // 1. Clear-sky scene stays 100% dormant (0 bytes, 0 dispatches, 0 shader compiles).
    let mut clear_game = world::fixtures::example().game;
    clear_game.environment.sky = None;
    clear_game.environment.clouds = 0.0;
    clear_game.environment.atmosphere = None;
    let mut dome = Dome::new(&d, &clear_game, false);
    let clouds = CloudSystem::new(&d, &q, Tier::Standard);
    let u = empty(
        &d,
        "clear frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );
    let mut weather: Weather = (&clear_game.environment).into();
    let (f, rc) = build_frame(
        &q,
        &mut dome,
        &clear_game.environment,
        &mut weather,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 60.0, -100.0),
        None,
        64,
        64,
        0,
        true,
        false,
        clouds.shadow_size,
    );
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f));

    assert!(!rc.active);
    assert!(!clouds.is_allocated());
    assert_eq!(clouds.bytes(), 0);
    assert_eq!([f.cloud_ctrl[0], f.cloud_ctrl[1], f.cloud_ctrl[3]], [0, 0, 0]);
    let depth = Image::new(&d, "clear depth", 64, 64, DEPTH);
    write_depth_split(&d, &q, &depth, 0.0, 0.0, 0.0);
    let targets = CloudTargets::new(&d, None, &clouds, &dome, &u, &clamp, &repeat, 64, 64, &depth);
    assert!(!programs.ready(), "dormant clear sky must not compile cloud pipelines");
    assert!(!targets.active);
    assert_eq!(targets.bytes, 0);
    let rep = clouds.report(&f, Some(&targets), &dome, None);
    assert_eq!(rep["active"], false);
    assert_eq!(rep["bytes"], 0);
    assert_eq!(rep["resolution"], json!([0, 0]));
    assert_eq!(rep["shadowMapSize"], json!([0, 0]));

    // Diagnostic on dormant scene writes (0.0, 1.0, 0.0, 0.0) everywhere.
    let diag = run_diagnostic(&d, &q, &programs, &u, &depth, &targets, 0, 64, 64);
    for px in &diag {
        assert_eq!(*px, [0.0, 1.0, 0.0, 0.0]);
    }

    // 2. Compact tier allocates compact LUTs (< 1.5 MiB shared) and runs cleanly.
    let game_c = cloudy_game(0.65, 0.4, 7);
    let mut dome_c = Dome::new(&d, &game_c, true);
    let mut clouds_c = CloudSystem::new(&d, &q, Tier::Compact);
    let mut w_c: Weather = (&game_c.environment).into();
    let (fc, rc_c) = build_frame(
        &q,
        &mut dome_c,
        &game_c.environment,
        &mut w_c,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 45.0, -100.0),
        None,
        64,
        64,
        0,
        true,
        true,
        clouds_c.shadow_size,
    );
    q.write_buffer(&u, 0, bytemuck::bytes_of(&fc));
    assert!(rc_c.active);
    assert!(clouds_c.ensure_active(
        &d,
        &q,
        &programs,
        &u,
        &mut dome_c,
        &repeat,
        rc_c.seed,
        rc_c.sky_coupled
    ));
    assert_eq!(clouds_c.shape_size, 64);
    assert_eq!(clouds_c.weather_size, 128);
    assert_eq!(clouds_c.shadow_size, 128);
    assert_eq!(dome_c.cloud_sky_dims(), [64, 32]);
    let shared_bytes = clouds_c.bytes() + dome_c.cloud_sky_bytes();
    assert!(
        shared_bytes < 1_500_000,
        "compact shared cloud VRAM {shared_bytes} exceeds 1.5 MiB"
    );
    let targets_c = CloudTargets::new(
        &d,
        Some(&programs),
        &clouds_c,
        &dome_c,
        &u,
        &clamp,
        &repeat,
        64,
        64,
        &depth,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    clouds_c.record_shared(&mut cmd, &programs, &fc, &dome_c, None);
    targets_c.record(&mut cmd, &programs, 0, None);
    q.submit([cmd.finish()]);
    let diag_c = run_diagnostic(&d, &q, &programs, &u, &depth, &targets_c, 0, 64, 64);
    assert!(diag_c.iter().all(|p| p.iter().all(|v| v.is_finite())));
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn cloud_host_trait_contract_matches_direct_lifecycle() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let (clamp, repeat, _) = samplers(&d);
    let host = AtmosphereCloudHost;

    let game = cloudy_game(0.70, 0.35, 13);
    let mut dome = Dome::new(&d, &game, true);
    let mut sys = host.create_system(&d, &q, Tier::Compact);
    let u = empty(
        &d,
        "host contract frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );
    let depth = Image::new(&d, "host depth", 64, 64, DEPTH);
    write_depth_split(&d, &q, &depth, 0.0, 0.0, 0.0);

    // Dormant create_targets accepts programs = None cleanly.
    let mut targets = host.create_targets(
        &d,
        None,
        sys.as_ref(),
        &dome,
        &u,
        &clamp,
        &repeat,
        64,
        64,
        &depth,
    );
    assert!(!targets.active());
    assert_eq!(targets.bytes(), 0);

    let mut weather: Weather = (&game.environment).into();
    let (mut f, _) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut weather,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 50.0, -100.0),
        None,
        64,
        64,
        0,
        true,
        true,
        sys.shadow_size(),
    );
    let sun_dir = f.sun.truncate();
    let rc = host.setup_frame(
        &mut f,
        &game.environment,
        &weather,
        vec3(0.0, 50.0, -100.0),
        sun_dir,
        0,
        false,
        sys.shadow_size(),
    );
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f));
    assert!(rc.active);

    let pipes = host.create_pipelines(&d);
    let _diag_pipe = pipes.diagnostic();
    assert!(sys.ensure_active(
        &d,
        &q,
        pipes.as_ref(),
        &u,
        &mut dome,
        &repeat,
        rc.seed,
        rc.sky_coupled
    ));
    assert!(sys.is_allocated());
    assert!(sys.sky_coupled());
    assert!(sys.bytes() > 0);

    targets.rebind(
        &d,
        pipes.as_ref(),
        sys.as_ref(),
        &dome,
        &u,
        &clamp,
        &repeat,
        64,
        64,
        &depth,
    );
    assert!(targets.active());
    assert!(targets.bytes() > 0);
    let _ = (targets.hist_image(0), targets.meta_image(0), targets.hist_view(0), targets.meta_view(0));

    let mut cmd = d.create_command_encoder(&Default::default());
    sys.record_shared(&mut cmd, pipes.as_ref(), &f, &dome, None);
    targets.record(&mut cmd, pipes.as_ref(), 0, None);
    q.submit([cmd.finish()]);

    let rep = sys.report(&f, Some(targets.as_ref()), &dome, None);
    assert_eq!(rep["active"], true);
    assert_eq!(rep["resolution"], json!([32, 32]));
    assert_eq!(rep["shadowMapSize"], json!([128, 128]));
    assert_eq!(rep["targetBytes"], json!(targets.bytes()));
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn procedural_luts_are_deterministic_seamless_and_non_degenerate() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let programs = CloudPrograms::new(&d, false);
    let (_, repeat, _) = samplers(&d);
    let game = cloudy_game(0.6, 0.4, 42);
    let u = empty(
        &d,
        "lut frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );

    let mut dome_a = Dome::new(&d, &game, true);
    let mut a = CloudSystem::new(&d, &q, Tier::Compact);
    assert!(a.ensure_active(&d, &q, &programs, &u, &mut dome_a, &repeat, 42, true));

    let shape_a = read_tex_3d_rgba8(&d, &q, a._shape_tex.as_ref().unwrap(), a.shape_size);
    let detail_a = read_tex_3d_rgba8(&d, &q, a._detail_tex.as_ref().unwrap(), a.detail_size);
    let weather_a = read_tex_2d_rgba8(&d, &q, a._weather_tex.as_ref().unwrap(), a.weather_size);

    // Every channel must exhibit genuine non-degenerate noise distribution.
    for (name, data) in [("shape", &shape_a), ("detail", &detail_a), ("weather", &weather_a)] {
        for ch in 0..4 {
            let n = data.len() as f64;
            let mean = data.iter().map(|p| p[ch] as f64 / 255.0).sum::<f64>() / n;
            let var = data
                .iter()
                .map(|p| {
                    let x = p[ch] as f64 / 255.0 - mean;
                    x * x
                })
                .sum::<f64>()
                / n;
            let std = var.sqrt();
            assert!(
                std > 0.035,
                "{name} ch{ch} too flat: mean={mean:.4} std={std:.4}"
            );
            assert!(
                mean > 0.05 && mean < 0.95,
                "{name} ch{ch} degenerate mean={mean:.4}"
            );
        }
    }

    // Seamless periodic tiling across boundaries (wrap diff must match interior smoothness).
    let edge = a.shape_size as usize;
    let idx3 = |x: usize, y: usize, z: usize| z * edge * edge + y * edge + x;
    let mut wrap_diff = 0.0f64;
    let mut interior_diff = 0.0f64;
    let mut samples = 0usize;
    for z in 0..edge {
        for y in 0..edge {
            wrap_diff += (shape_a[idx3(0, y, z)][0] as f64
                - shape_a[idx3(edge - 1, y, z)][0] as f64)
                .abs();
            interior_diff +=
                (shape_a[idx3(1, y, z)][0] as f64 - shape_a[idx3(0, y, z)][0] as f64).abs();
            samples += 1;
        }
    }
    let mean_wrap = wrap_diff / (samples as f64 * 255.0);
    let mean_int = interior_diff / (samples as f64 * 255.0);
    assert!(
        mean_wrap < mean_int * 2.0 + 0.03,
        "3D shape LUT seam discontinuity: wrap={mean_wrap:.4} vs interior={mean_int:.4}"
    );

    // Bit-for-bit determinism across independent GPU bakes with identical seed.
    let mut dome_b = Dome::new(&d, &game, true);
    let mut b = CloudSystem::new(&d, &q, Tier::Compact);
    assert!(b.ensure_active(&d, &q, &programs, &u, &mut dome_b, &repeat, 42, true));
    assert_eq!(
        shape_a,
        read_tex_3d_rgba8(&d, &q, b._shape_tex.as_ref().unwrap(), b.shape_size)
    );
    assert_eq!(
        detail_a,
        read_tex_3d_rgba8(&d, &q, b._detail_tex.as_ref().unwrap(), b.detail_size)
    );
    assert_eq!(
        weather_a,
        read_tex_2d_rgba8(&d, &q, b._weather_tex.as_ref().unwrap(), b.weather_size)
    );

    // Seed sensitivity: changing seed rebakes a distinct weather map.
    b.ensure_active(&d, &q, &programs, &u, &mut dome_b, &repeat, 1337, true);
    let weather_diff = read_tex_2d_rgba8(&d, &q, b._weather_tex.as_ref().unwrap(), b.weather_size);
    assert_ne!(weather_a, weather_diff, "seed change must change weather LUT");
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn all_altitudes_and_3d_depth_occlusion_without_haloing() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let programs = CloudPrograms::new(&d, false);
    let (clamp, repeat, _) = samplers(&d);
    let game = cloudy_game(0.78, 0.55, 19);
    let mut dome = Dome::new(&d, &game, true);
    let mut clouds = CloudSystem::new(&d, &q, Tier::Compact);
    let u = empty(
        &d,
        "alt frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );
    let (w_px, h_px) = (96u32, 64u32);
    let depth = Image::new(&d, "alt depth", w_px, h_px, DEPTH);
    write_depth_split(&d, &q, &depth, 0.0, 0.0, 0.0);

    let mut weather: Weather = (&game.environment).into();
    let (_, rc) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut weather,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 60.0, -100.0),
        None,
        w_px,
        h_px,
        0,
        true,
        true,
        clouds.shadow_size,
    );
    assert!(clouds.ensure_active(
        &d,
        &q,
        &programs,
        &u,
        &mut dome,
        &repeat,
        rc.seed,
        rc.sky_coupled
    ));
    let targets = CloudTargets::new(
        &d,
        Some(&programs),
        &clouds,
        &dome,
        &u,
        &clamp,
        &repeat,
        w_px,
        h_px,
        &depth,
    );

    // Evaluate all 4 altitude regimes: ground, inside-cloud fly-through, above-cloud, orbital 100 km.
    let regimes = [
        ("below_cloud", vec3(0.0, 10.0, 0.0), vec3(0.0, 55.0, -100.0), 1.0f32, 80.0f32),
        ("inside_cloud", vec3(0.0, 2100.0, 0.0), vec3(0.0, 2120.0, -100.0), 0.02, 40.0),
        ("above_cloud", vec3(0.0, 8500.0, 0.0), vec3(0.0, 8440.0, -100.0), 5.0, 60.0),
        ("orbital_100km", vec3(0.0, 100_000.0, 0.0), vec3(0.0, 99_900.0, -60.0), 85.0, 400.0),
    ];

    for (idx, (label, eye, target, min_depth_km, max_depth_km)) in regimes.iter().enumerate() {
        let mut w_cur = weather.clone();
        let (f, _) = build_frame(
            &q,
            &mut dome,
            &game.environment,
            &mut w_cur,
            *eye,
            *target,
            None,
            w_px,
            h_px,
            idx as u32,
            true,
            true,
            clouds.shadow_size,
        );
        q.write_buffer(&u, 0, bytemuck::bytes_of(&f));
        let mut cmd = d.create_command_encoder(&Default::default());
        targets.record(&mut cmd, &programs, 0, None);
        q.submit([cmd.finish()]);
        let diag = run_diagnostic(&d, &q, &programs, &u, &depth, &targets, 0, w_px, h_px);
        assert!(
            diag.iter().all(|p| p.iter().all(|v| v.is_finite())),
            "{label}: non-finite output"
        );
        let max_opacity = diag.iter().map(|p| p[3]).fold(0.0f32, f32::max);
        let max_luma = diag.iter().map(|p| p[0]).fold(0.0f32, f32::max);
        let cloudy_depths: Vec<f32> = diag.iter().filter(|p| p[3] > 0.15).map(|p| p[2]).collect();
        assert!(
            max_opacity > 0.25,
            "{label}: expected visible clouds, max_opacity={max_opacity}"
        );
        assert!(
            max_luma > 0.05,
            "{label}: expected lit clouds, max_luma={max_luma}"
        );
        assert!(
            !cloudy_depths.is_empty(),
            "{label}: no cloudy pixels with opacity > 0.15"
        );
        let mean_depth = cloudy_depths.iter().sum::<f32>() / cloudy_depths.len() as f32;
        assert!(
            mean_depth >= *min_depth_km && mean_depth <= *max_depth_km,
            "{label}: mean cloud depth {mean_depth:.2} km outside [{min_depth_km}, {max_depth_km}]"
        );
    }

    // 3D depth occlusion check (below cloud): solid wall at d = 250 m on left half, sky (0.0) on right half.
    // Reverse-Z perspective RH with near=0.1, far=2000.0 -> z_ndc = near*(far - d)/(d*(far - near)).
    let near = 0.1f32;
    let far = 2000.0f32;
    let z_250m = (near * (far - 250.0)) / (250.0 * (far - near));
    write_depth_split(&d, &q, &depth, (w_px / 2) as f32, z_250m, 0.0);
    let mut w_occ = weather.clone();
    let (f_occ, _) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut w_occ,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 55.0, -100.0),
        None,
        w_px,
        h_px,
        10,
        true,
        true,
        clouds.shadow_size,
    );
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f_occ));
    let mut cmd = d.create_command_encoder(&Default::default());
    targets.record(&mut cmd, &programs, 0, None);
    q.submit([cmd.finish()]);
    let diag_occ = run_diagnostic(&d, &q, &programs, &u, &depth, &targets, 0, w_px, h_px);

    // Even the trace samples omitted by the Bayer pattern know the wall is
    // entirely in front of the cloud shells. Only the sky still needs a march.
    let tags = read_tex_2d_hdr(&d, &q, &targets.raw_meta.texture, targets.width, targets.height);
    for (index, tag) in tags.iter().enumerate() {
        let wall = index as u32 % targets.width < targets.width / 2;
        assert_eq!(tag[2] == 2., wall, "wrong clear-ray mark at {index}");
    }

    // Every pixel on the foreground occluded left half (including 1px next to silhouette!) must have ~0 cloud opacity.
    let mut left_max_opacity = 0.0f32;
    let mut right_max_opacity = 0.0f32;
    for y in 0..h_px {
        for x in 0..w_px {
            let op = diag_occ[(y * w_px + x) as usize][3];
            if x < w_px / 2 {
                left_max_opacity = left_max_opacity.max(op);
            } else {
                right_max_opacity = right_max_opacity.max(op);
            }
        }
    }
    assert!(
        left_max_opacity < 0.015,
        "foreground geometry suffered cloud silhouette haloing: left_max_opacity={left_max_opacity}"
    );
    assert!(
        right_max_opacity > 0.30,
        "sky half should show clouds: right_max_opacity={right_max_opacity}"
    );

    // Inside-cloud geometry piercing: object at d = 250 m inside cloud deck shows partial foreground cloud (< sky half).
    let (f_pierce, _) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut w_occ,
        vec3(0.0, 2100.0, 0.0),
        vec3(0.0, 2110.0, -100.0),
        None,
        w_px,
        h_px,
        11,
        true,
        true,
        clouds.shadow_size,
    );
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f_pierce));
    let mut cmd = d.create_command_encoder(&Default::default());
    targets.record(&mut cmd, &programs, 0, None);
    q.submit([cmd.finish()]);
    // The same geometry now lies inside the deck and has clouds in front.
    let tags = read_tex_2d_hdr(&d, &q, &targets.raw_meta.texture, targets.width, targets.height);
    assert!(tags.iter().all(|tag| tag[2] != 2.));
    let diag_pierce = run_diagnostic(&d, &q, &programs, &u, &depth, &targets, 0, w_px, h_px);
    let mut left_sum = 0.0f32;
    let mut right_sum = 0.0f32;
    let half_px = ((w_px / 2) * h_px) as f32;
    for y in 0..h_px {
        for x in 0..w_px {
            let op = diag_pierce[(y * w_px + x) as usize][3];
            if x < w_px / 2 {
                left_sum += op;
            } else {
                right_sum += op;
            }
        }
    }
    let left_mean = left_sum / half_px;
    let right_mean = right_sum / half_px;
    assert!(
        right_mean > left_mean + 0.05,
        "inside-cloud occlusion must integrate only up to solid geometry: left={left_mean:.3} right={right_mean:.3}"
    );
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn cloud_shadow_map_and_inject_medium_god_ray_modulation() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let programs = CloudPrograms::new(&d, false);
    let (clamp, repeat, cmp) = samplers(&d);
    let game = cloudy_game(0.74, 0.0, 31);
    let mut dome = Dome::new(&d, &game, true);
    let mut clouds = CloudSystem::new(&d, &q, Tier::Compact);
    let u = empty(
        &d,
        "shadow frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );

    let mut weather: Weather = (&game.environment).into();
    weather.fog = 0.65;
    let (mut f, rc) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut weather,
        vec3(0.0, 20.0, 0.0),
        vec3(0.0, 20.0, -80.0),
        None,
        64,
        64,
        0,
        true,
        true,
        clouds.shadow_size,
    );
    // Ensure sunlit hazy volume grid is active.
    f.aerial = vec4(0.003, 0.0005, 0.0, 0.0025);
    f.air_counts = [0, 0, 160, 1];
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f));
    assert!(clouds.ensure_active(
        &d,
        &q,
        &programs,
        &u,
        &mut dome,
        &repeat,
        rc.seed,
        rc.sky_coupled
    ));

    let mut cmd = d.create_command_encoder(&Default::default());
    clouds.record_shared(&mut cmd, &programs, &f, &dome, None);
    q.submit([cmd.finish()]);

    // Verify 2D volumetric cloud shadow map has spatially varying transmittance & valid altitudes.
    let s_px = read_tex_2d_hdr(
        &d,
        &q,
        &clouds.shadow_image.texture,
        clouds.shadow_size,
        clouds.shadow_size,
    );
    assert!(s_px.iter().all(|p| p.iter().all(|v| v.is_finite())));
    let min_t = s_px.iter().map(|p| p[0]).fold(1.0f32, f32::min);
    let max_t = s_px.iter().map(|p| p[0]).fold(0.0f32, f32::max);
    let hits = s_px.iter().filter(|p| p[3] > 0.01).count();
    assert!(
        hits > 100,
        "expected substantial cloud shadow coverage, got {hits} hits"
    );
    assert!(
        min_t < 0.72 && max_t > 0.85,
        "expected spatially varying shadow map, min={min_t:.3} max={max_t:.3}"
    );
    for p in s_px.iter().filter(|p| p[3] > 0.05) {
        assert!(
            p[1] >= 1150.0 && p[2] <= 3450.0 && p[2] >= p[1] - 1.0,
            "bad shadow altitude bounds: {:?}",
            p
        );
    }

    // Now run the REAL `inject_medium` compute shader from `air.wgsl` with and without cloud shadows!
    let post = shader_f16(&d, "test image formation", &shader_source::image_formation(), false);
    let inject = cs(&d, &post, "inject_medium");
    let grid_size = [32u32, 16, 16];
    let make_3d = |label: &'static str| {
        d.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d {
                width: grid_size[0],
                height: grid_size[1],
                depth_or_array_layers: grid_size[2],
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D3,
            format: HDR,
            usage: w::TextureUsages::STORAGE_BINDING
                | w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let scatter_out = make_3d("test scatter out");
    let scatter_prev = make_3d("test scatter prev");
    let sun_pair = d.create_texture(&w::TextureDescriptor {
        label: Some("dummy sun pair"),
        size: w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 2,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: DEPTH,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let local_depth = d.create_texture(&w::TextureDescriptor {
        label: Some("dummy local depth"),
        size: w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: DEPTH,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    // Clear dummy shadow maps to 1.0 (unoccluded terrain shadow) so only cloud_shadow modulates sun shafts!
    let mut clear_cmd = d.create_command_encoder(&Default::default());
    for layer in 0..2 {
        let v = sun_pair.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2),
            base_array_layer: layer,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let _pass = clear_cmd.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("clear sun"),
            color_attachments: &[],
            depth_stencil_attachment: z_attach_shadow(&v),
            ..Default::default()
        });
    }
    {
        let v = local_depth.create_view(&w::TextureViewDescriptor {
            dimension: Some(w::TextureViewDimension::D2),
            base_array_layer: 0,
            array_layer_count: Some(1),
            ..Default::default()
        });
        let _pass = clear_cmd.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("clear local"),
            color_attachments: &[],
            depth_stencil_attachment: z_attach_shadow(&v),
            ..Default::default()
        });
    }
    q.submit([clear_cmd.finish()]);

    let profiles = d.create_texture(&w::TextureDescriptor {
        label: Some("dummy profiles"),
        size: w::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: w::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let accel = empty(&d, "dummy accel", w::BufferUsages::STORAGE, 64);
    let lights = empty(&d, "dummy lights", w::BufferUsages::STORAGE, 64);
    let clusters = empty(&d, "dummy clusters", w::BufferUsages::STORAGE, 64);
    let lamp_book = empty(&d, "dummy lamp book", w::BufferUsages::UNIFORM, 44_032);
    let lamp_tables = empty(&d, "dummy lamp tables", w::BufferUsages::UNIFORM, 10_240);

    let sun_pair_v = sun_pair.create_view(&w::TextureViewDescriptor {
        dimension: Some(w::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let local_depth_v = local_depth.create_view(&w::TextureViewDescriptor {
        dimension: Some(w::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let profiles_v = profiles.create_view(&w::TextureViewDescriptor {
        dimension: Some(w::TextureViewDimension::D2Array),
        ..Default::default()
    });
    let out_v = scatter_out.create_view(&Default::default());
    let prev_v = scatter_prev.create_view(&Default::default());

    let bg = group(
        &d,
        &inject,
        &[
            buf(0, &u),
            sample(4, &clamp),
            tex(8, &sun_pair_v),
            buf(13, &accel),
            sample(23, &repeat),
            buf(28, &lights),
            buf(29, &clusters),
            tex(30, &out_v),
            tex(32, &prev_v),
            tex(33, &local_depth_v),
            buf(44, &lamp_book),
            tex(45, &profiles_v),
            buf(46, &lamp_tables),
            tex(47, clouds.shadow_view()),
            sample(34, &cmp),
        ],
    );
    // One texel of the farthest depth: nothing hides the air.
    let behind = d.create_texture(&w::TextureDescriptor {
        label: Some("nothing in front of the air"),
        size: w::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        format: TextureFormat::R32Float,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let hides = d.create_bind_group(&w::BindGroupDescriptor {
        label: Some("what hides the air"),
        layout: &inject.get_bind_group_layout(1),
        entries: &[tex(0, &behind.create_view(&Default::default()))],
    });
    let run = |label: &str| {
        let mut cmd = d.create_command_encoder(&Default::default());
        let mut pass = cmd.begin_compute_pass(&w::ComputePassDescriptor { label: Some(label), timestamp_writes: None });
        pass.set_pipeline(&inject);
        pass.set_bind_group(0, &bg, &[]);
        pass.set_bind_group(1, &hides, &[]);
        pass.dispatch_workgroups(grid_size[0] / 4, grid_size[1] / 4, grid_size[2] / 4);
        drop(pass);
        q.submit([cmd.finish()]);
    };

    // Run 1: cloud shadows OFF (`cloud_ctrl[1] = 0`)
    f.cloud_ctrl[1] = 0;
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f));
    run("inject clear");
    let froxels_unshadowed = read_tex_3d_hdr(&d, &q, &scatter_out, grid_size);

    // Run 2: cloud shadows ON (`cloud_ctrl[1] = 1`), shifting focus so shadowed band crosses view frustum.
    // Find the darkest shadow texel in the baked shadow map and place the froxel camera directly under it.
    let (dark_idx, _) = s_px
        .iter()
        .enumerate()
        .min_by(|a, b| a.1[0].total_cmp(&b.1[0]))
        .unwrap();
    let dx = ((dark_idx as u32 % clouds.shadow_size) as f32 + 0.5) / clouds.shadow_size as f32;
    let dy = ((dark_idx as u32 / clouds.shadow_size) as f32 + 0.5) / clouds.shadow_size as f32;
    // Reconstruct world position on y = 20 that maps to that darkest texel.
    let u_ax = f.cloud_shadow_u.truncate();
    let v_ax = f.cloud_shadow_v.truncate();
    let p_perp = u_ax * ((dx - f.cloud_shadow_u.w) / u_ax.length_squared())
        + v_ax * ((dy - f.cloud_shadow_v.w) / v_ax.length_squared());
    let l = f.sun.truncate().normalize();
    let t_ground = (20.0 - p_perp.y) / l.y.max(0.05);
    let dark_eye = p_perp + l * t_ground;
    let dark_target = dark_eye + vec3(0.0, 0.0, -80.0);
    let view = Mat4::look_to_rh(dark_eye, vec3(0.0, 0.0, -1.0), Vec3::Y);
    let (near, far) = (0.1f32, 2000.0f32);
    let proj = perspective_reverse_z(55.0f32.to_radians(), 1.0, near, far);
    f.clip = proj * view;
    f.previous = f.clip;
    let (inv_clip, camera_dir) = inverse_clip_reverse_z(view, proj, Vec2::ZERO, dark_eye, near, far);
    f.inv_clip = inv_clip;
    f.clip_planes = vec4(near, far, near.recip(), far.recip());
    f.camera_dir = camera_dir.extend(0.0);
    f.eye = dark_eye.extend(0.0);
    f.view = dark_target.extend(0.0);
    f.cloud_ctrl[1] = 1;
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f));
    run("inject cloud shadow");
    let froxels_shadowed = read_tex_3d_hdr(&d, &q, &scatter_out, grid_size);

    // Run 3: a wall 30 m ahead fills the picture. The air before it stays as it was, and
    // the air behind it is left out.
    let wall = f.clip * (dark_eye + vec3(0., 0., -30.)).extend(1.);
    q.write_texture(
        behind.as_image_copy(),
        bytemuck::bytes_of(&(wall.z / wall.w)),
        w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: None },
        behind.size(),
    );
    run("inject before a wall");
    let froxels_walled = read_tex_3d_hdr(&d, &q, &scatter_out, grid_size);
    let (across, deep) = (grid_size[0] as usize * grid_size[1] as usize, grid_size[2] as usize);
    let at = |slice: usize| (1. + f.air_counts[2] as f32).powf(slice as f32 / (deep - 1) as f32) - 1.;
    let mut left_out = 0;
    for (i, (walled, free)) in froxels_walled.iter().zip(&froxels_shadowed).enumerate() {
        let slice = i / across;
        if at(slice.saturating_sub(1)) < 30. {
            assert_eq!(walled, free, "a cell {} m away has other air", at(slice));
        }
        left_out += usize::from(walled[3] < 0.);
    }
    // Three cells behind it stay, and towards the corners the wall is farther away.
    let behind_wall = (3..deep).filter(|&k| at(k - 3) > 38.).count() * across;
    assert!(behind_wall > 0 && left_out == behind_wall, "{left_out} cells left out and {behind_wall} behind the wall");

    let luma_sum = |v: &[[f32; 4]]| {
        v.iter()
            .map(|p| p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722)
            .sum::<f32>()
            / v.len() as f32
    };
    let mean_unshadowed = luma_sum(&froxels_unshadowed);
    let mean_shadowed = luma_sum(&froxels_shadowed);
    assert!(
        mean_unshadowed > 0.0001 && mean_shadowed < mean_unshadowed * 0.94,
        "volumetric cloud shadows must darken inject_medium sun shafts: unshadowed={mean_unshadowed:.6} shadowed={mean_shadowed:.6}"
    );
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn sky_dome_coupling_temporal_convergence_and_cut_reset_parity() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let programs = CloudPrograms::new(&d, false);
    let (clamp, repeat, _) = samplers(&d);
    let mut game = cloudy_game(0.80, 0.45, 55);
    game.environment.atmosphere.as_mut().unwrap().drawn_light = true;
    let mut dome = Dome::new(&d, &game, true);
    let mut clouds = CloudSystem::new(&d, &q, Tier::Compact);
    let u = empty(
        &d,
        "sky temp frame",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Frame>(),
    );

    // 1. Verify diffuse SH coupling on overcast clouds vs clear sky.
    let mut clear_game = game.clone();
    clear_game.environment.clouds = 0.0;
    clear_game.environment.atmosphere = None;
    let mut clear_dome = Dome::new(&d, &clear_game, true);
    let mut clear_w: Weather = (&clear_game.environment).into();
    let clear_ambient = clear_dome.illuminate(
        &q,
        &clear_game.environment,
        &mut clear_w,
        vec3(0.0, 10.0, 0.0),
        0.0,
        false,
    ).ambient_color;
    assert_eq!(
        clear_dome.diffuse,
        [Vec4::ZERO; 9],
        "clear procedural sky keeps legacy SH path"
    );

    let (w_px, h_px) = (64u32, 64u32);
    let depth = Image::new(&d, "sky depth", w_px, h_px, DEPTH);
    write_depth_split(&d, &q, &depth, 0.0, 0.0, 0.0);
    let mut weather: Weather = (&game.environment).into();
    let (f0, rc) = build_frame(
        &q,
        &mut dome,
        &game.environment,
        &mut weather,
        vec3(0.0, 10.0, 0.0),
        vec3(0.0, 55.0, -100.0),
        None,
        w_px,
        h_px,
        0,
        true,
        true,
        clouds.shadow_size,
    );
    assert!(
        dome.diffuse[0].truncate().length() > 0.05,
        "overcast cloud SH L0 must be positive: {:?}",
        dome.diffuse[0]
    );
    assert!(dome.diffuse.iter().all(|v| v.is_finite()));
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f0));
    assert!(clouds.ensure_active(
        &d,
        &q,
        &programs,
        &u,
        &mut dome,
        &repeat,
        rc.seed,
        rc.sky_coupled
    ));

    // Bake cloud-coupled equirectangular reflection sky dome and verify clouds appear in upper hemisphere.
    let mut cmd = d.create_command_encoder(&Default::default());
    clouds.record_shared(&mut cmd, &programs, &f0, &dome, None);
    q.submit([cmd.finish()]);
    let [sw, sh] = dome.cloud_sky_dims();
    let sky_px = read_tex_2d_hdr(&d, &q, dome.cloud_sky_texture().unwrap(), sw, sh);
    assert!(sky_px.iter().all(|p| p.iter().all(|v| v.is_finite())));
    let upper = &sky_px[..(sw * (sh / 2)) as usize];
    let min_sky_trans = upper.iter().map(|p| p[3]).fold(1.0f32, f32::min);
    let max_sky_rad = upper
        .iter()
        .map(|p| p[0].max(p[1]).max(p[2]))
        .fold(0.0f32, f32::max);
    assert!(
        min_sky_trans < 0.75,
        "cloud sky dome must attenuate upper hemisphere: min_trans={min_sky_trans}"
    );
    assert!(
        max_sky_rad > 0.1,
        "cloud sky dome must carry lit cloud radiance: max_rad={max_sky_rad}"
    );
    // Past the probe grids the ground takes its light from the harmonics, and
    // inside them from this dome. A border shows where the two differ.
    let up = |d: &Dome| d.diffuse[0].truncate() + d.diffuse[2].truncate() + d.diffuse[7].truncate() * 2.0;
    let (mut drawn, mut area) = (Vec3::ZERO, 0.0);
    for (i, p) in upper.iter().enumerate() {
        let (a, y) = (((i as u32 / sw) as f32 + 0.5) * std::f32::consts::PI / sh as f32).sin_cos();
        drawn += vec3(p[0], p[1], p[2]) * (a * y);
        area += a * y;
    }
    let share = up(&dome) * area / drawn;
    assert!(share.min_element() > 0.65 && share.max_element() < 1.5, "harmonics hold {share} times the light of the drawn sky");
    // Half a cover draws hardly any cloud, so it has to light like a clear sky.
    let mut fair_game = game.clone();
    fair_game.environment.clouds = 0.45;
    let mut fair_dome = Dome::new(&d, &fair_game, true);
    let mut fair_w: Weather = (&fair_game.environment).into();
    let fair = fair_dome.illuminate(&q, &fair_game.environment, &mut fair_w, vec3(0.0, 10.0, 0.0), 0.0, false);
    let share = fair.ambient_color / clear_ambient;
    assert!(share.min_element() > 0.9 && share.max_element() < 1.1, "fair weather holds {share} times the light of a clear sky");

    // 2. Temporal convergence across 8 frames + exact camera-cut reset parity.
    let targets = CloudTargets::new(
        &d,
        Some(&programs),
        &clouds,
        &dome,
        &u,
        &clamp,
        &repeat,
        w_px,
        h_px,
        &depth,
    );
    let mut cmd = d.create_command_encoder(&Default::default());
    targets.record(&mut cmd, &programs, 0, None);
    q.submit([cmd.finish()]);
    let ref_cut = read_tex_2d_hdr(&d, &q, &targets.hist[0].texture, targets.width, targets.height);

    let mut prev_clip = f0.clip;
    for step in 1..=8u32 {
        let idx = (step % 2) as usize;
        let pan = step as f32 * 0.4;
        let mut w_step = weather.clone();
        let (fs, _) = build_frame(
            &q,
            &mut dome,
            &game.environment,
            &mut w_step,
            vec3(pan, 10.0, 0.0),
            vec3(pan, 55.0, -100.0),
            Some(prev_clip),
            w_px,
            h_px,
            step,
            false,
            true,
            clouds.shadow_size,
        );
        q.write_buffer(&u, 0, bytemuck::bytes_of(&fs));
        let mut cmd = d.create_command_encoder(&Default::default());
        targets.record(&mut cmd, &programs, idx, None);
        q.submit([cmd.finish()]);
        let cur = read_tex_2d_hdr(
            &d,
            &q,
            &targets.hist[idx].texture,
            targets.width,
            targets.height,
        );
        assert!(
            cur.iter().all(|p| p.iter().all(|v| v.is_finite() && *v >= 0.0)),
            "temporal frame {step} non-finite/negative"
        );
        prev_clip = fs.clip;
    }

    // Poison both history buffers with extreme magenta garbage, then submit a camera-cut frame (`reset = true`)
    // matching `f0`. The output MUST match `ref_cut` bit-for-bit!
    let poison_px: [u16; 4] = [
        f32_to_f16_bits(100.0),
        f32_to_f16_bits(0.0),
        f32_to_f16_bits(100.0),
        f32_to_f16_bits(0.0),
    ];
    let poison_row = vec![poison_px; targets.width as usize];
    let poison_img: Vec<u8> = (0..targets.height)
        .flat_map(|_| bytemuck::cast_slice(&poison_row).iter().copied())
        .collect();
    for h_img in &targets.hist {
        q.write_texture(
            h_img.texture.as_image_copy(),
            &poison_img,
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(targets.width * 8),
                rows_per_image: Some(targets.height),
            },
            w::Extent3d {
                width: targets.width,
                height: targets.height,
                depth_or_array_layers: 1,
            },
        );
    }
    q.write_buffer(&u, 0, bytemuck::bytes_of(&f0));
    let mut cmd = d.create_command_encoder(&Default::default());
    targets.record(&mut cmd, &programs, 0, None);
    q.submit([cmd.finish()]);
    let after_cut = read_tex_2d_hdr(&d, &q, &targets.hist[0].texture, targets.width, targets.height);
    assert_eq!(
        ref_cut, after_cut,
        "camera-cut reset must discard poisoned temporal history bit-for-bit"
    );
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

#[test]
fn reverse_z_resolves_thin_markings_across_halton_jitter_and_extended_far_plane() {
    let Some((d, q)) = gpu() else { return };
    let scope = d.push_error_scope(w::ErrorFilter::Validation);
    let wgsl = r#"
struct Params {
    clip: mat4x4f,
    top_color: vec4f,
    base_color: vec4f,
    // xyz = base quad center, w = half-size; sep = normal separation along +Y
    quad: vec4f,
    sep: vec4f,
}
@group(0) @binding(0) var<uniform> u: Params;
struct Out { @builtin(position) pos: vec4f, @location(0) color: vec4f }
@vertex fn vs(@builtin(vertex_index) v: u32, @builtin(instance_index) inst: u32) -> Out {
    let corners = array<vec2f, 6>(
        vec2f(-1., -1.), vec2f(1., -1.), vec2f(1., 1.),
        vec2f(-1., -1.), vec2f(1., 1.), vec2f(-1., 1.),
    );
    let c = corners[v] * u.quad.w;
    // Slight 18° tilt along Z so subpixel jitter shifts depth across pixels (like ER-02's bridge).
    let tilt = c.y * 0.32;
    let lift = select(0.0, u.sep.x, inst == 1u);
    let p = u.quad.xyz + vec3f(c.x, tilt + lift, c.y);
    return Out(u.clip * vec4f(p, 1.0), select(u.base_color, u.top_color, inst == 1u));
}
@fragment fn fs(v: Out) -> @location(0) vec4f { return v.color; }
"#;
    let module = d.create_shader_module(w::ShaderModuleDescriptor {
        label: Some("reverse-z precision test"),
        source: w::ShaderSource::Wgsl(wgsl.into()),
    });
    let pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
        label: Some("reverse-z precision pipe"),
        layout: None,
        vertex: w::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(w::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(true),
            depth_compare: Some(w::CompareFunction::GreaterEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(w::FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(w::ColorTargetState {
                format: HDR,
                blend: None,
                write_mask: w::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct Params {
        clip: [f32; 16],
        top: [f32; 4],
        base: [f32; 4],
        quad: [f32; 4],
        sep: [f32; 4],
    }
    // At 64 px the oblique plane is only 14 rows tall in the first case.
    // Use enough resolution for the full 24 x 24 patch even on the far edge
    // of the most foreshortened case (14 px from center before jitter).
    let (w_px, h_px) = (192u32, 192u32);
    let color = Image::new(&d, "rz color", w_px, h_px, HDR);
    let depth = Image::new(&d, "rz depth", w_px, h_px, DEPTH);
    let u = empty(
        &d,
        "rz params",
        w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        std::mem::size_of::<Params>(),
    );
    let bg = group(&d, &pipe, &[buf(0, &u)]);
    let halton = |mut i: u32, base: u32| -> f32 {
        let (mut f, mut r) = (1.0f32, 0.0f32);
        while i > 0 {
            f /= base as f32;
            r += f * (i % base) as f32;
            i /= base;
        }
        r - 0.5
    };
    // Test ER-01 (19 mm at 230 & 300 m), ER-02 (46.5 mm at 300 m across 8 Halton jitter phases),
    // and ER-04 (20 mm at 1000 m with extended live far=2000 m).
    let cases = [
        ("ER-01 19mm @ 230m", 0.07f32, 490.0f32, 230.0f32, 0.019f32, 40.0f32),
        ("ER-01 19mm @ 300m", 0.07, 490.0, 300.0, 0.019, 50.0),
        ("ER-02 46.5mm @ 300m", 0.07, 490.0, 300.0, 0.0465, 50.0),
        ("ER-04 20mm @ 1000m (far=2000m)", 0.07, 2000.0, 1000.0, 0.020, 140.0),
    ];
    for (label, near, far, dist, sep, half) in cases {
        let eye = vec3(0.0, dist * 0.6, dist * 0.8);
        let view = Mat4::look_at_rh(eye, Vec3::ZERO, Vec3::Y);
        let proj = perspective_reverse_z(32.0f32.to_radians(), 1.0, near, far);
        for phase in 1..=8u32 {
            let jx = halton(phase, 2) * 2.0 / w_px as f32;
            let jy = halton(phase, 3) * 2.0 / h_px as f32;
            let clip = Mat4::from_translation(vec3(jx, jy, 0.0)) * proj * view;
            let params = Params {
                clip: clip.to_cols_array(),
                top: [0.0, 1.0, 0.0, 1.0],
                base: [1.0, 0.0, 0.0, 1.0],
                quad: [0.0, 0.0, 0.0, half],
                sep: [sep, 0.0, 0.0, 0.0],
            };
            q.write_buffer(&u, 0, bytemuck::bytes_of(&params));
            // Draw base first then top (instance 0 then 1), AND reverse draw order (1 then 0)
            // to guarantee depth separation does not depend on draw order.
            for order in [0..2u32, 1..2u32] {
                let mut cmd = d.create_command_encoder(&Default::default());
                {
                    let mut pass = cmd.begin_render_pass(&w::RenderPassDescriptor {
                        label: Some("rz pass"),
                        color_attachments: &[attach(&color.view, false)],
                        depth_stencil_attachment: z_attach_scene(&depth.view),
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipe);
                    pass.set_bind_group(0, &bg, &[]);
                    if order.start == 0 {
                        pass.draw(0..6, 0..2);
                    } else {
                        pass.draw(0..6, 1..2);
                        pass.draw(0..6, 0..1);
                    }
                }
                q.submit([cmd.finish()]);
                let px = read_tex_2d_hdr(&d, &q, &color.texture, w_px, h_px);
                let mut green = 0usize;
                let mut red = 0usize;
                // Sample inner region well away from silhouette edges.
                for y in (h_px / 2 - 12)..(h_px / 2 + 12) {
                    for x in (w_px / 2 - 12)..(w_px / 2 + 12) {
                        let p = px[(y * w_px + x) as usize];
                        if p[1] > 0.5 && p[0] < 0.1 {
                            green += 1;
                        }
                        if p[0] > 0.5 && p[1] < 0.1 {
                            red += 1;
                        }
                    }
                }
                assert!(
                    green == 24 * 24 && red == 0,
                    "{label} phase={phase} order={order:?}: Z-fighting detected! green={green} red={red}"
                );
            }
        }
    }
    assert!(
        wait(Some(&d), scope.pop()).is_none(),
        "unexpected wgpu validation error"
    );
}

// Probe the shipped temporal pass at (0, 0). Each pixel describes the HDR
// colour + depth, motion in pixels + reactive mask, and prior colour + depth.
type TemporalPixel = [[f32; 4]; 3];
fn temporal_probe() -> Option<impl Fn(f32, bool, &dyn Fn(i32, i32) -> TemporalPixel) -> f32> {
    let (d, q) = gpu()?;
    const W: u32 = 64;
    const H: u32 = 8;
    const X: u32 = W / 2;
    let module = shader_f16(
        &d,
        "temporal coverage",
        &shader_source::image_formation(),
        false,
    );
    let programs = render::temporal::Temporal::new(&d, &module);
    let sampler = d.create_sampler(&w::SamplerDescriptor {
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        ..Default::default()
    });
    let source = Image::with_usage(&d, "current", W, H, HDR, w::TextureUsages::COPY_DST);
    let vectors = Image::with_usage(&d, "motion", W, H, HDR, w::TextureUsages::COPY_DST);
    let history = Image::with_usage(&d, "previous", W, H, HDR, w::TextureUsages::COPY_DST);
    let result = Image::new(&d, "resolved", W, H, HDR);
    Some(
        move |phase: f32, cut: bool, pixel: &dyn Fn(i32, i32) -> TemporalPixel| {
            for (slot, image) in [&source, &vectors, &history].into_iter().enumerate() {
                let pixels: Vec<_> = (0..W * H)
                    .map(|i| {
                        let mut p =
                            pixel((i % W) as i32 - X as i32, (i / W) as i32 - (H / 2) as i32)[slot];
                        if slot == 1 {
                            p[0] = (p[0] + phase) / W as f32;
                        }
                        p.map(f32_to_f16_bits)
                    })
                    .collect();
                q.write_texture(
                    image.texture.as_image_copy(),
                    bytemuck::cast_slice(&pixels),
                    w::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(W * 8),
                        rows_per_image: None,
                    },
                    w::Extent3d {
                        width: W,
                        height: H,
                        depth_or_array_layers: 1,
                    },
                );
            }
            let mut f = Frame::default();
            f.screen = vec4(W as f32, H as f32, W as f32, H as f32);
            f.lens = vec4(1., 2. * phase / W as f32, 0., 1.);
            // Match the velocity from jitter so own_motion sees a stationary
            // surface. A zero projection would flag every tap as moving.
            f.previous = perspective_reverse_z(1., W as f32 / H as f32, 0.1, 100.);
            let (inverse, direction) = inverse_clip_reverse_z(
                Mat4::IDENTITY,
                f.previous,
                Vec2::new(f.lens.y, 0.),
                Vec3::ZERO,
                0.1,
                100.,
            );
            f.inv_clip = inverse;
            f.camera_dir = direction.extend(0.);
            f.settings[1] = u32::from(cut);
            f.grade.y = 1.;
            let params = upload(&d, "temporal frame", w::BufferUsages::UNIFORM, &[f]);
            let exposure = empty(&d, "temporal exposure", w::BufferUsages::STORAGE, 272);
            let bind = group(
                &d,
                &programs,
                &[
                    buf(0, &params),
                    tex(1, &source.view),
                    tex(2, &vectors.view),
                    sample(4, &sampler),
                    tex(5, &history.view),
                    buf(15, &exposure),
                ],
            );
            let mut cmd = d.create_command_encoder(&Default::default());
            quad(&mut cmd, "silhouette", programs.of(1., false), &bind, &result.view, None);
            q.submit([cmd.finish()]);
            let pixels = read_tex_2d_hdr(&d, &q, &result.texture, W, H);
            pixels[(W * (H / 2) + X) as usize][0]
        },
    )
}

// A tower covers half a pixel against bright distant clouds. Both jitter
// phases end at the same pixel after a three-pixel camera pan.
#[test]
fn moving_silhouette_keeps_coverage_only_when_both_layers_reproject() {
    let Some(probe) = temporal_probe() else { return };
    let sky = [0.95, 0.95, 0.95, 100.0];
    let wall = [0.05, 0.05, 0.05, 10.0];
    let resolve = |phase: f32, sky_motion: f32, depth: f32, cut: bool, reactive: f32| {
        probe(phase, cut, &|x, _| {
            let near = x > 0 || (x == 0 && phase < 0.);
            let history = match (x + 3).cmp(&0) {
                std::cmp::Ordering::Less => sky,
                std::cmp::Ordering::Equal => [0.5, 0.5, 0.5, depth],
                std::cmp::Ordering::Greater => wall,
            };
            [
                if near { wall } else { sky },
                [if near { 3. } else { sky_motion }, 0., reactive, 0.],
                history,
            ]
        })
    };
    for phase in [-0.0625, 0.0625] {
        let pan = resolve(phase, 3., 55., false, 0.);
        let cut = resolve(phase, 3., 55., true, 0.);
        let separated = resolve(phase, 0., 55., false, 0.);
        let stale = resolve(phase, 3., 900., false, 0.);
        let reactive = resolve(phase, 3., 55., false, 1.);
        assert!(
            (reactive - cut).abs() < 0.01,
            "reactive trail {reactive} vs {cut}"
        );
        assert!((pan - 0.5).abs() < 0.08, "unstable coverage {phase} {pan}");
        assert!((cut - 0.5).abs() > 0.35, "cut kept old coverage {cut}");
        assert!(
            (separated - cut).abs() < 0.01,
            "motion trail {separated} vs {cut}"
        );
        assert!((stale - cut).abs() < 0.01, "stale depth {stale} vs {cut}");
    }
}

#[test]
fn parked_subpixel_strip_survives_a_missed_phase_without_holding_a_scene_change() {
    let Some(probe) = temporal_probe() else { return };
    // A lit strip on a dark tower can fall between *all* samples in the
    // current 3x3 footprint. Only the preceding frame saw the strip.
    let wall = [0.05, 0.05, 0.05, 10.];
    for phase in [-0.375, 0.125] {
        let missed = |depth, cut, reactive, broad, speed| {
            probe(phase, cut, &|x, _| {
                let prev = if x == -(speed as i32) || broad {
                    [0.35, 0.35, 0.35, depth]
                } else {
                    wall
                };
                [wall, [speed, 0., reactive, 0.], prev]
            })
        };
        let strip = missed(10., false, 0., false, 0.);
        assert!((0.30..0.35).contains(&strip), "lost strip coverage {strip}");
        // One isolated history flag can be a missed grille slat. A receding
        // shadow leaves several changed pixels in the same neighbourhood.
        let flagged = |two: bool| {
            probe(phase, false, &|x, y| {
                let mut old = if x == 0 {
                    [0.35, 0.35, 0.35, 10.]
                } else {
                    wall
                };
                if x == 1 && (y == 1 || (two && y == -1)) {
                    old[3] += 1. / 128.; // Low bit of the f16 depth at 10.
                }
                [wall, [0.; 4], old]
            })
        };
        assert!(flagged(false) > 0.30, "isolated flag erased a stationary strip");
        assert!(flagged(true) < 0.065, "held a moving edge");

        // The same missed detail at a depth edge must disappear when a
        // continuous background is revealed across the whole footprint.
        let reveal = |edge: bool| {
            probe(phase, false, &|x, _| {
                let mut now = wall;
                if edge && x > 0 {
                    now[3] = 10.18;
                }
                let l = if x == 0 { 0.35 } else { wall[0] };
                [now, [0.; 4], [l, l, l, 9.875]] // Unmarked history depth.
            })
        };
        assert!(reveal(true) > 0.30, "lost a stationary depth edge");
        assert!(reveal(false) < 0.065, "held a departed foreground");

        for stale in [
            missed(10., true, 0., false, 0.),  // camera cut
            missed(75., false, 0., false, 0.), // no depth support
            missed(10., false, 1., false, 0.), // reactive surface
            missed(10., false, 0., true, 0.),  // whole patch changed
            missed(10., false, 0., false, 1.), // moving surface
        ] {
            assert!((stale - wall[0]).abs() < 0.015, "unexpected trail {stale}");
        }
        // A change of colour alone can leave the luminance exactly the same.
        let red = probe(phase, false, &|_, _| {
            [[0., 0., 0.95, 10.], [0.; 4], [0.95, 0., 0., 10.]]
        });
        assert!(red < 0.015, "kept previous colour {red}");
    }
    // Only the old footprint resolves the lit foreground sliver, but
    // both footprints contain the dark background. No carry across
    // independent motion or when a different surface covers the patch.
    let sliver = |far_speed, prior_background: bool| {
        probe(-0.375, false, &|x, _| {
            let now = if x > 0 {
                [0.05, 0.05, 0.05, 11.]
            } else {
                wall
            };
            let prev = if x == 0 || !prior_background {
                [0.35, 0.35, 0.35, 8.]
            } else {
                wall
            };
            [now, [if x > 0 { far_speed } else { 0. }, 0., 0., 0.], prev]
        })
    };
    assert!(sliver(0., true) > 0.30);
    assert!(sliver(3., true) < 0.065);
    assert!(sliver(0., false) < 0.065);

    // A coherent pan can keep some coverage where contrast remains, but
    // the same pan over a flat reveal must still erase the previous line.
    let panning = |level| {
        probe(0.125, false, &|x, _| {
            let now = if x > 0 {
                [level, level, level, 10.]
            } else {
                wall
            };
            let prev = if x == -3 {
                [0.35, 0.35, 0.35, 10.]
            } else {
                wall
            };
            [now, [3., 0., 0., 0.], prev]
        })
    };
    let line = panning(0.12);
    assert!((0.17..0.30).contains(&line), "pan coverage {line}");
    assert!(panning(0.05) < 0.065);
}

// ER-16: Verify compose only adds the behind-cloud sky lightning flash to open
// sky pixels before cloud/medium extinction — never washing out sheltered walls
// or close-ups, and letting clouds attenuate the flash cleanly.
#[test]
fn compose_lightning_stays_behind_walls_water_and_clouds() {
    let Some((d, q)) = gpu() else { return };
    const W: u32 = 8;
    const H: u32 = 8;
    let module = shader_f16(
        &d,
        "compose lightning",
        &shader_source::image_formation(),
        false,
    );
    let pipe = screen(&d, &module, "compose", HDR);

    let clamp_sampler = d.create_sampler(&w::SamplerDescriptor {
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        ..Default::default()
    });
    let shadow_sampler = d.create_sampler(&w::SamplerDescriptor {
        mag_filter: w::FilterMode::Linear,
        min_filter: w::FilterMode::Linear,
        compare: Some(w::CompareFunction::LessEqual),
        ..Default::default()
    });

    let color = Image::with_usage(&d, "compose color", W, H, HDR, w::TextureUsages::COPY_DST);
    let motion = Image::with_usage(&d, "compose motion", W, H, HDR, w::TextureUsages::COPY_DST);
    let depth = Image::new(&d, "compose depth", W, H, DEPTH);
    let contact = Image::new(&d, "compose contact", W, H, w::TextureFormat::R32Uint);
    let result = Image::new(&d, "compose out", W, H, HDR);
    let cloud_hist = Image::with_usage(&d, "cloud hist", W, H, HDR, w::TextureUsages::COPY_DST);
    let cloud_meta = Image::with_usage(
        &d,
        "cloud meta",
        W,
        H,
        w::TextureFormat::Rg16Float,
        w::TextureUsages::COPY_DST,
    );

    let make_view = |fmt: w::TextureFormat,
                     dim: w::TextureDimension,
                     depth_or_layers: u32,
                     view_dim: w::TextureViewDimension| {
        let t = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: depth_or_layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: dim,
            format: fmt,
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::COPY_DST
                | w::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        t.create_view(&w::TextureViewDescriptor {
            dimension: Some(view_dim),
            ..Default::default()
        })
    };
    let sun_shadows = make_view(
        w::TextureFormat::Depth32Float,
        w::TextureDimension::D2,
        4,
        w::TextureViewDimension::D2Array,
    );
    let local_depth = make_view(
        w::TextureFormat::Depth32Float,
        w::TextureDimension::D2,
        2,
        w::TextureViewDimension::D2Array,
    );
    let sky_view = make_view(
        w::TextureFormat::Rgba8Unorm,
        w::TextureDimension::D2,
        1,
        w::TextureViewDimension::D2,
    );
    let medium_view = make_view(
        w::TextureFormat::Rgba16Float,
        w::TextureDimension::D3,
        1,
        w::TextureViewDimension::D3,
    );
    let light_profiles = make_view(
        w::TextureFormat::Rgba8Unorm,
        w::TextureDimension::D2,
        2,
        w::TextureViewDimension::D2Array,
    );
    let cloud_shadow = make_view(
        w::TextureFormat::Rgba8Unorm,
        w::TextureDimension::D2,
        1,
        w::TextureViewDimension::D2,
    );

    let zero_storage = |n: usize| empty(&d, "zero storage", w::BufferUsages::STORAGE, n);
    let zero_uniform = |n: usize| empty(&d, "zero uniform", w::BufferUsages::UNIFORM, n);
    let probes = zero_storage(256);
    let lights = zero_storage(256);
    let clusters = zero_storage(256);
    let nodes = zero_storage(256);
    let lamp_book = zero_uniform(44_032);
    let lamp_tables = zero_uniform(10_240);

    let write_hdr = |image: &Image, px: [f32; 4]| {
        let data: Vec<[u16; 4]> = vec![px.map(f32_to_f16_bits); (W * H) as usize];
        q.write_texture(
            image.texture.as_image_copy(),
            bytemuck::cast_slice(&data),
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(W * 8),
                rows_per_image: None,
            },
            w::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
    };
    let write_rg16 = |image: &Image, px: [f32; 2]| {
        let data: Vec<[u16; 2]> = vec![px.map(f32_to_f16_bits); (W * H) as usize];
        q.write_texture(
            image.texture.as_image_copy(),
            bytemuck::cast_slice(&data),
            w::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(W * 4),
                rows_per_image: None,
            },
            w::Extent3d {
                width: W,
                height: H,
                depth_or_array_layers: 1,
            },
        );
    };

    write_hdr(&motion, [0., 0., 0., 0.]);
    let run = |base_rgb: [f32; 3], depth_z: f32, lightning: f32, cloud: Option<([f32; 3], f32)>| -> [f32; 4] {
        write_hdr(&color, [base_rgb[0], base_rgb[1], base_rgb[2], 0.0]);
        if let Some((c_rgb, trans)) = cloud {
            write_hdr(&cloud_hist, [c_rgb[0], c_rgb[1], c_rgb[2], trans]);
            write_rg16(&cloud_meta, [20.0, 1.0]);
        } else {
            write_hdr(&cloud_hist, [0., 0., 0., 1.]);
            write_rg16(&cloud_meta, [20.0, 0.0]);
        }
        let mut f = Frame::default();
        f.screen = vec4(W as f32, H as f32, W as f32, H as f32);
        f.eye = vec4(0., 2., 0., 0.);
        f.camera_dir = vec4(0., 0., -1., 0.);
        f.inv_clip = Mat4::from_cols(
            vec4(0.5, 0., 0., 0.),
            vec4(0., 0.5, 0., 0.),
            vec4(0., 0., 1., 0.),
            vec4(0., 0., 0., 1.),
        );
        // Sun behind camera so shafts stay inactive and isolate the compose lightning path.
        f.sun = vec4(0., 0., 1., 0.);
        f.storm = vec4(0., lightning, 0., 0.);
        f.cloud_ctrl = [u32::from(cloud.is_some()), 0, 0, 0];
        let params = upload(&d, "compose frame", w::BufferUsages::UNIFORM, &[f]);
        let bind = group(
            &d,
            &pipe,
            &[
                buf(0, &params),
                tex(1, &color.view),
                tex(2, &motion.view),
                tex(3, &depth.view),
                sample(4, &clamp_sampler),
                tex(7, &contact.view),
                tex(8, &sun_shadows),
                buf(26, &probes),
                tex(22, &sky_view),
                sample(23, &clamp_sampler),
                buf(28, &lights),
                buf(29, &clusters),
                buf(13, &nodes),
                tex(31, &medium_view),
                tex(33, &local_depth),
                buf(44, &lamp_book),
                tex(45, &light_profiles),
                buf(46, &lamp_tables),
                tex(47, &cloud_shadow),
                tex(48, &cloud_hist.view),
                tex(49, &cloud_meta.view),
                sample(34, &shadow_sampler),
            ],
        );
        let mut cmd = d.create_command_encoder(&Default::default());
        {
            let _clear_depth = cmd.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("seed compose depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(depth_z),
                        store: w::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
        }
        quad(&mut cmd, "compose lightning", &pipe, &bind, &result.view, None);
        q.submit([cmd.finish()]);
        let pixels = read_tex_2d_hdr(&d, &q, &result.texture, W, H);
        pixels[(W * (H / 2) + W / 2) as usize]
    };

    let wall_base = [0.012, 0.010, 0.008];
    let sky_base = [0.005, 0.006, 0.010];
    let flash = 0.19;
    let flash_rgb = [0.41 * flash, 0.69 * flash, 1.31 * flash];

    // 1. Sheltered close-up (~2 m, z = 0.035) and distant solid (~22 m, z = 0.003) receive zero additive blue wash.
    for z in [0.035_f32, 0.003_f32] {
        let dark = run(wall_base, z, 0.0, None);
        let lit = run(wall_base, z, flash, None);
        for c in 0..3 {
            assert!(
                (lit[c] - dark[c]).abs() < 1e-4,
                "solid pixel (z={z}) washed out by lightning: dark={dark:?} lit={lit:?}"
            );
        }
    }

    // 2. Open sky (z = 0.0) without clouds receives the full storm sky flash.
    let open_sky = run(sky_base, 0.0, flash, None);
    for c in 0..3 {
        let expected = sky_base[c] + flash_rgb[c];
        assert!(
            (open_sky[c] - expected).abs() < 2e-3,
            "open sky channel {c} mismatch: got {} expected {}",
            open_sky[c],
            expected
        );
    }

    // 3. Cloud-occluded sky (transmittance 0.25) attenuates the sky flash before adding cloud radiance.
    let cloud_rgb = [0.04, 0.05, 0.08];
    let cloud_trans = 0.25;
    let occluded = run(sky_base, 0.0, flash, Some((cloud_rgb, cloud_trans)));
    for c in 0..3 {
        let expected = (sky_base[c] + flash_rgb[c]) * cloud_trans + cloud_rgb[c];
        assert!(
            (occluded[c] - expected).abs() < 3e-3,
            "cloud-occluded sky channel {c} mismatch: got {} expected {}",
            occluded[c],
            expected
        );
    }
    assert!(
        occluded[2] < open_sky[2] * 0.65,
        "dense cloud must attenuate sky flash: occluded={} open={}",
        occluded[2],
        open_sky[2]
    );
}
