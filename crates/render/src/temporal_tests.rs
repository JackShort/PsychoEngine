//! What the temporal resolve leaves behind moving objects and shadows, and how
//! steady it keeps still details. A drawn scene goes through the production pipeline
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
/// a ball that crosses the ground with its shadow. All of it is lit by `light`.
fn scene(p: Vec2, ball: f32, speed: f32, light: f32) -> (Vec3, f32, f32) {
    if p.distance(vec2(ball, 56.)) < RADIUS {
        return (vec3(1.4, 1., 0.35) * light, GROUND - 0.4, speed);
    }
    let line = p.y < 32. && ((p.x - 60.3).abs() < 0.3 || (p.x - 0.31 * p.y - 120.).abs() < 0.35 || (p.y - 16.4).abs() < 0.3);
    if line {
        return (vec3(1.2, 1.2, 1.1) * light, GROUND, 0.);
    }
    let shadow = ((p - vec2(ball + 6., 76.)) / vec2(1.5, 0.7)).length() < RADIUS;
    (vec3(0.05, 0.08, 0.11) * light * if shadow { 0.4 } else { 1. }, GROUND, 0.)
}

struct Bench {
    d: w::Device,
    q: w::Queue,
    programs: crate::temporal::Temporal,
    sampler: w::Sampler,
    uniform: w::Buffer,
    exposure: w::Buffer,
    /// What the display multiplies the picture by.
    gain: f32,
}
impl Bench {
    fn new() -> Option<Self> {
        let (d, q) = crate::test_card::open(|a| a.limits())?;
        let module = gpu::shader_f16(&d, "temporal trails", &gpu::shader_source::image_formation(), false);
        let programs = crate::temporal::Temporal::new(&d, &module);
        let sampler = d.create_sampler(&w::SamplerDescriptor {
            mag_filter: w::FilterMode::Linear,
            min_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let uniform = gpu::empty(&d, "temporal frame", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, std::mem::size_of::<Frame>());
        let exposure = gpu::empty(&d, "temporal exposure", w::BufferUsages::STORAGE, 272);
        Some(Self { d, q, programs, sampler, uniform, exposure, gain: 1. })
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
    fn play(&self, scale: f32, light: f32, frames: u32, at: impl Fn(u32) -> f32, keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        self.film(scale, frames, |p, n| {
            let (c, depth, own) = scene(p, at(n), at(n) - at(n.max(1) - 1), light);
            (c, depth, vec2(own, 0.))
        }, keep)
    }
    /// Resolve `frames` pictures of a scene, which gives the colour, the depth
    /// in front of the camera and the own motion at a point in a frame.
    fn film(&self, scale: f32, frames: u32, scene: impl Fn(Vec2, u32) -> (Vec3, f32, Vec2), keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        self.pan(scale, frames, Vec2::ZERO, scene, keep)
    }
    /// The same while the camera turns, so that everything still moves by `pan`
    /// output pixels a frame.
    fn pan(&self, scale: f32, frames: u32, pan: Vec2, scene: impl Fn(Vec2, u32) -> (Vec3, f32, Vec2), keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        self.sweep(scale, frames, |_| pan, scene, keep)
    }
    /// The same with a step of its own for each frame.
    fn sweep(&self, scale: f32, frames: u32, step: impl Fn(u32) -> Vec2, scene: impl Fn(Vec2, u32) -> (Vec3, f32, Vec2), keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        let out = vec2(OUT[0] as f32, OUT[1] as f32);
        let (near, far) = (0.07, 490.);
        let proj = crate::lens::perspective_reverse_z(0.7, out.x / out.y, near, far);
        let spread = vec2(0.35f32.tan() * out.x / out.y, 0.35f32.tan());
        let flip = vec2(0.5, -0.5);
        let scene = &scene;
        self.resolve(scale, frames, |n, jitter, last| {
            let pan = step(n);
            let clip = Mat4::from_translation(jitter.extend(0.)) * proj;
            let (inv_clip, camera_dir) = crate::lens::inverse_clip_reverse_z(Mat4::IDENTITY, proj, jitter, Vec3::ZERO, near, far);
            let before = if n == 0 { clip } else { last.clip };
            let frame = Frame {
                clip,
                previous: Mat4::from_translation((pan / out / flip * -1.).extend(0.)) * before,
                inv_clip,
                camera_dir: camera_dir.extend(0.),
                clip_planes: vec4(near, far, near.recip(), far.recip()),
                ..Default::default()
            };
            let shift = (jitter - vec2(last.lens.y, last.lens.z)) * flip;
            (frame, move |uv: Vec2| {
                let (c, depth, own) = scene((uv - jitter * flip) * out, n);
                let ndc = (uv - jitter * flip - 0.5) * vec2(2., -2.);
                // What a turn moves across the picture stays as far away.
                let distance = if pan == Vec2::ZERO { depth * (ndc * spread).extend(1.).length() } else { depth };
                (c, distance, shift + (own + pan) / out, 0.)
            })
        }, keep)
    }
    /// Resolve `frames` pictures of a still place that the camera travels through,
    /// from `eye` and with a field of view of `fov`. `place` gives the colour and
    /// the distance along a ray, or no distance for sky.
    fn travel(&self, scale: f32, fov: f32, frames: u32, eye: impl Fn(u32) -> Vec3, place: impl Fn(Vec3, Vec3) -> (Vec3, Option<f32>), keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        let (near, far) = (0.07, 490.);
        let proj = crate::lens::perspective_reverse_z(fov, OUT[0] as f32 / OUT[1] as f32, near, far);
        let place = &place;
        self.resolve(scale, frames, |n, jitter, last| {
            let eye = eye(n);
            let view = Mat4::from_translation(-eye);
            let clip = Mat4::from_translation(jitter.extend(0.)) * proj * view;
            let (inv_clip, camera_dir) = crate::lens::inverse_clip_reverse_z(view, proj, jitter, eye, near, far);
            let previous = if n == 0 { clip } else { last.clip };
            let frame = Frame {
                clip,
                previous,
                inv_clip,
                camera_dir: camera_dir.extend(0.),
                clip_planes: vec4(near, far, near.recip(), far.recip()),
                eye: eye.extend(0.),
                prev_eye: if n == 0 { eye.extend(0.) } else { last.eye },
                ..Default::default()
            };
            (frame, move |uv: Vec2| {
                let ndc = (uv - 0.5) * vec2(2., -2.);
                let ray = camera_dir + inv_clip.x_axis.truncate() * ndc.x + inv_clip.y_axis.truncate() * ndc.y;
                let dir = ray.normalize();
                let (c, distance) = place(eye, dir);
                // As `sky` in main.wgsl and `compose` write what lies behind everything.
                let at = previous * (eye + dir * distance.unwrap_or(480.)).extend(1.);
                let was = vec2(at.x, at.y) / at.w * vec2(0.5, -0.5) + 0.5;
                (c, distance.unwrap_or(far * ray.length()), uv - was, if distance.is_none() { 0.236 } else { 0. })
            })
        }, keep)
    }
    /// Resolve `frames` pictures. `shoot` gets the number of a frame, its jitter and
    /// the frame before. It returns the camera and what is seen at a place in the
    /// picture: colour, distance, motion since the last frame and how reactive it is.
    fn resolve<S: Fn(Vec2) -> (Vec3, f32, Vec2, f32)>(&self, scale: f32, frames: u32, shoot: impl Fn(u32, Vec2, &Frame) -> (Frame, S), keep: impl Fn(u32) -> bool) -> Vec<Vec<f32>> {
        let out = vec2(OUT[0] as f32, OUT[1] as f32);
        let size = [(out.x * scale).round() as u32, (out.y * scale).round() as u32];
        let input = vec2(size[0] as f32, size[1] as f32);
        let source = |name| Image::with_usage(&self.d, name, size[0], size[1], HDR, w::TextureUsages::COPY_DST);
        let (color, motion) = (source("trail color"), source("trail motion"));
        let history = [0, 1].map(|_| Image::new(&self.d, "trail history", OUT[0], OUT[1], HDR));
        let groups = [0, 1].map(|i: usize| {
            gpu::group(&self.d, &self.programs, &[
                gpu::buf(0, &self.uniform),
                gpu::tex(1, &color.view),
                gpu::tex(2, &motion.view),
                gpu::sample(4, &self.sampler),
                gpu::tex(5, &history[1 - i].view),
                gpu::buf(15, &self.exposure),
            ])
        });
        let phases = tsr_jitter_phases(scale);
        let mut last = Frame::default();
        let mut kept = vec![];
        for n in 0..frames {
            let jitter = halton(n % phases + 1) * 2. / input;
            if n == 0 {
                last.lens = vec4(100., jitter.x, jitter.y, scale);
            }
            let (camera, seen) = shoot(n, jitter, &last);
            let mut pixels = Vec::with_capacity((size[0] * size[1]) as usize);
            let mut vectors = Vec::with_capacity(pixels.capacity());
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let (c, distance, mv, reactive) = seen((vec2(x as f32, y as f32) + 0.5) / input);
                    pixels.push([c.x, c.y, c.z, distance]);
                    vectors.push([mv.x, mv.y, reactive, 0.]);
                }
            }
            let frame = Frame {
                screen: vec4(input.x, input.y, out.x, out.y),
                lens: vec4(100., jitter.x, jitter.y, scale),
                counts: [0, 0, 0, n],
                settings: [0, u32::from(n == 0), 0, 0],
                aux: vec4(0., 0., last.lens.y, last.lens.z),
                grade: vec4(0., self.gain, 0., 0.),
                motion_ctrl: vec4(0., 0., 0., if n < phases { 1. / (n + 1) as f32 } else { 0. }),
                ..camera
            };
            last = frame;
            self.q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&frame));
            self.write(&color, &pixels);
            self.write(&motion, &vectors);
            let mut e = self.d.create_command_encoder(&Default::default());
            let i = (n % 2) as usize;
            gpu::quad(&mut e, "trail step", self.programs.of(scale, false), &groups[i], &history[i].view, None);
            self.q.submit([e.finish()]);
            if keep(n) {
                kept.push(self.read(&history[i]));
            }
        }
        kept
    }
}

