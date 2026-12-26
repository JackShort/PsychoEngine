//! The detailed smoke and fire for path-traced pictures: a bound of every brick
//! and the WGSL that reads the grid. Only the authoring player has this.
use super::{FluidsRenderInstance, bg_buf, bg_sam, bg_tex, shaders};
use crate::{detail, schema::MAX_DETAIL_SLOTS, sim::FluidsState};
use render::plugin::{TraceCtx, Traced, TracedInput, TracedMesh, TracedVolumes};
use std::sync::OnceLock;

const LOOK: &str = world::wgsl!("../shaders/trace/look.wgsl");
/// A picture has room for this many volumes: PT_PLUMES in path_volumes.wgsl.
const MOST: usize = 8;
/// Bytes of a triangle of the liquids.
const TRIANGLE: u64 = 144;

/// What the last frame showed, and the pipelines once a picture needed them.
#[derive(Default)]
pub(super) struct Tracing {
    /// The detailed regions, in the order of their slots on the graphics card,
    /// and whether the fire of each lights the scene with a lamp of its own.
    lamps: Vec<bool>,
    liquid: bool,
    bounds: OnceLock<wgpu::ComputePipeline>,
    surface: OnceLock<[wgpu::ComputePipeline; 2]>,
}
impl Tracing {
    pub(super) fn show(&mut self, state: &FluidsState) {
        self.lamps.clear();
        self.liquid = false;
        // Regions with detail come first.
        for id in &state.gpu_slot_region_ids {
            let Some(r) = state.regions.iter().find(|r| *id != 0 && r.domain.id == *id && r.detail.on()) else { break };
            self.liquid |= r.domain.solver >= crate::schema::SOLVER_SHALLOW;
            self.lamps.push(r.emission.light.is_some());
        }
    }
}

pub(super) fn bounds_source() -> String {
    shaders::join(&[shaders::UNIFORM, shaders::D_GRID, LOOK, world::wgsl!("../shaders/trace/bounds.wgsl")])
}
pub(super) fn volume_source() -> String {
    let parts = [shaders::UNIFORM, shaders::D_GRID, shaders::D_TAP, shaders::D_SMOOTH, shaders::D_SOLIDS, shaders::D_FIRE, shaders::D_SURFACE_TAP, LOOK];
    [shaders::join(&parts), world::wgsl!("../shaders/trace/volume.wgsl").into()].join("\n")
}
pub(super) fn surface_source() -> String {
    use shaders::*;
    join(&[UNIFORM, NOISE, D_GRID, D_TAP, D_SOLIDS, D_POOL, D_SURFACE_TAP, world::wgsl!("../shaders/trace/surface.wgsl")])
}

pub(super) fn give(of: &FluidsRenderInstance, gpu: &TraceCtx<'_>) -> Option<Traced> {
    let tracing = &of.tracing;
    if !of.has_detail_active && !of.has_coarse_visible {
        return Some(Traced::default());
    }
    // Everything of this plugin goes over the picture together, or nothing.
    // Regions that the graphics card has no slot for count as coarse here.
    let whole = of.has_detail_active && !of.has_coarse_visible && tracing.lamps.len() <= MOST;
    let detail = of.detail.as_ref().filter(|_| whole)?;
    let grids = Grids {
        uniform: &of.coarse.uniform,
        spec: &detail.spec,
        smoke: &detail.sa_view,
        foam: &detail.sb_view,
        sheet: &detail.sheet_view,
        bodies: &detail.bodies,
        sampler: &of.coarse.clamp_sampler,
        slots: detail.slots,
        bricks: detail.bricks,
        particles: detail.particles,
    };
    let kept = tracing.bounds(gpu, &grids, &tracing.lamps);
    let inputs = vec![TracedInput::Buffer(kept), TracedInput::View(grids.smoke.clone()), TracedInput::Sampler(grids.sampler.clone()), TracedInput::View(grids.sheet.clone())];
    let meshes = Vec::from_iter(tracing.liquid.then(|| tracing.surface(gpu, &grids)));
    Some(Traced { volumes: Some(TracedVolumes { code: volume_source().into(), inputs }), meshes, ..Default::default() })
}

