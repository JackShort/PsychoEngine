//! What the temporal resolve leaves behind a moving object, and how steady it
//! keeps still details. A drawn scene goes through the production pipeline
//! with jitter, motion and depth as the renderer would write them.
use crate::{
    gpu::{self, HDR, Image},
    lighting::Frame,
    quality::tsr_jitter_phases,
};
use art::{Mat4, Vec2, Vec3, vec2, vec3, vec4};
use wgpu as w;

const OUT: [u32; 2] = [240, 96];
const GROUND: f32 = 12.;
const RADIUS: f32 = 11.;
const START: f32 = 40.;
const REACH: f32 = 160.;

fn wait<T>(fut: impl std::future::Future<Output = T>) -> T {
    let mut fut = std::pin::pin!(fut);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    loop {
        if let std::task::Poll::Ready(v) = fut.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}
fn halton(n: u32) -> Vec2 {
    let radical = |base: u32| {
        let (mut n, mut v, mut denom) = (n, 0f32, 1f32);
        while n > 0 {
            denom *= base as f32;
            v += (n % base) as f32 / denom;
            n /= base;
        }
        v - 0.5
    };
    vec2(radical(2), radical(3))
}

/// Colour, depth in front of the camera and own motion at a point of the
/// picture, in output pixels: still lines thinner than a pixel, and below them
/// a ball that crosses the ground with its shadow.
fn scene(p: Vec2, ball: f32, speed: f32) -> (Vec3, f32, f32) {
    if p.distance(vec2(ball, 56.)) < RADIUS {
        return (vec3(1.4, 1., 0.35), GROUND - 0.4, speed);
    }
    let line = p.y < 32. && ((p.x - 60.3).abs() < 0.3 || (p.x - 0.31 * p.y - 120.).abs() < 0.35 || (p.y - 16.4).abs() < 0.3);
    if line {
        return (vec3(1.2, 1.2, 1.1), GROUND, 0.);
    }
    let shadow = ((p - vec2(ball + 6., 76.)) / vec2(1.5, 0.7)).length() < RADIUS;
    (vec3(0.05, 0.08, 0.11) * if shadow { 0.4 } else { 1. }, GROUND, 0.)
}

struct Bench {
    d: w::Device,
    q: w::Queue,
    pipe: w::RenderPipeline,
    sampler: w::Sampler,
    uniform: w::Buffer,
}
impl Bench {
    fn new() -> Option<Self> {
        let instance = w::Instance::default();
        let adapter = wait(instance.request_adapter(&w::RequestAdapterOptions {
            power_preference: w::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .ok()?;
        let (d, q) = wait(adapter.request_device(&w::DeviceDescriptor {
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .ok()?;
        let module = gpu::shader_f16(&d, "temporal trails", &gpu::shader_source::image_formation(), false);
        let pipe = gpu::screen(&d, &module, "temporal", HDR);
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = gpu::empty(&d, "temporal frame", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>());
        Some(Self { d, q, pipe, sampler, uniform })
    }
    fn write(&self, image: &Image, pixels: &[[f32; 4]]) {
        let raw: Vec<u8> = pixels.iter().flatten().flat_map(|&v| half::f16::from_f32(v).to_le_bytes()).collect();
        self.q.write_texture(
            image.texture.as_image_copy(),
            &raw,
            w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(image.width * 8), rows_per_image: None },
            image.texture.size(),
        );
    }
    /// Roughly what the display shows, from 0 to 1.
    fn read(&self, image: &Image) -> Vec<f32> {
        let pitch = (image.width * 8).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = gpu::empty(&self.d, "temporal readback", w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, (pitch * image.height) as usize);
        let mut e = self.d.create_command_encoder(&Default::default());
        e.copy_texture_to_buffer(
            image.texture.as_image_copy(),
            w::TexelCopyBufferInfo {
                buffer: &staging,
                layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None },
            },
            image.texture.size(),
        );
        self.q.submit([e.finish()]);
        staging.slice(..).map_async(w::MapMode::Read, |r| r.unwrap());
        self.d.poll(w::PollType::wait_indefinitely()).unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap();
        let half = |b: &[u8]| half::f16::from_le_bytes([b[0], b[1]]).to_f32();
        data.chunks_exact(pitch as usize)
            .flat_map(|row| row[..(image.width * 8) as usize].chunks_exact(8))
            .map(|px| {
                let y = 0.2126 * half(px) + 0.7152 * half(&px[2..]) + 0.0722 * half(&px[4..]);
                assert!(y.is_finite() && y >= 0., "not a colour: {y}");
                (y / (1. + y)).sqrt()
            })
            .collect()
    }
    /// Resolve `frames` pictures with the ball `at` a place in each, and return
    /// the asked ones.
    fn play(&self, scale: f32, frames: u32, at: impl Fn(u32) -> f32, keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        let out = vec2(OUT[0] as f32, OUT[1] as f32);
        let size = [(out.x * scale).round() as u32, (out.y * scale).round() as u32];
        let input = vec2(size[0] as f32, size[1] as f32);
        let source = |name| Image::with_usage(&self.d, name, size[0], size[1], HDR, w::TextureUsages::COPY_DST);
        let (color, motion) = (source("trail color"), source("trail motion"));
        let history = [0, 1].map(|_| Image::new(&self.d, "trail history", OUT[0], OUT[1], HDR));
        let groups = [0, 1].map(|i: usize| {
            gpu::group(&self.d, &self.pipe, &[
                gpu::buf(0, &self.uniform),
                gpu::tex(1, &color.view),
                gpu::tex(2, &motion.view),
                gpu::sample(4, &self.sampler),
                gpu::tex(5, &history[1 - i].view),
            ])
        });
        let (near, far) = (0.07, 490.);
        let proj = crate::lens::perspective_reverse_z(0.7, out.x / out.y, near, far);
        let spread = vec2(0.35f32.tan() * out.x / out.y, 0.35f32.tan());
        let phases = tsr_jitter_phases(scale);
        let mut last = (Vec2::ZERO, Mat4::IDENTITY, at(0));
        let mut kept = vec![];
        for n in 0..frames {
            let jitter = halton(n % phases + 1) * 2. / input;
            let clip = Mat4::from_translation(jitter.extend(0.)) * proj;
            let (inv_clip, camera_dir) = crate::lens::inverse_clip_reverse_z(Mat4::IDENTITY, proj, jitter, Vec3::ZERO, near, far);
            if n == 0 {
                last = (jitter, clip, at(0));
            }
            let flip = vec2(0.5, -0.5);
            let (ball, speed) = (at(n), at(n) - last.2);
            let mut pixels = Vec::with_capacity((size[0] * size[1]) as usize);
            let mut vectors = Vec::with_capacity(pixels.capacity());
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let uv = (vec2(x as f32, y as f32) + 0.5) / input - jitter * flip;
                    let (c, depth, own) = scene(uv * out, ball, speed);
                    let ndc = (uv - 0.5) * vec2(2., -2.);
                    let distance = depth * (ndc * spread).extend(1.).length();
                    pixels.push([c.x, c.y, c.z, distance]);
                    let mv = (jitter - last.0) * flip + vec2(own / out.x, 0.);
                    vectors.push([mv.x, mv.y, 0., 0.]);
                }
            }
            let frame = Frame {
                clip,
                previous: last.1,
                inv_clip,
                camera_dir: camera_dir.extend(0.),
                clip_planes: vec4(near, far, near.recip(), far.recip()),
                screen: vec4(input.x, input.y, out.x, out.y),
                lens: vec4(100., jitter.x, jitter.y, scale),
                settings: [0, u32::from(n == 0), 0, 0],
                aux: vec4(0., 0., last.0.x, last.0.y),
                motion_ctrl: vec4(0., 0., 0., if n < phases { 1. / (n + 1) as f32 } else { 0. }),
                ..Default::default()
            };
            last = (jitter, clip, ball);
            self.q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&frame));
            self.write(&color, &pixels);
            self.write(&motion, &vectors);
            let mut e = self.d.create_command_encoder(&Default::default());
            let i = (n % 2) as usize;
            gpu::quad(&mut e, "trail step", &self.pipe, &groups[i], &history[i].view, None);
            self.q.submit([e.finish()]);
            if keep(n) {
                kept.push(self.read(&history[i]));
            }
        }
        kept
    }
}

/// Output pixels that differ by more than about 8 of 255 levels, in the band of
/// the ball and its shadow, leaving out both where they are now.
fn residue(now: &[f32], settled: &[f32], ball: f32) -> usize {
    now.iter()
        .zip(settled)
        .enumerate()
        .filter(|&(i, (a, b))| {
            let (x, y) = ((i as u32 % OUT[0]) as f32, (i as u32 / OUT[0]) as f32);
            y > 40. && x < ball - RADIUS - 4. && (a - b).abs() > 0.03
        })
        .count()
}

#[test]
fn a_moving_object_leaves_no_outlines_and_still_details_stay_steady() {
    let Some(bench) = Bench::new() else { return };
    // Holding history on still pixels hides the jitter on lines thinner than a
    // pixel. Without it about 600, 300 and 340 pixels change visibly. Holding it
    // everywhere kept 700 to 1500 pixels of the ball's and the shadow's outlines.
    for (scale, limit) in [(1., 20), (0.88, 100), (0.6, 330)] {
        let still = bench.play(scale, 96, |_| START, |n| n >= 64);
        let unsteady = (0..(OUT[0] * 34) as usize)
            .filter(|&i| {
                let (lo, hi) = still.iter().fold((f32::MAX, 0f32), |(lo, hi), f| (lo.min(f[i]), hi.max(f[i])));
                hi - lo > 0.03
            })
            .count();
        assert!(unsteady <= limit, "scale {scale}: {unsteady} pixels of still lines flicker");
        for speed in [9f32, 2.5] {
            let (warm, steps) = (20, (REACH / speed) as u32);
            let end = warm + steps;
            let at = |n: u32| START + speed * n.saturating_sub(warm).min(steps) as f32;
            let frames = bench.play(scale, end + 91, at, |n| n == end || n == end + 90);
            let left = residue(&frames[0], &frames[1], at(end));
            eprintln!("scale {scale}: {unsteady} unsteady pixels at rest, {left} left behind at {speed} pixels a frame");
            assert!(left <= 40, "scale {scale}: {left} pixels left behind a ball moving {speed} pixels a frame");
        }
    }
}
