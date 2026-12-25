//! Whether the filter of the ambient occlusion leaves blotches on thin layers
//! that lie over one another, as strands of hair do.
use crate::{
    gpu::{self, Image},
    lighting::Frame,
};
use art::{Mat4, Vec2, Vec3, vec2, vec4};
use wgpu as w;

const SIZE: [u32; 2] = [256, 192];
/// Upright strips seven pixels wide, each some millimetres nearer than the ground.
const STRIPS: &str = "
@group(0) @binding(0) var<uniform> clip:vec4f; // near, far, distance, size of a millimetre
@vertex fn corners(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{
    return vec4f(f32(i&1u)*4.-1.,f32(i>>1u)*4.-1.,0.,1.);
}
@fragment fn strips(@builtin(position) at:vec4f)->@builtin(frag_depth) f32{
    var rise=array<f32,6>(0.,6.,2.,9.,4.,11.);
    let far=clip.z-rise[u32(at.x)/7u%6u]*clip.w;
    return clip.x*(clip.y/far-1.)/(clip.y-clip.x);
}";

struct Bench {
    d: w::Device,
    q: w::Queue,
    depth: Image,
}
impl Bench {
    fn new() -> Option<Self> {
        let (d, q) = crate::test_card::open(|a| a.limits())?;
        let depth = Image::new(&d, "strips", SIZE[0], SIZE[1], gpu::DEPTH);
        let module = d.create_shader_module(w::ShaderModuleDescriptor { label: Some("strips"), source: w::ShaderSource::Wgsl(STRIPS.into()) });
        let pipe = d.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("strips"),
            layout: None,
            vertex: w::VertexState { module: &module, entry_point: Some("corners"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: Some(w::DepthStencilState {
                format: gpu::DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(w::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(w::FragmentState { module: &module, entry_point: Some("strips"), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        });
        let clip = gpu::upload(&d, "strips clip", w::BufferUsages::UNIFORM, &[0.07f32, 490., 0.75, 0.001]);
        let bind = gpu::group(&d, &pipe, &[gpu::buf(0, &clip)]);
        let mut e = d.create_command_encoder(&Default::default());
        {
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("strips"),
                color_attachments: &[],
                depth_stencil_attachment: gpu::z_attach_scene(&depth.view),
                ..Default::default()
            });
            pass.set_pipeline(&pipe);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        q.submit([e.finish()]);
        Some(Self { d, q, depth })
    }
    /// The filtered visibility of 255 for each texel, traced with the pattern of
    /// play or with the `noise` of film.
    fn trace(&self, taps: [f32; 2], jitter: Vec2, noise: bool) -> Vec<f32> {
        let (d, size) = (&self.d, vec2(SIZE[0] as f32, SIZE[1] as f32));
        let module = gpu::shader_f16(d, "occlusion", &gpu::shader_source::image_formation(), false);
        let (trace, filter) = (gpu::cs(d, &module, "contact_half"), gpu::cs(d, &module, "contact_filter"));
        let [x, y] = SIZE.map(|v| v / 2);
        let raw = Image::storage(d, "occlusion trace", x, y, w::TextureFormat::R32Uint);
        let done = d.create_texture(&w::TextureDescriptor {
            label: Some("occlusion"),
            size: raw.texture.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::R32Uint,
            usage: w::TextureUsages::STORAGE_BINDING | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let proj = crate::lens::perspective_reverse_z(0.5, size.x / size.y, 0.07, 490.);
        let shift = jitter * 2. / size;
        let (inv_clip, camera_dir) = crate::lens::inverse_clip_reverse_z(Mat4::IDENTITY, proj, shift, Vec3::ZERO, 0.07, 490.);
        let frame = Frame {
            clip: Mat4::from_translation(shift.extend(0.)) * proj,
            inv_clip,
            camera_dir: camera_dir.extend(0.),
            clip_planes: vec4(0.07, 490., 0.07f32.recip(), 490f32.recip()),
            aux: vec4(if noise { -1. } else { 0. }, 0., 0., 0.),
            screen: vec4(size.x, size.y, size.x, size.y),
            lens: vec4(size.y / (2. * 0.25f32.tan()), shift.x, shift.y, 1.),
            occlusion: vec4(1.1, 1., taps[0], taps[1]),
            occlusion_range: vec4(80., 112., 0.12 * size.y, 0.),
            ..Default::default()
        };
        let uniform = gpu::upload(d, "occlusion frame", w::BufferUsages::UNIFORM, &[frame]);
        let motion = Image::new(d, "no motion", SIZE[0], SIZE[1], gpu::HDR);
        let shadow = Image::new(d, "no shadow", 1, 1, gpu::DEPTH);
        let shadow = shadow.texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() });
        let compare = d.create_sampler(&w::SamplerDescriptor { compare: Some(w::CompareFunction::LessEqual), ..Default::default() });
        let first = gpu::group(d, &trace, &[
            gpu::buf(0, &uniform),
            gpu::tex(2, &motion.view),
            gpu::tex(3, &self.depth.view),
            gpu::tex(8, &shadow),
            gpu::tex(9, &raw.view),
            gpu::sample(34, &compare),
        ]);
        let view = done.create_view(&Default::default());
        let second = gpu::group(d, &filter, &[gpu::tex(7, &raw.view), gpu::tex(9, &view)]);
        let pitch = (x * 4).next_multiple_of(w::COPY_BYTES_PER_ROW_ALIGNMENT);
        let staging = gpu::empty(d, "occlusion readback", w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ, (pitch * y) as usize);
        let mut e = d.create_command_encoder(&Default::default());
        gpu::dispatch(&mut e, "occlusion", &trace, &first, x.div_ceil(8), y.div_ceil(8), None);
        gpu::dispatch(&mut e, "occlusion filter", &filter, &second, x.div_ceil(8), y.div_ceil(8), None);
        e.copy_texture_to_buffer(
            done.as_image_copy(),
            w::TexelCopyBufferInfo { buffer: &staging, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(pitch), rows_per_image: None } },
            done.size(),
        );
        self.q.submit([e.finish()]);
        staging.slice(..).map_async(w::MapMode::Read, |r| r.unwrap());
        d.poll(w::PollType::wait_indefinitely()).unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap();
        data.chunks_exact(pitch as usize).flat_map(|row| row[..x as usize * 4].chunks_exact(4)).map(|v| f32::from(v[0])).collect()
    }
}
/// How uneven the picture is along the strips, away from its edges, and how
/// much it darkens on average.
fn along(v: &[f32]) -> (f32, f32) {
    let [x, y] = SIZE.map(|v| v as usize / 2);
    let at = |i: usize, j: usize| v[j * x + i];
    let (mut uneven, mut dark, mut n) = (0., 0., 0.);
    for j in 24..y - 24 {
        for i in 24..x - 24 {
            let off = at(i, j) - (at(i, j - 3) + at(i, j + 3)) / 2.;
            uneven += off * off;
            dark += 255. - at(i, j);
            n += 1.;
        }
    }
    ((uneven / n).sqrt(), dark / n)
}

#[test]
fn layers_like_hair_show_no_blotches() {
    let Some(bench) = Bench::new() else { return };
    for (name, taps) in [("compact", [2., 3.]), ("standard", [3., 4.])] {
        for jitter in [Vec2::ZERO, vec2(0.25, -0.17)] {
            let (even, dark) = along(&bench.trace(taps, jitter, false));
            let (noisy, _) = along(&bench.trace(taps, jitter, true));
            println!("{name} {jitter}: uneven by {even:.2} of 255, with noise {noisy:.2}, darker by {dark:.1}");
            assert!(dark > 20., "{name}: the strips hardly shade each other: {dark}");
            // The filter evens out the pattern of play, but not noise.
            assert!(even < 0.6 && even * 2.5 < noisy, "{name}: blotches of {even} of 255, {noisy} with noise");
        }
    }
}