/// Output pixels that differ by more than `least`, in the band of the ball and its
/// shadow, leaving out both where they are now.
fn residue(now: &[f32], settled: &[f32], ball: f32, least: f32) -> usize {
    now.iter()
        .zip(settled)
        .enumerate()
        .filter(|&(i, (a, b))| {
            let (x, y) = ((i as u32 % OUT[0]) as f32, (i as u32 / OUT[0]) as f32);
            y > 40. && x < ball - RADIUS - 4. && (a - b).abs() > least
        })
        .count()
}

#[test]
fn a_moving_object_leaves_no_outlines_and_still_details_stay_steady() {
    let Some(bench) = Bench::new() else { return };
    // Holding history on still pixels hides the jitter on lines thinner than a
    // pixel. Without it about 600, 300 and 340 pixels change visibly. Holding it
    // everywhere kept 700 to 1500 pixels of the ball's and the shadow's outlines.
    for (scale, limit) in [(1., 20), (0.88, 100), (0.6, 330), (0.5, 480)] {
        let still = bench.play(scale, 1., 96, |_| START, |n| n >= 64);
        let unsteady = (0..(OUT[0] * 34) as usize)
            .filter(|&i| {
                let (lo, hi) = still.iter().fold((f32::MAX, 0f32), |(lo, hi), f| (lo.min(f[i]), hi.max(f[i])));
                hi - lo > 0.03
            })
            .count();
        assert!(unsteady <= limit, "scale {scale}: {unsteady} pixels of still lines flicker");
        eprintln!("scale {scale}: {unsteady} unsteady pixels at rest");
    }
    // On ground near the black point the eye sees smaller steps, and a rule for
    // dark grilles once kept 250 to 540 pixels of the outlines there.
    for (scale, light, least, limit) in [
        (1., 1., 0.03, 10), (0.88, 1., 0.03, 10), (0.6, 1., 0.03, 20), (0.5, 1., 0.03, 20),
        (1., 0.2, 0.012, 40), (0.66, 0.2, 0.012, 40),
    ] {
        for speed in [9f32, 2.5] {
            let (warm, steps) = (20, (REACH / speed) as u32);
            let end = warm + steps;
            let at = |n: u32| START + speed * n.saturating_sub(warm).min(steps) as f32;
            let frames = bench.play(scale, light, end + 91, at, |n| n == end || n == end + 90);
            let left = residue(&frames[0], &frames[1], at(end), least);
            eprintln!("scale {scale}, light {light}: {left} pixels left behind at {speed} pixels a frame");
            assert!(left <= limit, "scale {scale}, light {light}: {left} pixels left behind a ball moving {speed} pixels a frame");
        }
    }
}

