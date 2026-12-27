//! Sparse GPU emitter descriptors and opt-in ping-pong stateful GPU particle simulation.
//! Analytic emitters reconstruct directly from admitted birth indices with zero cross-frame state.
//! Opt-in simulated emitters (`gpuSim`, `turbulence`, `collideScene`, `attractor`, `ribbon`,
//! `subEmitter`) run a deterministic ping-pong compute pass reading the scene `BoxProxy` BVH and
//! Reverse-Z depth buffer, writing into the same shared billboard/spark/ribbon sprite buffer.
use ::render::shared::Shared;
use super::gather::Drawn;
use ::render::{gpu, lamps::Mount, timing::Timer};
use art::*;
use bytemuck::{Pod, Zeroable};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use wgpu::{self as w, Buffer, BufferUsages as Usage, Device};
use world::particles::{BirthRun, EmitterTrail, RateLog, Scale, Window};

fn encode_recorded(v: Option<bool>) -> u8 {
    match v {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}
fn decode_recorded(v: u8) -> Option<bool> {
    match v {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

const SIM_FLAG_ENABLED: u32 = 1;
const SIM_FLAG_COLLIDE_SCENE: u32 = 2;
const SIM_FLAG_COLLIDE_DEPTH: u32 = 4;
const SIM_FLAG_EXTINGUISH_WATER: u32 = 8;
const SIM_FLAG_ATTR_LOCAL: u32 = 16;
const SIM_FLAG_SUB_COLLISION: u32 = 32;
const SIM_FLAG_SUB_WATER: u32 = 64;
const SIM_FLAG_FLOOR: u32 = 128;
const SIM_FLAG_CLEAR: u32 = 256;

/// Marks a state slot the CPU filled with a birth. Mirrors `PARTICLE_FLAG_BORN`.
const PARTICLE_FLAG_BORN: u32 = 2;
/// Added to the sprite type of an emitter lit by the scene. Mirrors `SCENE_LIT`.
const SCENE_LIT: u32 = 8;
/// A sprite type holds one plus the row of its sheet above these bits. Mirrors `SHEET_SHIFT`.
const SHEET_SHIFT: u32 = 4;
/// Sheet particles that one workgroup sorts. Mirrors `STRETCH` in particle_order.wgsl.
const STRETCH: u32 = 2048;
/// Ribbon points that lie before `clock` seconds, one per tick. A clock that reaches a tick up
/// to rounding has not passed its point yet.
fn ribbon_points(clock: f64) -> f64 {
    (clock * f64::from(world::HZ) - 0.02).ceil().max(0.)
}
/// Longest step the stateful kernel takes, in seconds. Mirrors `MAX_STEP`.
const MAX_STEP: f32 = 0.1;
/// The web clock falls back by the unspent fraction of a tick on pause. That is not a rewind.
const PAUSE_SLIP: f32 = 1.01 / world::HZ as f32;

const STATS_BYTES: u64 = 32;
const STATS_PER_FRAME_CLEAR_BYTES: u64 = 24;

fn sprite_kind(source: &world::Emitter, config: &world::particles::Config) -> u32 {
    let kind = match source.kind.as_str() {
        "motes" => 2,
        "embers" => 3,
        _ => 0,
    };
    kind | if config.scene_light { SCENE_LIT } else { 0 }
}
/// A film that the particles of one emitter play. Mirrors `Sheet` in particle_sheet_table.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SheetGpu {
    cells: Vec4,
    play: Vec4,
    form: Vec4,
    fire: Vec4,
    ids: [u32; 4],
}
impl SheetGpu {
    fn new(sheet: &world::particles::Sheet, aspect: f32) -> Self {
        let flags = [
            sheet.looped,
            sheet.random_start,
            sheet.blend,
            sheet.mirror,
            sheet.gas,
            sheet.sun_right,
            sheet.fire_map,
            sheet.one_sided,
        ];
        let flags: u32 = flags.iter().enumerate().map(|(i, on)| u32::from(*on) << i).sum();
        let motion = (sheet.motion * 65535.).round() as u32;
        let tall = aspect * 2. * sheet.foot.max(1. - sheet.foot);
        Self {
            cells: vec4(
                sheet.columns as f32,
                sheet.rows as f32,
                sheet.frame_count() as f32,
                sheet.seconds,
            ),
            play: vec4(sheet.fade[0], sheet.fade[1], sheet.turn, 1f32.hypot(tall)),
            form: vec4(aspect, sheet.foot, sheet.soft, sheet.zoom[0]),
            fire: linear(to_rgb(&sheet.fire_color)).extend(sheet.fire),
            ids: [0, flags | motion << 16, sheet.zoom[1].to_bits(), sheet.ease.to_bits()],
        }
    }
}
/// The sheets that the emitters of a scene name, one row for each such emitter.
#[derive(Default)]
struct SheetRows {
    surfaces: Vec<String>,
    rows: Vec<SheetGpu>,
    /// Particles that all these emitters hold together.
    capacity: u32,
}
impl SheetRows {
    /// The bits that name this emitter's sheet in a sprite type.
    fn add(&mut self, config: &world::particles::Config) -> u32 {
        let Some(sheet) = &config.sheet else {
            return 0;
        };
        self.surfaces.push(sheet.surface.clone());
        self.rows.push(SheetGpu::new(sheet, config.aspect));
        self.capacity = self.capacity.saturating_add(config.capacity);
        (self.rows.len() as u32) << SHEET_SHIFT
    }
}
/// The passes that sort the particles that play a sheet.
pub(crate) struct OrderPipelines {
    rank: w::ComputePipeline,
    merge_far: w::ComputePipeline,
    merge_near: w::ComputePipeline,
    write: w::ComputePipeline,
}
impl OrderPipelines {
    pub fn new(d: &Device, module: &w::ShaderModule) -> Self {
        let pass = |name| gpu::cs(d, module, name);
        // The native library clears `held` at the start of every workgroup. It has more than 8 KB,
        // which Metal clears about a hundred times slower: 8 ms a frame for 100,000 particles.
        // These two can do without. Each writes every place of `held` that it reads, all below
        // `size` or `STRETCH`, before the barrier that `exchange` begins with. A browser always clears.
        let uncleared = |name: &'static str| {
            gpu::compute(d, module, name.into(), move |d, module| {
                d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    module,
                    entry_point: Some(name),
                    compilation_options: w::PipelineCompilationOptions {
                        zero_initialize_workgroup_memory: false,
                        ..Default::default()
                    },
                    cache: None,
                })
            })
        };
        Self {
            rank: uncleared("rank"),
            merge_far: pass("merge_far"),
            merge_near: uncleared("merge_near"),
            write: pass("write_order"),
        }
    }
}
/// Steps that join sorted stretches into one of at least `count` entries, in order: the size of
/// the block that a step works on, and how far apart its pairs lie. A gap of 0 finishes the block
/// within its stretches.
fn merges(count: u32) -> Vec<[u32; 2]> {
    let mut steps = Vec::new();
    let mut block = STRETCH;
    while block < count {
        block = block.saturating_mul(2);
        let mut gap = block / 2;
        while gap >= STRETCH {
            steps.push([block, gap]);
            gap /= 2;
        }
        steps.push([block, 0]);
    }
    steps
}
/// The sheets of a scene and where their particles stand among the sprites this frame.
struct Sheets {
    surfaces: Vec<String>,
    rows: Vec<SheetGpu>,
    /// Upper bound on visible sheet sprites, for the dispatch sizes.
    count: u32,
    /// Places of all particles, those that play no sheet too.
    places: u32,
    /// Sorted copies that fit.
    capacity: u32,
    table: Buffer,
    ranks: Buffer,
    /// The steps of `merges`, `STEP` bytes apart.
    steps: Buffer,
}
impl Sheets {
    /// The offset that every graphics card accepts for a part of a uniform buffer.
    const STEP: u64 = 256;
    fn new(d: &Device, sheets: SheetRows) -> Self {
        let SheetRows { surfaces, rows, capacity } = sheets;
        let storage = |name, bytes| gpu::empty(d, name, Usage::STORAGE | Usage::COPY_DST, bytes);
        let row = std::mem::size_of::<SheetGpu>();
        let steps: Vec<[u32; Self::STEP as usize / 4]> = merges(capacity)
            .into_iter()
            .map(|[block, gap]| std::array::from_fn(|i| [block, gap].get(i).copied().unwrap_or(0)))
            .collect();
        Self {
            table: storage("particle sheets", 16 + rows.len().max(1) * row),
            ranks: storage("particle sheet order", capacity.max(1) as usize * 8),
            steps: gpu::upload(d, "particle sheet merges", Usage::UNIFORM, &steps),
            surfaces,
            rows,
            count: 0,
            places: 0,
            capacity,
        }
    }
    fn begin(&mut self) {
        self.count = 0;
    }
    fn include(&mut self, sheet: u32, count: u32) {
        if sheet != 0 {
            self.count += count.min(self.capacity - self.count);
        }
    }
    fn write(&self, q: &dyn render::post::Mail) {
        let head = [0, self.count, 0, self.places];
        q.write_late(&self.table, 0, bytemuck::bytes_of(&head));
        q.write_late(&self.table, 16, bytemuck::cast_slice(&self.rows));
    }
    fn bytes(&self) -> u64 {
        [&self.table, &self.ranks, &self.steps].iter().map(|b| b.size()).sum()
    }
    /// Copy the particles of this frame to the first places of `drawn`, from the farthest to the nearest.
    fn sort(
        &self,
        d: &Device,
        pass: &mut w::ComputePass<'_>,
        passes: &OrderPipelines,
        uniform: &Buffer,
        sprites: &Buffer,
        drawn: &Drawn,
    ) {
        use gpu::buf;
        if self.count == 0 {
            return;
        }
        let (ranges, ranks) = (buf(14, &drawn.stretches), buf(11, &self.ranks));
        let sprites = buf(2, sprites);
        let mut run = |pipeline: &w::ComputePipeline, inputs: &[w::BindGroupEntry<'_>], groups| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &gpu::group(d, pipeline, inputs), &[]);
            pass.dispatch_workgroups(groups, 1, 1);
        };
        let stretches = self.count.div_ceil(STRETCH);
        let inputs = [buf(0, uniform), sprites.clone(), ranges.clone(), ranks.clone()];
        run(&passes.rank, &inputs, stretches);
        for (i, [block, gap]) in merges(self.count).into_iter().enumerate() {
            let step = w::BindGroupEntry {
                binding: 12,
                resource: w::BindingResource::Buffer(w::BufferBinding {
                    buffer: &self.steps,
                    offset: i as u64 * Self::STEP,
                    size: w::BufferSize::new(16),
                }),
            };
            let inputs = [ranges.clone(), ranks.clone(), step];
            if gap == 0 {
                run(&passes.merge_near, &inputs, stretches);
            } else {
                let pairs = self.count.next_multiple_of(block) / 2;
                run(&passes.merge_far, &inputs, pairs.div_ceil(256));
            }
        }
        let inputs = [sprites, ranges, ranks, buf(13, &drawn.sprites)];
        run(&passes.write, &inputs, self.count.div_ceil(256));
    }
}

/// Where in the birth volume a particle starts, as shares of its half extents, and its velocity
/// away from the upright axis. Mirrors `birth_draw` in emission.wgsl.
fn birth_draw(n: Vec3, outward: f32) -> (Vec3, Vec3) {
    if outward == 0. {
        return (n, Vec3::ZERO);
    }
    let (sin, cos) = (n.x * std::f32::consts::PI).sin_cos();
    let r = (0.5 + 0.5 * n.z).sqrt();
    (vec3(cos * r, n.y, sin * r), vec3(cos, 0., sin) * outward)
}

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
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SimEmitterGpu {
    slot_info: [u32; 4],
    ribbon_info: [u32; 4],
    origin_life: [f32; 4],
    air: [f32; 4],
    accel_rain: [f32; 4],
    size_spin: [f32; 4],
    turb_floor: [f32; 4],
    collide_cfg: [f32; 4],
    attr_pos: [f32; 4],
    attr_axis: [f32; 4],
    attr_weights: [f32; 4],
    sub_color: [f32; 4],
    sub_cfg: [f32; 4],
    carry: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ParticleStateGpu {
    pos_age: [f32; 4],
    vel_life: [f32; 4],
    color_alpha: [f32; 4],
    meta: [u32; 4],
    prev_pos_size: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SimStepParamsGpu {
    dt_time: [f32; 4],
    counts: [u32; 4],
    layout: [u32; 4],
    shift: [f32; 4],
}

struct Site {
    id: String,
    source: world::Emitter,
    mount: Mount,
    position: Vec3,
    seed: u32,
    /// Its sheet, as the high bits of the sprite type. Zero without one.
    sheet: u32,
    window: Window,
    enabled: bool,
    trail_samples: usize,
}
struct StatefulSite {
    site: Site,
    first_primary: u32,
    ribbon_segments: u32,
    first_trail_slot: u32,
    sprite_slots: u32,
    births: Births,
    /// Where the emitter is in the prepared step, and where it was in the last recorded one.
    at: Vec3,
    left: Option<Vec3>,
}

impl SimEmitterGpu {
    // A site's simulation, slot range and sheet are fixed for this Simulation.
    // Pack them once after the sub-particle and ribbon offsets are final.
    fn configured(s: &StatefulSite) -> Self {
        let c = s.site.source.simulation.as_ref().unwrap();
        let kind = sprite_kind(&s.site.source, c) | s.site.sheet;
        let mut flags = 0u32;
        if c.collide_scene.as_ref().is_some_and(|sc| sc.enabled) {
            flags |= SIM_FLAG_COLLIDE_SCENE;
            if c.collide_scene.as_ref().is_some_and(|sc| sc.depth_buffer) {
                flags |= SIM_FLAG_COLLIDE_DEPTH;
            }
        }
        if c.collision.as_ref().is_some_and(|v| v.extinguish_in_water) {
            flags |= SIM_FLAG_EXTINGUISH_WATER;
        }
        if c.collision.as_ref().and_then(|v| v.floor).is_some() {
            flags |= SIM_FLAG_FLOOR;
        }
        if c.attractor.as_ref().is_some_and(|a| a.local) {
            flags |= SIM_FLAG_ATTR_LOCAL;
        }
        if let Some(sub) = &c.sub_emitter {
            if sub.on_collision {
                flags |= SIM_FLAG_SUB_COLLISION;
            }
            if sub.on_water {
                flags |= SIM_FLAG_SUB_WATER;
            }
        }
        let turb = c.turbulence.as_ref();
        let sc = c.collide_scene.as_ref();
        let floor_rest = c.collision.as_ref().map_or(0.0, |v| v.restitution);
        let attr = c.attractor.as_ref();
        let attr_axis = attr
            .map(|a| Vec3::from_array(a.axis).normalize_or(Vec3::Y))
            .unwrap_or(Vec3::Y);
        let rib = c.ribbon.as_ref().filter(|r| r.enabled);
        let sub = c.sub_emitter.as_ref();
        let sub_rgb = sub
            .map(|se| linear(to_rgb(&se.color)))
            .unwrap_or(Vec3::ONE);

        Self {
            slot_info: [s.first_primary, c.capacity, s.site.seed, kind],
            ribbon_info: [s.ribbon_segments, 0, s.first_trail_slot, flags],
            origin_life: [0., 0., 0., c.lifetime],
            air: [c.drag, c.wind, 0., 0.],
            accel_rain: [
                c.acceleration[0],
                c.acceleration[1],
                c.acceleration[2],
                c.rain,
            ],
            size_spin: [c.radius[0], c.radius[1], c.aspect, c.spin],
            turb_floor: [
                turb.map_or(0.0, |t| t.strength),
                turb.map_or(1.0, |t| t.frequency),
                turb.map_or(0.0, |t| t.scroll_speed),
                0.,
            ],
            collide_cfg: [
                sc.map_or(0.25, |v| v.friction),
                sc.map_or(0.45, |v| v.restitution),
                sc.map_or(1.0, |v| v.radius_scale),
                floor_rest,
            ],
            attr_pos: [0., 0., 0., attr.map_or(0.0, |a| a.strength)],
            attr_axis: [
                attr_axis.x,
                attr_axis.y,
                attr_axis.z,
                attr.map_or(0.0, |a| a.radius),
            ],
            attr_weights: [
                attr.map_or(1.0, |a| a.radial),
                attr.map_or(0.0, |a| a.swirl),
                rib.map_or(0.0, |r| r.width),
                rib.map_or(1.0, |r| r.stretch),
            ],
            sub_color: [
                sub_rgb.x,
                sub_rgb.y,
                sub_rgb.z,
                sub.map_or(0.5, |se| se.lifetime),
            ],
            sub_cfg: [
                sub.map_or(0.0, |se| se.burst_count as f32),
                sub.map_or(1.0, |se| se.spread),
                sub.map_or(2.0, |se| se.speed),
                sub.map_or(0.03, |se| se.radius),
            ],
            carry: [0.; 4],
        }
    }

    fn update(&mut self, s: &StatefulSite, first: u32, changed_origin: Option<Vec3>, carry: Vec3) {
        self.ribbon_info[1] = first;
        self.ribbon_info[3] &= !(SIM_FLAG_ENABLED | SIM_FLAG_CLEAR);
        if s.site.enabled {
            self.ribbon_info[3] |= SIM_FLAG_ENABLED;
        }
        if s.births.clear {
            self.ribbon_info[3] |= SIM_FLAG_CLEAR;
        }
        self.origin_life[..3].copy_from_slice(&s.at.to_array());
        if let Some(origin) = changed_origin {
            let c = s.site.source.simulation.as_ref().unwrap();
            self.turb_floor[3] = c.collision.as_ref().and_then(|v| v.floor).unwrap_or(0.0) + origin.y;
            if let Some(a) = &c.attractor {
                let center = Vec3::from_array(a.center) + if a.local { Vec3::ZERO } else { origin };
                self.attr_pos[..3].copy_from_slice(&center.to_array());
            }
        }
        self.carry = carry.extend(0.).to_array();
    }
}

/// Actor and trail reads can follow the maps' key order. Drawing, slot assignment and
/// reports still follow the two site lists in scene order.
fn read_order(sites: &[Site], stateful: &[StatefulSite]) -> Vec<usize> {
    let mut keys: Vec<_> = sites
        .iter()
        .chain(stateful.iter().map(|s| &s.site))
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    keys.sort_unstable();
    keys.into_iter().map(|(_, i)| i).collect()
}

#[derive(Default, Clone, Copy)]
struct Inputs<'a> {
    current: Option<&'a world::Presentation>,
    previous: Option<&'a world::Presentation>,
    disabled: bool,
    trail: Option<&'a EmitterTrail>,
    life: u32,
}

fn inputs<'a>(
    state: &'a world::State,
    alpha: f32,
    sites: &[Site],
    stateful: &[StatefulSite],
    order: &[usize],
    reset: bool,
    step_recorded: bool,
) -> Vec<Inputs<'a>> {
    let Some(game) = &state.play else { return Vec::new() };
    if order.is_empty() {
        return Vec::new();
    }
    let mut rows = vec![Inputs::default(); order.len()];
    let mut poses = world::shared::Along::new(&game.poses);
    let mut trails = world::shared::Along::new(&game.emitter_trails);
    let mut bodies = game.physics.poses().peekable();
    let mut previous = game.previous.iter().peekable();
    // Avoid walking the whole scene for a handful of emitters.
    let walk_poses = order.len().saturating_mul(8) >= game.poses.len();
    let walk_bodies = order.len().saturating_mul(8) >= game.physics.len();
    let current_only = alpha >= 1. || game.previous.shares(&game.poses);
    for &i in order {
        let row = &mut rows[i];
        let simulated = i.checked_sub(sites.len()).map(|n| &stateful[n]);
        let site = if let Some(s) = simulated {
            row.life = game.emission.life(&s.site.id);
            &s.site
        } else {
            &sites[i]
        };
        let id = site.id.as_str();
        let c = site.source.simulation.as_ref().unwrap();
        if c.space == world::particles::Space::World {
            row.trail = game.emission.trail(id).or_else(|| trails.get(id));
        }
        row.current = if walk_poses { poses.get(id) } else { game.poses.get(id) };
        if row.current.is_none() {
            continue;
        }
        // World trails supply each birth's position, colour and scale. Still read
        // the actor's visibility and settings every frame. The stateful kernel
        // reads the interpolated origin only to clear slots or move a local attractor.
        let on_trail = row.trail.is_some() && !reset;
        let needs_origin = simulated.is_some_and(|s| {
            (!step_recorded && s.births.clear) || s.births.life != row.life
                || c.attractor.as_ref().is_some_and(|a| a.local)
        });
        if !current_only && (!on_trail || needs_origin) {
            // A few local attractors should not force a walk of the entire previous scene.
            row.previous = if walk_poses && !on_trail {
                while previous.next_if(|(k, _)| k.as_str() < id).is_some() {}
                previous.next_if(|(k, _)| k.as_str() == id).map(|(_, p)| p)
            } else {
                game.previous.get(id)
            };
        }
        row.disabled = if walk_bodies {
            while bodies.next_if(|(k, _)| *k < id).is_some() {}
            bodies.peek().is_some_and(|&(k, p)| k == id && !p.enabled)
        } else {
            game.physics.pose(id).is_some_and(|p| !p.enabled)
        };
    }
    rows
}

