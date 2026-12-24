//! Presentation-only debug primitives: lines, boxes, spheres, points, labels.
//!
//! A gameplay step may return `debug`. The simulation carries that value
//! untouched in `world::debug_draw::Layer`, outside every digest, save and
//! recording. This module turns it into screen-space marks and draws them in
//! its own pass, with its own shader, on the finished display image. It is
//! off until `Renderer::set_debug_draw(true)`. It writes no scene target, no
//! depth and nothing the simulation or another pass reads.
//!
//! Parsing is lenient on purpose. A malformed primitive is skipped and
//! counted, never an error, so debug content cannot fail a tick or a frame.
use bytemuck::{Pod, Zeroable};
use glam::{Quat, Vec3};
use serde_json::Value;

/// Initial GPU mark buffer capacity. Grows dynamically by doubling up to the
/// adapter's `max_storage_buffer_binding_size / size_of::<Mark>()`.
pub const DEFAULT_MARK_CAPACITY: usize = 16_384;
/// Default portable ceiling for standalone `build()` calls (128 MiB / 64 B).
/// `Pass::record` queries the live device limit directly so native GPUs can
/// exceed this ceiling when their storage binding limit allows.
pub const MAX_MARKS: usize = 2_097_152;
/// Characters drawn per label.
pub const MAX_LABEL: usize = 512;
const SPHERE_SEGMENTS: usize = 24;
const DEFAULT_COLOR: [f32; 4] = [1., 0.85, 0.2, 1.];

pub const LINE: u32 = 0;
pub const POINT: u32 = 1;
pub const GLYPH: u32 = 2;
/// Set in `data[0]` to draw through scene geometry.
pub const XRAY: u32 = 256;

/// One instanced quad. The layout matches `Mark` in `shaders/debug_draw.wgsl`.
///
/// - Line: `a.xyz` and `b.xyz` are world ends, `a.w` the half width in pixels.
/// - Point: `a.xyz` is the world centre, `a.w` the radius in pixels.
/// - Glyph: `a.xyz` is the label's world anchor, `a.w` pixels per font cell,
///   `b.xy` the glyph's offset from the anchor in cells, `data[1]` and
///   `data[2]` the 35 glyph bits.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct Mark {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub color: [f32; 4],
    pub data: [u32; 4],
}

/// What one frame's `debug` value produced.
#[derive(Debug, Default, PartialEq)]
pub struct Built {
    pub marks: Vec<Mark>,
    /// Primitives accepted, by kind: lines, boxes, spheres, points, labels.
    pub accepted: [u32; 5],
    /// Entries skipped as malformed, plus primitives that did not fit.
    pub skipped: u32,
}

fn number(v: &Value) -> Option<f32> {
    let n = v.as_f64()? as f32;
    n.is_finite().then_some(n)
}
fn vec3(v: &Value) -> Option<Vec3> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    let p = Vec3::new(number(&a[0])?, number(&a[1])?, number(&a[2])?);
    // Keep coordinates where f32 projection stays meaningful.
    (p.abs().max_element() <= 1e6).then_some(p)
}
/// `"#rrggbb"`, `"#rrggbbaa"`, `[r,g,b]` or `[r,g,b,a]` with channels in 0..1.
fn color(v: Option<&Value>) -> Option<[f32; 4]> {
    let Some(v) = v else { return Some(DEFAULT_COLOR) };
    if let Some(text) = v.as_str() {
        let hex = text.strip_prefix('#')?;
        if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let channel = |i: usize| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap() as f32 / 255.;
        return Some([channel(0), channel(1), channel(2), if hex.len() == 8 { channel(3) } else { 1. }]);
    }
    let a = v.as_array()?;
    if !(a.len() == 3 || a.len() == 4) {
        return None;
    }
    let mut out = [1.; 4];
    for (slot, item) in out.iter_mut().zip(a) {
        *slot = number(item)?.clamp(0., 1.);
    }
    Some(out)
}
fn scalar(item: &Value, key: &str, default: f32, low: f32, high: f32) -> Option<f32> {
    match item.get(key) {
        None => Some(default),
        Some(v) => Some(number(v)?.clamp(low, high)),
    }
}
fn flags(item: &Value, kind: u32) -> Option<u32> {
    match item.get("xray") {
        None => Some(kind),
        Some(Value::Bool(on)) => Some(kind | if *on { XRAY } else { 0 }),
        Some(_) => None,
    }
}