/// Distance from `p` to the segment from `a` to `b`.
fn to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let (d, e) = (p - a, b - a);
    d.distance(e * (d.dot(e) / e.dot(e)).clamp(0., 1.))
}
/// How far `p` is outside the shadow of a walking figure in frame `n`.
fn walker(p: Vec2, n: u32, speed: f32) -> f32 {
    let x = 30. + speed * n as f32;
    if (p.x - x).abs() > 45. {
        return 45.;
    }
    let swing = (x * 0.11).sin();
    let hip = vec2(x, 44.);
    let mut d = to_segment(p, vec2(x, 20.), hip) - 5.;
    for side in [1f32, -1.] {
        let knee = hip + vec2(13. * swing * side, 17.);
        let foot = knee + vec2(9. * swing * side - 5. * (1. - swing * side).max(0.), 17.);
        d = d.min(to_segment(p, hip, knee) - 2.2).min(to_segment(p, knee, foot) - 1.5);
        let hand = vec2(x - 15. * swing * side, 42.);
        d = d.min(to_segment(p, vec2(x, 22.), hand) - 1.3);
    }
    d
}
fn shown(c: Vec3) -> f32 {
    let y = 0.2126 * c.x + 0.7152 * c.y + 0.0722 * c.z;
    (y / (1. + y)).sqrt()
}
/// Index and centre of each output pixel.
fn pixels() -> impl Iterator<Item = (usize, Vec2)> {
    (0..OUT[0] * OUT[1]).map(|i| (i as usize, vec2((i % OUT[0]) as f32, (i / OUT[0]) as f32) + 0.5))
}

#[test]
fn a_walking_figure_leaves_no_specks_of_its_shadow() {
    let Some(bench) = Bench::new() else { return };
    let paint = vec3(0.62, 0.58, 0.5);
    // Only the light on a still floor changes. Before the resolve told the rim of
    // a shadow from a missed detail, 85 to 160 pixels a frame kept old shade, and
    // 12 to 54 before it remembered where a colour had just changed.
    for (scale, soft, exposure, limit) in [
        (1., 3., 1., 1.), (1., 0.6, 1., 12.),
        (0.66, 3., 1., 1.), (0.66, 0.6, 1., 3.),
        (0.5, 3., 1., 2.), (0.5, 0.6, 1., 7.),
        // Dark paint must not turn the edge of a departing shadow
        // into a stationary detail, even near the black point.
        (1., 3., 0.35, 1.), (1., 0.6, 0.35, 3.),
        (1., 3., 0.1, 1.), (1., 0.6, 0.1, 3.),
    ] {
        let floor = paint * exposure;
        let speed = 4.;
        let lit = |p, n| 0.3 + 0.7 * (walker(p, n, speed) / soft * 0.5 + 0.5).clamp(0., 1.);
        let kept = |n| n > 12 && n % 3 == 0;
        let frames = bench.film(scale, 30, |p, n| (floor * lit(p, n), GROUND, Vec2::ZERO), kept);
        let specks: usize = (0..30)
            .filter(|&n| kept(n))
            .zip(&frames)
            .map(|(n, f)| {
                let even = |p| walker(p, n, speed).abs() > soft + 3.;
                pixels().filter(|&(i, p)| even(p) && (f[i] - shown(floor * lit(p, n))).abs() > 0.03).count()
            })
            .sum();
        let specks = specks as f32 / frames.len() as f32;
        eprintln!("scale {scale}, exposure {exposure}: {specks} specks a frame beside a shadow with a rim of {soft} pixels");
        assert!(specks <= limit, "scale {scale}, exposure {exposure}, rim {soft}: {specks} specks a frame");
    }
}

#[test]
fn a_thin_moving_straw_keeps_its_strength_and_leaves_no_copy() {
    let Some(bench) = Bench::new() else { return };
    // A tilted straw 1.6 pixels wide in front of patterned ground.
    let ground = |p: Vec2| vec3(0.2, 0.24, 0.16) * (1. + 0.35 * (p.x * 0.9).sin() * (p.y * 0.7).cos());
    for scale in [1., 0.66] {
        let still = bench.film(scale, 64, |p, _| (ground(p), GROUND, Vec2::ZERO), |n| n >= 56);
        for speed in [1.5f32, 9.] {
            let place = |p: Vec2, n: u32| (p.x - 0.4 * (p.y - 48.) - 40. - speed * n as f32) / 1.077;
            let straw = |p: Vec2, n| place(p, n).abs() < 0.8 && (p.y - 48.).abs() < 34.;
            let steps = (150. / speed) as u32;
            let frames = bench.film(scale, steps, |p, n| if straw(p, n) { (vec3(0.9, 0.75, 0.3), GROUND - 0.5, vec2(speed, 0.)) } else { (ground(p), GROUND, Vec2::ZERO) }, |n| n > 12);
            // A copy is a line beside the straw, so average the error along such lines.
            let (mut copy, mut strength) = (0f32, vec![]);
            for (n, f) in (13..).zip(&frames) {
                let (mut lines, mut sum) = ([(0f32, 0f32); 40], 0.);
                for (i, p) in pixels().filter(|(_, p)| (p.y - 48.).abs() < 30.) {
                    let (d, e) = (place(p, n), f[i] - still.iter().map(|f| f[i]).sum::<f32>() / still.len() as f32);
                    if d.abs() < 1.5 {
                        sum += e.max(0.);
                    } else if (-43. ..-3.).contains(&d) {
                        let line = &mut lines[(-d - 3.) as usize];
                        *line = (line.0 + e, line.1 + 1.);
                    }
                }
                copy = lines.iter().filter(|l| l.1 > 20.).fold(copy, |most, l| most.max((l.0 / l.1).abs()));
                strength.push(sum);
            }
            let mean = strength.iter().sum::<f32>() / strength.len() as f32;
            let uneven = strength.iter().map(|v| (v - mean).abs()).fold(0., f32::max) / mean;
            eprintln!("scale {scale}: at {speed} pixels a frame the straw shows {mean:.1} give or take {uneven:.2}, its copies {:.1} of 255", copy * 255.);
            assert!(copy * 255. < 4., "scale {scale}, speed {speed}: a copy of {} of 255", copy * 255.);
            assert!(mean > 17. && uneven < 0.2, "scale {scale}, speed {speed}: strength {mean} give or take {uneven}");
        }
    }
}

