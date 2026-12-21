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
    origin: Vec4,
    volume: Vec4,
    velocity: Vec4,
    spread: Vec4,
    acceleration: Vec4,
    color: Vec4,
    size: Vec4,
    response: Vec4,
}
struct Site {
    id: String,
    source: world::Emitter,
    mount: crate::lamps::Mount,
    position: Vec3,
    seed: u32,
    window: Window,
    enabled: bool,
}
pub(super) struct Simulation {
    sites: Vec<Site>,
    packed: Vec<Block>,
    blocks: Buffer,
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
        let mut capacity = 0u32;
        let mut rows = 0u32;
        let mut adapter_clamped = false;
        let sites = p
            .scene
            .entities
            .iter()
            .filter_map(|entity| {
                let src = entity.components.emitter.as_ref()?;
                let config = src.simulation.as_ref()?;
                let add_rows = config.capacity.div_ceil(64);
                if (rows.saturating_add(add_rows) as usize) > max_rows {
                    adapter_clamped = true;
                    return None;
                }
                let mount = crate::lamps::Mount::new(p, entity);
                let matrix = scene::entity_matrix(p, entity);
                let position = matrix.w_axis.truncate();
                capacity = capacity.saturating_add(config.capacity);
                rows = rows.saturating_add(add_rows);
                Some(Site {
                    id: entity.id.clone(),
                    source: src.clone(),
                    mount,
                    position,
                    window: Window::default(),
                    enabled: false,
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
        let stats = gpu::empty(
            d,
            "particle counters",
            Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
            16,
        );
        Self {
            sites,
            packed: Vec::with_capacity(rows as usize),
            blocks,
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
        (self.blocks.size() + self.stats.size()) as usize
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
        for site in &mut self.sites {
            let c = site.source.simulation.as_ref().unwrap();
            let mut color = linear(to_rgb(&site.source.color));
            let mut opacity = c.opacity;
            let mut pos = site.position;
            site.enabled = enabled;
            if let Some(pose) = state.presentation(&site.mount.root, alpha) {
                site.enabled &= pose.visible;
                pos = site.mount.model(&pose).w_axis.truncate();
                if site.mount.direct
                    && let Some(e) = &pose.emitter
                {
                    site.source.rate = e.rate;
                    site.source.color.clone_from(&e.color);
                    color = linear(to_rgb(&e.color));
                }
                color *= Vec3::from_array(pose.tint) * pose.emission;
                opacity *= pose.opacity;
            }
            let w = c.window(site.source.rate, f64::from(self.seconds));
            site.window = w;
            if !site.enabled || w.active == 0 {
                continue;
            }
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
            for k in (0..w.active).step_by(64) {
                let block = Block {
                    indices: [w.first + k, w.admitted, w.births, offset + self.count + k],
                    schedule: [w.period, w.slots, site.seed, kind],
                    origin: pos.extend(site.source.rate.recip()),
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
            q.write_buffer(&self.blocks, 0, bytemuck::cast_slice(&self.packed))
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
                v
            })
            .collect::<Vec<_>>();
        json!({"enabled":true,"seconds":self.seconds,"capacity":self.capacity,"emitters":self.sites.len(),"limits":self.limits,"adapterClamped":self.adapter_clamped,"descriptorBytes":self.bytes(),
     "modeled":{"submitted":self.count,"drops":self.drops(),"sources":sources},
     "observation":self.observed.borrow().clone().unwrap_or_else(||json!({"reason":"Awaiting a completed real-time readback"})),
     "timing":timing})
    }
}
