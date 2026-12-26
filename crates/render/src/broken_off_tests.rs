use super::*;
use crate::{render::native::wait, test_card};

/// Opening the device a second time changes nothing that a program sees.
#[test]
fn a_device_that_listens_is_as_wgpu_gives_it() {
    let Some(adapter) = test_card::adapter() else { return };
    let mut descriptor = w::DeviceDescriptor { required_features: adapter.features() & w::Features::TIMESTAMP_QUERY, required_limits: adapter.limits(), ..Default::default() };
    let plain = wait(None, adapter.request_device(&descriptor)).unwrap();
    let ours = wait(None, request_device(&adapter, &descriptor)).unwrap();
    assert_eq!((plain.0.features(), plain.0.limits()), (ours.0.features(), ours.0.limits()));
    assert_eq!(plain.1.get_timestamp_period(), ours.1.get_timestamp_period());
    let listens = |d: &w::Device| DEVICES.lock().unwrap().iter().any(|(k, _)| *k == key(d));
    assert_eq!((listens(&plain.0), listens(&ours.0)), (false, adapter.get_info().backend == w::Backend::Metal));
    assert_eq!(count(&ours.0), 0);
    // A game that somebody plays.
    let game = wait(None, open(&adapter, &descriptor, false)).unwrap();
    assert!(!listens(&game.0));
    // What wgpu refuses stays refused.
    descriptor.required_limits.max_texture_dimension_2d = u32::MAX;
    assert!(matches!(wait(None, request_device(&adapter, &descriptor)), Err(w::RequestDeviceError { .. })));
}

const SLOW: &str = "
struct Load{loops:u32,seed:u32}
@group(0) @binding(0) var<uniform> load:Load;
@group(0) @binding(1) var<storage,read_write> data:array<u32>;
fn work(at:u32)->u32{var x=at+load.seed;for(var i=0u;i<load.loops;i++){x=x*1664525u+1013904223u+(x>>7u);}return select(x,1u,x==0u);}
@compute @workgroup_size(64) fn fill(@builtin(global_invocation_id) id:vec3u){data[id.x]=work(id.x);}
@vertex fn corner(@builtin(vertex_index) i:u32)->@builtin(position) vec4f{return vec4f(f32(i32(i&1u)*4-1),f32(i32(i>>1u)*4-1),0.,1.);}
@fragment fn paint(@builtin(position) p:vec4f)->@location(0) vec4f{return vec4f(select(1.,.5,work(u32(p.x)+u32(p.y)*1024u)==1u));}";