fn noise(p: Vec2) -> f32 {
    let (i, f) = (p.floor(), p - p.floor());
    let f = f * f * (Vec2::splat(3.) - f * 2.);
    let at = |x: f32, y: f32| (((i.x + x) * 127.1 + (i.y + y) * 311.7).sin() * 43758.547).fract().abs();
    let top = at(0., 0.) + (at(1., 0.) - at(0., 0.)) * f.x;
    let low = at(0., 1.) + (at(1., 1.) - at(0., 1.)) * f.x;
    top + (low - top) * f.y
}
/// Wood at a grazing angle: long streaks, much finer than a pixel across.
fn wood(p: Vec2) -> Vec3 {
    let far = 1. / (0.35 + p.y / 96.);
    let grain = 0.55 * noise(vec2(p.x * 0.09 * far, p.y * p.y * 0.012 + p.y * 1.7)) + 0.45 * noise(vec2(p.x * 0.6, p.y * 3.1 + 40.));
    vec3(0.42, 0.27, 0.15) * (0.25 + 1.1 * grain)
}
fn mean(frames: &[Vec<f32>]) -> Vec<f32> {
    (0..frames[0].len()).map(|i| frames.iter().map(|f| f[i]).sum::<f32>() / frames.len() as f32).collect()
}

#[test]
fn ground_behind_a_dark_bar_settles_soon() {
    let Some(bench) = Bench::new() else { return };
    // When the first sample of uncovered ground kept most of the weight, tiles were
    // off by 3.7, 4.7 and 6.3 of 255 after 2 frames and by 2.3, 3.4 and 4.3 after 9.
    for (scale, limits) in [(1., [2.6, 1.5]), (0.66, [3.3, 2.1]), (0.5, [3.7, 2.2])] {
        let (warm, end) = (24, 48);
        let at = |n: u32| 20. + 5. * n.saturating_sub(warm).min(end - warm) as f32;
        let view = |p: Vec2, n: u32, speed: f32| {
            if (p.x - at(n) - 0.15 * p.y).abs() < 14. {
                (vec3(0.02, 0.022, 0.025), GROUND - 0.5, vec2(speed, 0.))
            } else {
                (wood(p), GROUND, Vec2::ZERO)
            }
        };
        let frames = bench.film(scale, end + 10, |p, n| view(p, n, at(n) - at(n.max(1) - 1)), |n| n == end + 2 || n == end + 9);
        let settled = mean(&bench.film(scale, 112, |p, _| view(p, end, 0.), |n| n >= 96));
        for ((frame, after), limit) in frames.iter().zip([2, 9]).zip(limits) {
            let mut tiles = std::collections::HashMap::<_, (f32, f32)>::new();
            for (i, p) in pixels() {
                let behind = at(end) + 0.15 * p.y - p.x;
                if (17. ..120.).contains(&behind) && p.x > 20. {
                    let tile = tiles.entry((p.x as u32 / 8, p.y as u32 / 8)).or_default();
                    *tile = (tile.0 + frame[i] - settled[i], tile.1 + 1.);
                }
            }
            let off = tiles.values().filter(|t| t.1 > 60.).fold(0f32, |most, t| most.max((t.0 / t.1).abs())) * 255.;
            eprintln!("scale {scale}: {after} frames after the bar has stopped a tile is off by {off:.2} of 255");
            assert!(off <= limit, "scale {scale}: {after} frames after the bar has stopped a tile is off by {off} of 255");
        }
    }
}

#[test]
fn a_soft_shadow_that_comes_to_rest_does_not_trail() {
    let Some(bench) = Bench::new() else { return };
    // On textured ground the old shade stays within what the clamp allows, and 800
    // to 1300 pixels still showed it after 2 frames, 260 to 430 after 9.
    for (scale, limits) in [(1., [340, 40]), (0.66, [760, 150]), (0.5, [930, 160])] {
        let (warm, end) = (20, 44);
        let lit = |p: Vec2, n: u32| {
            let t = n.saturating_sub(warm).min(end - warm) as f32 / (end - warm) as f32;
            let out = ((p - vec2(60. + 110. * t, 30. + 34. * t * t)) / vec2(1.6, 0.8)).length();
            wood(p) * (0.35 + 0.65 * ((out - 14.) / 9. + 0.5).clamp(0., 1.))
        };
        let frames = bench.film(scale, end + 10, |p, n| (lit(p, n), GROUND, Vec2::ZERO), |n| n == end + 2 || n == end + 9);
        let settled = mean(&bench.film(scale, 112, |p, _| (lit(p, end), GROUND, Vec2::ZERO), |n| n >= 96));
        for ((frame, after), limit) in frames.iter().zip([2, 9]).zip(limits) {
            let old = frame.iter().zip(&settled).filter(|(a, b)| (*a - *b).abs() > 0.03).count();
            eprintln!("scale {scale}: {after} frames after the shadow has stopped {old} pixels show where it was");
            assert!(old <= limit, "scale {scale}: {after} frames after the shadow has stopped {old} pixels show where it was");
        }
    }
}

