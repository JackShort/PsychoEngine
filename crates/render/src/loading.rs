//! What the window shows while the shaders compile, for a game that has no loading screen of its own: its
//! icon, its name and a line that fills. It waits a moment first, so that a start with everything in the
//! driver's cache goes straight to the game.
#[cfg(feature = "portable-ui")]
use interface::{layout::Text, package::Package, text::Fonts};
use wgpu as w;

/// Milliseconds before the picture appears, and how long it takes to.
const DELAY: f64 = 600.;
const FADE: f64 = 250.;
/// The last shaders are the largest, and for seconds none is done. The line
/// then creeps through this share of what is left, more slowly over time.
const CREEP: f32 = 0.7;
const PACE: f64 = 12_000.;
/// The parts from top to bottom, in points at the window's scale.
const ICON: f32 = 96.;
#[cfg(feature = "portable-ui")]
const LETTERS: f32 = 26.;
#[cfg(feature = "portable-ui")]
const NAME: f32 = 36.;
const LINE: [f32; 2] = [220., 3.];
const GAP: f32 = 24.;
/// The least room around it. A smaller window gets a smaller picture.
const ROOM: [f32; 2] = [280., 260.];

/// What the picture is made of.
#[derive(Clone)]
pub struct Brand {
    /// Width, height and RGBA with straight alpha.
    pub icon: (u32, u32, Vec<u8>),
    pub name: String,
}

/// What a window shows until its game can be drawn.
pub enum Loading {
    Black,
    /// The game's own packed interface, which knows the loading phase.
    Interface(Vec<u8>),
    /// The picture, with the packed interface for its font.
    Picture(Brand, Option<Vec<u8>>),
}

/// Straight RGBA in window pixels, for the icon and the name below it.
struct Card {
    size: [u32; 2],
    pixels: Vec<u8>,
}
impl Card {
    #[cfg(feature = "portable-ui")]
    fn new(brand: &Brand, fonts: Option<&mut Fonts>, scale: f32) -> Self {
        let side = (ICON * scale).round().max(16.) as u32;
        let icon = fit(&brand.icon, side);
        let name = fonts.and_then(|f| lettering(f, &brand.name, scale));
        let below = (GAP * scale).round() as u32;
        let width = name.as_ref().map_or(side, |n| n.0.max(side));
        let height = side + name.as_ref().map_or(0, |n| below + n.1);
        let mut pixels = vec![0; (width * height * 4) as usize];
        let at = |x: u32, y: u32| ((y * width + x) * 4) as usize;
        let left = (width - side) / 2;
        for y in 0..side {
            let from = (y * side * 4) as usize;
            pixels[at(left, y)..at(left, y) + side as usize * 4].copy_from_slice(&icon[from..from + side as usize * 4]);
        }
        if let Some((w, h, cover)) = name {
            let left = (width - w) / 2;
            for y in 0..h {
                for x in 0..w {
                    let to = at(left + x, side + below + y);
                    pixels[to..to + 4].copy_from_slice(&[240, 238, 232, cover[(y * w + x) as usize]]);
                }
            }
        }
        Self { size: [width, height], pixels }
    }
    #[cfg(not(feature = "portable-ui"))]
    fn new(brand: &Brand, scale: f32) -> Self {
        let side = (ICON * scale).round().max(16.) as u32;
        let pixels = fit(&brand.icon, side);
        Self { size: [side, side], pixels }
    }
}