struct Builder {
    out: Built,
    limit: usize,
}
impl Builder {
    fn room(&self, marks: usize) -> bool {
        self.out.marks.len().saturating_add(marks) <= self.limit
    }
    fn stroke(&mut self, a: Vec3, b: Vec3, half: f32, color: [f32; 4], flags: u32) {
        self.out.marks.push(Mark {
            a: [a.x, a.y, a.z, half],
            b: [b.x, b.y, b.z, 0.],
            color,
            data: [flags, 0, 0, 0],
        });
    }
    /// Run `add` for each entry of `debug[key]`. It returns the marks it
    /// needs, or `None` for a malformed entry.
    fn each(&mut self, debug: &Value, key: &str, slot: usize, add: impl Fn(&mut Self, &Value) -> Option<()>) {
        let Some(items) = debug.get(key) else { return };
        let Some(items) = items.as_array() else {
            self.out.skipped += 1;
            return;
        };
        for item in items {
            let before = self.out.marks.len();
            if item.is_object() && add(self, item).is_some() {
                self.out.accepted[slot] += 1;
            } else {
                // A refused entry leaves no partial shape behind.
                self.out.marks.truncate(before);
                self.out.skipped += 1;
            }
        }
    }
}

/// Convert a step's `debug` value to marks up to `MAX_MARKS`. Never fails.
pub fn build(debug: &Value) -> Built {
    build_with_limit(debug, MAX_MARKS)
}

/// Convert a step's `debug` value to marks up to `max_marks` (typically derived
/// from `device.limits().max_storage_buffer_binding_size / size_of::<Mark>()`).
pub fn build_with_limit(debug: &Value, max_marks: usize) -> Built {
    let mut b = Builder { out: Built::default(), limit: max_marks };
    if !debug.is_object() {
        b.out.skipped = 1;
        return b.out;
    }
    b.each(debug, "lines", 0, |b, item| {
        let (from, to) = (vec3(item.get("from")?)?, vec3(item.get("to")?)?);
        let half = scalar(item, "width", 1.5, 1., 8.)? * 0.5;
        let (color, flags) = (color(item.get("color"))?, flags(item, LINE)?);
        b.room(1).then(|| b.stroke(from, to, half, color, flags))
    });
    b.each(debug, "boxes", 1, |b, item| {
        let center = vec3(item.get("center")?)?;
        let half_size = vec3(item.get("size")?)? * 0.5;
        if half_size.min_element() < 0. {
            return None;
        }
        let rotation = match item.get("rotation") {
            None => Quat::IDENTITY,
            Some(v) => {
                let a = v.as_array()?;
                if a.len() != 4 {
                    return None;
                }
                let q = Quat::from_xyzw(number(&a[0])?, number(&a[1])?, number(&a[2])?, number(&a[3])?);
                if !(0.5..=2.).contains(&q.length_squared()) {
                    return None;
                }
                q.normalize()
            }
        };
        let half = scalar(item, "width", 1.5, 1., 8.)? * 0.5;
        let (color, flags) = (color(item.get("color"))?, flags(item, LINE)?);
        if !b.room(12) {
            return None;
        }
        let corner = |i: usize| {
            let sign = |bit: usize| if i >> bit & 1 == 1 { 1. } else { -1. };
            center + rotation * (half_size * Vec3::new(sign(0), sign(1), sign(2)))
        };
        for i in 0..8usize {
            for bit in 0..3 {
                // Each edge once: from the corner whose bit is clear.
                if i >> bit & 1 == 0 {
                    b.stroke(corner(i), corner(i | 1 << bit), half, color, flags);
                }
            }
        }
        Some(())
    });
    b.each(debug, "spheres", 2, |b, item| {
        let center = vec3(item.get("center")?)?;
        let radius = number(item.get("radius")?)?;
        if !(0. ..=1e6).contains(&radius) {
            return None;
        }
        let half = scalar(item, "width", 1.5, 1., 8.)? * 0.5;
        let (color, flags) = (color(item.get("color"))?, flags(item, LINE)?);
        if !b.room(3 * SPHERE_SEGMENTS) {
            return None;
        }
        for (u, v) in [(Vec3::X, Vec3::Y), (Vec3::X, Vec3::Z), (Vec3::Y, Vec3::Z)] {
            let at = |k: usize| {
                let angle = k as f32 / SPHERE_SEGMENTS as f32 * std::f32::consts::TAU;
                center + (u * angle.cos() + v * angle.sin()) * radius
            };
            for k in 0..SPHERE_SEGMENTS {
                b.stroke(at(k), at(k + 1), half, color, flags);
            }
        }
        Some(())
    });
    b.each(debug, "points", 3, |b, item| {
        let at = vec3(item.get("at")?)?;
        let radius = scalar(item, "size", 6., 1., 32.)? * 0.5;
        let (color, flags) = (color(item.get("color"))?, flags(item, POINT)?);
        b.room(1).then(|| {
            b.out.marks.push(Mark { a: [at.x, at.y, at.z, radius], b: [0.; 4], color, data: [flags, 0, 0, 0] })
        })
    });
    b.each(debug, "labels", 4, |b, item| {
        let at = vec3(item.get("at")?)?;
        let text: Vec<char> = item.get("text")?.as_str()?.chars().take(MAX_LABEL).collect();
        let cell = scalar(item, "size", 2., 1., 6.)?.round();
        let (color, flags) = (color(item.get("color"))?, flags(item, GLYPH)?);
        if !b.room(text.len()) {
            return None;
        }
        // Centred over the anchor, one cell of clearance above it.
        let left = -(text.len() as f32) * ADVANCE[0] * 0.5;
        for (i, c) in text.iter().enumerate() {
            let bits = glyph(*c);
            b.out.marks.push(Mark {
                a: [at.x, at.y, at.z, cell],
                b: [left + i as f32 * ADVANCE[0], -ADVANCE[1] - 1., 0., 0.],
                color,
                data: [flags, bits as u32, (bits >> 32) as u32, 0],
            });
        }
        Some(())
    });
    b.out
}