#[test]
fn changing_light_draws_no_outlines_on_a_night_wall() {
    let Some(mut bench) = Bench::new() else { return };
    // The display brightens the picture by this much. The filter took a tenth of what
    // it shows for equal, and where the light had changed by more the wall jumped.
    bench.gain = 6.3;
    for scale in [1., 0.66] {
        let wall = |p: Vec2, n: u32| {
            let t = (n.saturating_sub(20) as f32 / 30.).min(1.);
            vec3(0.022, 0.019, 0.009) * (1. + 0.6 * t * (-p.distance_squared(vec2(90., 50.)) / 1800.).exp())
        };
        let frames = bench.film(scale, 64, |p, n| (wall(p, n), GROUND, Vec2::ZERO), |n| n >= 20);
        let (mut step, mut late) = (0f32, 0f32);
        for (frame, n) in frames.iter().zip(20..) {
            let off: Vec<f32> = pixels().map(|(i, p)| frame[i] / shown(wall(p, n)) - 1.).collect();
            for (i, _) in pixels().filter(|(_, p)| p.x > 4. && p.x < OUT[0] as f32 - 8. && p.y > 4. && p.y < OUT[1] as f32 - 4.) {
                step = step.max((off[i + 4] - off[i]).abs());
                late = late.max(off[i].abs());
            }
        }
        eprintln!("scale {scale}: the light is {:.1} percent off, and {:.1} within 4 pixels", late * 100., step * 100.);
        assert!(step < 0.02, "scale {scale}: a step of {:.1} percent within 4 pixels", step * 100.);
    }
}
#[test]
fn the_bars_of_a_still_grille_do_not_flash() {
    let Some(bench) = Bench::new() else { return };
    // Some jitter phases miss every bar of a dense grille at once. Taken for
    // something that has left, up to two thirds of the picture flashed.
    // The resolve learns within a few checks that a grille lasts. Before it did, up
    // to 8500 pixels flashed.
    for (scale, bars, shine, limits) in [
        (1., "plain", 0., [40, 10, 10]), (1., "metal", 4., [1700, 1100, 20]),
        (0.88, "plain", 0., [10, 10, 10]), (0.88, "metal", 4., [90, 90, 10]),
        (0.66, "plain", 0., [10, 10, 10]), (0.66, "metal", 4., [400, 380, 15]),
        (0.5, "plain", 0., [140, 15, 15]), (0.5, "metal", 4., [750, 300, 40]),
    ] {
        for ((width, period), limit) in [(0.5, 2.3), (0.8, 3.1), (2., 5.1)].into_iter().zip(limits) {
            let grille = |p: Vec2| {
                let across = (p.y + 0.03 * p.x).rem_euclid(period);
                if across >= width {
                    return (Vec3::splat(0.01), GROUND + 0.1);
                }
                let hot = shine > 0. && (across - width * 0.3).abs() < 0.12;
                (vec3(1., 0.95, 0.85) * if hot { shine } else { 0.25 }, GROUND)
            };
            // The renderer leaves a trace of motion on a movable object at rest.
            let rest = |p: Vec2| vec2((p.x * 7.3).sin(), (p.y * 5.1).cos()) * 0.004;
            let frames = bench.film(scale, 48, |p, _| {
                let (c, depth) = grille(p);
                (c, depth, rest(p))
            }, |n| n >= 40);
            let flashing = (0..frames[0].len())
                .filter(|&i| {
                    let (lo, hi) = frames.iter().fold((f32::MAX, 0f32), |(lo, hi), f| (lo.min(f[i]), hi.max(f[i])));
                    (hi - lo) * 255. >= 32.
                })
                .count();
            eprintln!("scale {scale}: {bars} bars {width} wide every {period}: {flashing} pixels flash");
            assert!(flashing <= limit, "scale {scale}: {bars} bars {width} wide every {period}: {flashing} pixels flash");
        }
    }
}

#[test]
fn a_bright_lamp_leaves_no_lit_edges_behind() {
    let Some(bench) = Bench::new() else { return };
    // Blades and crates stand out from the ground, and there the resolve holds on to
    // what a jitter phase misses. It took their rims for that when the lamp had left,
    // and 90 to 470 pixels stayed lit.
    let place = |p: Vec2| {
        let blade = p.x * 0.23 + p.y * 0.05;
        if p.y > 62. + 20. * noise(vec2(blade.floor(), 3.)) && blade.rem_euclid(1.) < 0.3 {
            return (vec3(0.5, 0.6, 0.25), GROUND - 0.25);
        }
        let d = vec2((p.x - 38.).rem_euclid(80.) - 40., p.y - 38.).abs();
        if d.x < 13. && d.y < 11. {
            return (vec3(0.55, 0.42, 0.3) * if d.x > 11.5 || d.y > 9.5 { 1.4 } else { 1. }, GROUND - 0.8);
        }
        (wood(p) * 0.6, GROUND)
    };
    // Either the lamp moves over a still picture, or the camera turns with it.
    for (scale, speed, turns, limits) in [
        (1., 2.5, false, [10, 5]), (1., 7., false, [20, 15]), (1., 7., true, [5, 5]),
        (0.66, 2.5, false, [15, 5]), (0.66, 7., false, [10, 5]), (0.66, 7., true, [5, 5]),
        (0.5, 2.5, false, [15, 10]), (0.5, 7., false, [10, 5]),
    ] {
        let end = 24 + (120. / speed) as u32;
        let pan = if turns { vec2(-speed, 0.) } else { Vec2::ZERO };
        let lamp = |n: u32| vec2(if turns { 180. } else { 60. + speed * n.saturating_sub(24) as f32 }, 48.);
        let film = |power: f32| {
            let lit = |p: Vec2, n| {
                let (albedo, depth) = place(p - pan * n as f32);
                (albedo * (0.03 + power * ((31. - p.distance(lamp(n))) / 10.).clamp(0., 1.)), depth, Vec2::ZERO)
            };
            bench.pan(scale, end + 1, pan, lit, |n| n == end).remove(0)
        };
        let (seen, dark) = (film(2.2), film(0.));
        for (after, limit) in [3., 12.].into_iter().zip(limits) {
            // How many frames ago the light has left a pixel.
            let ago = |p: Vec2| (lamp(end).x - (31.5f32.powi(2) - (p.y - 48.).powi(2)).max(0.).sqrt() - p.x) / speed;
            let left = pixels().filter(|&(_, p)| (p.y - 48.).abs() < 30. && (after..after + 9.).contains(&ago(p)));
            let off: Vec<f32> = left.map(|(i, _)| (seen[i] - dark[i]).abs()).collect();
            let old = off.iter().filter(|&&v| v > 0.1).count();
            let most = off.iter().fold(0f32, |a, &b| a.max(b)) * 255.;
            let who = if turns { "camera" } else { "lamp" };
            eprintln!("scale {scale}, {who} at {speed} pixels a frame: {after} frames on, {old} of {} pixels are still lit, by up to {most:.0} of 255", off.len());
            assert!(old <= limit, "scale {scale}, {who} at {speed} pixels a frame: {after} frames on, {old} pixels are still lit");
        }
    }
}