/// The icon at `side` pixels, each the average of those it covers. The longer side fills the square.
fn fit((width, height, rgba): &(u32, u32, Vec<u8>), side: u32) -> Vec<u8> {
    let ratio = (*width).max(*height) as f32 / side as f32;
    let offset = [(side as f32 - *width as f32 / ratio) / 2., (side as f32 - *height as f32 / ratio) / 2.];
    let mut out = vec![0; (side * side * 4) as usize];
    // The source pixels under one of ours, at least one.
    let span = |i: u32, k: usize, limit: u32| {
        let from = (i as f32 - offset[k]) * ratio;
        let (a, b) = (from.round().max(0.) as u32, (from + ratio).round().max(0.) as u32);
        (from + ratio > 0. && from < limit as f32).then(|| a.min(limit - 1)..b.max(a + 1).min(limit))
    };
    for y in 0..side {
        let Some(rows) = span(y, 1, *height) else { continue };
        for x in 0..side {
            let Some(columns) = span(x, 0, *width) else { continue };
            let (mut sum, mut alpha, mut count) = ([0u32; 3], 0u32, 0u32);
            for v in rows.clone() {
                for u in columns.clone() {
                    let p = &rgba[((v * width + u) * 4) as usize..][..4];
                    let a = p[3] as u32;
                    (0..3).for_each(|k| sum[k] += p[k] as u32 * a);
                    alpha += a;
                    count += 1;
                }
            }
            let to = ((y * side + x) * 4) as usize;
            (0..3).for_each(|k| out[to + k] = sum[k].checked_div(alpha).unwrap_or(0) as u8);
            out[to + 3] = alpha.checked_div(count).unwrap_or(0) as u8;
        }
    }
    out
}

/// The name on one line as width, height and coverage. `None` when the font has no letter for part of it: the
/// title bar still says it, in the system's fonts.
#[cfg(feature = "portable-ui")]
fn lettering(fonts: &mut Fonts, name: &str, scale: f32) -> Option<(u32, u32, Vec<u8>)> {
    let shape = |fonts: &mut Fonts, scale: f32| {
        let style = Text { size: LETTERS * scale, line: NAME * scale, family: "system".into(), weight: 400, wrap: false, ..Default::default() };
        fonts.paragraph(name, &style, f32::INFINITY)
    };
    let mut size = scale;
    let mut text = shape(fonts, size);
    let room = 560. * scale;
    if text.size[0] > room {
        size *= (room / text.size[0]).max(0.5);
        text = shape(fonts, size);
    }
    let line = text.lines.first()?;
    if !text.missing.is_empty() || text.lines.len() > 1 || line.width < 1. || line.width > room + 1. {
        return None;
    }
    let (width, height) = (line.width.ceil() as u32 + 2, line.height.ceil() as u32);
    let mut cover = vec![0u8; (width * height) as usize];
    for glyph in &line.glyphs {
        let (m, mask) = fonts.faces[glyph.font].raster.rasterize_indexed(glyph.index, LETTERS * size);
        let left = 1 + (glyph.pos[0] + m.xmin as f32).round() as i32;
        let top = (glyph.pos[1] - m.height as f32 - m.ymin as f32).round() as i32;
        for (i, &c) in mask.iter().enumerate() {
            let (x, y) = (left + (i % m.width) as i32, top + (i / m.width) as i32);
            if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                let to = &mut cover[(y as u32 * width + x as u32) as usize];
                *to = (*to).max(c);
            }
        }
    }
    Some((width, height, cover))
}

/// The brand on its way to the screen. Nothing is made for a start that is over before `DELAY`.
pub(crate) struct Picture {
    brand: Brand,
    #[cfg(feature = "portable-ui")]
    interface: Option<Vec<u8>>,
    #[cfg(feature = "portable-ui")]
    fonts: Option<Fonts>,
    drawn: Option<Drawn>,
    /// When it first showed, and how full the line is on screen.
    since: Option<f64>,
    filled: f32,
    last: f64,
}
struct Drawn {
    scale: f32,
    size: [u32; 2],
    pipeline: w::RenderPipeline,
    look: w::Buffer,
    group: w::BindGroup,
}