/// A glyph's advance box in font cells: 5 by 7 lit cells and half a cell of
/// margin on every side.
pub const ADVANCE: [f32; 2] = [6., 8.];

/// Bit `row * 5 + column` is lit, row 0 at the top. Characters outside
/// printable ASCII draw as `?`.
pub fn glyph(c: char) -> u64 {
    let code = c as u32;
    FONT[if (32..127).contains(&code) { code as usize - 32 } else { '?' as usize - 32 }]
}
const fn g(rows: &[u8; 41]) -> u64 {
    let mut bits = 0u64;
    let mut i = 0;
    while i < 41 {
        let (row, column) = (i / 6, i % 6);
        if column == 5 {
            assert!(rows[i] == b'/');
        } else {
            assert!(rows[i] == b'#' || rows[i] == b'.');
            if rows[i] == b'#' {
                bits |= 1 << (row * 5 + column);
            }
        }
        i += 1;
    }
    bits
}
/// Printable ASCII, 5 by 7, drawn for this engine. Rows run top to bottom.
const FONT: [u64; 95] = [
    g(b"...../...../...../...../...../...../....."), // space
    g(b"..#../..#../..#../..#../..#../...../..#.."), // !
    g(b".#.#./.#.#./.#.#./...../...../...../....."), // "
    g(b".#.#./.#.#./#####/.#.#./#####/.#.#./.#.#."), // #
    g(b"..#../.####/#.#../.###./..#.#/####./..#.."), // $
    g(b"##..#/##..#/...#./..#../.#.../#..##/#..##"), // %
    g(b".##../#..#./#.#../.#.../#.#.#/#..#./.##.#"), // &
    g(b"..#../..#../..#../...../...../...../....."), // '
    g(b"...#./..#../.#.../.#.../.#.../..#../...#."), // (
    g(b".#.../..#../...#./...#./...#./..#../.#..."), // )
    g(b"...../..#../#.#.#/.###./#.#.#/..#../....."), // *
    g(b"...../..#../..#../#####/..#../..#../....."), // +
    g(b"...../...../...../...../..##./...#./..#.."), // ,
    g(b"...../...../...../#####/...../...../....."), // -
    g(b"...../...../...../...../...../..##./..##."), // .
    g(b"....#/....#/...#./..#../.#.../#..../#...."), // /
    g(b".###./#...#/#..##/#.#.#/##..#/#...#/.###."), // 0
    g(b"..#../.##../..#../..#../..#../..#../.###."), // 1
    g(b".###./#...#/....#/...#./..#../.#.../#####"), // 2
    g(b".###./#...#/....#/..##./....#/#...#/.###."), // 3
    g(b"...#./..##./.#.#./#..#./#####/...#./...#."), // 4
    g(b"#####/#..../####./....#/....#/#...#/.###."), // 5
    g(b"..##./.#.../#..../####./#...#/#...#/.###."), // 6
    g(b"#####/....#/...#./..#../.#.../.#.../.#..."), // 7
    g(b".###./#...#/#...#/.###./#...#/#...#/.###."), // 8
    g(b".###./#...#/#...#/.####/....#/...#./.##.."), // 9
    g(b"...../..##./..##./...../..##./..##./....."), // :
    g(b"...../..##./..##./...../..##./...#./..#.."), // ;
    g(b"...#./..#../.#.../#..../.#.../..#../...#."), // <
    g(b"...../...../#####/...../#####/...../....."), // =
    g(b".#.../..#../...#./....#/...#./..#../.#..."), // >
    g(b".###./#...#/....#/...#./..#../...../..#.."), // ?
    g(b".###./#...#/#.###/#.#.#/#.###/#..../.###."), // @
    g(b".###./#...#/#...#/#####/#...#/#...#/#...#"), // A
    g(b"####./#...#/#...#/####./#...#/#...#/####."), // B
    g(b".###./#...#/#..../#..../#..../#...#/.###."), // C
    g(b"####./#...#/#...#/#...#/#...#/#...#/####."), // D
    g(b"#####/#..../#..../####./#..../#..../#####"), // E
    g(b"#####/#..../#..../####./#..../#..../#...."), // F
    g(b".###./#...#/#..../#.###/#...#/#...#/.####"), // G
    g(b"#...#/#...#/#...#/#####/#...#/#...#/#...#"), // H
    g(b".###./..#../..#../..#../..#../..#../.###."), // I
    g(b"..###/...#./...#./...#./...#./#..#./.##.."), // J
    g(b"#...#/#..#./#.#../##.../#.#../#..#./#...#"), // K
    g(b"#..../#..../#..../#..../#..../#..../#####"), // L
    g(b"#...#/##.##/#.#.#/#.#.#/#...#/#...#/#...#"), // M
    g(b"#...#/##..#/#.#.#/#..##/#...#/#...#/#...#"), // N
    g(b".###./#...#/#...#/#...#/#...#/#...#/.###."), // O
    g(b"####./#...#/#...#/####./#..../#..../#...."), // P
    g(b".###./#...#/#...#/#...#/#.#.#/#..#./.##.#"), // Q
    g(b"####./#...#/#...#/####./#.#../#..#./#...#"), // R
    g(b".####/#..../#..../.###./....#/....#/####."), // S
    g(b"#####/..#../..#../..#../..#../..#../..#.."), // T
    g(b"#...#/#...#/#...#/#...#/#...#/#...#/.###."), // U
    g(b"#...#/#...#/#...#/#...#/#...#/.#.#./..#.."), // V
    g(b"#...#/#...#/#...#/#.#.#/#.#.#/##.##/#...#"), // W
    g(b"#...#/#...#/.#.#./..#../.#.#./#...#/#...#"), // X
    g(b"#...#/#...#/.#.#./..#../..#../..#../..#.."), // Y
    g(b"#####/....#/...#./..#../.#.../#..../#####"), // Z
    g(b".###./.#.../.#.../.#.../.#.../.#.../.###."), // [
    g(b"#..../#..../.#.../..#../...#./....#/....#"), // backslash
    g(b".###./...#./...#./...#./...#./...#./.###."), // ]
    g(b"..#../.#.#./#...#/...../...../...../....."), // ^
    g(b"...../...../...../...../...../...../#####"), // _
    g(b".#.../..#../...#./...../...../...../....."), // `
    g(b"...../...../.###./....#/.####/#...#/.####"), // a
    g(b"#..../#..../####./#...#/#...#/#...#/####."), // b
    g(b"...../...../.###./#...#/#..../#...#/.###."), // c
    g(b"....#/....#/.####/#...#/#...#/#...#/.####"), // d
    g(b"...../...../.###./#...#/#####/#..../.###."), // e
    g(b"..##./.#..#/.#.../###../.#.../.#.../.#..."), // f
    g(b"...../.####/#...#/#...#/.####/....#/.###."), // g
    g(b"#..../#..../#.##./##..#/#...#/#...#/#...#"), // h
    g(b"..#../...../.##../..#../..#../..#../.###."), // i
    g(b"...#./...../..##./...#./...#./#..#./.##.."), // j
    g(b"#..../#..../#..#./#.#../##.../#.#../#..#."), // k
    g(b".##../..#../..#../..#../..#../..#../.###."), // l
    g(b"...../...../##.#./#.#.#/#.#.#/#.#.#/#.#.#"), // m
    g(b"...../...../#.##./##..#/#...#/#...#/#...#"), // n
    g(b"...../...../.###./#...#/#...#/#...#/.###."), // o
    g(b"...../####./#...#/#...#/####./#..../#...."), // p
    g(b"...../.####/#...#/#...#/.####/....#/....#"), // q
    g(b"...../...../#.##./##..#/#..../#..../#...."), // r
    g(b"...../...../.####/#..../.###./....#/####."), // s
    g(b".#.../.#.../###../.#.../.#.../.#..#/..##."), // t
    g(b"...../...../#...#/#...#/#...#/#..##/.##.#"), // u
    g(b"...../...../#...#/#...#/#...#/.#.#./..#.."), // v
    g(b"...../...../#...#/#...#/#.#.#/#.#.#/.#.#."), // w
    g(b"...../...../#...#/.#.#./..#../.#.#./#...#"), // x
    g(b"...../#...#/#...#/#...#/.####/....#/.###."), // y
    g(b"...../...../#####/...#./..#../.#.../#####"), // z
    g(b"...#./..#../..#../.#.../..#../..#../...#."), // {
    g(b"..#../..#../..#../..#../..#../..#../..#.."), // |
    g(b".#.../..#../..#../...#./..#../..#../.#..."), // }
    g(b"...../...../.#.../#.#.#/...#./...../....."), // ~
];