/// Bare trees and posts on patchy snow, seen from far above, and a roof's edge.
fn park(p: Vec2) -> (Vec3, f32) {
    let snow = 0.16 + 0.28 * noise(p * 0.31) + 0.1 * noise(p * 1.7 + 9.);
    let ground = (vec3(0.8, 0.9, 1.) * snow, GROUND);
    let cell = (p / vec2(31., 40.)).floor();
    let q = p - cell * vec2(31., 40.) - vec2(15., 36.);
    let mut d = to_segment(q, Vec2::ZERO, vec2(0., -13.)) - 0.9;
    for (from, x, y, thick) in [(-9f32, -8f32, -21f32, 0.45f32), (-11., 7., -24., 0.45), (-13., -3., -29., 0.4), (-13., 3., -28., 0.35), (-12., 10., -17., 0.3), (-12., -11., -16., 0.3)] {
        d = d.min(to_segment(q, vec2(0., from), vec2(x, y)) - thick);
    }
    if d < 0. {
        return (Vec3::splat(0.012), GROUND * 0.985);
    }
    ground
}

#[test]
fn thin_things_keep_their_shape_while_the_camera_slides() {
    let Some(bench) = Bench::new() else { return };
    // Output pixels a frame, and the error in steps of 255 that a slide may leave.
    // Without the check of what slipped past, all but the first are above it.
    for (speed, limit) in [(0f32, 5.), (1.3, 7.8), (4.3, 9.), (12.4, 13.9), (24.7, 13.6), (40.6, 8.8)] {
        // The camera swings to and fro, so that the middle stays in view.
        // Its period shares no factor with the jitter's.
        let place = |n: u32| vec2(-speed, -speed * 0.48) * [0., 1., 2., 1.5, 0.5][(n % 5) as usize];
        let step = |n: u32| place(n) - place(n.max(1) - 1);
        let end = 48;
        let at = |p: Vec2, n: u32| {
            let (c, d) = park(p - place(n) + vec2(0., 2000.));
            (c, d, Vec2::ZERO)
        };
        let frames = bench.sweep(0.5, end + 1, step, at, |n| n == end);
        let inner = |p: Vec2| p.x > 86. && p.x < 154. && p.y > 42. && p.y < 54.;
        let (mut sum, mut count) = (0f32, 0f32);
        for (i, p) in pixels().filter(|&(_, p)| inner(p)) {
            // What a perfect picture shows: the mean over the output pixel.
            let mean = (0..64).map(|k| {
                let o = (vec2((k % 8) as f32, (k / 8) as f32) + 0.5) / 8. - 0.5;
                let c = at(p + o, end).0;
                let luma = vec3(0.2126, 0.7152, 0.0722);
                (c / (1. + c.dot(luma))).dot(luma)
            }).sum::<f32>() / 64.;
            sum += (frames[0][i] - mean.sqrt()).powi(2);
            count += 1.;
        }
        let rms = (sum / count).sqrt() * 255.;
        assert!(rms < limit, "a slide of {speed} pixels leaves an error of {rms:.2}");
    }
}

/// A pillar before sky and grass: its front is light, and its side dark.
fn gate(eye: Vec3, dir: Vec3) -> (Vec3, Option<f32>) {
    let t = (-4. - eye.z) / dir.z;
    let p = eye + dir * t;
    let across = p.x + 0.02 * p.y;
    if (-0.6..0.).contains(&across) {
        return (if across < -0.25 { vec3(0.36, 0.31, 0.24) } else { vec3(0.022, 0.03, 0.028) }, Some(t));
    }
    if dir.y < -0.004 {
        let t = -eye.y / dir.y;
        let p = eye + dir * t;
        let blades = 0.6 * noise(vec2(p.x, p.z) * 1.3 + 500.) + 0.4 * noise(vec2(p.x, p.z) * 5. + 500.);
        return (vec3(0.1, 0.14, 0.06) * (0.6 + 0.8 * blades), Some(t));
    }
    (vec3(0.17, 0.25, 0.36).lerp(vec3(0.3, 0.33, 0.35), (1. - dir.y * 5.).clamp(0., 1.)), None)
}

#[test]
fn sky_behind_a_pillar_keeps_none_of_its_colour() {
    let Some(bench) = Bench::new() else { return };
    let fov = 0.35;
    // Metres that one output pixel covers at the pillar.
    let metre = 4. * 2. * (fov * 0.5f32).tan() / OUT[1] as f32;
    // The camera walks past at 3 metres a second. The edge of a pillar five metres
    // away then moves by about 0.6 output pixels a frame at 144 frames a second, by
    // 1.2 at 60 and by 2.5 at 30. The filter took that edge for a detail that lasts,
    // and 110 to 350 pixels of the sky kept its colour, by up to 21 of 255.
    for (scale, speed) in [
        (1., 0.6f32), (1., 1.2), (0.88, 0.6), (0.88, 1.2), (0.88, 2.5), (0.66, 0.6), (0.66, 2.5),
        (0.5, 0.6), (0.5, 1.2), (0.5, 2.5), (0.5, 5.),
    ] {
        let steps = ((110. / speed).ceil() as u32).min(90);
        let (warm, end) = (24, 24 + steps);
        // The pillar's dark side starts 70 pixels right of the middle.
        let eye = |n: u32| vec3((speed * n.saturating_sub(warm).min(steps) as f32 - 70.) * metre, 1.2, 0.);
        let frame = bench.travel(scale, fov, end + 1, eye, gate, |n| n == end).remove(0);
        let fresh = mean(&bench.travel(scale, fov, 64, |_| eye(end), gate, |n| n >= 32));
        // From 3 pixels beside the pillar on, as its edge is smoothed.
        let side = |p: Vec2| p.x - 120. + (eye(end).x + 0.02 * (eye(end).y + (48. - p.y) * metre)) / metre;
        let (mut sky, mut grass, mut most) = (0, 0, 0f32);
        for (i, p) in pixels().filter(|&(_, p)| (3. ..70.).contains(&side(p)) && (p.y - 48.).abs() > 2.) {
            let off = (frame[i] - fresh[i]).abs() * 255.;
            if p.y < 48. {
                sky += usize::from(off > 4.);
                most = most.max(off);
            } else {
                grass += usize::from(off > 8.);
            }
        }
        eprintln!("scale {scale}: {speed} pixels a frame leave {sky} specks in the sky, by up to {most:.0} of 255, and {grass} on the grass");
        assert!(sky == 0, "scale {scale}: {speed} pixels a frame leave {sky} specks in the sky, by up to {most:.0} of 255");
        assert!(grass <= 15, "scale {scale}: {speed} pixels a frame leave {grass} specks on the grass");
    }
}

