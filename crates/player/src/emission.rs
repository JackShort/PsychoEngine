//! Sparse GPU emitter descriptors. The CPU admits births and supplies world
//! transforms. The GPU evaluates trajectories and writes directly into the
//! common billboard buffer, followed by an occasional 16 byte readback.
use crate::{gpu, timing::Timer};
use art::*;
use bytemuck::{Pod, Zeroable};
use serde_json::{Value, json};
use crate::shared::Shared;
use wgpu::{self as w, Buffer, BufferUsages as Usage, Device, Queue};
use world::particles::Window;
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Block {
    indices: [u32; 4],
    schedule: [u32; 4],
    trail: [u32; 4],
    origin: Vec4,
    volume: Vec4,
    velocity: Vec4,
    spread: Vec4,
    acceleration: Vec4,
    color: Vec4,
    size: Vec4,
    response: Vec4,
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TrailSampleGpu {
    pos_time: [f32; 4],
    rot: [f32; 4],
    color: [f32; 4],
    counts: [u32; 4],
}
struct Site {
    id: String,
    source: world::Emitter,
    mount: crate::lamps::Mount,
    position: Vec3,
    seed: u32,
    window: Window,
    enabled: bool,
    trail_samples: usize,
}
pub(super) struct Simulation {
    sites: Vec<Site>,
    packed: Vec<Block>,
    packed_trails: Vec<TrailSampleGpu>,
    blocks: Buffer,
    trails: Buffer,
    trail_capacity: usize,
    stats: Buffer,
    pub capacity: u32,
    pub count: u32,
    limits: world::ResolvedParticleBudgets,
    adapter_clamped: bool,
    seconds: f32,
    observed: Shared<Option<Value>>,
}
impl Simulation {
    pub fn new(d: &Device, p: &world::Project) -> Self {
        let limits = p.budgets().particles;
        let max_storage = d.limits().max_storage_buffer_binding_size as usize;
        let max_rows = (max_storage / std::mem::size_of::<Block>()).max(1);
        let max_trail_slots = (max_storage / std::mem::size_of::<TrailSampleGpu>()).max(1);
        let mut capacity = 0u32;
        let mut rows = 0u32;
        let mut trail_slots = 0usize;
        let mut adapter_clamped = false;
        let sites = p
            .scene
            .entities
            .iter()
            .filter_map(|entity| {
                let src = entity.components.emitter.as_ref()?;
                let config = src.simulation.as_ref()?;
                let add_rows = config.capacity.div_ceil(64);
                let add_trails = if config.space == world::particles::Space::World {
                    world::particles::MAX_TRAIL_SAMPLES
                } else {
                    0
                };
                if (rows.saturating_add(add_rows) as usize) > max_rows
                    || trail_slots.saturating_add(add_trails) > max_trail_slots
                {
                    adapter_clamped = true;
                    return None;
                }
                let mount = crate::lamps::Mount::new(p, entity);
                let matrix = scene::entity_matrix(p, entity);
                let position = matrix.w_axis.truncate();
                capacity = capacity.saturating_add(config.capacity);
                rows = rows.saturating_add(add_rows);
                trail_slots = trail_slots.saturating_add(add_trails);
                Some(Site {
                    id: entity.id.clone(),
                    source: src.clone(),
                    mount,
                    position,
                    window: Window::default(),
                    enabled: false,
                    trail_samples: 0,
                    seed: entity
                        .id
                        .bytes()
                        .fold(config.seed, |n, c| world::mix(n ^ u32::from(c))),
                })
            })
            .collect();
        let bytes = rows.max(1) as usize * std::mem::size_of::<Block>();
        let blocks = gpu::empty(
            d,
            "particle emitter descriptors",
            Usage::STORAGE | Usage::COPY_DST,
            bytes,
        );
        let trail_capacity = trail_slots.max(1);
        let trails = gpu::empty(
            d,
            "particle emitter trails",
            Usage::STORAGE | Usage::COPY_DST,
            trail_capacity * std::mem::size_of::<TrailSampleGpu>(),
        );
        let stats = gpu::empty(
            d,
            "particle counters",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            16,
        );
        Self {
            sites,
            packed: Vec::with_capacity(rows as usize),
            packed_trails: Vec::with_capacity(trail_slots),
            blocks,
            trails,
            trail_capacity,
            stats,
            capacity,
            count: 0,
            limits,
            adapter_clamped,
            seconds: 0.,
            observed: Shared::default(),
        }
    }
    pub fn bytes(&self) -> usize {
        (self.blocks.size() + self.trails.size() + self.stats.size()) as usize
    }
    pub fn bindings(
        &self,
        d: &Device,
        p: &w::ComputePipeline,
        uniform: &Buffer,
        dst: &Buffer,
        water: &Buffer,
    ) -> w::BindGroup {
        use gpu::buf;
        gpu::group(
            d,
            p,
            &[
                buf(0, uniform),
                buf(1, &self.blocks),
                buf(2, dst),
                buf(3, &self.stats),
                buf(4, &self.trails),
                buf(27, water),
            ],
        )
    }
    pub fn prepare(
        &mut self,
        q: &Queue,
        state: &world::State,
        seconds: f32,
        alpha: f32,
        enabled: bool,
        offset: u32,
    ) {
        self.count = 0;
        self.seconds = seconds.clamp(0., 86400.);
        self.packed.clear();
        self.packed_trails.clear();
        for site in &mut self.sites {
            let c = site.source.simulation.as_ref().unwrap();
            let mut color = linear(to_rgb(&site.source.color));
            let mut opacity = c.opacity;
            let mut pos = site.position;
            site.enabled = enabled;
            site.trail_samples = 0;
            let trail_opt = if c.space == world::particles::Space::World {
                state.host().and_then(|g| g.emitter_trails.get(&site.id))
            } else {
                None
            };
            let (pose_opt, is_direct) = match state.presentation(&site.id, alpha) {
                Some(p) => (Some(p), true),
                None => (state.presentation(&site.mount.root, alpha), site.mount.direct),
            };
            if let Some(pose) = pose_opt {
                if trail_opt.is_none() {
                    site.enabled &= pose.visible;
                }
                pos = if is_direct {
                    Vec3::from_array(pose.translation)
                } else {
                    site.mount.model(&pose).w_axis.truncate()
                };
                if is_direct && let Some(e) = &pose.emitter {
                    site.source.rate = e.rate;
                    site.source.color.clone_from(&e.color);
                    color = linear(to_rgb(&e.color));
                }
                color *= Vec3::from_array(pose.tint) * pose.emission;
                opacity *= pose.opacity;
            }
            let (w, trail_header) = if let Some(trail) = trail_opt {
                let now = world::particles::trail_seconds(state.tick, alpha);
                let w = trail.window(now, c);
                site.window = w;
                site.trail_samples = trail.samples.len();
                if !site.enabled
                    || w.active == 0
                    || trail.samples.len() < 2
                    || self.packed_trails.len() + trail.samples.len() > self.trail_capacity
                {
                    continue;
                }
                let first_sample = self.packed_trails.len() as u32;
                let sample_count = trail.samples.len() as u32;
                for s in &trail.samples {
                    let rel_t = (f64::from(s.tick) / f64::from(world::HZ) - now) as f32;
                    self.packed_trails.push(TrailSampleGpu {
                        pos_time: [s.position[0], s.position[1], s.position[2], rel_t],
                        rot: s.rotation,
                        color: [s.color[0], s.color[1], s.color[2], s.opacity],
                        counts: [s.births, 0, 0, 0],
                    });
                }
                (w, [first_sample, sample_count, 0, 0])
            } else {
                let w = c.window(site.source.rate, f64::from(self.seconds));
                site.window = w;
                if !site.enabled || w.active == 0 {
                    continue;
                }
                (w, [0, 0, 0, 0])
            };
            let kind = match site.source.kind.as_str() {
                "motes" => 2,
                "embers" => 3,
                _ => 0,
            };
            let floor = c.collision.as_ref().and_then(|v| v.floor);
            let water = c.collision.as_ref().is_some_and(|v| v.extinguish_in_water);
            let bounce = if floor.is_some() {
                c.collision.as_ref().unwrap().restitution
            } else {
                -1.
            };
            let sec_per_birth = if site.source.rate > 0. {
                site.source.rate.recip()
            } else {
                0.
            };
            for k in (0..w.active).step_by(64) {
                let block = Block {
                    indices: [w.first + k, w.admitted, w.births, offset + self.count + k],
                    schedule: [w.period, w.slots, site.seed, kind],
                    trail: trail_header,
                    origin: pos.extend(sec_per_birth),
                    volume: Vec3::from_array(c.volume).extend(w.phase),
                    velocity: Vec3::from_array(c.velocity).extend(c.lifetime),
                    spread: Vec3::from_array(c.spread).extend(c.drag),
                    acceleration: Vec3::from_array(c.acceleration).extend(c.wind),
                    color: color.extend(opacity),
                    size: vec4(c.radius[0], c.radius[1], c.aspect, c.spin),
                    response: vec4(
                        floor.unwrap_or(0.),
                        bounce,
                        c.rain,
                        if water { 1. } else { 0. },
                    ),
                };
                self.packed.push(block);
            }
            self.count += w.active;
        }
        if self.count > 0 {
            q.write_buffer(&self.blocks, 0, bytemuck::cast_slice(&self.packed));
            if !self.packed_trails.is_empty() {
                q.write_buffer(&self.trails, 0, bytemuck::cast_slice(&self.packed_trails));
            }
        }
    }
    fn drops(&self) -> u64 {
        self.sites.iter().map(|s| u64::from(s.window.dropped)).sum()
    }
    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &self,
        d: &Device,
        e: &mut w::CommandEncoder,
        kernel: &w::ComputePipeline,
        bindings: &w::BindGroup,
        clock: Option<&Timer>,
        frame: u32,
        offline: bool,
    ) {
        if self.count == 0 {
            return;
        }
        e.clear_buffer(&self.stats, 0, None);
        gpu::dispatch(
            e,
            "particle simulation",
            kernel,
            bindings,
            self.packed.len() as u32,
            1,
            clock.map(|c| c.compute(15)),
        );
        if offline || !frame.is_multiple_of(16) && frame != 1 {
            return;
        }
        let read = gpu::empty(
            d,
            "particle observation",
            Usage::COPY_DST | Usage::MAP_READ,
            16,
        );
        e.copy_buffer_to_buffer(&self.stats, 0, &read, 0, 16);
        let observed = self.observed.clone();
        let (seconds, expected, modeled_drops) = (self.seconds, self.count, self.drops());
        let reader = read.clone();
        e.map_buffer_on_submit(&read,w::MapMode::Read,..,move|ok|{
        if ok.is_err(){return}
        let Ok(bytes)=reader.slice(..).get_mapped_range()else{return};
        let u=|i:usize|u32::from_le_bytes(bytes[4*i..4*i+4].try_into().unwrap());
        let mut slot=observed.borrow_mut();
        if slot.as_ref().and_then(|v|v["frame"].as_u64()).unwrap_or_default()<u64::from(frame){
            *slot=Some(json!({"source":"WebGPU storage counters","frame":frame,"seconds":seconds,"evaluated":u(0),
                "floorContact":u(1),"submerged":u(2),"inFrustum":u(3),
                "scope":"Particle centers and radii before opaque depth testing",
                "modeled":{"submitted":expected,"drops":modeled_drops}}));
        }
        drop(bytes);reader.unmap();
    });
    }
    pub fn report(&self, clock: Option<&Timer>) -> Value {
        if self.capacity == 0 {
            return json!({"enabled":false});
        }
        let timing = match clock
            .and_then(|c| c.extension(4))
            .filter(|_| self.count != 0)
        {
            Some((frame, ms)) => json!({"frame":frame,"gpuMs":ms,"source":"timestamp-query"}),
            None => {
                json!({"gpuMs":null,"reason":"No current dispatch, below resolution or no completed timestamp query"})
            }
        };
        let sources = self
            .sites
            .iter()
            .map(|site| {
                let mut v = site.window.report(
                    &site.id,
                    &site.source,
                    site.source.simulation.as_ref().unwrap(),
                );
                v["enabled"] = json!(site.enabled);
                if site.trail_samples > 0 {
                    v["trailSamples"] = json!(site.trail_samples);
                }
                v
            })
            .collect::<Vec<_>>();
        json!({"enabled":true,"seconds":self.seconds,"capacity":self.capacity,"emitters":self.sites.len(),"limits":self.limits,"adapterClamped":self.adapter_clamped,"descriptorBytes":self.bytes(),
     "modeled":{"submitted":self.count,"drops":self.drops(),"sources":sources},
     "observation":self.observed.borrow().clone().unwrap_or_else(||json!({"reason":"Awaiting a completed real-time readback"})),
     "timing":timing})
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};
    use std::time::Duration;

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable, Debug, PartialEq)]
    struct SpriteOut {
        pos: [f32; 4],
        color: [f32; 4],
        shape: [f32; 4],
    }

    struct NoopWake;
    impl Wake for NoopWake {
        fn wake(self: Arc<Self>) {}
    }

    fn wait<F: std::future::Future>(d: Option<&Device>, f: F) -> F::Output {
        let mut f = std::pin::pin!(f);
        let waker = Waker::from(Arc::new(NoopWake));
        let mut cx = Context::from_waker(&waker);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
            if let Some(dev) = d {
                let _ = dev.poll(w::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_millis(4)),
                });
            } else {
                std::thread::yield_now();
            }
        }
    }

    fn gpu() -> Option<(Device, Queue)> {
        let instance = w::Instance::default();
        let adapter = wait(
            None,
            instance.request_adapter(&w::RequestAdapterOptions {
                power_preference: w::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                ..Default::default()
            }),
        )
        .ok()?;
        wait(
            None,
            adapter.request_device(&w::DeviceDescriptor {
                label: Some("emission world-trail test device"),
                ..Default::default()
            }),
        )
        .ok()
    }

    fn read_sprites(d: &Device, q: &Queue, src: &Buffer, count: usize) -> Vec<SpriteOut> {
        let bytes = (count * std::mem::size_of::<SpriteOut>()) as u64;
        let staging = gpu::empty(d, "sprites readback", Usage::COPY_DST | Usage::MAP_READ, bytes as usize);
        let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        q.submit([enc.finish()]);
        let done = Arc::new(Mutex::new(None));
        let slot = done.clone();
        staging.map_async(w::MapMode::Read, .., move |r| {
            *slot.lock().unwrap() = Some(r);
        });
        wait(
            Some(d),
            std::future::poll_fn(|_| match done.lock().unwrap().take() {
                Some(r) => Poll::Ready(r),
                None => Poll::Pending,
            }),
        )
        .unwrap();
        let data = staging.slice(..).get_mapped_range().unwrap().to_vec();
        staging.unmap();
        bytemuck::cast_slice(&data).to_vec()
    }

    #[test]
    fn gpu_world_space_trail_90_deg_turn_rate_cut_pause_and_replay() {
        let Some((d, q)) = gpu() else {
            eprintln!("[emission::tests] skipping GPU test: no adapter available");
            return;
        };
        let config = world::particles::Config {
            space: world::particles::Space::World,
            capacity: 256,
            lifetime: 2.0,
            velocity: [0., 0., 0.],
            spread: [0., 0., 0.],
            volume: [0., 0., 0.],
            wind: 0.,
            radius: [0.25, 0.25],
            opacity: 1.0,
            ..Default::default()
        };
        let mut project = world::fixtures::example();
        project.game.armies.clear();
        project.game.play = Some(world::Play::default());
        project.game.terrain = Some(world::Terrain::default());
        project.kits.clear();
        project.game.requirements.clear();
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[15,60,15]},"Camera":{"target":[15,0,-15],"fov":60}}},
                {"id":"mover","name":"Mover","components":{"Transform":{"translation":[0,0,0]},"Driver":{},
                    "Emitter":{"kind":"smoke","rate":60.0,"color":"#ff8844","simulation":config}}}
            ]
        }))
        .unwrap();
        let script = r#"
          return {step(f) {
            const t = f.tick;
            if (t <= 30) {
              return {actors:{mover:{translation:[t, 0, 0], emitter:{rate:60}}}};
            }
            if (t <= 60) {
              return {actors:{mover:{translation:[30, 0, -(t - 30)], emitter:{rate:60}}}};
            }
            return {actors:{mover:{translation:[30 + (t - 60) * 5, 0, -30], emitter:{rate:0}}}};
          }}
        "#;
        project.scripts.insert(project.game.rules.clone(), script.into());
        let mut run = world::Run::new(&project, &world::cook_rules(script).unwrap(), 119, 0).unwrap();

        let source = crate::gpu::shader_source::link(
            &[world::water::WGSL, include_str!("shaders/emission.wgsl")].join("\n"),
            false,
        );
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("emission test shader"),
            source: w::ShaderSource::Wgsl(source.into()),
        });
        let pipeline = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("emit_particles test"),
            layout: None,
            module: &module,
            entry_point: Some("emit_particles"),
            compilation_options: Default::default(),
            cache: None,
        });

        let mut sim = Simulation::new(&d, &project);
        let sprites = gpu::empty(
            &d,
            "test sprites",
            Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST,
            sim.capacity as usize * std::mem::size_of::<SpriteOut>(),
        );
        let water = gpu::empty(&d, "test water", Usage::STORAGE | Usage::COPY_DST, 256 * 16);

        // Wide overhead reverse-Z camera that sees the entire [0..35, -35..5] arena cleanly.
        let eye = vec3(15., 80., 10.);
        let target = vec3(15., 0., -15.);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let near = 0.5_f32;
        let far = 500.0_f32;
        let proj = Mat4::perspective_infinite_reverse_rh(60_f32.to_radians(), 1.0, near);
        let mut frame = crate::lighting::Frame::zeroed();
        frame.clip = proj * view;
        frame.eye = eye.extend(1.0);
        frame.screen = vec4(1024., 1024., 1024., 1024.);
        frame.lens = vec4(512., 0., 0., 1.);
        frame.clip_planes = vec4(near, far, near.recip(), far.recip());
        let uniform = gpu::empty(
            &d,
            "test frame uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<crate::lighting::Frame>(),
        );
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
        let bind = sim.bindings(&d, &pipeline, &uniform, &sprites, &water);

        let eval = |sim: &mut Simulation, state: &world::State, wall_seconds: f32, alpha: f32| -> Vec<SpriteOut> {
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            enc.clear_buffer(&sprites, 0, None);
            sim.prepare(&q, state, wall_seconds, alpha, true, 0);
            sim.record(&d, &mut enc, &pipeline, &bind, None, 1, true);
            q.submit([enc.finish()]);
            if sim.count == 0 {
                vec![]
            } else {
                read_sprites(&d, &q, &sprites, sim.count as usize)
            }
        };

        // 1. After 90-degree turn (tick 60): leg 1 stays east (z == 0), leg 2 sits north (x == 30).
        run.advance(60).unwrap();
        let saved = run.recording();
        let out60 = eval(&mut sim, &run.state, 1.0, 1.0);
        assert_eq!(out60.len(), 60);
        let east_count = out60
            .iter()
            .filter(|s| s.pos[3] > 0. && s.pos[0] > 0. && s.pos[0] < 30. && s.pos[2].abs() < 1e-4)
            .count();
        let north_count = out60
            .iter()
            .filter(|s| s.pos[3] > 0. && (s.pos[0] - 30.).abs() < 1e-4 && s.pos[2] < 0. && s.pos[2] > -30.)
            .count();
        assert!(east_count >= 25, "expected east leg particles on GPU, got {east_count}");
        assert!(north_count >= 25, "expected north leg particles on GPU, got {north_count}");

        // 2. Paused (speed = 0): wall-clock seconds change does not disturb world-space particles.
        let out60_paused = eval(&mut sim, &run.state, 99.5, 1.0);
        assert_eq!(out60_paused, out60, "paused render must match bit-identically regardless of wall clock");

        // 3. Cut rate to 0 for 30 ticks while emitter zooms to x = 180: old particles stay put and survive!
        run.advance(30).unwrap();
        let out90 = eval(&mut sim, &run.state, 1.5, 1.0);
        assert_eq!(out90.len(), 60);
        for (a, b) in out60.iter().zip(out90.iter()) {
            if a.pos[3] > 0. && b.pos[3] > 0. {
                assert!((a.pos[0] - b.pos[0]).abs() < 1e-4 && (a.pos[2] - b.pos[2]).abs() < 1e-4,
                    "world-space particle moved after rate cut: {a:?} -> {b:?}");
            }
        }
        assert!(out90.iter().all(|s| s.pos[0] <= 30.01), "no particle should follow the emitter past x=30");

        // 4. Replay seek/restore reproduces bit-identical GPU sprite buffer!
        run.restore(&saved).unwrap();
        run.advance(30).unwrap();
        let out90_replayed = eval(&mut sim, &run.state, 1.5, 1.0);
        assert_eq!(out90_replayed, out90, "replay restore must reproduce bit-identical GPU sprites");

        // 5. Advance past lifetime (tick 185): all particles expire to 0 active.
        run.advance(95).unwrap();
        let out185 = eval(&mut sim, &run.state, 3.1, 1.0);
        assert!(out185.is_empty(), "expected 0 live particles after lifetime expiry, got {}", out185.len());
    }
}