/// What the detailed solver holds after a frame. The first slot of `uniform`
/// tells the quality of that frame.
struct Grids<'a> {
    uniform: &'a wgpu::Buffer,
    spec: &'a wgpu::Buffer,
    smoke: &'a wgpu::TextureView,
    foam: &'a wgpu::TextureView,
    sheet: &'a wgpu::TextureView,
    bodies: &'a wgpu::Buffer,
    sampler: &'a wgpu::Sampler,
    slots: u32,
    bricks: u32,
    particles: u32,
}
impl Grids<'_> {
    fn frame(&self) -> wgpu::BindGroupEntry<'_> {
        let slot = wgpu::BufferBinding { buffer: self.uniform, offset: 0, size: wgpu::BufferSize::new(size_of::<super::FluidsUniform>() as u64) };
        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Buffer(slot) }
    }
}
fn pipelines<const N: usize>(d: &wgpu::Device, code: String, entries: [&str; N]) -> [wgpu::ComputePipeline; N] {
    let label = Some("pe-fluids.trace");
    let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label, source: wgpu::ShaderSource::Wgsl(code.into()) });
    entries.map(|entry| {
        d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label, layout: None, module: &module, entry_point: Some(entry), compilation_options: Default::default(), cache: None })
    })
}
fn buffer(d: &wgpu::Device, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    d.create_buffer(&wgpu::BufferDescriptor { label: Some("pe-fluids.trace"), size, usage, mapped_at_creation: false })
}
/// Groups in rows of 32,768, as a card need not take more than 65,535 in one.
fn run(gpu: &TraceCtx<'_>, pipeline: &wgpu::ComputePipeline, entries: &[wgpu::BindGroupEntry<'_>], groups: u32) {
    let label = Some("pe-fluids.trace");
    let group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label, layout: &pipeline.get_bind_group_layout(0), entries });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label, timestamp_writes: None });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(groups.min(1 << 15), groups.div_ceil(1 << 15), 1);
    }
    gpu.queue.submit([encoder.finish()]);
}
impl Tracing {
    /// What the volume's WGSL reads: the rows of all slots, one for each brick,
    /// and at the end how many regions there are and where the bricks begin.
    fn bounds(&self, gpu: &TraceCtx<'_>, grids: &Grids<'_>, lamps: &[bool]) -> wgpu::Buffer {
        use wgpu::BufferUsages as Usage;
        let pipeline = self.bounds.get_or_init(|| {
            let [p] = pipelines(gpu.device, bounds_source(), ["cs_main"]);
            p
        });
        let kept = buffer(gpu.device, (u64::from(grids.slots) * detail::ROWS as u64 + u64::from(grids.bricks) + 1) * 16, Usage::STORAGE);
        let mut regions = [0u32; 4 + MAX_DETAIL_SLOTS];
        regions[0] = lamps.len() as u32;
        regions[4..].iter_mut().zip(lamps).for_each(|(to, &lamp)| *to = u32::from(lamp));
        let shown = buffer(gpu.device, size_of_val(&regions) as u64, Usage::UNIFORM | Usage::COPY_DST);
        gpu.queue.write_buffer(&shown, 0, bytemuck::cast_slice(&regions));
        run(gpu, pipeline, &[grids.frame(), bg_buf(1, grids.spec), bg_tex(2, grids.smoke), bg_buf(3, &kept), bg_buf(4, &shown), bg_tex(5, grids.sheet)], grids.bricks);
        kept
    }
    /// The liquids and their loose drops as triangles.
    fn surface(&self, gpu: &TraceCtx<'_>, grids: &Grids<'_>) -> TracedMesh {
        use wgpu::BufferUsages as Usage;
        let [surface, drops] = self.surface.get_or_init(|| pipelines(gpu.device, surface_source(), ["cs_surface", "cs_drops"]));
        // A flat surface gives a brick 512 triangles. The rest is for waves and drops.
        let room = u64::from(gpu.device.limits().max_storage_buffer_binding_size) / TRIANGLE;
        let most = u64::from(grids.bricks * 768).max(400_000).min(room) as u32;
        let corners = buffer(gpu.device, u64::from(most) * TRIANGLE, Usage::STORAGE | Usage::COPY_SRC);
        let count = buffer(gpu.device, 4, Usage::STORAGE | Usage::COPY_SRC);
        let own = [bg_buf(6, &corners), bg_buf(7, &count)];
        let shared = [grids.frame(), bg_buf(1, grids.spec), bg_tex(2, grids.sheet), bg_sam(5, grids.sampler)];
        run(gpu, surface, &[&shared[..], &own, &[bg_tex(3, grids.foam)]].concat(), grids.bricks * 8);
        run(gpu, drops, &[&shared[..], &own, &[bg_buf(4, grids.bodies)]].concat(), grids.particles.div_ceil(64));
        TracedMesh { corners, count, most }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait<F: std::future::Future>(f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let mut task = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut task) {
                return v;
            }
            std::thread::yield_now();
        }
    }
    /// The nearest smaller half float of a number from 0 to 2.
    fn half(v: f32) -> u16 {
        let bits = v.to_bits();
        if v < 1e-4 { 0 } else { (((bits >> 23) - 112) << 10 | (bits >> 13 & 0x3ff)) as u16 }
    }
    /// Rays through uneven smoke. Each point must lie in a stretch that `next`
    /// gives, under its bound, or be empty.
    const RAYS: &str = "