/// Thin upright bars before the sky, and before a hill below it.
fn fence(eye: Vec3, dir: Vec3) -> (Vec3, Option<f32>) {
    let t = (-4. - eye.z) / dir.z;
    let p = eye + dir * t;
    // A bar 1.1 output pixels wide every 6.5.
    if (p.x + 0.04 * p.y + 100.).rem_euclid(0.096) < 0.016 {
        return (vec3(0.022, 0.03, 0.028), Some(t));
    }
    if dir.y < 0. {
        let t = (-9. - eye.z) / dir.z;
        let p = eye + dir * t;
        return (vec3(0.16, 0.2, 0.1) * (0.6 + 0.8 * noise(vec2(p.x, p.y) * 9. + 500.)), Some(t));
    }
    (vec3(0.17, 0.25, 0.36).lerp(vec3(0.3, 0.33, 0.35), (1. - dir.y * 5.).clamp(0., 1.)), None)
}

#[test]
fn a_fence_before_the_sky_keeps_its_bars_while_the_camera_slides() {
    let Some(bench) = Bench::new() else { return };
    let fov = 0.35;
    let metre = 4. * 2. * (fov * 0.5f32).tan() / OUT[1] as f32;
    let spread = vec2((fov * 0.5f32).tan() * OUT[0] as f32 / OUT[1] as f32, (fov * 0.5f32).tan());
    // A bar slides past the sky as the pillar above does, and still has to stay.
    // Before the filter told the two apart, a slide of 0.3 pixels at full scale left
    // an error of 16.4 and 11.5, and one of 0.1 at 66 percent left 20.4 and 15.5.
    for (scale, limits) in [
        (1., [(0f32, 5.6, 3.8), (0.1, 13.4, 9.), (0.3, 15.3, 10.9), (1.1, 16.1, 10.8), (3.1, 12.7, 11.)]),
        (0.66, [(0., 22., 16.5), (0.1, 16.4, 15.9), (0.3, 18.4, 13.), (1.1, 20.1, 14.4), (3.1, 19.4, 14.7)]),
        (0.5, [(0., 23.4, 17.6), (0.1, 22.9, 17.5), (0.3, 20.7, 15.4), (1.1, 22.4, 16.7), (3.1, 21.4, 17.2)]),
    ] {
        for (speed, before_sky, before_hill) in limits {
            let end = 100;
            let eye = |n: u32| vec3(speed * n as f32 * metre, 1.2, 0.);
            let frames = bench.travel(scale, fov, end, eye, fence, |n| n >= end - 6);
            let (mut sums, mut count) = ([0f32; 2], 0f32);
            for (frame, n) in frames.iter().zip(end - 6..) {
                for (i, p) in pixels().filter(|(_, p)| p.x > 20. && p.x < 220. && (6. ..90.).contains(&p.y) && p.x as u32 % 2 == 0) {
                    let mean = (0..16).map(|k| {
                        let o = p + (vec2((k % 4) as f32, (k / 4) as f32) + 0.5) / 4. - 0.5;
                        let ndc = (o / vec2(OUT[0] as f32, OUT[1] as f32) - 0.5) * vec2(2., -2.);
                        let c = fence(eye(n), (ndc * spread).extend(-1.).normalize()).0;
                        let y = c.dot(vec3(0.2126, 0.7152, 0.0722));
                        y / (1. + y)
                    }).sum::<f32>() / 16.;
                    sums[usize::from(p.y > 48.)] += (frame[i] - mean.sqrt()).powi(2);
                    count += 0.5;
                }
            }
            let [sky, hill] = sums.map(|s| (s / count).sqrt() * 255.);
            eprintln!("scale {scale}: at {speed} pixels a frame the bars are off by {sky:.2} of 255 before the sky and by {hill:.2} before the hill");
            assert!(sky <= before_sky && hill <= before_hill, "scale {scale}: at {speed} pixels a frame the bars are off by {sky:.2} of 255 before the sky and by {hill:.2} before the hill");
        }
    }
}