/// Work that takes a moment or seconds, in a compute or a render pass, and how it went.
struct Trial {
    device: w::Device,
    queue: w::Queue,
    load: w::Buffer,
    fill: w::ComputePipeline,
    paint: w::RenderPipeline,
}
struct Went {
    /// Numbers that nobody wrote.
    holes: usize,
    /// Losses that were told when the numbers came, and those a moment later.
    told: u32,
    late: u32,
}
impl Trial {
    const SIDE: u32 = 1024;
    fn new(adapter: &w::Adapter) -> Self {
        let (device, queue) = wait(None, request_device(adapter, &w::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).unwrap();
        let module = device.create_shader_module(w::ShaderModuleDescriptor { label: None, source: w::ShaderSource::Wgsl(SLOW.into()) });
        let load = device.create_buffer(&w::BufferDescriptor { label: None, size: 16, usage: w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST, mapped_at_creation: false });
        let fill = device.create_compute_pipeline(&w::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("fill"), compilation_options: Default::default(), cache: None });
        let paint = device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: w::VertexState { module: &module, entry_point: Some("corner"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(w::FragmentState { module: &module, entry_point: Some("paint"), compilation_options: Default::default(), targets: &[Some(w::TextureFormat::R32Float.into())] }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { device, queue, load, fill, paint }
    }
    fn run(&self, render: bool, heavy: bool) -> Went {
        let (d, begun) = (&self.device, Instant::now());
        // A pixel is as much work as a cell, and there are half as many.
        let cells = Self::SIDE * Self::SIDE * if render { 1 } else { 2 };
        let loops = if !heavy { 2_000 } else if render { 1_600_000u32 } else { 800_000 };
        self.queue.write_buffer(&self.load, 0, bytemuck::cast_slice(&[loops, 7, 0, 0]));
        let bytes = u64::from(cells) * 4;
        let buffer = |usage| d.create_buffer(&w::BufferDescriptor { label: None, size: bytes, usage, mapped_at_creation: false });
        let back = buffer(w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ);
        let before = count(d);
        let mut e = d.create_command_encoder(&Default::default());
        if render {
            let size = w::Extent3d { width: Self::SIDE, height: Self::SIDE, depth_or_array_layers: 1 };
            let picture = d.create_texture(&w::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::R32Float,
                usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            let view = picture.create_view(&Default::default());
            let group = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &self.paint.get_bind_group_layout(0), entries: &[w::BindGroupEntry { binding: 0, resource: self.load.as_entire_binding() }] });
            let ops = w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Store };
            let mut pass = e.begin_render_pass(&w::RenderPassDescriptor { color_attachments: &[Some(w::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops })], ..Default::default() });
            pass.set_pipeline(&self.paint);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            e.copy_texture_to_buffer(picture.as_image_copy(), w::TexelCopyBufferInfo { buffer: &back, layout: w::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(Self::SIDE * 4), rows_per_image: None } }, size);
        } else {
            let data = buffer(w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC);
            let entries = [w::BindGroupEntry { binding: 0, resource: self.load.as_entire_binding() }, w::BindGroupEntry { binding: 1, resource: data.as_entire_binding() }];
            let group = d.create_bind_group(&w::BindGroupDescriptor { label: None, layout: &self.fill.get_bind_group_layout(0), entries: &entries });
            let mut pass = e.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.fill);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(cells / 64, 1, 1);
            drop(pass);
            e.copy_buffer_to_buffer(&data, 0, &back, 0, bytes);
        }
        self.queue.submit([e.finish()]);
        let out = wait(Some(d), crate::render::mapped(&back)).unwrap();
        let told = count(d) - before;
        std::thread::sleep(Duration::from_millis(100));
        let late = count(d) - before - told;
        let holes = out.as_chunks::<4>().0.iter().filter(|v| **v == [0; 4]).count();
        println!("{} {} {:.2} s, {holes} holes, told {told} and {late} later", if render { "render " } else { "compute" }, if heavy { "heavy" } else { "light" }, begun.elapsed().as_secs_f32());
        Went { holes, told, late }
    }
}

/// Keeps the card from everything else for a second or two, until macOS breaks the work off.
/// Windows and other programs lose work then too. So run it by hand, and only after a change
/// of broken_off.rs or of wgpu:
/// `cargo test -p render --lib provoked -- --ignored --nocapture`.
#[test]
#[ignore = "keeps the graphics card from every other program"]
fn provoked_losses_are_noticed_in_compute_and_in_render_passes() {
    // Windows would reset the driver, and every program would lose its device.
    if !cfg!(target_vendor = "apple") {
        return;
    }
    card_turn::take_all();
    // Nobody should run this test again for what it loses on purpose.
    world::broken_off::hear(|_| ());
    let Some(adapter) = test_card::adapter() else { return };
    let trial = Trial::new(&adapter);
    for render in [false, true] {
        let light = trial.run(render, false);
        assert_eq!((light.holes, light.told), (0, 0));
        // It lets some pass, so ask twice.
        let lost = (0..2).map(|_| trial.run(render, true)).find(|went| went.holes > 0).expect("macOS broke nothing off, so this run shows nothing");
        // Who has the numbers asks at once, so later is too late.
        assert!(lost.told > 0 && lost.late == 0);
    }
}

#[test]
#[ignore = "by hand"]
fn how_long_the_second_opening_takes() {
    let Some(adapter) = test_card::adapter() else { return };
    let descriptor = w::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
    for listens in [false, true, false, true] {
        let mut ms: Vec<f64> = (0..20).map(|_| { let t = Instant::now(); let d = wait(None, open(&adapter, &descriptor, listens)).unwrap(); let t = t.elapsed().as_secs_f64() * 1e3; drop(d); t }).collect();
        ms.sort_by(f64::total_cmp);
        eprintln!("listens {listens}: median {:.2} ms, {:.2} to {:.2}", ms[10], ms[0], ms[19]);
    }
}