const SLOT:u32=0u;
struct TracedSpan{start:f32,end:f32,most:f32,step:f32}
struct TracedPoint{extinction:f32,albedo:vec3f,absorption:vec3f,glow:vec3f}
@group(0) @binding(4) var<storage,read_write> found:array<vec4f>;
fn some(n:u32)->vec3f{var h=n*747796405u+2891336453u;h=(h^(h>>16u))*277803737u;let a=h^(h>>15u);let b=(a*1664525u+1013904223u)^(a>>11u);let c=(b*1664525u+1013904223u)^(b>>13u);return vec3f(vec3u(a,b,c)>>vec3u(8u))/16777216.;}
@compute @workgroup_size(64) fn rays(@builtin(global_invocation_id) id:vec3u){
    let a=(some(2u*id.x)-.5)*vec3f(5.,6.,5.)+vec3f(1.,2.,3.);
    let b=(some(2u*id.x+1u)-.5)*vec3f(2.,3.,2.)+vec3f(1.,2.,3.);
    let d=normalize(b-a);
    var s=TracedSpan(0.,0.,0.,0.);
    var out=vec4f(0.);
    var open=true;
    for(var i=0u;i<600u;i++){
        let t=(f32(i)+.5)*.013;
        for(var n=0u;n<99u&&open&&t>s.end;n++){
            s=fluids_next(SLOT,a,d,s.end,7.8);
            open=s.most>0.;
        }
        // The grid ends at the walls of its region, but its edge cells go on.
        let x=inRegion(SLOT,a+d*t);
        if any(x<vec3f(1e-3))||any(x>vec3f(2.2,3.2,2.2)-1e-3){continue;}
        let q=fluids_at(SLOT,a+d*t,true);
        // Points in the last thousandth of a stretch belong to either brick.
        let inside=open&&t>=s.start&&t<=s.end;
        let taken=q.extinction+q.absorption.x;
        if(inside){out.x=max(out.x,taken/s.most);}else if(!open||t<s.start-1e-3){out.y=max(out.y,taken);}
        // Fire where nothing would read it.
        if q.glow.x>0.&&inside&&s.step<=0.{out.y=9.;}
        out.z+=taken;
        out.w+=q.glow.x;
    }
    if fluids_count()!=SLOT+1u{out.y=99.;}
    found[id.x]=out;
}";
    fn device() -> Option<(wgpu::Device, wgpu::Queue)> {
        card_turn::take();
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        match wait(instance.request_adapter(&Default::default())) {
            Ok(adapter) => Some(wait(render::broken_off::request_device(&adapter, &Default::default())).unwrap()),
            Err(e) => {
                crate::tests::without_gpu(e);
                None
            }
        }
    }
    fn texture(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, cells: &[[u16; 4]]) -> wgpu::TextureView {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height: 640, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let place = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 8), rows_per_image: None };
        queue.write_texture(texture.as_image_copy(), bytemuck::cast_slice(cells), place, texture.size());
        texture.create_view(&Default::default())
    }
    fn read(gpu: &TraceCtx<'_>, from: &wgpu::Buffer) -> Vec<u8> {
        let back = buffer(gpu.device, from.size(), wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
        let mut e = gpu.device.create_command_encoder(&Default::default());
        e.copy_buffer_to_buffer(from, 0, &back, 0, from.size());
        gpu.queue.submit([e.finish()]);
        back.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        back.slice(..).get_mapped_range().unwrap().to_vec()
    }
    fn linear(device: &wgpu::Device) -> wgpu::Sampler {
        device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() })
    }

    /// A ball, and water that fills the lower half of its region up to the walls.
    #[test]
    fn a_liquid_gives_a_closed_surface_around_its_volume() {
        let Some((device, queue)) = device() else { return };
        let gpu = TraceCtx { device: &device, queue: &queue };
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST;
        let mut rows = [[0f32; 4]; 160];
        rows[0][1] = 2.;
        rows[1] = [1., 2., 3., 1.];
        rows[2] = [0., 0.6, 0., 0.8];
        rows[3] = [2., 3., 2., 0.];
        rows[4] = [32., 48., 32., 0.];
        rows[15] = [1.333, 0.05, 0., 0.];
        let spec = buffer(&device, 160 * 16, storage);
        queue.write_buffer(&spec, 0, bytemuck::cast_slice(&rows));
        let uniform = buffer(&device, 64, wgpu::BufferUsages::UNIFORM);
        let bodies = buffer(&device, 131_072 * 32, storage);
        let foam = texture(&device, &queue, 512, &vec![[0u16; 4]; 512 * 640]);
        let sampler = linear(&device);
        let ball = |x: f32, y: f32, z: f32| 0.5 + 4. * (0.7 - ((x - 1.).powi(2) + (y - 1.4).powi(2) + (z - 0.9).powi(2)).sqrt());
        let pool = |_: f32, y: f32, _: f32| 0.5 + 4. * (1.51 - y);
        let volumes = [std::f64::consts::PI * 4. / 3. * 0.343, (2. + 1. / 32.) * (2. + 1. / 32.) * (1.51 + 1. / 64.)];
        for (field, volume) in [&ball as &dyn Fn(f32, f32, f32) -> f32, &pool].into_iter().zip(volumes) {
            let mut cells = vec![[0u16; 4]; 1024 * 640];
            for (z, y, x) in (0..64).flat_map(|z| (0..96).flat_map(move |y| (0..64).map(move |x| (z, y, x)))) {
                let at = |i: usize| (i as f32 + 0.5) / 32.;
                let texel = (x + (z / 4 % 16) * 64) + 1024 * (y + (z / 4 / 16) * 96);
                cells[texel][z % 4] = half(field(at(x), at(y), at(z)).clamp(0., 1.));
            }
            let sheet = texture(&device, &queue, 1024, &cells);
            let grids = Grids { uniform: &uniform, spec: &spec, smoke: &foam, foam: &foam, sheet: &sheet, bodies: &bodies, sampler: &sampler, slots: 2, bricks: 512, particles: 131_072 };
            let mesh = Tracing::default().surface(&gpu, &grids);
            let count = bytemuck::pod_read_unaligned::<u32>(&read(&gpu, &mesh.count)) as usize;
            let bytes = read(&gpu, &mesh.corners);
            let corners: &[[[f32; 4]; 3]] = bytemuck::cast_slice(&bytes[..count * 144]);
            assert!(count > 5000 && count < mesh.most as usize, "{count} triangles");
            let mut edges = std::collections::HashMap::<_, i32>::new();
            let mut inside = 0f64;
            for t in corners.chunks(3) {
                let p = [0, 1, 2].map(|k| [0, 1, 2].map(|i| f64::from(t[k][0][i]) - [1., 2., 3.][i]));
                let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
                let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
                inside += dot(p[0], cross(p[1], p[2])) / 6.;
                let [e1, e2] = [1, 2].map(|k| [0, 1, 2].map(|i| p[k][i] - p[0][i]));
                let n = [0, 1, 2].map(|i| t.iter().map(|c| f64::from(c[1][i])).sum::<f64>());
                assert!(dot(cross(e1, e2), n) >= 0., "a normal points into the liquid: {t:?}");
                for k in 0..3 {
                    let [a, b] = [k, (k + 1) % 3].map(|k| [0, 1, 2].map(|i| t[k][0][i].to_bits()));
                    *edges.entry(if a < b { (a, b) } else { (b, a) }).or_default() += if a < b { 1 } else { -1 };
                }
            }
            assert!(edges.iter().all(|((a, b), n)| a == b || *n == 0), "the surface has holes");
            assert!((inside / volume - 1.).abs() < 0.01, "{inside} m3 of liquid and it should be {volume}");
        }
    }
    #[test]
    fn no_smoke_is_denser_than_the_bound_of_its_brick() {
        let Some((device, queue)) = device() else { return };
        let gpu = TraceCtx { device: &device, queue: &queue };
        // Alone, and as the last of three regions that share a larger pool.
        for (compact, slot) in [(false, 0), (true, 0), (false, 2), (true, 2)] {
            let (slots, bricks) = (slot as u32 + 2, 512 + 256 * slot as u32);
            let own = 80 * slot;
            let buffer = |size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
            let uniform = buffer(64, wgpu::BufferUsages::UNIFORM);
            let mut frame = [0u32; 16];
            (frame[3], frame[13]) = (if compact { 4 } else { 0 }, slots);
            queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&frame));
            let n = if compact { [16u32, 24, 16] } else { [32, 48, 32] };
            let share = slot as u32 + 1;
            let mut rows = vec![[0f32; 4]; 80 * slots as usize];
            rows[own][1] = 1.;
            rows[own + 1] = [1., 2., 3., share as f32];
            rows[own + 2] = [0., 0.6, 0., 0.8];
            rows[own + 3] = [2.2, 3.2, 2.2, 0.];
            // Only one of the two rows is the grid of this quality.
            rows[own + 4] = [32., 48., 32., 400. * slot as f32];
            rows[own + 5] = [16., 24., 16., 100. * slot as f32];
            rows[own + 10][2] = 1900.;
            rows[own + 13] = [0.5, 0.5, 0.5, 3.];
            rows[own + 14][3] = 2.;
            rows[own + 15][2] = 1.;
            let spec = buffer(rows.len() as u64 * 16, wgpu::BufferUsages::STORAGE);
            queue.write_buffer(&spec, 0, bytemuck::cast_slice(&rows));
            // Single cells of smoke, heat and flame, about one to four bricks.
            let mut cells = vec![[0u16; 4]; 512 * 640];
            let mut dice = 7u32;
            for z in 0..n[2] {
                for y in 0..n[1] {
                    for x in 0..n[0] {
                        dice = dice.wrapping_mul(1664525).wrapping_add(1013904223);
                        if dice >> 20 < 2 {
                            let columns = 512 / n[0];
                            let top = slot as u32 * (640 / share);
                            let at = (x + (z % columns) * n[0]) + 512 * (top + y + (z / columns) * n[1]);
                            let v = (dice >> 8 & 0xffff) as f32 / 65536. * 2.;
                            cells[at as usize] = [v, 2. - v, v * 0.5, v * 0.7].map(half);
                        }
                    }
                }
            }
            let view = texture(&device, &queue, 512, &cells);
            let bodies = buffer(16, wgpu::BufferUsages::STORAGE);
            let sampler = linear(&device);
            let grids = Grids { uniform: &uniform, spec: &spec, smoke: &view, foam: &view, sheet: &view, bodies: &bodies, sampler: &sampler, slots, bricks, particles: 131_072 };
            let kept = Tracing::default().bounds(&gpu, &grids, &vec![false; slot + 1]);
            let source = format!("{}\n{}", volume_source().replace("@group(2)", "@group(0)"), RAYS.replace("SLOT:u32=0u", &format!("SLOT:u32={slot}u")));
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(source.into()) });
            let rays = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("rays"), compilation_options: Default::default(), cache: None });
            let found = buffer(4096 * 16, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &rays.get_bind_group_layout(0),
                entries: &[bg_buf(0, &kept), bg_tex(1, &view), bg_sam(2, &sampler), bg_tex(3, &view), bg_buf(4, &found)],
            });
            let mut e = device.create_command_encoder(&Default::default());
            {
                let mut pass = e.begin_compute_pass(&Default::default());
                pass.set_pipeline(&rays);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(64, 1, 1);
            }
            queue.submit([e.finish()]);
            let bytes = read(&gpu, &found);
            let found: &[[f32; 4]] = bytemuck::cast_slice(&bytes);
            let most = |k: usize| found.iter().map(|f| f[k]).fold(0., f32::max);
            assert!(most(2) > 1. && most(3) > 1., "the rays met no smoke or no fire: {} {}", most(2), most(3));
            assert!(most(0) <= 1. && most(0) > 0.3, "densest smoke over its bound, compact {compact}: {}", most(0));
            assert_eq!(most(1), 0., "smoke where the walk saw none, compact {compact}, slot {slot}");
        }
    }
}