impl Site {
    /// An empty world-space span contributes no draw block. Keep the same
    /// reporting and actor overrides as appearance(), without converting
    /// colours or interpolating poses that the GPU will never read.
    fn dormant(&mut self, row: Inputs<'_>, enabled: bool, now: f64) -> bool {
        let (Some(trail), Some(p), None) = (row.trail, row.current, row.previous) else {
            return false;
        };
        if p.staged.is_some() || trail.samples.first().is_some_and(|a| a.births != trail.total_births) {
            return false;
        }
        self.settings(Some(p));
        self.enabled = enabled && !row.disabled && p.visible;
        self.window = trail.window(now, self.source.simulation.as_ref().unwrap());
        self.trail_samples = trail.samples.len();
        true
    }

    fn settings(&mut self, pose: Option<&world::Presentation>) -> Scale {
        let mut scale = Scale::default();
        if let Some(e) = pose.and_then(|p| p.emitter.as_ref()) {
            self.source.rate = e.rate;
            self.source.color.clone_from(&e.color);
            scale = Scale { size: e.size, speed: e.speed };
        }
        scale
    }

    fn appearance(
        &mut self,
        state: &world::State,
        alpha: f32,
        enabled: bool,
        row: Inputs<'_>,
    ) -> (Vec3, Vec3, f32, Scale) {
        let sampled;
        let pose = if let Some(p) = row.current {
            let old = row.previous.unwrap_or(p);
            // Direct emitters only read these animated fields. The emitter settings
            // themselves always come from the current tick, even when hidden.
            // Let sample handle zero scalars too, to preserve the sign of zero.
            let resting = old.translation == p.translation && old.tint == p.tint
                && old.emission == p.emission && old.opacity == p.opacity
                && p.emission > 0. && p.opacity > 0. && alpha.is_finite();
            if alpha >= 1. || old.visible != p.visible || resting {
                Some(p)
            } else {
                sampled = p.sample(old, alpha.clamp(0., 1.));
                Some(&sampled)
            }
        } else {
            None
        };
        let parent = if pose.is_none() && !self.mount.direct {
            state.presentation(&self.mount.root, alpha)
        } else {
            None
        };
        let scale = self.settings(pose);
        let mut color = linear(to_rgb(&self.source.color));
        let mut opacity = self.source.simulation.as_ref().unwrap().opacity;
        let mut pos = self.position;
        self.enabled = enabled && !row.disabled;
        if let Some(p) = pose.or(parent.as_ref()) {
            // Hiding stops the drawing only. The emitter carries on out of sight.
            self.enabled &= p.visible;
            pos = if pose.is_some() {
                Vec3::from_array(p.translation)
            } else {
                self.mount.model(p).w_axis.truncate()
            };
            color *= Vec3::from_array(p.tint) * p.emission;
            opacity *= p.opacity;
        }
        (pos, color, opacity, scale)
    }
}

impl StatefulSite {
    /// A world trail supplies its own colours, opacity and scale. When it
    /// needs no interpolation, read only visibility, origin and settings.
    /// Keep settings current even while hidden, in case the trail ends.
    fn appearance(
        &mut self,
        state: &world::State,
        alpha: f32,
        enabled: bool,
        row: Inputs<'_>,
    ) -> (Vec3, Vec3, f32, Scale) {
        if row.trail.is_some() && row.previous.is_none()
            && let Some(p) = row.current
            && p.staged.is_none()
        {
            let scale = self.site.settings(Some(p));
            self.site.enabled = enabled && !row.disabled && p.visible;
            (Vec3::from_array(p.translation), Vec3::ZERO, 0., scale)
        } else {
            self.site.appearance(state, alpha, enabled, row)
        }
    }

    /// Stateful particles have their own actual birth counters. Only
    /// diagnostics need the hypothetical steady-rate admission schedule.
    fn reported_window(&self, at: Option<f32>) -> Window {
        let Some(now) = at else { return self.site.window };
        let c = self.site.source.simulation.as_ref().unwrap();
        let counts = self.site.window;
        Window {
            period: c.window(self.site.source.rate, f64::from(now)).period,
            ..counts
        }
    }
}

/// Birth-time attributes, before the per-ordinal random spread is applied.
#[derive(Clone, Copy)]
struct Birth {
    ordinal: u32,
    /// Presentation time of the birth, on the clock passed to `prepare`.
    seconds: f64,
    position: Vec3,
    rotation: Quat,
    color: Vec4,
    scale: Scale,
}
#[derive(Clone, Copy)]
struct Pending {
    slot: u32,
    birth: Birth,
}

/// Schedules births for one stateful emitter and assigns them to state slots.
///
/// Slots form a ring. Every particle of an emitter shares one lifetime, so the next slot in the
/// ring is always the first to free up.
#[derive(Clone, Default)]
struct Births {
    /// Cumulative births taken so far, counted as `source` counts them.
    taken: Option<u32>,
    source: Source,
    /// Time of the last prepared frame on the trails' clock.
    at: f64,
    admitted: u32,
    dropped: u32,
    cursor: u32,
    /// Birth times on the kernel's own clock: live particles, then recent births without a slot.
    live: VecDeque<f64>,
    refused: VecDeque<f64>,
    /// Earliest next admission while demand exceeds capacity.
    next: f64,
    /// Births no recorded step has consumed yet.
    pending: Vec<Pending>,
    /// `Ledger::life` of the particles held. The next recorded step clears those of an earlier
    /// life.
    life: u32,
    clear: bool,
    /// Until when, on the kernel's own clock, a particle given a slot so far may live.
    until: Option<f64>,
}
/// Where an emitter's births are counted.
#[derive(Clone, Copy, Default, PartialEq)]
enum Source {
    /// Nowhere yet, so there is no count to go on from.
    #[default]
    None,
    /// `space: "world"`: the simulated trail.
    Trail,
    /// A local emitter whose rate has changed.
    Log,
    /// A local emitter at a constant rate.
    Steady(f32),
}
/// `noise3_id` in `emission.wgsl`: three draws in [-1, 1).
fn noise3(seed: u32) -> Vec3 {
    let draw = |n: u32| (world::mix(seed.wrapping_add(n)) >> 8) as f32 * (2. / 16777216.) - 1.;
    vec3(draw(0), draw(1), draw(2))
}
/// The births of an emitter with a burst in a scene without a game, and the log's time now.
/// Without a burst, `Config::window` needs no log.
fn authored(
    rate: f32,
    seconds: f64,
    c: &world::particles::Config,
) -> Option<(Cow<'static, RateLog>, f64)> {
    (c.burst > 0).then(|| {
        (Cow::Owned(RateLog::authored(rate, seconds, c)), RateLog::ticks(seconds))
    })
}
impl Births {
    /// No new births to transfer and no previous transfer to retry. The
    /// simulation still steps its live slots, including ribbons and sparks.
    fn caught_up(&mut self, row: Inputs<'_>, at: f64) -> bool {
        if self.clear || self.life != row.life || !self.pending.is_empty()
            || !row.trail.is_some_and(|trail| self.taken == Some(trail.total_births))
        {
            return false;
        }
        self.source = Source::Trail;
        self.at = at;
        true
    }

    /// Births the simulation recorded since the last call. The first call takes up every particle
    /// still alive, so a loaded save or a new renderer shows what is in flight. The trail counts
    /// every tick, so a pulse that rises and falls between two presented frames is kept.
    fn from_trail(
        &mut self,
        trail: &world::particles::EmitterTrail,
        c: &world::particles::Config,
        now: f64,
        seconds: f64,
        out: &mut Vec<Birth>,
    ) {
        // A trail with no outstanding birth cannot extend this range,
        // even if the display clock advances within the same tick.
        if self.taken == Some(trail.total_births) {
            self.source = Source::Trail;
            return;
        }
        let end = trail.births_at_or_before(now);
        let first = match self.taken {
            Some(last) if last <= trail.total_births => last,
            // The trail restarted with its actor.
            Some(_) => end,
            None => trail.births_at_or_before(now - f64::from(c.lifetime)),
        };
        for ordinal in first..end {
            // `end` rounds to the nearest birth. Do not lose one to the last bit of `now`.
            let Some(b) = trail.evaluate_birth(ordinal, now + 1e-6, c) else {
                continue;
            };
            out.push(Birth {
                ordinal,
                seconds: seconds - f64::from(b.age),
                position: Vec3::from_array(b.position),
                rotation: Quat::from_array(b.rotation),
                color: Vec3::from_array(b.color).extend(b.opacity),
                scale: b.scale,
            });
        }
        self.taken = Some(first.max(end));
        self.source = Source::Trail;
    }
    /// Births of a local emitter since the last call. `at` is the time on the trails' clock and
    /// `now` the presentation time, both in seconds. The first call is as in `from_trail`.
    fn from_rate(
        &mut self,
        log: Option<&RateLog>,
        rate: f32,
        c: &world::particles::Config,
        [at, now, last]: [f64; 3],
        mut birth: Birth,
        out: &mut Vec<Birth>,
    ) {
        let hz = f64::from(world::HZ);
        let own = authored(rate, now, c).filter(|_| log.is_none());
        let source = log.map_or(Source::Steady(rate), |_| Source::Log);
        let steady = |s: f64| c.window(rate, s).births;
        let count = |at: f64, s: f64| log.map_or_else(|| steady(s), |l| l.count(at * hz));
        let end = count(at, now);
        // A change of source counts afresh up to the last frame. A log takes over the ordinals of
        // the steady rate before it, and a birth on that very frame may round either way there.
        let first = match self.taken {
            Some(taken) if self.source == source => taken,
            Some(taken) => Some(count(self.at, last)).filter(|n| n.abs_diff(taken) > 1).unwrap_or(taken),
            None => count(at - f64::from(c.lifetime), now - f64::from(c.lifetime)),
        }
        .min(end);
        let scale = birth.scale;
        let mut push = |run: BirthRun, clock: f64| {
            for k in 0..run.count {
                birth.ordinal = run.first + k;
                birth.scale = run.scale;
                birth.seconds = now - (clock - (run.at + f64::from(k) * run.every)) / hz;
                out.push(birth);
            }
        };
        if let Some(log) = log {
            log.runs(first, end).for_each(|run| push(run, at * hz));
        } else if let Some((log, at)) = own {
            log.runs(first, end).for_each(|run| push(BirthRun { scale, ..run }, at));
        } else if first < end {
            let every = hz / f64::from(rate);
            push(
                BirthRun {
                    first,
                    count: end - first,
                    at: f64::from(c.start) * hz + f64::from(first) * every,
                    every,
                    scale,
                },
                now * hz,
            );
        }
        self.taken = Some(end);
        self.source = source;
    }
    /// Free the slots of particles that are gone at kernel time `t`.
    fn expire(&mut self, t: f64, life: f64) {
        // The last hundredth of a life is already invisible. It absorbs clock rounding.
        for q in [&mut self.live, &mut self.refused] {
            while q.front().is_some_and(|b| b + life * 0.99 <= t) {
                q.pop_front();
            }
        }
    }
    /// Give a birth at kernel time `t` a slot, or refuse it. Demand within capacity is always
    /// admitted. Beyond it, births are thinned evenly instead of filling and draining in waves.
    fn admit(&mut self, birth: Birth, t: f64, life: f64, capacity: u32) {
        let gap = life / f64::from(capacity);
        self.expire(t, life);
        let free = self.live.len() < capacity as usize;
        if self.live.len() + self.refused.len() >= capacity as usize {
            if !free || t < self.next {
                self.refuse(t);
                return;
            }
            self.next = self.next.max(t - gap) + gap;
        }
        self.place(birth, t, life, capacity);
    }
    fn refuse(&mut self, t: f64) {
        self.refused.push_back(t);
        self.dropped = self.dropped.wrapping_add(1);
    }
    fn place(&mut self, birth: Birth, t: f64, life: f64, capacity: u32) {
        self.live.push_back(t);
        self.until = Some(self.until.map_or(t + life, |u| u.max(t + life)));
        self.pending.push(Pending {
            slot: self.cursor,
            birth,
        });
        self.cursor = (self.cursor + 1) % capacity;
        self.admitted = self.admitted.wrapping_add(1);
    }
    /// The last prepared step was recorded, so its births now live on the GPU. A reset step also
    /// cleared every other slot.
    fn consumed(&mut self, reset: bool) {
        if reset {
            self.refused.clear();
            let old = self.live.len().saturating_sub(self.pending.len());
            self.live.drain(..old);
        }
        self.pending.clear();
        self.clear = false;
    }
    /// The actor was destroyed. Its particles go with it.
    fn end(&mut self, life: u32) {
        self.life = life;
        self.clear = true;
        self.live.clear();
        self.refused.clear();
        self.pending.clear();
        self.until = None;
    }
}