/// Smoke with billows a few pixels wide: colour and opacity.
fn smoke(p: Vec2) -> (Vec3, f32) {
    let billow = noise(p * 0.21) * 0.6 + noise(p * 0.47 + 9.) * 0.4;
    (vec3(1., 0.95, 0.88) * (0.15 + 0.9 * billow), 0.35 + 0.6 * noise(p * 0.16 + 31.))
}
/// How far a point is from the nearest of five blades that have turned by `angle`.
fn blade(p: Vec2, angle: f32) -> f32 {
    let p = p - vec2(120., 48.);
    (0..5)
        .map(|k| {
            let along = Vec2::from_angle(angle + k as f32 * std::f32::consts::TAU / 5.);
            to_segment(p, along * 4., along * 44.) - 1.1
        })
        .fold(f32::INFINITY, f32::min)
}
#[test]
fn smoke_behind_turning_blades_shows_no_squares() {
    let Some(bench) = Bench::new() else { return };
    let module = gpu::shader_f16(&bench.d, "particle overlay", &gpu::shader_source::image_formation(), false);
    let pipe = gpu::raster(&bench.d, &module, "fullscreen", Some("particle_overlay"), &[HDR, w::TextureFormat::R8Unorm], false);
    let out = vec2(OUT[0] as f32, OUT[1] as f32);
    let ground = vec3(0.1, 0.12, 0.16);
    // Of the smoke, a fifth lies in front of the blades on the right and a trace on the left.
    let front = |p: Vec2| if p.x > 120. { 0.2 } else { 0.0008 };
    // Below them stands a rough hull, which hides some of it as well.
    let hull = |p: Vec2| if p.y > 48. { 0.1 + 0.8 * noise(p * 0.3 + 70.) } else { 1. };
    let open = |p: Vec2, angle: f32| if blade(p, angle) < 0. { front(p) } else { hull(p) };
    // How far smoke beside the blades and on their edges may be off, and how much an
    // edge may change from frame to frame, in percent of white.
    let turning = [(0.6, 0.05, [2.2, 5.1, 3.9]), (1., 0.05, [1., 3.9, 5.2])];
    let still = [(0.6, 0., [1.6, 3.3, 1.7]), (1., 0., [0.7, 1.4, 1.])];
    for (scale, turn, limits) in turning.into_iter().chain(still) {
        let input = (out * scale).round();
        let size = [input.x as u32, input.y as u32];
        let source = |name, format| Image::with_usage(&bench.d, name, size[0], size[1], format, w::TextureUsages::COPY_DST);
        let (layer, motion) = (source("smoke layer", HDR), source("smoke motion", HDR));
        let hidden = source("smoke hidden", w::TextureFormat::R8Unorm);
        let scene = Image::with_usage(&bench.d, "smoke scene", OUT[0], OUT[1], HDR, w::TextureUsages::COPY_DST);
        bench.write(&scene, &vec![[ground.x, ground.y, ground.z, 1.]; (OUT[0] * OUT[1]) as usize]);
        let result = Image::new(&bench.d, "smoke result", OUT[0], OUT[1], HDR);
        let held = [0, 1].map(|_| Image::new(&bench.d, "smoke outlines", OUT[0], OUT[1], w::TextureFormat::R8Unorm));
        let groups = [0, 1].map(|i: usize| {
            gpu::group(&bench.d, &pipe, &[
                gpu::buf(0, &bench.uniform),
                gpu::tex(1, &scene.view),
                gpu::tex(2, &motion.view),
                gpu::sample(4, &bench.sampler),
                gpu::tex(5, &held[1 - i].view),
                gpu::tex(54, &layer.view),
                gpu::tex(55, &hidden.view),
            ])
        });
        let flip = vec2(0.5, -0.5);
        let mut before: Option<Vec<f32>> = None;
        let (mut edge, mut edges, mut flicker) = (0f64, 0u32, 0f64);
        let mut last = Vec2::ZERO;
        let (mut sum, mut count) = (0f64, 0u32);
        for n in 0..32u32 {
            let jitter = halton(n % tsr_jitter_phases(scale) + 1) * 2. / input;
            let angle = 0.2 + turn * n as f32;
            let (mut light, mut cover, mut vectors) = (vec![], vec![], vec![]);
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let uv = (vec2(x as f32, y as f32) + 0.5) / input;
                    let (c, a) = smoke(uv * out);
                    // Blades and ground move with the jitter, smoke does not.
                    let p = (uv - jitter * flip) * out;
                    let o = open(p, angle);
                    light.push([c.x * a * o, c.y * a * o, c.z * a * o, 1. - a * o]);
                    cover.push((a * (1. - o) * 255.).round() as u8);
                    let arm = p - vec2(120., 48.);
                    let own = if blade(p, angle) < 0. { arm - Vec2::from_angle(-turn).rotate(arm) } else { Vec2::ZERO };
                    let mv = (jitter - last) * flip + own / out;
                    vectors.push([mv.x, mv.y, 0., 0.]);
                }
            }
            bench.write(&layer, &light);
            bench.write(&motion, &vectors);
            bench.q.write_texture(
                hidden.texture.as_image_copy(),
                &cover,
                w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0]), rows_per_image: None },
                hidden.texture.size(),
            );
            let frame = Frame {
                screen: vec4(input.x, input.y, out.x, out.y),
                lens: vec4(100., jitter.x, jitter.y, scale),
                aux: vec4(0., 0., last.x, last.y),
                settings: [0, u32::from(n == 0), 0, 0],
                ..Default::default()
            };
            last = jitter;
            bench.q.write_buffer(&bench.uniform, 0, bytemuck::bytes_of(&frame));
            let i = (n % 2) as usize;
            let mut e = bench.d.create_command_encoder(&Default::default());
            {
                let target = |view| {
                    Some(w::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: Default::default() })
                };
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                    label: Some("smoke overlay"),
                    color_attachments: &[target(&result.view), target(&held[i].view)],
                    ..Default::default()
                });
                pass.set_pipeline(&pipe);
                pass.set_bind_group(0, &groups[i], &[]);
                pass.draw(0..3, 0..1);
            }
            bench.q.submit([e.finish()]);
            if n < 16 {
                continue;
            }
            let got = bench.read(&result);
            for (at, p) in pixels() {
                let gap = blade(p, angle);
                let (c, a) = smoke(p);
                if (1.5..4.).contains(&gap) {
                    // Beside the blades.
                    sum += f64::from(got[at] - shown(ground.lerp(c, a * hull(p)))).powi(2);
                    count += 1;
                } else if gap.abs() < 1.5 {
                    let o = front(p) + (hull(p) - front(p)) * (gap + 0.5).clamp(0., 1.);
                    edge += f64::from(got[at] - shown(ground.lerp(c, a * o))).powi(2);
                    edges += 1;
                    if let Some(before) = &before {
                        flicker += f64::from(got[at] - before[at]).powi(2);
                    }
                }
            }
            before = Some(got);
        }
        let share = |sum: f64, n: u32| (sum / f64::from(n)).sqrt() * 100.;
        let found = [share(sum, count), share(edge, edges), share(flicker, edges)];
        assert!(
            found.iter().zip(limits).all(|(found, limit)| *found < limit),
            "smoke beside the blades, on their edges and its flicker at {scale} turning by {turn}: {found:.2?} of {limits:?} %"
        );
    }
}