pub(crate) fn grow_mark_capacity(current: usize, needed: usize, max_cap: usize) -> usize {
    let target = needed.min(max_cap);
    let mut cap = current.max(DEFAULT_MARK_CAPACITY.min(max_cap)).max(1);
    while cap < target && cap < max_cap {
        cap = cap.saturating_mul(2).min(max_cap);
    }
    cap.min(max_cap)
}

pub(crate) use pass::Pass;
mod pass {
    use super::{Built, DEFAULT_MARK_CAPACITY, Mark, build_with_limit, grow_mark_capacity};
    use crate::gpu::{attach, buf, empty, group, tex, upload};
    use bytemuck::Zeroable;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use wasm_bindgen::prelude::*;
    use wgpu as w;

    fn max_mark_capacity(d: &w::Device) -> usize {
        let mark_bytes = std::mem::size_of::<Mark>() as u64;
        let by_storage = u64::from(d.limits().max_storage_buffer_binding_size) / mark_bytes;
        let by_buffer = d.limits().max_buffer_size / mark_bytes;
        by_storage
            .min(by_buffer)
            .min(usize::MAX as u64)
            .min(u64::from(u32::MAX))
            .max(1) as usize
    }

    /// Matches `Scene` in the shader: 96 bytes.
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct Scene {
        clip: [f32; 16],
        viewport: [f32; 2],
        depth_offset: [f32; 2],
        srgb: f32,
        padding: [f32; 3],
    }
    struct Gpu {
        pipeline: w::RenderPipeline,
        marks: w::Buffer,
        marks_capacity: usize,
        scene: w::Buffer,
        format: w::TextureFormat,
    }
    /// The whole feature's renderer state. Disabled and empty by default.
    #[derive(Default)]
    pub struct Pass {
        enabled: bool,
        gpu: Option<Gpu>,
        /// The layer the uploaded marks came from. Holding the clone keeps
        /// its address from being reused, so `ptr_eq` is a sound cache key.
        source: Option<Arc<Value>>,
        count: u32,
        accepted: [u32; 5],
        skipped: u32,
    }
    impl Pass {
        fn gpu(d: &w::Device, format: w::TextureFormat) -> Gpu {
            let module = d.create_shader_module(w::ShaderModuleDescriptor {
                label: Some("debug draw"),
                source: w::ShaderSource::Wgsl(include_str!("shaders/debug_draw.wgsl").into()),
            });
            let pipeline = d.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: Some("debug draw"),
                layout: None,
                vertex: w::VertexState {
                    module: &module,
                    entry_point: Some("debugVertex"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: w::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(w::FragmentState {
                    module: &module,
                    entry_point: Some("debugFragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(w::ColorTargetState {
                        format,
                        blend: Some(w::BlendState::ALPHA_BLENDING),
                        write_mask: w::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
            let usage = w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST;
            let initial_cap = DEFAULT_MARK_CAPACITY.min(max_mark_capacity(d)).max(1);
            Gpu {
                pipeline,
                marks: empty(d, "debug draw marks", usage, initial_cap * std::mem::size_of::<Mark>()),
                marks_capacity: initial_cap,
                scene: upload(d, "debug draw scene", w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, &[Scene::zeroed()]),
                format,
            }
        }
        /// Draw the current step's primitives over `display`. Does nothing
        /// while disabled or when the step returned none.
        #[allow(clippy::too_many_arguments)]
        pub fn record(
            &mut self,
            layer: Option<&Arc<Value>>,
            d: &w::Device,
            q: &w::Queue,
            enc: &mut w::CommandEncoder,
            display: &w::TextureView,
            depth: &w::TextureView,
            format: w::TextureFormat,
            white: f32,
            clip: [f32; 16],
            viewport: [f32; 2],
            depth_offset: [f32; 2],
        ) {
            if !self.enabled {
                return;
            }
            let Some(layer) = layer else {
                self.source = None;
                (self.count, self.accepted, self.skipped) = (0, [0; 5], 0);
                return;
            };
            if self.gpu.as_ref().is_none_or(|g| g.format != format) {
                self.gpu = Some(Self::gpu(d, format));
                self.source = None;
            }
            let gpu = self.gpu.as_mut().unwrap();
            if !self.source.as_ref().is_some_and(|old| Arc::ptr_eq(old, layer)) {
                let max_cap = max_mark_capacity(d);
                let Built { marks, accepted, skipped } = build_with_limit(layer, max_cap);
                if marks.len() > gpu.marks_capacity {
                    let new_cap = grow_mark_capacity(gpu.marks_capacity, marks.len(), max_cap);
                    let usage = w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST;
                    gpu.marks = empty(d, "debug draw marks", usage, new_cap * std::mem::size_of::<Mark>());
                    gpu.marks_capacity = new_cap;
                }
                if !marks.is_empty() {
                    q.write_buffer(&gpu.marks, 0, bytemuck::cast_slice(&marks));
                }
                self.source = Some(layer.clone());
                (self.count, self.accepted, self.skipped) = (marks.len() as u32, accepted, skipped);
            }
            if self.count == 0 {
                return;
            }
            // See `output::shader_white`: 0 encodes, else linear times this.
            let scene = Scene { clip, viewport, depth_offset, srgb: white, padding: [0.; 3] };
            q.write_buffer(&gpu.scene, 0, bytemuck::bytes_of(&scene));
            let set = group(d, &gpu.pipeline, &[buf(0, &gpu.scene), buf(1, &gpu.marks), tex(2, depth)]);
            let mut pass = enc.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("debug draw"),
                color_attachments: &[attach(display, true)],
                ..Default::default()
            });
            pass.set_pipeline(&gpu.pipeline);
            pass.set_bind_group(0, &set, &[]);
            pass.draw(0..6, 0..self.count);
        }
    }

    use crate::render::Renderer;
    #[wasm_bindgen]
    impl Renderer {
        /// Turn the debug draw pass on or off. Off is the default, and an
        /// export leaves it off unless its manifest says `debugDraw: true`.
        pub fn set_debug_draw(&mut self, on: bool) {
            self.debug_draw.enabled = on;
            if !on {
                self.debug_draw = Pass::default();
            }
        }
        /// What the last drawn frame's `debug` value produced.
        pub fn debug_draw_report(&self) -> String {
            let p = &self.debug_draw;
            let capacity = p.gpu.as_ref().map_or(DEFAULT_MARK_CAPACITY, |g| g.marks_capacity);
            json!({"enabled":p.enabled,"marks":p.count,"capacity":capacity,"skipped":p.skipped,
                "lines":p.accepted[0],"boxes":p.accepted[1],"spheres":p.accepted[2],"points":p.accepted[3],"labels":p.accepted[4]})
            .to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn mark_layout_matches_the_shader_record() {
        assert_eq!(std::mem::size_of::<Mark>(), 64);
        assert_eq!(std::mem::align_of::<Mark>(), 4);
    }

    #[test]
    fn each_kind_expands_to_its_marks() {
        let built = build(&json!({
            "lines":[{"from":[0,0,0],"to":[1,2,3],"color":"#ff000080","width":4,"xray":true}],
            "boxes":[{"center":[0,1,0],"size":[2,4,6]}],
            "spheres":[{"center":[5,0,0],"radius":2,"color":[0,1,0]}],
            "points":[{"at":[1,1,1],"size":10}],
            "labels":[{"at":[0,3,0],"text":"Hi!","size":3}]
        }));
        assert_eq!(built.accepted, [1, 1, 1, 1, 1]);
        assert_eq!(built.skipped, 0);
        assert_eq!(built.marks.len(), 1 + 12 + 72 + 1 + 3);

        let line = built.marks[0];
        assert_eq!(line.a, [0., 0., 0., 2.]);
        assert_eq!(&line.b[..3], &[1., 2., 3.]);
        assert_eq!(line.color, [1., 0., 0., 128. / 255.]);
        assert_eq!(line.data[0], LINE | XRAY);

        // Twelve distinct edges, each joining corners that differ on one axis by the full size.
        let edges = &built.marks[1..13];
        let mut seen = std::collections::BTreeSet::new();
        for edge in edges {
            let (a, b) = (Vec3::from_slice(&edge.a[..3]), Vec3::from_slice(&edge.b[..3]));
            let d = (b - a).abs();
            assert!([Vec3::new(2., 0., 0.), Vec3::new(0., 4., 0.), Vec3::new(0., 0., 6.)].contains(&d), "{d}");
            assert!((a - Vec3::new(0., 1., 0.)).abs() == Vec3::new(1., 2., 3.));
            assert_eq!(edge.data[0], LINE);
            assert!(seen.insert(format!("{a}{b}")));
        }

        // Three closed rings on the sphere.
        let rings = &built.marks[13..85];
        for ring in rings.chunks(24) {
            for (i, seg) in ring.iter().enumerate() {
                let (a, b) = (Vec3::from_slice(&seg.a[..3]), Vec3::from_slice(&seg.b[..3]));
                assert!(((a - Vec3::new(5., 0., 0.)).length() - 2.).abs() < 1e-4);
                let next = Vec3::from_slice(&ring[(i + 1) % 24].a[..3]);
                assert!((b - next).length() < 1e-4, "ring is closed");
                assert_eq!(seg.color, [0., 1., 0., 1.]);
            }
        }

        let point = built.marks[85];
        assert_eq!((point.a, point.data[0]), ([1., 1., 1., 5.], POINT));

        let text = &built.marks[86..];
        for (i, (mark, c)) in text.iter().zip("Hi!".chars()).enumerate() {
            assert_eq!(mark.a, [0., 3., 0., 3.]);
            assert_eq!(mark.b[0], -9. + 6. * i as f32, "centred, one advance apart");
            assert_eq!(mark.b[1], -9.);
            assert_eq!(mark.data[0], GLYPH);
            assert_eq!(mark.data[1] as u64 | (mark.data[2] as u64) << 32, glyph(c));
        }
    }

    #[test]
    fn a_rotated_box_keeps_its_edge_lengths() {
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let built = build(&json!({"boxes":[{"center":[0,0,0],"size":[2,2,8],"rotation":[0,half,0,half]}]}));
        assert_eq!(built.marks.len(), 12);
        let mut lengths: Vec<i32> = built.marks.iter()
            .map(|m| ((Vec3::from_slice(&m.b[..3]) - Vec3::from_slice(&m.a[..3])).length() * 100.).round() as i32)
            .collect();
        lengths.sort();
        assert_eq!(lengths, [200, 200, 200, 200, 200, 200, 200, 200, 800, 800, 800, 800]);
        // A quarter turn about Y carries the long local Z axis onto world X.
        let reach = built.marks.iter().map(|m| m.a[0].abs()).fold(0., f32::max);
        assert!((reach - 4.).abs() < 1e-4, "{reach}");
    }

    #[test]
    fn malformed_entries_are_skipped_and_never_fail() {
        for odd in [json!(null), json!("text"), json!([1, 2, 3]), json!(7)] {
            let built = build(&odd);
            assert!(built.marks.is_empty());
            assert_eq!(built.skipped, 1);
        }
        assert_eq!(build(&json!({})), Built::default());
        assert_eq!(build(&json!({"unknown":[1],"lines":[]})), Built::default());
        let built = build(&json!({
            "lines":[
                {"from":[0,0,0],"to":[1,0,0]},
                {"from":[0,0,0]},
                {"from":[0,0],"to":[1,0,0]},
                {"from":[0,0,"x"],"to":[1,0,0]},
                {"from":[0,0,0],"to":[1e30,0,0]},
                {"from":[0,0,0],"to":[1,0,0],"color":"red"},
                {"from":[0,0,0],"to":[1,0,0],"color":"#12345"},
                {"from":[0,0,0],"to":[1,0,0],"color":[1,2]},
                {"from":[0,0,0],"to":[1,0,0],"width":"wide"},
                {"from":[0,0,0],"to":[1,0,0],"xray":1},
                "line", 4, null
            ],
            "boxes":{"center":[0,0,0]},
            "spheres":[{"center":[0,0,0],"radius":-1},{"center":[0,0,0]},{"center":[0,0,0],"radius":1}],
            "points":[{"at":[0,0,0],"size":1000},{"at":"origin"}],
            "labels":[{"at":[0,0,0],"text":5},{"at":[0,0,0]},{"at":[0,0,0],"text":""}]
        }));
        assert_eq!(built.accepted, [1, 0, 1, 1, 1]);
        assert_eq!(built.skipped, 12 + 1 + 2 + 1 + 2);
        assert_eq!(built.marks.len(), 1 + 72 + 1);
        assert_eq!(built.marks[73].a[3], 16., "point size is clamped to 32 pixels");
        let boxes = build(&json!({"boxes":[
            {"center":[0,0,0],"size":[1,1,1],"rotation":[0,0,0,0]},
            {"center":[0,0,0],"size":[1,-1,1]},
            {"center":[0,0,0],"size":[1,1,1],"rotation":[0,0,1]}]}));
        assert_eq!((boxes.marks.len(), boxes.skipped), (0, 3));
    }

    #[test]
    fn defaults_and_clamps_are_applied() {
        let built = build(&json!({
            "lines":[{"from":[0,0,0],"to":[1,0,0]},{"from":[0,0,0],"to":[1,0,0],"width":100,"color":[2,-1,0.5,0.25]}],
            "labels":[{"at":[0,0,0],"text":"a","size":40}]
        }));
        assert_eq!(built.marks[0].color, DEFAULT_COLOR);
        assert_eq!(built.marks[0].a[3], 0.75);
        assert_eq!(built.marks[0].data[0], LINE);
        assert_eq!(built.marks[1].a[3], 4.);
        assert_eq!(built.marks[1].color, [1., 0., 0.5, 0.25]);
        assert_eq!(built.marks[2].a[3], 6.);
    }

    #[test]
    fn output_is_capped_and_whole_shapes_are_dropped() {
        let line = json!({"from":[0,0,0],"to":[1,0,0]});
        let sphere = json!({"center":[0,0,0],"radius":1});
        let cap = 256usize;
        let built = build_with_limit(&json!({
            "lines":vec![line.clone(); cap - 100],
            "spheres":vec![sphere; 3],
            "points":vec![json!({"at":[0,0,0]}); 40],
            "labels":[{"at":[0,0,0],"text":"x".repeat(600)}]
        }), cap);
        // One sphere fits in the last 100 marks, two do not, and no ring is left partial.
        assert_eq!(built.accepted, [(cap - 100) as u32, 0, 1, 28, 0]);
        assert_eq!(built.marks.len(), cap);
        assert_eq!(built.skipped, 2 + 12 + 1);
        // Labels accept up to MAX_LABEL = 512 characters cleanly.
        assert_eq!(MAX_LABEL, 512);
        let medium = build(&json!({"labels":[{"at":[0,0,0],"text":"y".repeat(300)}]}));
        assert_eq!(medium.marks.len(), 300);
        let long = build(&json!({"labels":[{"at":[0,0,0],"text":"y".repeat(600)}]}));
        assert_eq!(long.marks.len(), MAX_LABEL);
        // Default build accepts well beyond the old 16,384 mark cap.
        let many = build(&json!({"lines":vec![line.clone(); DEFAULT_MARK_CAPACITY + 4_000]}));
        assert_eq!((many.marks.len(), many.skipped), (DEFAULT_MARK_CAPACITY + 4_000, 0));
        // Capacity grows by doubling up to hardware max_cap.
        assert_eq!(grow_mark_capacity(DEFAULT_MARK_CAPACITY, DEFAULT_MARK_CAPACITY + 1, 1_000_000), DEFAULT_MARK_CAPACITY * 2);
        assert_eq!(grow_mark_capacity(DEFAULT_MARK_CAPACITY, 70_000, 1_000_000), 131_072);
        assert_eq!(grow_mark_capacity(DEFAULT_MARK_CAPACITY, 900_000, 500_000), 500_000);
    }

    #[test]
    fn font_covers_printable_ascii_with_distinct_glyphs() {
        assert_eq!(glyph(' '), 0);
        let mut seen = std::collections::BTreeMap::new();
        for code in 33u8..127 {
            let bits = glyph(code as char);
            assert!(bits != 0 && bits < 1 << 35, "{}", code as char);
            assert!(bits.count_ones() >= 2 || matches!(code as char, '.' | '\''), "{}", code as char);
            if let Some(other) = seen.insert(bits, code as char) {
                panic!("{} and {} share a glyph", other, code as char);
            }
        }
        assert_eq!(glyph('é'), glyph('?'));
        assert_eq!(glyph('\n'), glyph('?'));
        // Row 0 is the top: T has a full top row and a centre stem.
        let t = glyph('T');
        assert_eq!(t & 0b11111, 0b11111);
        for row in 1..7 {
            assert_eq!(t >> (row * 5) & 0b11111, 0b00100);
        }
        // Column 0 is the left: L has a left stem and a full bottom row.
        let l = glyph('L');
        for row in 0..6 {
            assert_eq!(l >> (row * 5) & 0b11111, 0b00001);
        }
        assert_eq!(l >> 30 & 0b11111, 0b11111);
    }
}