/// Shared explicit bind-group layout and compute pipelines for the stateful GPU
/// particle passes (`simulate_sub_particles` and `simulate_particles`).
pub struct StatefulPipelines {
    pub layout: w::BindGroupLayout,
    pub sub_step: w::ComputePipeline,
    pub main_step: w::ComputePipeline,
}
impl StatefulPipelines {
    pub fn new(d: &Device, module: &w::ShaderModule) -> Self {
        let storage = |binding: u32, read_only: bool| w::BindGroupLayoutEntry {
            binding,
            visibility: w::ShaderStages::COMPUTE,
            ty: w::BindingType::Buffer {
                ty: w::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let uniform = |binding: u32| w::BindGroupLayoutEntry {
            binding,
            visibility: w::ShaderStages::COMPUTE,
            ty: w::BindingType::Buffer {
                ty: w::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = d.create_bind_group_layout(&w::BindGroupLayoutDescriptor {
            label: Some("stateful particle simulation layout"),
            entries: &[
                uniform(0),
                storage(9, true),
                storage(2, false),
                storage(3, false),
                storage(5, true),
                storage(6, true),
                storage(7, false),
                w::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: w::ShaderStages::COMPUTE,
                    ty: w::BindingType::Texture {
                        sample_type: w::TextureSampleType::Depth,
                        view_dimension: w::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                uniform(10),
                storage(13, true),
                storage(27, true),
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&w::PipelineLayoutDescriptor {
            label: Some("stateful particle pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make = |entry: &'static str| {
            let pipeline_layout = pipeline_layout.clone();
            gpu::compute(d, module, entry.into(), move |d, module| d.create_compute_pipeline(&w::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            }))
        };
        Self {
            layout,
            sub_step: make("simulate_sub_particles"),
            main_step: make("simulate_particles"),
        }
    }
}

struct CachedStatefulBindings {
    depth: w::TextureView,
    acceleration: Buffer,
    water: Buffer,
    groups: [w::BindGroup; 2],
}

pub struct Simulation {
    sites: Vec<Site>,
    read_order: Vec<usize>,
    sheets: Sheets,
    packed: Vec<Block>,
    packed_trails: Vec<TrailSampleGpu>,
    blocks: Buffer,
    trails: Buffer,
    trail_capacity: usize,
    stats: Buffer,
    stateful_sites: Vec<StatefulSite>,
    packed_stateful: Vec<SimEmitterGpu>,
    /// Origin for the floor and attractor centres already in packed_stateful.
    packed_origin: Option<[u32; 3]>,
    sim_emitters_buf: Buffer,
    sim_params_buf: Buffer,
    state_ping: [Buffer; 2],
    stateful_cache: Shared<Option<CachedStatefulBindings>>,
    ping: AtomicUsize,
    primary_slots: u32,
    sub_offset: u32,
    sub_capacity: u32,
    stateful_sprite_capacity: u32,
    analytic_count: u32,
    stateful_count: u32,
    last_seconds: Option<f32>,
    /// Time of the stateful counters. Entering or resuming may reset last_seconds.
    reported_at: Option<f32>,
    /// Presentation time the GPU state has reached. `prepare` may run several times per step.
    stepped_seconds: f32,
    /// Simulated tick of the last prepared frame, and the game it belongs to.
    tick: u32,
    world: u32,
    /// Kernel time at `stepped_seconds`, and the step now prepared.
    clock: f64,
    step: f32,
    /// How far the origin of a streamed world has moved since the level opened: now, in the
    /// prepared step and in the last recorded one.
    origin: Vec3,
    origins: [Vec3; 2],
    reset_pending: AtomicBool,
    /// The prepared step was recorded, and whether it reset the state.
    recorded: AtomicU8,
    fresh: Vec<Birth>,
    born: Vec<ParticleStateGpu>,
    pub capacity: u32,
    pub count: u32,
    /// An emitter takes the scene's light, so the draw needs the lamps.
    pub scene_lit: bool,
    limits: world::ResolvedParticleBudgets,
    adapter_clamped: bool,
    seconds: f32,
    observed: Shared<Option<Value>>,
}
/// All stateful particles at one tick of a film.
pub struct Held {
    /// Births, and where the emitter was in the last step.
    sites: Vec<(Births, Option<Vec3>, Vec3)>,
    origins: [Vec3; 2],
    seconds: [f32; 2],
    tick: u32,
    clock: f64,
    step: f32,
    reset_pending: bool,
    recorded: Option<bool>,
    states: Buffer,
    stats: Buffer,
}
impl Held {
    pub fn bytes(&self) -> usize {
        (self.states.size() + self.stats.size()) as usize
    }
}
impl Simulation {
    pub fn new(d: &Device, p: &world::Project) -> Self {
        let limits = p.budgets().particles;
        let max_storage = d.limits().max_storage_buffer_binding_size as usize;
        let max_rows = (max_storage / std::mem::size_of::<Block>()).max(1);
        let max_trail_slots = (max_storage / std::mem::size_of::<TrailSampleGpu>()).max(1);
        let max_state_slots = (max_storage / std::mem::size_of::<ParticleStateGpu>()).max(1);
        let max_sub_pool: u32 = (limits.slots as usize)
            .min(max_state_slots / 2)
            .min(u32::MAX as usize) as u32;
        let mut analytic_capacity = 0u32;
        let mut rows = 0u32;
        let mut trail_slots = 0usize;
        let mut primary_slots = 0u32;
        let mut total_trail_history = 0u32;
        let mut sub_demand = 0u32;
        let mut stateful_sprite_primary = 0u32;
        let mut adapter_clamped = false;
        let mut sites = Vec::new();
        let mut stateful_sites = Vec::new();
        let mut sheets = SheetRows::default();

        for entity in &p.scene.entities {
            let Some(src) = entity.components.emitter.as_ref() else {
                continue;
            };
            let Some(config) = src.simulation.as_ref() else {
                continue;
            };
            let mount = Mount::new(p, entity);
            let matrix = scene::entity_matrix(p, entity);
            let position = matrix.w_axis.truncate();
            let seed = entity
                .id
                .bytes()
                .fold(config.seed, |n, c| world::mix(n ^ u32::from(c)));
            let mut site = Site {
                id: entity.id.clone(),
                source: src.clone(),
                mount,
                position,
                window: Window::default(),
                enabled: false,
                trail_samples: 0,
                seed,
                sheet: 0,
            };

            if config.uses_gpu_sim() {
                let ribbon_segments = config
                    .ribbon
                    .as_ref()
                    .filter(|r| r.enabled)
                    .map_or(0u32, |r| r.segments.clamp(1, 256));
                let sprite_slots = config.capacity.saturating_mul(ribbon_segments.max(1));
                let add_trail_hist = if ribbon_segments >= 2 {
                    config.capacity.saturating_mul(ribbon_segments + 1)
                } else {
                    0
                };
                let add_sub = config
                    .sub_emitter
                    .as_ref()
                    .filter(|s| s.burst_count > 0 && (s.on_collision || s.on_water))
                    .map_or(0u32, |s| {
                        config
                            .capacity
                            .saturating_mul(s.burst_count)
                            .max(64)
                            .min(limits.per_emitter.max(64))
                            .min(max_sub_pool)
                    });
                let next_state = primary_slots
                    .saturating_add(config.capacity)
                    .saturating_add(total_trail_history)
                    .saturating_add(add_trail_hist)
                    .saturating_add(sub_demand.saturating_add(add_sub).min(max_sub_pool));
                if (next_state as usize) > max_state_slots {
                    adapter_clamped = true;
                    continue;
                }
                site.sheet = sheets.add(config);
                // find_emitter_for_primary searches these starts in stateful_sites order.
                let first_primary = primary_slots;
                primary_slots = primary_slots.saturating_add(config.capacity);
                let first_trail_slot = total_trail_history;
                total_trail_history = total_trail_history.saturating_add(add_trail_hist);
                sub_demand = sub_demand.saturating_add(add_sub).min(max_sub_pool);
                stateful_sprite_primary = stateful_sprite_primary.saturating_add(sprite_slots);
                stateful_sites.push(StatefulSite {
                    site,
                    first_primary,
                    ribbon_segments,
                    first_trail_slot,
                    sprite_slots,
                    births: Births::default(),
                    at: position,
                    left: None,
                });
            } else {
                let add_rows = config.capacity.div_ceil(64);
                let trail = world::particles::MAX_TRAIL_SAMPLES;
                let c = &entity.components;
                let add_trails = if config.space == world::particles::Space::World {
                    trail
                } else if (!site.mount.direct
                    || c.driver.is_some()
                    || c.body.is_some()
                    || config.burst > 0)
                    && trail_slots.saturating_add(trail) <= max_trail_slots
                {
                    // An actor can change the rate of this local emitter, or a burst starts it.
                    trail
                } else {
                    0
                };
                if (rows.saturating_add(add_rows) as usize) > max_rows
                    || trail_slots.saturating_add(add_trails) > max_trail_slots
                {
                    adapter_clamped = true;
                    continue;
                }
                site.sheet = sheets.add(config);
                analytic_capacity = analytic_capacity.saturating_add(config.capacity);
                rows = rows.saturating_add(add_rows);
                trail_slots = trail_slots.saturating_add(add_trails);
                sites.push(site);
            }
        }

        let scene_lit = sites
            .iter()
            .chain(stateful_sites.iter().map(|s| &s.site))
            .any(|s| s.source.simulation.as_ref().is_some_and(|c| c.scene_light));
        let sub_offset = primary_slots;
        let sub_capacity = sub_demand;
        let ribbon_history_offset = sub_offset.saturating_add(sub_capacity);
        for s in &mut stateful_sites {
            if s.ribbon_segments >= 2 {
                s.first_trail_slot = s.first_trail_slot.saturating_add(ribbon_history_offset);
            }
        }
        let total_state_slots = ribbon_history_offset
            .saturating_add(total_trail_history)
            .max(1);
        let stateful_sprite_capacity = stateful_sprite_primary.saturating_add(sub_capacity);
        let capacity = analytic_capacity.saturating_add(stateful_sprite_capacity);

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
            STATS_BYTES as usize,
        );
        let sim_emitters_buf = gpu::empty(
            d,
            "stateful particle emitters",
            Usage::STORAGE | Usage::COPY_DST,
            stateful_sites.len().max(1) * std::mem::size_of::<SimEmitterGpu>(),
        );
        let sim_params_buf = gpu::empty(
            d,
            "stateful particle params",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<SimStepParamsGpu>(),
        );
        let state_bytes = total_state_slots as usize * std::mem::size_of::<ParticleStateGpu>();
        let state_ping = [
            gpu::empty(
                d,
                "stateful particles A",
                Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
                state_bytes,
            ),
            gpu::empty(
                d,
                "stateful particles B",
                Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC,
                state_bytes,
            ),
        ];

        Self {
            read_order: read_order(&sites, &stateful_sites),
            sites,
            sheets: Sheets::new(d, sheets),
            packed: Vec::with_capacity(rows as usize),
            packed_trails: Vec::with_capacity(trail_slots),
            blocks,
            trails,
            trail_capacity,
            stats,
            packed_stateful: stateful_sites.iter().map(SimEmitterGpu::configured).collect(),
            packed_origin: None,
            stateful_sites,
            sim_emitters_buf,
            sim_params_buf,
            state_ping,
            stateful_cache: Shared::default(),
            ping: AtomicUsize::new(0),
            primary_slots,
            sub_offset,
            sub_capacity,
            stateful_sprite_capacity,
            analytic_count: 0,
            stateful_count: 0,
            last_seconds: None,
            reported_at: None,
            stepped_seconds: 0.,
            origin: Vec3::ZERO,
            origins: [Vec3::ZERO; 2],
            tick: 0,
            world: 0,
            clock: 0.,
            step: 0.,
            reset_pending: AtomicBool::new(true),
            recorded: AtomicU8::new(0),
            fresh: Vec::new(),
            born: Vec::new(),
            capacity,
            count: 0,
            scene_lit,
            limits,
            adapter_clamped,
            seconds: 0.,
            observed: Shared::default(),
        }
    }
    /// Start over if `world` is not the game drawn so far: a loaded save or a replaced scene. The
    /// GPU state follows the game alone, so a camera cut or new render targets leave it as it is.
    /// `fresh` also starts over, for a film or a still that must not depend on earlier draws.
    /// Returns whether it did.
    pub fn enter(&mut self, world: u32, fresh: bool, origin: Vec3) -> bool {
        let start = self.world != world || fresh;
        if start {
            self.world = world;
            self.last_seconds = None;
        }
        self.origin = origin;
        start
    }
    /// Whether a picture shows more than the particles in flight, which can be flown to their age:
    /// a trail behind them, or what they left on impact.
    pub fn remembers(&self) -> bool {
        self.sub_capacity > 0 || self.stateful_sites.iter().any(|s| s.ribbon_segments >= 2)
    }
    /// Whether the step that was prepared last may hold a particle that can hit the scene. This
    /// follows from what `hold` keeps, so a resumed film has the same answer.
    pub fn collides(&self) -> bool {
        self.stateful_sites.iter().any(|s| {
            let c = s.site.source.simulation.as_ref().unwrap();
            // What a particle leaves on impact outlives it, and hits the scene too.
            let after = c.sub_emitter.as_ref().map_or(0., |v| f64::from(v.lifetime).max(0.05));
            // The card adds up its ages in single precision. The slack is far above the error.
            c.collide_scene.as_ref().is_some_and(|c| c.enabled) && s.births.until.is_some_and(|t| t + after + 0.05 > self.clock)
        })
    }
    /// Keep what the last recorded step left, for `resume`.
    pub fn hold(&self, d: &Device, e: &mut w::CommandEncoder) -> Held {
        let copy = |e: &mut w::CommandEncoder, b: &Buffer| {
            let to = gpu::empty(d, "held particles", Usage::COPY_SRC | Usage::COPY_DST, b.size() as usize);
            e.copy_buffer_to_buffer(b, 0, &to, 0, b.size());
            to
        };
        Held {
            sites: self.stateful_sites.iter().map(|s| (s.births.clone(), s.left, s.at)).collect(),
            origins: self.origins,
            seconds: [self.last_seconds.unwrap_or_default(), self.stepped_seconds],
            tick: self.tick,
            clock: self.clock,
            step: self.step,
            reset_pending: self.reset_pending.load(Ordering::Relaxed),
            recorded: decode_recorded(self.recorded.load(Ordering::Relaxed)),
            states: copy(e, &self.state_ping[self.ping.load(Ordering::Relaxed)]),
            stats: copy(e, &self.stats),
        }
    }
    /// Go on from there in `world`, whatever was drawn since, even if this is a new simulation of
    /// the same level. Submit `e` before the next `prepare`.
    pub fn resume(&mut self, world: u32, held: &Held, e: &mut w::CommandEncoder) {
        self.world = world;
        for (site, (births, left, at)) in self.stateful_sites.iter_mut().zip(&held.sites) {
            site.births.clone_from(births);
            site.left = *left;
            site.at = *at;
        }
        self.origins = held.origins;
        self.last_seconds = Some(held.seconds[0]);
        self.stepped_seconds = held.seconds[1];
        self.tick = held.tick;
        self.clock = held.clock;
        self.step = held.step;
        self.reset_pending.store(held.reset_pending, Ordering::Relaxed);
        self.recorded
            .store(encode_recorded(held.recorded), Ordering::Relaxed);
        e.copy_buffer_to_buffer(
            &held.states,
            0,
            &self.state_ping[self.ping.load(Ordering::Relaxed)],
            0,
            held.states.size(),
        );
        e.copy_buffer_to_buffer(&held.stats, 0, &self.stats, 0, held.stats.size());
    }
    pub fn has_stateful(&self) -> bool {
        self.primary_slots > 0
    }
    /// Give every sheet the material layer of its surface.
    pub fn place_sheets(&mut self, slot: &dyn Fn(&str) -> Option<u32>) {
        for (row, surface) in self.sheets.rows.iter_mut().zip(&self.sheets.surfaces) {
            row.ids[0] = slot(surface).map_or(0, |n| n + 1);
        }
    }
    /// Material layers that the sheets show.
    pub fn sheet_layers(&self) -> Vec<u32> {
        self.sheets.rows.iter().filter_map(|row| row.ids[0].checked_sub(1)).collect()
    }
    pub fn has_sheets(&self) -> bool {
        !self.sheets.rows.is_empty()
    }
    /// The sheets, and the order of the particles that play one.
    pub(crate) fn sheet_order(&self) -> [&Buffer; 2] {
        [&self.sheets.table, &self.sheets.ranks]
    }
    pub fn sheet_table(&self) -> &Buffer {
        &self.sheets.table
    }
    /// Sort the particles that play a sheet, after both kernels have written them.
    pub(crate) fn record_order(
        &self,
        d: &Device,
        pass: &mut w::ComputePass<'_>,
        passes: &OrderPipelines,
        uniform: &Buffer,
        sprites: &Buffer,
        drawn: &Drawn,
    ) {
        self.sheets.sort(d, pass, passes, uniform, sprites, drawn);
    }
    pub fn bytes(&self) -> usize {
        (self.blocks.size()
            + self.trails.size()
            + self.stats.size()
            + self.sim_emitters_buf.size()
            + self.sim_params_buf.size()
            + self.sheets.bytes()
            + self.state_ping[0].size()
            + self.state_ping[1].size()) as usize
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
                buf(9, &self.sheets.table),
                buf(27, water),
            ],
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn build_stateful_groups(
        &self,
        d: &Device,
        pipelines: &StatefulPipelines,
        uniform: &Buffer,
        dst: &Buffer,
        acceleration: &Buffer,
        depth_view: &w::TextureView,
        water: &Buffer,
    ) -> [w::BindGroup; 2] {
        use gpu::{buf, tex};
        std::array::from_fn(|p| {
            d.create_bind_group(&w::BindGroupDescriptor {
                label: Some("stateful particle simulation"),
                layout: &pipelines.layout,
                entries: &[
                    buf(0, uniform),
                    buf(2, dst),
                    buf(3, &self.stats),
                    buf(5, &self.sim_emitters_buf),
                    buf(6, &self.state_ping[p]),
                    buf(7, &self.state_ping[1 - p]),
                    tex(8, depth_view),
                    buf(9, &self.sheets.table),
                    buf(10, &self.sim_params_buf),
                    buf(13, acceleration),
                    buf(27, water),
                ],
            })
        })
    }
    pub fn prepare(
        &mut self,
        q: &dyn render::post::Mail,
        state: &world::State,
        seconds: f32,
        alpha: f32,
        enabled: bool,
        offset: u32,
    ) {
        self.prepare_with_depth_flag(q, state, seconds, alpha, enabled, offset, true);
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_with_depth_flag(
        &mut self,
        q: &dyn render::post::Mail,
        state: &world::State,
        seconds: f32,
        alpha: f32,
        enabled: bool,
        offset: u32,
        depth_valid: bool,
    ) {
        self.analytic_count = 0;
        self.stateful_count = 0;
        self.count = 0;
        let clamped_seconds = seconds.clamp(0., 86400.);
        self.seconds = clamped_seconds;
        self.packed.clear();
        self.packed_trails.clear();
        self.sheets.begin();

        // Settle the preceding clock here, and each emitter when preparing
        // it below. Only the clear flag affects the intervening pose lookup.
        let mut time_reset = false;
        let mut recorded = None;
        if !self.stateful_sites.is_empty() {
            recorded = decode_recorded(self.recorded.swap(0, Ordering::Relaxed));
            if recorded.is_some() {
                self.clock += f64::from(self.step);
                self.stepped_seconds = self.last_seconds.unwrap_or(clamped_seconds);
                self.origins[1] = self.origins[0];
            }
            time_reset = self.last_seconds.is_none_or(|last| {
                !(-PAUSE_SLIP..=1.0).contains(&(clamped_seconds - last))
                    || clamped_seconds - self.stepped_seconds > 1.0
                    || state.tick < self.tick
            });
            self.tick = state.tick;
            if time_reset {
                // Nothing of what was drawn before may show.
                recorded = None;
                self.reset_pending.store(true, Ordering::Relaxed);
                self.clock = 0.;
                self.stepped_seconds = clamped_seconds;
                for s in &mut self.stateful_sites {
                    s.births = Births::default();
                    s.left = None;
                }
                self.origins = [self.origin; 2];
            }
        }
        let do_reset = !self.stateful_sites.is_empty() && self.reset_pending.load(Ordering::Relaxed);
        let rows = inputs(state, alpha, &self.sites, &self.stateful_sites, &self.read_order, do_reset, recorded.is_some());
        let trail_time = world::particles::trail_seconds(state.tick, alpha);
        // 1. Stateless analytic emitters.
        for (i, site) in self.sites.iter_mut().enumerate() {
            let row = rows.get(i).copied().unwrap_or_default();
            if site.dormant(row, enabled, trail_time) {
                continue;
            }
            let (pos, color, opacity, scale) = site.appearance(state, alpha, enabled, row);
            let c = site.source.simulation.as_ref().unwrap();
            site.trail_samples = 0;
            let (w, trail_header) = if let Some(trail) = row.trail {
                let now = trail_time;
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
                self.packed_trails.extend(trail.samples.iter().map(|s| {
                    let rel_t = (f64::from(s.tick) / f64::from(world::HZ) - now) as f32;
                    TrailSampleGpu {
                        pos_time: [s.position[0], s.position[1], s.position[2], rel_t],
                        rot: s.rotation,
                        color: [s.color[0], s.color[1], s.color[2], s.opacity],
                        counts: [s.births, s.scale.size.to_bits(), s.scale.speed.to_bits(), 0],
                    }
                }));
                (w, [first_sample, sample_count, 0, 0])
            } else if let Some((log, at)) = state
                .play
                .as_ref()
                .and_then(|g| g.emission.rates(&site.id))
                .map(|log| {
                    (Cow::Borrowed(log), trail_time * f64::from(world::HZ))
                })
                .or_else(|| authored(site.source.rate, f64::from(self.seconds), c))
                .filter(|_| {
                    self.packed_trails.len() + world::particles::MAX_TRAIL_SAMPLES
                        <= self.trail_capacity
                })
            {
                let hz = f64::from(world::HZ);
                let w = log.window(at, c);
                site.window = w;
                if !site.enabled || w.active == 0 {
                    continue;
                }
                // The kernel spaces births evenly between two samples. Every sample sits at the
                // emitter, because local particles follow it.
                let first_sample = self.packed_trails.len() as u32;
                for run in log.runs(w.births - w.requested, w.births) {
                    let from = run.at - 0.5 * run.every;
                    for n in [0, run.count] {
                        let time = from + f64::from(n) * run.every;
                        self.packed_trails.push(TrailSampleGpu {
                            pos_time: pos.extend(((time - at) / hz) as f32).to_array(),
                            rot: Quat::IDENTITY.to_array(),
                            color: color.extend(opacity).to_array(),
                            counts: [
                                run.first + n,
                                run.scale.size.to_bits(),
                                run.scale.speed.to_bits(),
                                0,
                            ],
                        });
                    }
                }
                let sample_count = self.packed_trails.len() as u32 - first_sample;
                site.trail_samples = sample_count as usize;
                (w, [first_sample, sample_count, 0, 0])
            } else {
                let w = c.window(site.source.rate, f64::from(self.seconds));
                site.window = w;
                if !site.enabled || w.active == 0 {
                    continue;
                }
                (w, [0, 0, 0, 0])
            };
            // Births on a trail carry their own scale.
            let Scale { size, speed } = if trail_header[1] > 0 { Scale::default() } else { scale };
            let kind = sprite_kind(&site.source, c) | site.sheet;
            let floor = c.collision.as_ref().and_then(|v| v.floor).map(|y| y + self.origin.y);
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
                    indices: [
                        w.first + k,
                        w.admitted,
                        w.births,
                        offset + self.analytic_count + k,
                    ],
                    schedule: [w.period, w.slots, site.seed, kind],
                    trail: [
                        trail_header[0],
                        trail_header[1],
                        c.size_spread.to_bits(),
                        (c.outward * speed).to_bits(),
                    ],
                    origin: pos.extend(sec_per_birth),
                    volume: (Vec3::from_array(c.volume) * size).extend(w.phase),
                    velocity: (Vec3::from_array(c.velocity) * speed).extend(c.lifetime),
                    spread: (Vec3::from_array(c.spread) * speed).extend(c.drag),
                    acceleration: Vec3::from_array(c.acceleration).extend(c.wind),
                    color: color.extend(opacity),
                    size: vec4(c.radius[0] * size, c.radius[1] * size, c.aspect, c.spin),
                    response: vec4(
                        floor.unwrap_or(0.),
                        bounce,
                        c.rain,
                        if water { 1. } else { 0. },
                    ),
                };
                self.packed.push(block);
            }
            self.sheets.include(site.sheet, w.active);
            self.analytic_count += w.active;
        }
        if self.analytic_count > 0 {
            q.write_late(&self.blocks, 0, bytemuck::cast_slice(&self.packed));
            if !self.packed_trails.is_empty() {
                q.write_late(&self.trails, 0, bytemuck::cast_slice(&self.packed_trails));
            }
        }

        // 2. Opt-in stateful ping-pong GPU compute emitters.
        if !self.stateful_sites.is_empty() {
            // The last call placed the births that wait for a step. The last step placed the rest.
            let waited = self.origin - self.origins[0];
            self.origins[0] = self.origin;
            let shift = self.origin - self.origins[1];
            // Time only moves forward here, so the fraction given up by a pause is not spent twice.
            let last = self
                .last_seconds
                .filter(|_| !time_reset)
                .unwrap_or(clamped_seconds);
            let now = clamped_seconds.max(last);
            self.last_seconds = Some(now);
            self.reported_at = Some(now);
            if !enabled {
                // Nothing steps while effects are off. The particles wait where they are.
                self.stepped_seconds = now;
            }
            let elapsed = now - self.stepped_seconds;
            let dt = elapsed.min(MAX_STEP);
            self.step = dt;
            // A hitch longer than one step squeezes its births into the step that shows them.
            let squeeze = f64::from(if elapsed > dt { dt / elapsed } else { 1. });
            let kernel_now = self.clock + f64::from(dt);
            let mut fresh = std::mem::take(&mut self.fresh);
            let mut running_sprite = offset.saturating_add(self.analytic_count);
            let origin_bits = self.origin.to_array().map(f32::to_bits);
            let changed_origin = (self.packed_origin != Some(origin_bits)).then_some(self.origin);
            self.packed_origin = Some(origin_bits);
            for (i, s) in self.stateful_sites.iter_mut().enumerate() {
                if let Some(reset) = recorded {
                    s.births.consumed(reset);
                    s.left = Some(s.at);
                }
                let row = rows.get(self.sites.len() + i).copied().unwrap_or_default();
                let (pos, color, opacity, scale) = s.appearance(state, alpha, enabled, row);
                let c = s.site.source.simulation.as_ref().unwrap();
                s.at = pos;
                let local = c.space == world::particles::Space::Local;
                let carry = if local { pos - s.left.unwrap_or(pos) } else { shift };
                // Even quiet sites retain their sprite slots in the same
                // order. Keep diagnostics, shifts and kernel parameters live.
                let mut finish = |s: &mut StatefulSite, first: u32| {
                    let births = &s.births;
                    let live = births.live.len() as u32;
                    let refused = births.refused.len() as u32;
                    let total = births.taken.unwrap_or(0);
                    s.site.window = Window {
                        first: births.admitted.saturating_sub(live),
                        active: live,
                        requested: live + refused,
                        births: total,
                        admitted: births.admitted,
                        dropped: births.dropped,
                        ..Window::default()
                    };
                    if enabled {
                        self.sheets.include(s.site.sheet, s.sprite_slots);
                    }
                    self.packed_stateful[i].update(s, first, changed_origin, carry);
                    first.saturating_add(s.sprite_slots)
                };
                let births = &mut s.births;
                if births.caught_up(row, trail_time) {
                    births.expire(kernel_now, f64::from(c.lifetime));
                    running_sprite = finish(s, running_sprite);
                    continue;
                }
                for p in &mut births.pending {
                    p.birth.position += waited;
                }
                let first = births.taken.is_none();
                fresh.clear();
                if births.life != row.life {
                    births.end(row.life);
                }
                let at = trail_time;
                if let Some(trail) = row.trail {
                    births.from_trail(trail, c, at, f64::from(now), &mut fresh);
                } else {
                    births.from_rate(
                        state.play.as_ref().and_then(|g| g.emission.rates(&s.site.id)),
                        s.site.source.rate.max(0.),
                        c,
                        [at, f64::from(now), f64::from(last)],
                        Birth {
                            ordinal: 0,
                            seconds: 0.,
                            position: pos,
                            rotation: Quat::IDENTITY,
                            color: color.extend(opacity),
                            scale,
                        },
                        &mut fresh,
                    );
                }
                births.at = at;
                if first && !enabled {
                    births.taken = None;
                }
                let life = f64::from(c.lifetime);
                let age = |b: &Birth| ((f64::from(now) - b.seconds) * squeeze).max(0.);
                if enabled {
                    let (n, room) = (fresh.len(), c.capacity as usize);
                    for (i, b) in fresh.iter().enumerate() {
                        let t = kernel_now - age(b);
                        if !first {
                            births.admit(*b, t, life, c.capacity);
                        } else if n <= room || (i + 1) * room / n > i * room / n {
                            births.place(*b, t, life, c.capacity);
                        } else {
                            births.refuse(t);
                        }
                    }
                }
                births.expire(kernel_now, life);
                // Fill the slots the next step reads. Repeating this before that step only
                // refreshes their ages.
                let em_idx = i as u32;
                self.born.clear();
                self.born.extend(births.pending.iter().map(|p| {
                    let b = &p.birth;
                    let origin = if local { pos } else { b.position };
                    // Same draws as `emit_particles`: volume, then velocity, both in emitter space.
                    let seed = world::mix(b.ordinal ^ s.site.seed);
                    let (place, away) = birth_draw(noise3(seed), c.outward);
                    let at = origin + b.rotation * (place * Vec3::from_array(c.volume) * b.scale.size);
                    let velocity = b.rotation
                        * (Vec3::from_array(c.velocity)
                            + away
                            + noise3(seed.wrapping_add(3)) * Vec3::from_array(c.spread))
                        * b.scale.speed;
                    // Same draw as `size_draw`.
                    let size = b.scale.size * (1. + c.size_spread * noise3(seed.wrapping_add(9)).x);
                    ParticleStateGpu {
                        pos_age: at.extend(age(b) as f32).to_array(),
                        vel_life: velocity.extend(size).to_array(),
                        color_alpha: b.color.to_array(),
                        meta: [em_idx, seed, PARTICLE_FLAG_BORN, p.slot],
                        prev_pos_size: at.extend(c.radius[0] * size).to_array(),
                    }
                }));
                for run in self.born.chunk_by(|a, b| a.meta[3] + 1 == b.meta[3]) {
                    let slot = u64::from(s.first_primary + run[0].meta[3]);
                    q.write_late(
                        &self.state_ping[self.ping.load(Ordering::Relaxed)],
                        slot * std::mem::size_of::<ParticleStateGpu>() as u64,
                        bytemuck::cast_slice(run),
                    );
                }
                running_sprite = finish(s, running_sprite);
            }
            self.fresh = fresh;
            let sub_sprite_base = running_sprite;
            let params = SimStepParamsGpu {
                dt_time: [
                    dt,
                    clamped_seconds,
                    if depth_valid { 1.0 } else { 0.0 },
                    (kernel_now * f64::from(world::HZ) - ribbon_points(kernel_now) + 1.).min(1.) as f32,
                ],
                counts: [
                    self.primary_slots,
                    self.sub_offset,
                    self.sub_capacity,
                    u32::from(do_reset),
                ],
                layout: [
                    sub_sprite_base,
                    self.packed_stateful.len() as u32,
                    0,
                    (ribbon_points(kernel_now) - ribbon_points(self.clock)) as u32,
                ],
                shift: shift.extend(0.).to_array(),
            };
            q.write_late(
                &self.sim_emitters_buf,
                0,
                bytemuck::cast_slice(&self.packed_stateful),
            );
            q.write_late(&self.sim_params_buf, 0, bytemuck::bytes_of(&params));
            if enabled {
                self.stateful_count = self.stateful_sprite_capacity;
            }
        }
        self.count = self.analytic_count.saturating_add(self.stateful_count);
        self.sheets.places = offset + self.count;
        self.sheets.write(q);
    }
    fn drops(&self) -> u64 {
        self.sites
            .iter()
            .map(|s| u64::from(s.window.dropped))
            .chain(
                self.stateful_sites
                    .iter()
                    .map(|s| u64::from(s.site.window.dropped)),
            )
            .sum()
    }
    fn schedule_readback(&self, d: &Device, e: &mut w::CommandEncoder, frame: u32, offline: bool) {
        if offline || !frame.is_multiple_of(16) && frame != 1 {
            return;
        }
        let read = gpu::empty(
            d,
            "particle observation",
            Usage::COPY_DST | Usage::MAP_READ,
            STATS_BYTES as usize,
        );
        e.copy_buffer_to_buffer(&self.stats, 0, &read, 0, STATS_BYTES);
        let observed = self.observed.clone();
        let (seconds, expected, modeled_drops) = (self.seconds, self.count, self.drops());
        let reader = read.clone();
        e.map_buffer_on_submit(&read, w::MapMode::Read, .., move |ok| {
            if ok.is_err() {
                return;
            }
            let Ok(bytes) = reader.slice(..).get_mapped_range() else {
                return;
            };
            let u = |i: usize| u32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap());
            let mut slot = observed.borrow_mut();
            if slot
                .as_ref()
                .and_then(|v| v["frame"].as_u64())
                .unwrap_or_default()
                < u64::from(frame)
            {
                *slot = Some(json!({
                    "source": "WebGPU storage counters",
                    "frame": frame,
                    "seconds": seconds,
                    "evaluated": u(0),
                    "floorContact": u(1),
                    "submerged": u(2),
                    "inFrustum": u(3),
                    "sceneHit": u(4),
                    "subSpawned": u(5),
                    "scope": "Particle centers and radii before opaque depth testing",
                    "modeled": {"submitted": expected, "drops": modeled_drops}
                }));
            }
            drop(bytes);
            reader.unmap();
        });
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
        if self.analytic_count == 0 {
            return;
        }
        e.clear_buffer(&self.stats, 0, Some(STATS_PER_FRAME_CLEAR_BYTES));
        gpu::dispatch(
            e,
            "particle simulation",
            kernel,
            bindings,
            self.packed.len() as u32,
            1,
            clock.map(|c| c.compute(15)),
        );
        if !self.has_stateful() {
            self.schedule_readback(d, e, frame, offline);
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn record_stateful(
        &self,
        d: &Device,
        e: &mut w::CommandEncoder,
        pipelines: &StatefulPipelines,
        uniform: &Buffer,
        dst: &Buffer,
        acceleration: &Buffer,
        depth_view: &w::TextureView,
        water: &Buffer,
        clock: Option<&Timer>,
        frame: u32,
        offline: bool,
        advance: bool,
    ) {
        if !advance || self.stateful_count == 0 || self.primary_slots == 0 {
            return;
        }
        let full_reset = self.reset_pending.load(Ordering::Relaxed);
        if self.analytic_count == 0 {
            let clear_len = if full_reset {
                STATS_BYTES
            } else {
                STATS_PER_FRAME_CLEAR_BYTES
            };
            e.clear_buffer(&self.stats, 0, Some(clear_len));
        } else if full_reset {
            e.clear_buffer(&self.stats, STATS_PER_FRAME_CLEAR_BYTES, Some(8));
        }

        let mut cache = self.stateful_cache.borrow_mut();
        if cache
            .as_ref()
            .is_none_or(|c| c.depth != *depth_view || c.acceleration != *acceleration || c.water != *water)
        {
            let groups = self.build_stateful_groups(
                d,
                pipelines,
                uniform,
                dst,
                acceleration,
                depth_view,
                water,
            );
            *cache = Some(CachedStatefulBindings {
                depth: depth_view.clone(),
                acceleration: acceleration.clone(),
                water: water.clone(),
                groups,
            });
        }
        let p = self.ping.load(Ordering::Relaxed);
        let bg = &cache.as_ref().unwrap().groups[p];

        if self.sub_capacity > 0 {
            gpu::dispatch(
                e,
                "stateful sub-particle simulation",
                &pipelines.sub_step,
                bg,
                self.sub_capacity.div_ceil(64),
                1,
                None,
            );
        }
        let timer_write = if self.analytic_count == 0 {
            clock.map(|c| c.compute(15))
        } else {
            None
        };
        gpu::dispatch(
            e,
            "stateful particle simulation",
            &pipelines.main_step,
            bg,
            self.primary_slots.div_ceil(64),
            1,
            timer_write,
        );
        self.ping.store(1 - p, Ordering::Relaxed);
        self.reset_pending.store(false, Ordering::Relaxed);
        self.recorded
            .store(encode_recorded(Some(full_reset)), Ordering::Relaxed);
        self.schedule_readback(d, e, frame, offline);
    }
    #[cfg(test)]
    pub fn report(&self, clock: Option<&Timer>) -> Value {
        self.report_limited(clock, usize::MAX)
    }
    pub fn report_limited(&self, clock: Option<&Timer>, limit: usize) -> Value {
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
            .chain(self.stateful_sites.iter().map(|s| {
                let mut v = s.reported_window(self.reported_at).report(
                    &s.site.id,
                    &s.site.source,
                    s.site.source.simulation.as_ref().unwrap(),
                );
                v["enabled"] = json!(s.site.enabled);
                v["stateful"] = json!(true);
                v["ribbonSegments"] = json!(s.ribbon_segments);
                v
            }))
            .take(limit)
            .collect::<Vec<_>>();
        let omitted = self.sites.len() + self.stateful_sites.len() - sources.len();
        let mut report = json!({
            "enabled": true,
            "seconds": self.seconds,
            "capacity": self.capacity,
            "emitters": self.sites.len() + self.stateful_sites.len(),
            "statefulEmitters": self.stateful_sites.len(),
            "subPoolCapacity": self.sub_capacity,
            "sheets": self.sheets.rows.len(),
            "limits": self.limits,
            "adapterClamped": self.adapter_clamped,
            "descriptorBytes": self.bytes(),
            "modeled": {"submitted": self.count, "drops": self.drops(), "sources": sources},
            "observation": self.observed.borrow().clone().unwrap_or_else(|| json!({"reason":"Awaiting a completed real-time readback"})),
            "timing": timing
        });
        if omitted != 0 {
            report["modeled"]["omittedSources"] = json!(omitted);
        }
        report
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

    fn gpu() -> Option<(Device, w::Queue)> {
        card_turn::take();
        let instance = w::Instance::new(w::InstanceDescriptor::new_without_display_handle_from_env());
        let options = w::RequestAdapterOptions { power_preference: w::PowerPreference::HighPerformance, ..Default::default() };
        let adapter = match wait(None, instance.request_adapter(&options)) {
            Ok(adapter) => adapter,
            Err(e) => {
                crate::tests::without_gpu(e);
                return None;
            }
        };
        let desc = w::DeviceDescriptor { label: Some("emission test device"), ..Default::default() };
        let opened = wait(None, render::broken_off::request_device(&adapter, &desc));
        Some(opened.unwrap_or_else(|e| panic!("the graphics card did not open: {e}")))
    }

    fn read_buf<T: Pod>(d: &Device, q: &w::Queue, src: &Buffer, count: usize) -> Vec<T> {
        let bytes = (count * std::mem::size_of::<T>()) as u64;
        let staging = gpu::empty(
            d,
            "test readback",
            Usage::COPY_DST | Usage::MAP_READ,
            bytes as usize,
        );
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
    fn prepared_emitter_preserves_layout_across_frames_and_origin_changes() {
        let project = world::fixtures::example();
        let mut s = StatefulSite {
            site: Site {
                id: "test".into(),
                source: world::Emitter {
                    kind: "embers".into(), color: "#ee8822".into(), rate: 5.,
                    simulation: Some(world::particles::Config {
                        capacity: 8, gpu_sim: true,
                        collision: Some(world::particles::Collision {
                            floor: Some(3.), restitution: 0.5, ..Default::default()
                        }),
                        attractor: Some(world::particles::Attractor {
                            local: false, center: [4., 5., 6.], ..Default::default()
                        }),
                        ..Default::default()
                    }),
                },
                mount: Mount::new(&project, &project.scene.entities[0]),
                position: Vec3::ZERO, seed: 99, sheet: 0, window: Window::default(),
                enabled: false, trail_samples: 0,
            },
            first_primary: 7, ribbon_segments: 0, first_trail_slot: 40, sprite_slots: 8,
            births: Births::default(), at: Vec3::ZERO, left: None,
        };
        let mut row = SimEmitterGpu::configured(&s);
        let immutable = row.slot_info;
        for (n, bits) in [SIM_FLAG_ENABLED, SIM_FLAG_CLEAR, 0].into_iter().enumerate() {
            s.site.enabled = bits & SIM_FLAG_ENABLED != 0;
            s.births.clear = bits & SIM_FLAG_CLEAR != 0;
            let origin = Vec3::splat(n as f32 * 10.);
            s.at = origin + Vec3::X;
            row.update(&s, n as u32, Some(origin), -origin);
            let before = bytemuck::bytes_of(&row).to_vec();
            row.update(&s, n as u32, None, -origin);
            assert_eq!(bytemuck::bytes_of(&row), before.as_slice());
            assert_eq!(row.slot_info, immutable);
            assert_eq!(row.ribbon_info, [0, n as u32, 40, SIM_FLAG_FLOOR | bits]);
            assert_eq!(row.origin_life[..3], s.at.to_array());
            assert_eq!(row.turb_floor[3], 3. + origin.y);
            assert_eq!(row.attr_pos[..3], (vec3(4., 5., 6.) + origin).to_array());
            assert_eq!(row.carry, (-origin).extend(0.).to_array());
        }
    }

    #[test]
    fn primary_slot_search_matches_contiguous_ranges() {
        // Mirror emission.wgsl on CPU for singletons, partial workgroups and large
        // non-power-of-two tables. The GPU test below checks the actual slot metadata.
        for count in [1usize, 2, 3, 63, 64, 65, 812, 1536] {
            let mut starts = Vec::new();
            let mut end = 0;
            for i in 0..count {
                starts.push(end);
                end += [1, 63, 64, 65, 156, 257][i % 6];
            }
            for (owner, &start) in starts.iter().enumerate() {
                for slot in start..starts.get(owner + 1).copied().unwrap_or(end) {
                    let (mut low, mut high) = (0, count);
                    let mut probes = 0;
                    while high - low > 1 {
                        let middle = (low + high) / 2;
                        if starts[middle] <= slot {
                            low = middle;
                        } else {
                            high = middle;
                        }
                        probes += 1;
                    }
                    assert_eq!(low, owner, "slot {slot} in {count} emitters");
                    assert!(probes <= count.next_power_of_two().ilog2());
                }
            }
        }
    }

    #[test]
    fn ordered_emitter_reads_match_hidden_disabled_and_mounted_actors() {
        let project = world::fixtures::example();
        let rules = world::cook_rules(&project.scripts["game"]).unwrap();
        let mut run = world::Run::new(&project, &rules, 119, 0).unwrap();
        let mut sites = ["z", "mounted", "a"].map(|id| {
            let mut entity = project.scene.entities[0].clone();
            entity.id = id.into();
            entity.parent = (id == "mounted").then(|| "camera".into());
            let space = if id == "a" { world::particles::Space::Local } else { world::particles::Space::World };
            Site {
                id: id.into(),
                source: world::Emitter {
                    kind: "smoke".into(), color: "#ffffff".into(), rate: 5.,
                    simulation: Some(world::particles::Config { space, opacity: 0.75, ..Default::default() }),
                },
                mount: Mount::new(&project, &entity),
                position: Vec3::ZERO, seed: 0, sheet: 0, window: Window::default(),
                enabled: false, trail_samples: 0,
            }
        });
        let order = read_order(&sites, &[]);
        assert_eq!(order, [2, 1, 0]);
        let game = run.state.play.as_mut().unwrap();
        for (n, id) in ["z", "camera", "a"].into_iter().enumerate() {
            let pose = world::Presentation {
                translation: [4. + n as f32; 3], visible: id != "z",
                tint: [0.25, 0.5, 0.75], emission: 2., opacity: 0.5,
                emitter: Some(world::illumination::Emission {
                    color: "#aa3388".into(), rate: 20. + n as f32, size: 3., speed: 2.,
                }),
                ..Default::default()
            };
            game.poses.insert(id.into(), pose);
        }
        let body = world::Body { enabled: false, ..Default::default() };
        game.physics.insert("a", &body, [0.; 3], Quat::IDENTITY.to_array()).unwrap();
        for (n, site) in sites.iter().enumerate() {
            game.emitter_trails.insert(site.id.clone(), EmitterTrail { total_births: n as u32, ..Default::default() });
        }
        // Exercise both a dense sweep and sparse lookups through unrelated actors.
        for padding in [0, 40] {
            let game = run.state.play.as_mut().unwrap();
            for n in 0..padding {
                let id = format!("filler-{n}");
                game.physics.insert(&id, &body, [0.; 3], Quat::IDENTITY.to_array()).unwrap();
                game.poses.insert(id, world::Presentation::default());
            }
            game.previous.follow(&game.poses);
            game.previous.insert("z".into(), world::Presentation { visible: false, ..Default::default() });
            for alpha in [-0.5, 0.25, 1., 1.5] {
                let rows = inputs(&run.state, alpha, &sites, &[], &order, true, false);
                for (i, site) in sites.iter_mut().enumerate() {
                    let (pos, color, opacity, scale) = site.appearance(&run.state, alpha, true, rows[i]);
                    let p = run.state.presentation(&site.mount.root, alpha).unwrap();
                    let expected = if site.mount.direct { Vec3::from_array(p.translation) } else { site.mount.model(&p).w_axis.truncate() };
                    assert_eq!(pos, expected);
                    assert_eq!(site.enabled, p.visible);
                    assert_eq!(opacity, 0.75 * p.opacity);
                    let e = p.emitter.filter(|_| site.mount.direct);
                    assert_eq!(site.source.rate, e.as_ref().map_or(5., |e| e.rate));
                    assert_eq!(scale, e.as_ref().map_or(Scale::default(), |e| Scale { size: e.size, speed: e.speed }));
                    let rgb = e.as_ref().map_or("#ffffff", |e| e.color.as_str());
                    assert_eq!(color, linear(to_rgb(rgb)) * (Vec3::from_array(p.tint) * p.emission));
                    assert_eq!(rows[i].trail.map(|t| t.total_births), (site.id != "a").then_some(i as u32));
                }
            }
        }
    }

    #[test]
    fn an_idle_kernel_must_not_skip_a_pending_upload_or_a_new_life() {
        let c = world::particles::Config { space: world::particles::Space::World, gpu_sim: true, ..Default::default() };
        let mut trail = EmitterTrail::default();
        let q = Quat::IDENTITY.to_array();
        trail.record(1, [1.; 3], q, [1.; 3], q, 60., Scale::default(), [1.; 3], 1., true, &c);
        let row = Inputs { trail: Some(&trail), ..Default::default() };
        let mut b = Births::default();
        assert!(!b.caught_up(row, 1.));
        let mut fresh = Vec::new();
        b.from_trail(&trail, &c, 1. / 60., 1. / 60., &mut fresh);
        assert_eq!(fresh.len(), 1);
        b.place(fresh[0], 0., 1., c.capacity);
        assert!(!b.caught_up(row, 2.));
        b.consumed(false);
        assert!(b.caught_up(row, 3.));
        assert_eq!(b.at, 3.);
        assert_eq!(b.live.len(), 1);
        assert!(!b.caught_up(Inputs { life: 1, ..row }, 4.));
        assert!(!b.caught_up(Inputs::default(), 4.));
        b.end(1);
        assert!(!b.caught_up(Inputs { life: 1, ..row }, 5.));
        b.consumed(false);
        trail.record(2, [1.; 3], q, [1.; 3], q, 60., Scale::default(), [1.; 3], 1., true, &c);
        assert!(!b.caught_up(Inputs { trail: Some(&trail), life: 1, ..Default::default() }, 6.));
    }

    #[test]
    fn a_caught_up_trail_still_sees_the_next_pulse() {
        let c = world::particles::Config {
            space: world::particles::Space::World, gpu_sim: true,
            lifetime: 2., capacity: 12, ..Default::default()
        };
        let mut trail = EmitterTrail::default();
        let mut births = Births::default();
        let mut out = Vec::new();
        let q = Quat::IDENTITY.to_array();
        for tick in 1..=8 {
            let rate = if tick == 6 { world::HZ as f32 * 2. } else { 0. };
            trail.record(tick, [1.; 3], q, [1.; 3], q, rate, Scale::default(), [1.; 3], 1., true, &c);
            let t = f64::from(tick) / f64::from(world::HZ);
            births.from_trail(&trail, &c, t, t, &mut out);
            assert_eq!(births.taken, Some(trail.births_at_or_before(t)));
            let n = out.len();
            births.from_trail(&trail, &c, t, t, &mut out);
            assert_eq!(out.len(), n);
        }
        assert_eq!(out.iter().map(|b| b.ordinal).collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn empty_analytic_span_preserves_the_hidden_emitters_overrides() {
        let project = world::fixtures::example();
        let mut entity = project.scene.entities[0].clone();
        entity.id = "moving".into();
        entity.parent = None;
        let mut site = Site {
            id: entity.id.clone(),
            source: world::Emitter {
                kind: "motes".into(), color: "#ffffff".into(), rate: 0.,
                simulation: Some(world::particles::Config {
                    space: world::particles::Space::World, gpu_sim: false, ..Default::default()
                }),
            },
            mount: Mount::new(&project, &entity),
            position: Vec3::ZERO, seed: 0, sheet: 0, window: Window::default(),
            enabled: false, trail_samples: 0,
        };
        // Analytic sites use the same world overrides when the span
        // has no births. Retiring the rate alone must not take this path.
        let p = &world::Presentation {
            emitter: Some(world::illumination::Emission {
                color: "#dd8800".into(), rate: 7., size: 2., speed: 3.,
            }),
            ..Default::default()
        };
        let mut idle = EmitterTrail::default();
        let q = Quat::IDENTITY.to_array();
        let c = site.source.simulation.clone().unwrap();
        for tick in 0..=2 {
            idle.record(tick, [1.; 3], q, [1.; 3], q, 0., Scale::default(), [1.; 3], 1., true, &c);
        }
        let row = Inputs { current: Some(p), trail: Some(&idle), disabled: true, ..Default::default() };
        site.source.color = "#000000".into();
        assert!(site.dormant(row, true, 0.03));
        assert_eq!(site.source.color, "#dd8800");
        assert_eq!(site.trail_samples, idle.samples.len());
        assert_eq!(site.window, idle.window(0.03, &c));
        assert!(!site.enabled);
        assert!(!site.dormant(Inputs { previous: Some(p), ..row }, true, 0.03));
        idle.record(3, [1.; 3], q, [1.; 3], q, 60., Scale::default(), [1.; 3], 1., true, &c);
        idle.record(4, [1.; 3], q, [1.; 3], q, 0., Scale::default(), [1.; 3], 1., true, &c);
        assert!(!site.dormant(Inputs { current: Some(p), trail: Some(&idle), ..Default::default() }, true, 0.06));
    }

    #[test]
    fn world_trails_only_sample_the_actor_when_the_kernel_reads_its_origin() {
        let project = world::fixtures::example();
        let rules = world::cook_rules(&project.scripts["game"]).unwrap();
        let mut run = world::Run::new(&project, &rules, 119, 0).unwrap();
        let mut entity = project.scene.entities[0].clone();
        entity.id = "moving".into();
        entity.parent = None;
        let site = Site {
            id: entity.id.clone(),
            source: world::Emitter {
                kind: "motes".into(), color: "#ffffff".into(), rate: 0.,
                simulation: Some(world::particles::Config {
                    space: world::particles::Space::World, gpu_sim: true, ..Default::default()
                }),
            },
            mount: Mount::new(&project, &entity),
            position: Vec3::ZERO, seed: 0, sheet: 0, window: Window::default(),
            enabled: false, trail_samples: 0,
        };
        let mut sites = [StatefulSite {
            site, first_primary: 0, ribbon_segments: 0, first_trail_slot: 0, sprite_slots: 1,
            births: Births::default(), at: Vec3::ZERO, left: None,
        }];
        let game = run.state.play.as_mut().unwrap();
        game.poses.insert(entity.id.clone(), world::Presentation {
            translation: [8.; 3],
            emitter: Some(world::illumination::Emission {
                color: "#dd8800".into(), rate: 7., size: 2., speed: 3.,
            }),
            ..Default::default()
        });
        game.previous.insert(entity.id.clone(), world::Presentation::default());
        game.emitter_trails.insert(entity.id.clone(), EmitterTrail::default());
        for (reset, clear, life, attractor, sample) in [
            (false, false, 0, None, false),
            (false, false, 0, Some(false), false),
            (false, false, 0, Some(true), true),
            (true, false, 0, None, true),
            (false, true, 0, None, true),
            (false, false, 1, None, true),
        ] {
            sites[0].births.clear = clear;
            sites[0].births.life = life;
            sites[0].site.source.simulation.as_mut().unwrap().attractor =
                attractor.map(|local| world::particles::Attractor { local, ..Default::default() });
            let row = inputs(&run.state, 0.25, &[], &sites, &[0], reset, false)[0];
            assert_eq!(row.previous.is_some(), sample);
            // A preceding step consumes the clear flag before the next draw.
            let settled = inputs(&run.state, 0.25, &[], &sites, &[0], reset, true)[0];
            assert_eq!(settled.previous.is_some(), reset || life != 0 || attractor == Some(true));
            let (pos, _, _, _) = sites[0].appearance(&run.state, 0.25, true, row);
            if sample {
                assert_eq!(pos, Vec3::splat(2.));
            }
            assert!(sites[0].site.enabled);
            assert_eq!(sites[0].site.source.rate, 7.);
            assert_eq!(sites[0].site.source.color, "#dd8800");
        }
        // Even a hidden trail must remember the current overrides. Its
        // colour comes from the recorded samples until the trail ends.
        let row = inputs(&run.state, 1., &[], &sites, &[0], false, false)[0];
        sites[0].site.source.color = "#000000".into();
        let (pos, _, _, scale) = sites[0].appearance(&run.state, 1., true, Inputs { disabled: true, ..row });
        assert_eq!(pos, Vec3::splat(8.));
        assert_eq!(scale, Scale { size: 2., speed: 3. });
        assert!(!sites[0].site.enabled);
        assert_eq!(sites[0].site.source.color, "#dd8800");

        // If the trail or the emitter override goes away, sampling resumes with
        // the current pair of poses and the last settings seen on the actor.
        let game = run.state.play.as_mut().unwrap();
        game.emitter_trails.remove(&entity.id);
        game.poses.get_mut(&entity.id).unwrap().emitter = None;
        sites[0].births.life = 0;
        let row = inputs(&run.state, 0.25, &[], &sites, &[0], false, false)[0];
        let (pos, color, _, _) = sites[0].appearance(&run.state, 0.25, true, row);
        assert_eq!(pos, Vec3::splat(2.));
        assert_eq!(color, linear(to_rgb("#dd8800")));

        // The steady-rate period affects peak demand in the report only.
        let s = &mut sites[0];
        assert_eq!(s.reported_window(None), Window::default());
        s.site.window = Window { births: 17, admitted: 11, active: 3, requested: 4, dropped: 6, first: 8, ..Window::default() };
        for burst in [0, 2] {
            let c = s.site.source.simulation.as_mut().unwrap();
            c.burst = burst;
            let c = s.site.source.simulation.as_ref().unwrap();
            let old = Window {
                first: 8, active: 3, requested: 4, births: 17, admitted: 11, dropped: 6,
                ..c.window(s.site.source.rate, 1.25)
            };
            assert_eq!(s.reported_window(Some(1.25)).report("x", &s.site.source, c),
                       old.report("x", &s.site.source, c));
        }
    }

    #[test]
    fn gpu_world_space_trail_90_deg_turn_rate_cut_pause_and_replay() {
        let Some((d, q)) = gpu() else { return };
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
        let mut run =
            world::Run::new(&project, &world::cook_rules(script).unwrap(), 119, 0).unwrap();

        let source = ::render::gpu::shader_source::link(crate::particles::EMISSION_WGSL, false);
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

        let eye = vec3(15., 80., 10.);
        let target = vec3(15., 0., -15.);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let near = 0.5_f32;
        let far = 500.0_f32;
        let proj = Mat4::perspective_infinite_reverse_rh(60_f32.to_radians(), 1.0, near);
        let mut frame = ::render::lighting::Frame::zeroed();
        frame.clip = proj * view;
        frame.eye = eye.extend(1.0);
        frame.screen = vec4(1024., 1024., 1024., 1024.);
        frame.lens = vec4(512., 0., 0., 1.);
        frame.clip_planes = vec4(near, far, near.recip(), far.recip());
        let uniform = gpu::empty(
            &d,
            "test frame uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<::render::lighting::Frame>(),
        );
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
        let bind = sim.bindings(&d, &pipeline, &uniform, &sprites, &water);

        let eval = |sim: &mut Simulation,
                    state: &world::State,
                    wall_seconds: f32,
                    alpha: f32|
         -> Vec<SpriteOut> {
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            enc.clear_buffer(&sprites, 0, None);
            sim.prepare(&q, state, wall_seconds, alpha, true, 0);
            sim.record(&d, &mut enc, &pipeline, &bind, None, 1, true);
            q.submit([enc.finish()]);
            if sim.count == 0 {
                vec![]
            } else {
                read_buf(&d, &q, &sprites, sim.count as usize)
            }
        };

        run.advance(60).unwrap();
        let saved = run.recording();
        let out60 = eval(&mut sim, &run.state, 1.0, 1.0);
        assert_eq!(out60.len(), 60);
        let east_count = out60
            .iter()
            .filter(|s| {
                s.pos[3] > 0. && s.pos[0] > 0. && s.pos[0] < 30. && s.pos[2].abs() < 1e-4
            })
            .count();
        let north_count = out60
            .iter()
            .filter(|s| {
                s.pos[3] > 0. && (s.pos[0] - 30.).abs() < 1e-4 && s.pos[2] < 0. && s.pos[2] > -30.
            })
            .count();
        assert!(
            east_count >= 25,
            "expected east leg particles on GPU, got {east_count}"
        );
        assert!(
            north_count >= 25,
            "expected north leg particles on GPU, got {north_count}"
        );

        let out60_paused = eval(&mut sim, &run.state, 99.5, 1.0);
        assert_eq!(
            out60_paused, out60,
            "paused render must match bit-identically regardless of wall clock"
        );

        // Move the lens straight through one puff while the trail is
        // paused. A hard near-plane cut used to flash a screenful of smoke.
        let i = out60.iter().position(|p| p.color[3] > 0.9).unwrap();
        let puff = out60[i];
        let p = vec3(puff.pos[0], puff.pos[1], puff.pos[2]);
        let edge = near.max(puff.pos[3]);
        for (t, opacity) in [(0., 0.), (0.25, 0.15625), (0.5, 0.5), (0.75, 0.84375), (1., 1.), (2., 1.)] {
            let at = p + Vec3::Z * (edge + t * 2. * puff.pos[3]);
            let mut close = frame;
            close.clip = proj * Mat4::look_at_rh(at, p, Vec3::Y);
            close.eye = at.extend(1.);
            q.write_buffer(&uniform, 0, bytemuck::bytes_of(&close));
            let image = eval(&mut sim, &run.state, 99.5, 1.);
            assert!((image[i].color[3] - opacity * puff.color[3]).abs() < 0.001, "depth {t} {:?}", image[i]);
        }
        q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
        assert_eq!(eval(&mut sim, &run.state, 99.5, 1.), out60);

        run.advance(30).unwrap();
        let out90 = eval(&mut sim, &run.state, 1.5, 1.0);
        assert_eq!(out90.len(), 60);
        for (a, b) in out60.iter().zip(out90.iter()) {
            if a.pos[3] > 0. && b.pos[3] > 0. {
                assert!(
                    (a.pos[0] - b.pos[0]).abs() < 1e-4 && (a.pos[2] - b.pos[2]).abs() < 1e-4,
                    "world-space particle moved after rate cut: {a:?} -> {b:?}"
                );
            }
        }
        assert!(
            out90.iter().all(|s| s.pos[0] <= 30.01),
            "no particle should follow the emitter past x=30"
        );

        run.restore(&saved).unwrap();
        run.advance(30).unwrap();
        let out90_replayed = eval(&mut sim, &run.state, 1.5, 1.0);
        assert_eq!(
            out90_replayed, out90,
            "replay restore must reproduce bit-identical GPU sprites"
        );

        run.advance(95).unwrap();
        let out185 = eval(&mut sim, &run.state, 3.1, 1.0);
        assert!(
            out185.is_empty(),
            "expected 0 live particles after lifetime expiry, got {}",
            out185.len()
        );

        // One-tick pulses give both kernels the same births at any presentation rate. The second
        // one is born while its actor is hidden.
        let script = "return {step(f){const t=f.tick,v={visible:t<20||t>=40,emitter:{rate:t===11||t===30?300:0}};return {actors:{mover:v,twin:v}}}}";
        project.scripts.insert(project.game.rules.clone(), script.into());
        let mut twin = project.scene.entities[1].clone();
        twin.id = "twin".into();
        project.scene.entities.push(twin);
        let spaces = [world::particles::Space::World, world::particles::Space::Local];
        for (space, burst) in spaces.into_iter().flat_map(|s| [(s, 0), (s, 7)]) {
            for e in &mut project.scene.entities[1..] {
                let emitter = e.components.emitter.as_mut().unwrap();
                emitter.rate = 0.;
                let c = emitter.simulation.as_mut().unwrap();
                (c.space, c.lifetime, c.burst, c.gpu_sim) = (space, 1., burst, e.id == "twin");
            }
            let one = 5 + burst as usize;
            for hz in [10., 24., 60., 144.] {
                let code = world::cook_rules(script).unwrap();
                let mut run = world::Run::new(&project, &code, 119, 0).unwrap();
                let mut sim = Simulation::new(&d, &project);
                for frame in 0..(50. * hz / 60.) as u32 {
                    let at = f64::from(frame) * 60. / hz + 0.3;
                    run.advance(at as u32 - run.state.tick).unwrap();
                    sim.prepare(&q, &run.state, (at / 60.) as f32, at.fract() as f32, true, 0);
                    let (tick, live) = (run.state.tick, sim.stateful_sites[0].births.live.len());
                    let shown = sim.packed_stateful[0].ribbon_info[3] & SIM_FLAG_ENABLED != 0;
                    let drawn = sim.analytic_count as usize;
                    let what = format!("{space:?} {hz} Hz tick {tick} burst {burst}");
                    match tick {
                        // The first frame of a pulse already has its whole burst.
                        11 => assert!(drawn.min(live) >= burst as usize, "{what}: {drawn} {live}"),
                        13..20 => assert_eq!((drawn, live, shown), (one, one, true), "{what}"),
                        20..40 => assert_eq!((drawn, shown), (0, false), "{what}"),
                        40.. => assert_eq!((drawn, live, shown), (2 * one, 2 * one, true), "{what}"),
                        _ => {}
                    }
                }
                // Both pulses are in flight. A new renderer and a loaded save show them alike.
                let saved = run.recording();
                let mut loaded = world::Run::new(&project, &code, 7, 0).unwrap();
                loaded.restore(&saved).unwrap();
                let at = run.state.tick as f32 / 60.;
                sim.enter(1, false, Vec3::ZERO);
                for (state, sim) in [(&run.state, &mut Simulation::new(&d, &project)), (&loaded.state, &mut sim)] {
                    sim.prepare(&q, state, at, 1., true, 0);
                    let (drawn, births) = (sim.analytic_count, &sim.stateful_sites[0].births);
                    let all = [drawn as usize, births.live.len(), births.pending.len()];
                    assert_eq!(all, [2 * one; 3], "{space:?} {hz} Hz");
                }
            }
            // The kernel draws the whole burst at the pulse's first moment, all of one age. A
            // scene without a game counts the same from its settings.
            let code = world::cook_rules(script).unwrap();
            let mut run = world::Run::new(&project, &code, 119, 0).unwrap();
            run.advance(11).unwrap();
            let mut sim = Simulation::new(&d, &project);
            let bind = sim.bindings(&d, &pipeline, &uniform, &sprites, &water);
            let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
            enc.clear_buffer(&sprites, 0, None);
            sim.prepare(&q, &run.state, 0.17, 0.1, true, 0);
            sim.record(&d, &mut enc, &pipeline, &bind, None, 1, true);
            q.submit([enc.finish()]);
            if burst > 0 {
                let out: Vec<SpriteOut> = read_buf(&d, &q, &sprites, sim.analytic_count as usize);
                let sizes: Vec<_> = out.iter().take(burst as usize).map(|s| s.pos[3]).collect();
                assert!(sizes == [out[0].pos[3]; 7] && sizes[0] > 0., "{space:?} {sizes:?}");
            }
            let mut still = project.clone();
            for e in &mut still.scene.entities[1..] {
                e.components.emitter.as_mut().unwrap().rate = 60.;
            }
            let mut state = run.state.clone();
            state.play = None;
            let mut sim = Simulation::new(&d, &still);
            sim.prepare(&q, &state, 0.3, 1., true, 0);
            let live = sim.stateful_sites[0].births.live.len();
            assert_eq!([sim.analytic_count as usize, live], [19 + burst as usize; 2], "{space:?}");
        }
    }

    #[test]
    fn gpu_stateful_turbulence_bvh_bounce_sub_emitter_and_ribbons() {
        let Some((d, q)) = gpu() else { return };
        let spark_wall_cfg = world::particles::Config {
            capacity: 32,
            lifetime: 2.0,
            velocity: [10.0, 0.0, 0.0],
            spread: [0.0, 0.0, 0.0],
            volume: [0.0, 0.0, 0.0],
            acceleration: [0.0, -1.0, 0.0],
            wind: 0.0,
            radius: [0.05, 0.04],
            opacity: 1.0,
            gpu_sim: true,
            turbulence: Some(world::particles::Turbulence {
                strength: 4.0,
                frequency: 1.0,
                scroll_speed: 0.5,
            }),
            collide_scene: Some(world::particles::SceneCollision {
                enabled: true,
                friction: 0.2,
                restitution: 0.8,
                depth_buffer: false,
                radius_scale: 1.0,
            }),
            ribbon: Some(world::particles::Ribbon {
                enabled: true,
                width: 0.04,
                segments: 1,
                stretch: 1.5,
            }),
            sub_emitter: Some(world::particles::SubEmitter {
                burst_count: 4,
                spread: 1.2,
                speed: 3.5,
                color: "#ffdd66".into(),
                lifetime: 0.6,
                radius: 0.03,
                on_collision: true,
                on_water: false,
            }),
            ..Default::default()
        };
        spark_wall_cfg.validate().unwrap();

        let ribbon_vortex_cfg = world::particles::Config {
            capacity: 16,
            lifetime: 2.5,
            velocity: [0.0, 2.0, 0.0],
            spread: [0.2, 0.2, 0.2],
            volume: [0.5, 0.1, 0.5],
            acceleration: [0.0, 0.0, 0.0],
            wind: 0.0,
            radius: [0.05, 0.02],
            opacity: 0.9,
            gpu_sim: true,
            attractor: Some(world::particles::Attractor {
                center: [0.0, 2.0, 0.0],
                strength: 10.0,
                radial: 0.8,
                swirl: 2.5,
                axis: [0.0, 1.0, 0.0],
                radius: 12.0,
                local: true,
            }),
            ribbon: Some(world::particles::Ribbon {
                enabled: true,
                width: 0.05,
                segments: 4,
                stretch: 1.0,
            }),
            ..Default::default()
        };
        ribbon_vortex_cfg.validate().unwrap();

        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.game.terrain = Some(world::Terrain::default());
        project.kits.clear();
        project.game.requirements.clear();
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,5,18]},"Camera":{"target":[0,1.5,0],"fov":55}}},
                {"id":"sparks","name":"WallSparks","components":{"Transform":{"translation":[0,1.5,0]},
                    "Emitter":{"kind":"embers","rate":60.0,"color":"#ff6622","simulation":spark_wall_cfg}}},
                {"id":"ribbons","name":"VortexRibbons","components":{"Transform":{"translation":[-3,1.0,0]},
                    "Emitter":{"kind":"motes","rate":30.0,"color":"#44ccff","simulation":ribbon_vortex_cfg}}}
            ]
        }))
        .unwrap();
        let script = "return {step(){return {}}}";
        project.scripts.insert(project.game.rules.clone(), script.into());
        let run = world::Run::new(&project, &world::cook_rules(script).unwrap(), 7, 0).unwrap();

        let source = ::render::gpu::shader_source::link(crate::particles::EMISSION_WGSL, false);
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("stateful emission test shader"),
            source: w::ShaderSource::Wgsl(source.into()),
        });
        let pipelines = StatefulPipelines::new(&d, &module);

        let mut sim = Simulation::new(&d, &project);
        assert!(sim.has_stateful());
        assert!(sim.sub_capacity >= 64);

        let sprites = gpu::empty(
            &d,
            "stateful test sprites",
            Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST,
            sim.capacity as usize * std::mem::size_of::<SpriteOut>(),
        );
        let water = gpu::empty(&d, "test water", Usage::STORAGE | Usage::COPY_DST, 256 * 16);
        // Single solid BoxProxy wall at x in [1.5, 2.5], y in [-2, 6], z in [-6, 6].
        // Escape index lo.w = 1.0 (end of 1-node tree), leaf opacity hi.w = 1.0.
        let wall = art::scene::BoxProxy {
            min: [1.5, -2.0, -6.0, 1.0],
            max: [2.5, 6.0, 6.0, 1.0],
            albedo: [0.6, 0.6, 0.6, 0.0],
        };
        let acceleration = gpu::upload(
            &d,
            "test wall bvh",
            Usage::STORAGE | Usage::COPY_DST,
            &[wall],
        );
        let depth_img = gpu::Image::new(&d, "test depth", 16, 16, gpu::DEPTH);

        let eye = vec3(0., 4., 16.);
        let target = vec3(0., 1.5, 0.);
        let view = Mat4::look_at_rh(eye, target, Vec3::Y);
        let near = 0.2_f32;
        let far = 200.0_f32;
        let proj = Mat4::perspective_infinite_reverse_rh(55_f32.to_radians(), 1.0, near);
        let mut frame = ::render::lighting::Frame::zeroed();
        frame.clip = proj * view;
        frame.inv_clip = frame.clip.inverse();
        frame.eye = eye.extend(0.0);
        frame.screen = vec4(1024., 1024., 1024., 1024.);
        frame.lens = vec4(512., 0., 0., 1.);
        frame.counts[1] = 1; // 1 BVH node in `acceleration`
        frame.clip_planes = vec4(near, far, near.recip(), far.recip());
        let uniform = gpu::empty(
            &d,
            "stateful frame uniform",
            Usage::UNIFORM | Usage::COPY_DST,
            std::mem::size_of::<::render::lighting::Frame>(),
        );

        let time = std::cell::Cell::new((|step| step / 60.) as fn(f32) -> f32);
        // How far the origin of the world has moved, and the eye and the wall with it.
        let origin = std::cell::Cell::new(Vec3::ZERO);
        let mut run_frames = |sim: &mut Simulation, state: &world::State, frames: std::ops::Range<u32>, cut: bool| -> (Vec<u32>, Vec<ParticleStateGpu>, Vec<SpriteOut>) {
            let mut total_scene_hits = 0u32;
            let mut total_sub_spawned = 0u32;
            let mut last_stats = vec![0u32; 8];
            for step in frames {
                let sec = time.get()(step as f32);
                frame.eye.w = sec;
                frame.settings[1] = u32::from(cut);
                let by = origin.get();
                frame.origin = by.extend(0.);
                frame.eye = (eye + by).extend(sec);
                frame.clip = proj * Mat4::look_at_rh(eye + by, target + by, Vec3::Y);
                frame.inv_clip = frame.clip.inverse();
                let beside = |v: [f32; 4]| (Vec4::from_array(v) + by.extend(0.)).to_array();
                let wall = art::scene::BoxProxy { min: beside(wall.min), max: beside(wall.max), ..wall };
                q.write_buffer(&acceleration, 0, bytemuck::bytes_of(&wall));
                sim.enter(sim.world, false, by);
                q.write_buffer(&uniform, 0, bytemuck::bytes_of(&frame));
                let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                sim.prepare_with_depth_flag(&q, state, sec, 1.0, true, 0, false);
                sim.record_stateful(
                    &d,
                    &mut enc,
                    &pipelines,
                    &uniform,
                    &sprites,
                    &acceleration,
                    &depth_img.view,
                    &water,
                    None,
                    step + 1,
                    true,
                    true,
                );
                q.submit([enc.finish()]);
                last_stats = read_buf::<u32>(&d, &q, &sim.stats, 8);
                total_scene_hits += last_stats[4];
                total_sub_spawned += last_stats[5];
            }
            let states = read_buf::<ParticleStateGpu>(
                &d,
                &q,
                &sim.state_ping[sim.ping.load(Ordering::Relaxed)],
                sim.primary_slots as usize,
            );
            let out_sprites = read_buf::<SpriteOut>(&d, &q, &sprites, sim.count as usize);
            last_stats[4] = total_scene_hits;
            last_stats[5] = total_sub_spawned;
            (last_stats, states, out_sprites)
        };

        let (stats, states, out_sprites) = run_frames(&mut sim, &run.state, 0..35, false);
        // Cross the emitter boundary in a single partial workgroup. Even unused
        // primary slots must retain the correct owner and emitter-local offset.
        let mut slots = states.iter();
        for (owner, emitter) in sim.packed_stateful.iter().enumerate() {
            for local in 0..emitter.slot_info[1] {
                let slot = slots.next().unwrap();
                assert_eq!((slot.meta[0], slot.meta[3]), (owner as u32, local));
            }
        }
        assert!(slots.next().is_none());
        assert!(stats[0] > 0, "expected evaluated stateful particles, got {stats:?}");
        assert!(stats[3] > 0, "expected visible stateful sprites, got {stats:?}");
        assert!(
            stats[4] > 0,
            "expected BoxProxy BVH wall collisions (sceneHit > 0), got {stats:?}"
        );
        assert!(
            stats[5] > 0,
            "expected atomic sub-emitter burst spawns on wall impact, got {stats:?}"
        );

        // Verify emitter 0 particles bounced cleanly (reflected vel.x < 0), curled in Z under 3D turbulence,
        // and never tunneled deep inside the wall at x in [1.5, 2.5].
        let emitter0_live: Vec<_> = states[..32]
            .iter()
            .filter(|s| s.pos_age[3] > 0.0)
            .collect();
        assert!(!emitter0_live.is_empty());
        assert!(
            emitter0_live.iter().any(|s| s.vel_life[0] < -1.0),
            "expected reflected X velocity after BVH wall impact"
        );
        assert!(
            emitter0_live.iter().any(|s| s.pos_age[2].abs() > 0.02),
            "expected 3D curl turbulence lateral Z deflection"
        );
        assert!(
            emitter0_live.iter().all(|s| s.pos_age[0] <= 1.60),
            "particles must not penetrate BVH wall at x=1.5"
        );

        // Verify sprites include sparks (kind 7), connected ribbon segments (kind 6), and sub-emitter bursts.
        let spark_sprites = out_sprites
            .iter()
            .filter(|s| s.pos[3] > 0.0 && (s.shape[0] - 7.0).abs() < 0.01)
            .count();
        let ribbon_sprites = out_sprites
            .iter()
            .filter(|s| s.pos[3] > 0.0 && (s.shape[0] - 6.0).abs() < 0.01)
            .count();
        assert!(spark_sprites > 0, "expected velocity-stretched spark sprites (kind 7)");
        assert!(ribbon_sprites > 0, "expected connected ribbon segment sprites (kind 6)");

        // A new renderer at the same moment flies every live particle to where it was.
        let mut late = Simulation::new(&d, &project);
        let (_, refilled, alone) = run_frames(&mut late, &run.state, 34..35, false);
        // So does a fresh start, whatever was drawn before it: a film frame rendered alone is the
        // one from the whole film, bit for bit.
        for before in [0..3, 0..20] {
            let mut film = Simulation::new(&d, &project);
            run_frames(&mut film, &run.state, before, false);
            film.enter(0, true, Vec3::ZERO);
            let (_, _, within) = run_frames(&mut film, &run.state, 34..35, false);
            assert_eq!(alone, within);
        }
        let (mut worst, mut found) = ([0f32; 2], 0);
        for old in states.iter().filter(|s| s.pos_age[3] > 0.) {
            // Over capacity, the two thin the same births differently.
            let Some(new) = refilled.iter().find(|s| s.meta[..2] == old.meta[..2]) else {
                continue;
            };
            found += 1;
            assert!((new.pos_age[3] - old.pos_age[3]).abs() < 1e-3, "{:?} {:?}", new.pos_age, old.pos_age);
            let off = Vec4::from_array(new.pos_age).truncate().distance(Vec4::from_array(old.pos_age).truncate());
            let em = old.meta[0] as usize;
            worst[em] = worst[em].max(off);
        }
        assert!(found >= 40 && worst.iter().all(|m| *m < 0.01), "{found} {worst:?}");

        // The boxes of the scene matter from the first birth until the last spark of a hit is gone.
        let mut pulse = project.clone();
        pulse.scene.entities.truncate(2);
        let e = &mut pulse.scene.entities[1].components;
        e.driver = Some(Default::default());
        let emitter = e.emitter.as_mut().unwrap();
        emitter.rate = 0.;
        emitter.simulation.as_mut().unwrap().lifetime = 0.2;
        let script = "return {step(f){return {actors:{sparks:{emitter:{rate:f.tick>=20&&f.tick<26?60:0}}}}}}";
        pulse.scripts.insert(pulse.game.rules.clone(), script.into());
        let mut pulsing = world::Run::new(&pulse, &world::cook_rules(script).unwrap(), 7, 0).unwrap();
        let mut sim = Simulation::new(&d, &pulse);
        let (mut alive, mut asked) = (vec![], vec![]);
        for t in 1..121 {
            pulsing.advance(1).unwrap();
            let (stats, ..) = run_frames(&mut sim, &pulsing.state, t..t + 1, false);
            alive.extend((stats[0] > 0).then_some(t));
            asked.extend(sim.collides().then_some(t));
        }
        let ends = |v: &[u32]| [v[0], v[v.len() - 1]];
        let ([from, to], [first, last]) = (ends(&alive), ends(&asked));
        assert!(from >= 20 && to > from + 18 + 12, "sparks outlive what they came from: {from} {to}");
        assert!((from - 1..=from).contains(&first) && (to..to + 8).contains(&last), "{from} {to} {first} {last}");
        assert_eq!(asked.len() as u32, last - first + 1);

        // A local emitter takes its live particles and ribbons along. One in the world leaves them.
        let mut moving = project.clone();
        moving.scene.entities.remove(1);
        let script = "return {step(f){return {actors:{ribbons:{translation:[-3+Math.max(0,f.tick-20)*.1,1,0]}}}}}";
        moving.scripts.insert(moving.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        for space in [world::particles::Space::Local, world::particles::Space::World] {
            let e = &mut moving.scene.entities[1].components;
            e.driver = Some(Default::default());
            let c = e.emitter.as_mut().unwrap().simulation.as_mut().unwrap();
            (c.space, c.capacity, c.attractor) = (space, 32, None);
            c.ribbon.as_mut().unwrap().segments = 4;
            let mut run = world::Run::new(&moving, &code, 7, 0).unwrap();
            let mut sim = Simulation::new(&d, &moving);
            let mut at = vec![];
            for tick in [20, 40] {
                while run.state.tick < tick {
                    run.advance(1).unwrap();
                    let t = run.state.tick;
                    let (_, states, sprites) = run_frames(&mut sim, &run.state, t..t + 1, false);
                    if t == tick {
                        at.push((states, sprites));
                    }
                }
            }
            let gone = if space == world::particles::Space::Local { 2. } else { 0. };
            let mut kept = 0;
            for (i, old) in at[0].0.iter().enumerate().filter(|(_, s)| s.pos_age[3] >= 0. && s.vel_life[3] > 0.) {
                let new = &at[1].0[i];
                assert_eq!(new.meta[1], old.meta[1]);
                let moved = new.pos_age[0] - old.pos_age[0] - old.vel_life[0] / 3.;
                assert!((moved - gone).abs() < 1e-3, "{space:?} moved {moved}");
                // The whole ribbon hangs together: no segment spans the emitter's move, and each
                // is one frame of flight that begins where the one before it ends.
                let mut head = Vec3::from_slice(&new.pos_age);
                for s in &at[1].1[i * 4..i * 4 + 4] {
                    assert!(s.shape[1].abs() < 0.02, "{space:?} {s:?}");
                    let (mid, half) = (Vec3::from_slice(&s.pos), Vec3::from_slice(&s.shape[1..]));
                    let flown = Vec3::from_slice(&old.vel_life).length() / 60.;
                    assert!((half.length() * 2. - flown).abs() < 1e-3, "{space:?} {s:?} {flown}");
                    assert!((mid - half).distance(head) < 1e-3, "{space:?} {s:?} {head}");
                    head = mid + half;
                }
                kept += 1;
            }
            assert!(kept >= 8, "{space:?} {kept}");

            // A ribbon of 4 segments spans the last 4/60 s, however the frames come.
            for (steps, at) in [
                (45, (|s| s / 30.) as fn(f32) -> f32),
                (90, |s| s / 60.),
                (180, |s| s / 120.),
                (216, |s| s / 144.),
                (90, |s| (s + 0.45 * (s * 2.).sin()) / 60.),
            ] {
                time.set(at);
                let mut sim = Simulation::new(&d, &moving);
                let (_, states, sprites) = run_frames(&mut sim, &run.state, 0..steps, false);
                let mut seen = 0;
                for (i, s) in states.iter().enumerate().filter(|(_, s)| s.pos_age[3] > 0.2) {
                    let ribbon = &sprites[i * 4..i * 4 + 4];
                    let long: f32 = ribbon.iter().map(|s| Vec3::from_slice(&s.shape[1..]).length() * 2.).sum();
                    let flown = Vec3::from_slice(&s.vel_life).length() * 4. / 60.;
                    assert!((long / flown - 1.).abs() < 0.02, "{steps} steps: {long} m, not {flown}");
                    seen += 1;
                }
                assert!(seen >= 8, "{steps} steps: {seen}");
            }
            time.set(|step| step / 60.);
        }

        // The origin of a streamed world moves: particles, bursts and ribbons go on where they are,
        // with the wall, the floor, the eddies and the pull that stand there. The frames before
        // some moves are never drawn, and at the last move the next frame goes on from held
        // particles, as a film does.
        let mut wide = project.clone();
        for e in &mut wide.scene.entities[1..] {
            let c = e.components.emitter.as_mut().unwrap().simulation.as_mut().unwrap();
            (c.space, c.acceleration[1]) = (world::particles::Space::World, -1.);
            // Short enough that some are always being born.
            c.lifetime = 0.5;
            c.collision = Some(world::particles::Collision { floor: Some(0.4), restitution: 0.5, ..Default::default() });
            if let Some(a) = &mut c.attractor {
                (a.local, a.center) = (false, [-3., 2.5, 0.5]);
            }
        }
        let again = wide.clone();
        let sims = [0, 1].map(|_| Simulation::new(&d, &wide));
        let all = std::cell::RefCell::new((run_frames, sims, 0, [0; 4]));
        world::fixtures::streamed(wide, "return {step(){return {}}}", world::plugin::PluginRegistry::new(), 130, |run| {
            let (run_frames, sims, calls, seen) = &mut *all.borrow_mut();
            let sim = &mut sims[*calls % 2];
            *calls += 1;
            let tick = run.state.tick;
            origin.set(Vec3::from_array(run.frame_shift()));
            if tick % 16 >= 12 {
                sim.enter(sim.world, false, origin.get());
                sim.prepare_with_depth_flag(&q, &run.state, tick as f32 / 60., 1., true, 0, false);
                return vec![];
            }
            if tick % 16 == 0 && tick > 100 {
                let mut enc = d.create_command_encoder(&w::CommandEncoderDescriptor::default());
                let held = sim.hold(&d, &mut enc);
                *sim = Simulation::new(&d, &again);
                sim.resume(3, &held, &mut enc);
                q.submit([enc.finish()]);
            }
            let (stats, states, sprites) = run_frames(sim, &run.state, tick..tick + 1, false);
            let live = states.iter().filter(|s| s.pos_age[3] >= 0.).map(|s| s.pos_age);
            let shown = sprites.iter().filter(|s| s.pos[3] > 0.).map(|s| s.pos);
            for (sum, n) in seen.iter_mut().zip([stats[4], stats[5], live.clone().count() as u32, shown.clone().count() as u32]) {
                *sum += n;
            }
            live.chain(shown).map(|[x, y, z, _]| [x, y, z]).collect()
        });
        let (mut run_frames, _, _, seen) = all.into_inner();
        assert!(seen[0] > 20 && seen[1] > 40 && seen[2] > 2000 && seen[3] > 4000, "{seen:?}");
        origin.set(Vec3::ZERO);

        // Starting over and re-running the same sequence reproduces identical sprites. New render
        // targets or a camera cut reset the picture's history, here on every frame, and must not
        // touch the particles.
        let mut sim_a = Simulation::new(&d, &project);
        let (_, _, seq_a) = run_frames(&mut sim_a, &run.state, 0..16, false);
        sim_a.enter(0, true, Vec3::ZERO);
        let (_, _, seq_b) = run_frames(&mut sim_a, &run.state, 0..16, true);
        assert_eq!(seq_a, seq_b, "reset + identical dt sequence must be deterministic");
        // So does one whose bursts take their places in another order.
        sim_a.enter(0, true, Vec3::ZERO);
        run_frames(&mut sim_a, &run.state, 0..4, false);
        q.write_buffer(&sim_a.stats, STATS_PER_FRAME_CLEAR_BYTES, bytemuck::bytes_of(&5u32));
        let (_, _, seq_c) = run_frames(&mut sim_a, &run.state, 4..16, false);
        let sorted = |sprites: &[SpriteOut]| {
            let mut all: Vec<_> = sprites.iter().map(|s| bytemuck::cast::<SpriteOut, [u32; 12]>(*s)).collect();
            all.sort_unstable();
            all
        };
        assert_ne!(seq_a, seq_c);
        assert_eq!(sorted(&seq_a), sorted(&seq_c));
    }

    /// An emitter told to be three times as large and twice as fast, next to one left alone.
    #[test]
    fn gpu_size_and_speed_apply_from_birth() {
        let Some((d, q)) = gpu() else { return };
        use world::particles::Space;
        let source = ::render::gpu::shader_source::link(crate::particles::EMISSION_WGSL, false);
        let module = d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("scaled emission test shader"),
            source: w::ShaderSource::Wgsl(source.into()),
        });
        let analytic = d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: Some("scaled emit_particles test"),
            layout: None,
            module: &module,
            entry_point: Some("emit_particles"),
            compilation_options: Default::default(),
            cache: None,
        });
        let stateful = StatefulPipelines::new(&d, &module);
        let water = gpu::empty(&d, "test water", Usage::STORAGE | Usage::COPY_DST, 256 * 16);
        let nowhere = art::scene::BoxProxy {
            min: [500., 500., 500., 1.],
            max: [501., 501., 501., 1.],
            albedo: [0.6, 0.6, 0.6, 0.],
        };
        let boxes = gpu::upload(&d, "test boxes", Usage::STORAGE | Usage::COPY_DST, &[nowhere]);
        let depth = gpu::Image::new(&d, "test depth", 16, 16, gpu::DEPTH);
        let eye = vec3(0., 60., 30.);
        let mut frame = ::render::lighting::Frame::zeroed();
        frame.clip = Mat4::perspective_infinite_reverse_rh(1., 1., 0.5)
            * Mat4::look_at_rh(eye, vec3(0., 0., -5.), Vec3::Y);
        frame.eye = eye.extend(1.);
        frame.screen = Vec4::splat(1024.);
        frame.lens = vec4(512., 0., 0., 1.);
        frame.counts[1] = 1;
        frame.clip_planes = vec4(0.5, 500., 2., 1. / 500.);
        let uniform = gpu::upload(&d, "test frame", Usage::UNIFORM | Usage::COPY_DST, &[frame]);

        for (space, gpu_sim) in [
            (Space::World, false),
            (Space::Local, false),
            (Space::World, true),
            (Space::Local, true),
        ] {
            let config = world::particles::Config {
                space,
                gpu_sim,
                capacity: 128,
                lifetime: 1.,
                velocity: [4., 0., 0.],
                spread: [0.; 3],
                volume: [0.; 3],
                acceleration: [0.; 3],
                wind: 0.,
                drag: 0.,
                radius: [0.25, 0.25],
                opacity: 1.,
                ..Default::default()
            };
            let emitter = |id: &str, z: f32| {
                json!({"id":id,"name":id,"components":{"Transform":{"translation":[0,0,z]},"Driver":{},
                    "Emitter":{"kind":"smoke","rate":60.0,"color":"#ff8844","simulation":config}}})
            };
            let mut project = world::fixtures::example();
            project.game.play = Some(world::Play::default());
            project.game.terrain = Some(world::Terrain::default());
            project.kits.clear();
            project.game.requirements.clear();
            project.scene = serde_json::from_value(json!({
                "schema": 1,
                "scene": project.game.scene,
                "entities": [
                    {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,60,30]},"Camera":{"target":[0,0,-5],"fov":60}}},
                    emitter("plain", 0.), emitter("large", -10.),
                ]
            }))
            .unwrap();
            // The large one changes at tick 31, halfway through the life of its first particles.
            let script = "return {step(f){return f.tick>30?{actors:{large:{emitter:{size:3,speed:2}}}}:{}}}";
            project.scripts.insert(project.game.rules.clone(), script.into());
            let mut run =
                world::Run::new(&project, &world::cook_rules(script).unwrap(), 7, 0).unwrap();
            let mut sim = Simulation::new(&d, &project);
            let sprites = gpu::empty(
                &d,
                "scaled test sprites",
                Usage::STORAGE | Usage::COPY_SRC | Usage::COPY_DST,
                sim.capacity as usize * std::mem::size_of::<SpriteOut>(),
            );
            let bind = (!gpu_sim).then(|| sim.bindings(&d, &analytic, &uniform, &sprites, &water));
            for tick in 1..=48u32 {
                run.advance(1).unwrap();
                let mut enc = d.create_command_encoder(&Default::default());
                // The presentation clock runs one tick ahead of the trails'.
                let seconds = (tick + 1) as f32 / 60.;
                sim.prepare_with_depth_flag(&q, &run.state, seconds, 1., true, 0, false);
                if let Some(bind) = &bind {
                    sim.record(&d, &mut enc, &analytic, bind, None, 1, true);
                } else {
                    sim.record_stateful(
                        &d, &mut enc, &stateful, &uniform, &sprites, &boxes, &depth.view, &water,
                        None, tick, true, true,
                    );
                }
                q.submit([enc.finish()]);
            }
            let out = read_buf::<SpriteOut>(&d, &q, &sprites, sim.count as usize);
            let of = |z: f32, radius: f32| -> Vec<f32> {
                let mut x: Vec<f32> = (out.iter())
                    .filter(|s| (s.pos[2] - z).abs() < 1. && (s.pos[3] - radius).abs() < 1e-3)
                    .map(|s| s.pos[0])
                    .collect();
                x.sort_by(f32::total_cmp);
                x
            };
            let (plain, small, large) = (of(0., 0.25), of(-10., 0.25), of(-10., 0.75));
            let label = format!("{space:?} gpu_sim {gpu_sim}");
            assert!(plain.len() > 40, "{label}: {} sprites", plain.len());
            assert_eq!(plain.len(), small.len() + large.len(), "{label}");
            assert!((15..=18).contains(&large.len()), "{label}: {} large", large.len());
            for (k, x) in large.iter().enumerate() {
                assert!((x - 2. * plain[k]).abs() < 0.02, "{label}: {x} against {}", plain[k]);
            }
            // What was in the air already flies on as it was.
            for (k, x) in small.iter().rev().enumerate() {
                assert!((x - plain[plain.len() - 1 - k]).abs() < 0.02, "{label}");
            }
        }
    }

    /// However many particles play a sheet, over however many emitters, the draw takes them from
    /// the farthest to the nearest, and then the others in the order of their places. None is lost,
    /// and no empty place is drawn.
    #[test]
    fn gpu_sheet_order_sorts_any_number_over_any_number_of_emitters() {
        let Some((device, queue)) = gpu() else { return };
        let limit = device.limits().max_storage_buffer_binding_size;
        let link = gpu::shader(&device, "particle order", crate::particles::PARTICLE_ORDER_WGSL, false);
        let passes = OrderPipelines::new(&device, &link);
        let link = gpu::shader(&device, "particle gathering", crate::particles::PARTICLE_GATHER_WGSL, false);
        let gather = super::super::gather::GatherPipelines::new(&device, &link);
        let mut frame: render::lighting::Frame = Zeroable::zeroed();
        frame.eye = vec4(3., -2., 5., 1.);
        let uniform = gpu::upload(&device, "frame", Usage::UNIFORM, &[frame]);
        for (count, emitters) in
            [(1u32, 1u32), (2, 1), (3, 2), (300, 7), (2047, 1), (2048, 5), (2049, 5), (4097, 129), (10_000, 700), (70_001, 3),
             (71, 7), (70_003, 600)]
        {
            assert!(u64::from(count) * 96 < u64::from(limit));
            let label = format!("{count} particles of {emitters} emitters");
            let mut rows = SheetRows::default();
            let share = count.div_ceil(emitters);
            for n in 0..emitters {
                let config = world::particles::Config {
                    capacity: share.min(count.saturating_sub(n * share)),
                    sheet: Some(world::particles::Sheet::default()),
                    ..Default::default()
                };
                assert_eq!(rows.add(&config), (n + 1) << SHEET_SHIFT, "{label}");
            }
            assert_eq!(rows.capacity, count, "{label}");
            let mut sheets = Sheets::new(&device, rows);
            // A sprite that plays no sheet stands between those of any two emitters. One in three is there.
            let places = count + emitters;
            let mut sprites = vec![SpriteOut { pos: [0.; 4], color: [9.; 4], shape: [0.; 4] }; places as usize];
            sheets.places = places;
            sheets.begin();
            let mut live = Vec::new();
            for n in 0..emitters {
                let (start, len) = (n * share, share.min(count.saturating_sub(n * share)));
                sheets.include((n + 1) << SHEET_SHIFT, len);
                for place in start..start + len {
                    let roll = |k: u32| (world::mix(place * 4 + k) % 4001) as f32 * 0.05 - 100.;
                    let pos = match count {
                        // Empty, then sparse sheets all tied at the same distance across stretches.
                        71 => [0.; 4],
                        70_003 => [1., 1., 1., if place % 29 == 0 { 1. } else { 0. }],
                        _ => [roll(0), roll(1), roll(2), if world::mix(place ^ 77) % 9 == 0 { 0. } else { 1. }],
                    };
                    let radius = pos[3];
                    sprites[(place + n) as usize] = SpriteOut { pos, color: [1.; 4], shape: [16., place as f32, 0., 0.] };
                    if radius > 0. {
                        live.push((Vec3::from_slice(&pos).distance(frame.eye.truncate()), place));
                    }
                }
            }
            assert_eq!(sheets.count, count, "{label}");
            let mut others = Vec::new();
            for n in (0..emitters).step_by(3) {
                let at = ((n * share + share).min(count) + n) as usize;
                sprites[at] = SpriteOut { pos: [1.; 4], color: [n as f32 + 1.; 4], shape: [7., 0., 0., 0.] };
                others.push(sprites[at]);
            }
            let buffer = gpu::upload(&device, "sprites", Usage::STORAGE, &sprites);
            let drawn = Drawn::new(&device, sprites.len());
            let out = gpu::empty(&device, "out", Usage::COPY_DST | Usage::MAP_READ, sprites.len() * 48 + 20);
            sheets.write(&queue);
            let mut enc = device.create_command_encoder(&Default::default());
            let mut pass = enc.begin_compute_pass(&Default::default());
            drawn.record(&device, &mut pass, &gather, [&sheets.table, &sheets.ranks, &buffer], places);
            sheets.sort(&device, &mut pass, &passes, &uniform, &buffer, &drawn);
            drop(pass);
            enc.copy_buffer_to_buffer(&drawn.arguments, 0, &out, 0, 20);
            enc.copy_buffer_to_buffer(&drawn.sprites, 0, &out, 20, out.size() - 20);
            queue.submit([enc.finish()]);
            let done = Arc::new(Mutex::new(None));
            let slot = done.clone();
            out.map_async(w::MapMode::Read, .., move |r| *slot.lock().unwrap() = Some(r));
            wait(
                Some(&device),
                std::future::poll_fn(|_| done.lock().unwrap().take().map_or(Poll::Pending, Poll::Ready)),
            )
            .unwrap();
            let bytes = out.slice(..).get_mapped_range().unwrap().to_vec();
            let arguments: [u32; 5] = bytemuck::pod_read_unaligned(&bytes[..20]);
            assert_eq!(arguments, [6, (live.len() + others.len()) as u32, 0, 0, 0], "{label}");
            let sorted: Vec<SpriteOut> = bytemuck::pod_collect_to_vec(&bytes[20..]);
            let far = |s: &SpriteOut| Vec3::from_slice(&s.pos).distance(frame.eye.truncate());
            for (i, pair) in sorted[..live.len()].windows(2).enumerate() {
                assert!(far(&pair[0]) >= far(&pair[1]) - 1e-3, "{label}: {i} is nearer than the next");
            }
            let mut places: Vec<u32> = sorted[..live.len()].iter().map(|s| s.shape[1] as u32).collect();
            if count == 70_003 {
                assert!(places.iter().eq(live.iter().map(|(_, place)| place)), "{label}: ties reordered");
            }
            places.sort_unstable();
            assert!(places.iter().eq(live.iter().map(|(_, place)| place)), "{label}: some are lost or double");
            assert!(sorted[live.len()..][..others.len()] == others[..], "{label}: the others are not in order");
        }
    }

    #[test]
    fn gpu_stateful_ribbon_supports_more_than_16_segments() {
        let Some((d, _q)) = gpu() else { return };
        let cfg = world::particles::Config {
            capacity: 8,
            lifetime: 2.0,
            velocity: [0.0, 2.0, 0.0],
            spread: [0.1, 0.1, 0.1],
            radius: [0.05, 0.02],
            opacity: 0.9,
            gpu_sim: true,
            ribbon: Some(world::particles::Ribbon {
                enabled: true,
                width: 0.04,
                segments: 64,
                stretch: 1.0,
            }),
            ..Default::default()
        };
        cfg.validate().unwrap();
        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.game.terrain = Some(world::Terrain::default());
        project.kits.clear();
        project.game.requirements.clear();
        project.scene = serde_json::from_value(json!({
            "schema": 1,
            "scene": project.game.scene,
            "entities": [
                {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,5,18]},"Camera":{"target":[0,1.5,0],"fov":55}}},
                {"id":"long_ribbon","name":"LongRibbon","components":{"Transform":{"translation":[0,1.0,0]},
                    "Emitter":{"kind":"motes","rate":12.0,"color":"#44ccff","simulation":cfg}}}
            ]
        }))
        .unwrap();
        let sim = Simulation::new(&d, &project);
        assert_eq!(sim.stateful_sites.len(), 1);
        assert_eq!(sim.stateful_sites[0].ribbon_segments, 64);
        assert_eq!(sim.stateful_sites[0].sprite_slots, 8 * 64);
        assert_eq!(sim.capacity, 8 * 64);
        assert_eq!(sim.report(None)["modeled"]["sources"][0]["ribbonSegments"], json!(64));
        let brief = sim.report_limited(None, 0);
        assert_eq!(brief["modeled"]["sources"], json!([]));
        assert_eq!(brief["modeled"]["omittedSources"], json!(1));
        let full = sim.report(None);
        assert!(full["modeled"].get("omittedSources").is_none());
        assert_eq!(brief["modeled"]["submitted"], full["modeled"]["submitted"]);
        assert_eq!(brief["modeled"]["drops"], full["modeled"]["drops"]);
    }
}