impl Picture {
    pub fn new(brand: Brand, interface: Option<Vec<u8>>) -> Self {
        #[cfg(not(feature = "portable-ui"))]
        let _ = interface;
        Self {
            brand,
            #[cfg(feature = "portable-ui")]
            interface,
            #[cfg(feature = "portable-ui")]
            fonts: None,
            drawn: None,
            since: None,
            filled: 0.,
            last: 0.,
        }
    }
    /// Go on where another graphics device left off.
    pub fn follow(&mut self, before: Self) {
        *self = Self { drawn: None, ..before };
    }
    /// Draw into the pass, which has cleared to black. `age` is how long the start has taken and `done` how
    /// much of the work is over.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, d: &w::Device, q: &w::Queue, pass: &mut w::RenderPass<'_>, target: (w::TextureFormat, f32), window: [u32; 2], scale: f32, age: f64, done: f32) {
        if age < DELAY {
            return;
        }
        let since = *self.since.get_or_insert(age);
        let [width, height] = window.map(|v| v as f32);
        let scale = (scale.clamp(0.5, 8.)).min(width / ROOM[0]).min(height / ROOM[1]).max(0.25);
        if self.drawn.as_ref().is_none_or(|made| made.scale != scale) {
            #[cfg(feature = "portable-ui")]
            let card = {
                if let Some(pack) = self.interface.take() {
                    self.fonts = Package::open(&pack).ok().map(|p| p.fonts);
                }
                Card::new(&self.brand, self.fonts.as_mut(), scale)
            };
            #[cfg(not(feature = "portable-ui"))]
            let card = Card::new(&self.brand, scale);
            self.drawn = Some(Drawn::new(d, q, &card, target.0, scale));
        }
        let Some(made) = &self.drawn else { return };
        let done = done.clamp(0., 1.);
        let ahead = done + (1. - done) * CREEP * (1. - (-age / PACE).exp() as f32);
        // The line moves on smoothly and never back.
        let step = 1. - (-(age - self.last).clamp(0., 100.) as f32 / 160.).exp();
        self.last = age;
        self.filled += (ahead - self.filled).max(0.) * step;
        let line = LINE.map(|v| (v * scale).round().max(1.));
        let gap = (GAP * scale).round();
        let [w, h] = made.size.map(|v| v as f32);
        let top = ((height - h - gap - line[1]) / 2.).round();
        let fade = ((age - since) / FADE).clamp(0., 1.) as f32;
        let look: [f32; 12] = [
            ((width - w) / 2.).round(), top, w, h,
            ((width - line[0]) / 2.).round(), top + h + gap, line[0], line[1],
            self.filled, fade, target.1, 0.,
        ];
        q.write_buffer(&made.look, 0, bytemuck::cast_slice(&look));
        pass.set_pipeline(&made.pipeline);
        pass.set_bind_group(0, &made.group, &[]);
        pass.draw(0..3, 0..1);
    }
}
impl Drawn {
    fn new(d: &w::Device, q: &w::Queue, card: &Card, format: w::TextureFormat, scale: f32) -> Self {
        let module = d.create_shader_module(w::ShaderModuleDescriptor { label: Some("loading picture"), source: w::ShaderSource::Wgsl(include_str!("shaders/loading.wgsl").into()) });
        let pipeline = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("loading picture"),
            layout: None,
            vertex: w::VertexState { module: &module, entry_point: Some("cover"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(w::FragmentState {
                module: &module,
                entry_point: Some("picture"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let size = w::Extent3d { width: card.size[0], height: card.size[1], depth_or_array_layers: 1 };
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("loading picture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        q.write_texture(texture.as_image_copy(), &card.pixels, w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(card.size[0] * 4), rows_per_image: None }, size);
        let look = d.create_buffer(&w::BufferDescriptor { label: Some("loading picture"), size: 48, usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, mapped_at_creation: false });
        let group = d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("loading picture"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                w::BindGroupEntry { binding: 0, resource: look.as_entire_binding() },
                w::BindGroupEntry { binding: 1, resource: w::BindingResource::TextureView(&texture.create_view(&Default::default())) },
            ],
        });
        Self { scale, size: card.size, pipeline, look, group }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_keeps_its_shape_and_colour() {
        // Twice as wide as high: red on the left, clear on the right.
        let rgba: Vec<u8> = (0..32 * 16).flat_map(|i| if i % 32 < 16 { [200, 10, 20, 255] } else { [0; 4] }).collect();
        let out = fit(&(32, 16, rgba), 8);
        let at = |x: usize, y: usize| &out[(y * 8 + x) * 4..][..4];
        assert_eq!((at(1, 4), at(6, 4)[3]), (&[200, 10, 20, 255][..], 0));
        assert_eq!((at(1, 0)[3], at(1, 7)[3]), (0, 0), "the shorter side is centred");
        // A small icon grows without gaps.
        assert!(fit(&(16, 16, vec![255; 1024]), 100).iter().all(|v| *v == 255));
    }

    #[cfg(feature = "portable-ui")]
    #[test]
    fn a_name_without_letters_in_the_font_is_left_out() {
        let mut fonts = Fonts::default();
        let hack = include_bytes!("../../../tests/fixtures/folio.ui/Hack-Regular.ttf");
        fonts.add("system", hack.to_vec()).unwrap();
        let (width, height, cover) = lettering(&mut fonts, "Bell Yard", 1.).unwrap();
        assert!(width > 80 && width < 180 && height == 36, "{width} x {height}");
        assert!(cover.iter().any(|c| *c > 200));
        // Nothing of a letter is cut off at the sides.
        assert!((0..height).all(|y| cover[(y * width) as usize] == 0 && cover[((y + 1) * width - 1) as usize] < 40));
        assert!(lettering(&mut fonts, "灯", 1.).is_none());
        assert!(lettering(&mut fonts, "", 1.).is_none());
        // A long name gets smaller letters, and one far too long is left out.
        assert!(lettering(&mut fonts, &"Long name ".repeat(6), 1.).unwrap().0 <= 562);
        assert!(lettering(&mut fonts, &"Long name ".repeat(30), 1.).is_none());
        let card = Card::new(&Brand { icon: (16, 16, vec![255; 1024]), name: "灯".into() }, Some(&mut fonts), 2.);
        assert_eq!(card.size, [192, 192]);
    }

    #[test]
    fn the_picture_waits_and_then_fills_its_line() {
        let Ok(adapter) = pollster(w::Instance::default().request_adapter(&Default::default())) else { return };
        let Ok((d, q)) = pollster(adapter.request_device(&Default::default())) else { return };
        let format = w::TextureFormat::Rgba8Unorm;
        // Such rows need no padding in the copy.
        let (width, height) = (768u32, 432u32);
        let target = d.create_texture(&w::TextureDescriptor {
            label: None,
            size: w::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let brand = Brand { icon: (16, 16, [220, 60, 40, 255].repeat(256)), name: String::new() };
        let mut picture = Picture::new(brand, None);
        let mut shoot = |age: f64, done: f32| {
            let mut e = d.create_command_encoder(&Default::default());
            {
                let view = target.create_view(&Default::default());
                let mut pass = e.begin_render_pass(&w::RenderPassDescriptor { color_attachments: &[crate::gpu::attach(&view, false)], ..Default::default() });
                picture.draw(&d, &q, &mut pass, (format, 0.), [width, height], 1., age, done);
            }
            let buffer = d.create_buffer(&w::BufferDescriptor { label: None, size: (width * height * 4) as u64, usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, mapped_at_creation: false });
            let layout = w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: None };
            e.copy_texture_to_buffer(target.as_image_copy(), w::TexelCopyBufferInfo { buffer: &buffer, layout }, target.size());
            q.submit([e.finish()]);
            buffer.slice(..).map_async(w::MapMode::Read, |_| {});
            d.poll(w::PollType::wait_indefinitely()).unwrap();
            let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
            bytes.as_chunks::<4>().0.to_vec()
        };
        assert!(shoot(DELAY - 1., 0.5).iter().all(|p| p[..3] == [0; 3]), "a short start stays black");
        shoot(DELAY, 0.5);
        for frame in 1..100 {
            shoot(DELAY + frame as f64 * 16., 0.5);
        }
        // Less work done than before does not take the line back.
        let pixels = shoot(DELAY + 1600., 0.);
        let at = |x: u32, y: u32| pixels[(y * width + x) as usize];
        let top = (height as f32 - ICON - GAP - LINE[1]) / 2.;
        assert_eq!(at(width / 2, (top + ICON / 2.) as u32), [220, 60, 40, 255]);
        let line = (top.round() + ICON + GAP) as u32 + 1;
        let [left, right] = [width / 2 - 60, width / 2 + 60].map(|x| at(x, line)[0]);
        assert!(left > 200 && right > 20 && right < 60, "{left} {right}");
        assert_eq!(at(10, 10), [0, 0, 0, 255]);
    }
    fn pollster<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(out) = f.as_mut().poll(&mut cx) {
                return out;
            }
            std::thread::yield_now();
        }
    }
}
