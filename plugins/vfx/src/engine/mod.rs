//! VFX reference simulation, shared by the authoring cook and native runtime.
//! The only mutable inputs are this numeric checkpoint and the explicit
//! Environment. One step is one logical tick, independently of view count.
#![allow(dead_code)]

use crate::{
    ir,
    plan::{self, EMITTERS, Emitter, Plan, SLOTS, Vec3, Vec4},
};
mod analytic;
#[allow(unused_imports)]
pub use analytic::{SampleError, sample_motion};
mod linear;
mod math;
#[allow(unused_imports)]
pub use math::curve as sample_curve;
mod binding;
mod collision;
mod control;
mod quality;
mod receipts;
pub use binding::Skin;
#[allow(unused_imports)]
pub use binding::{UNAVAILABLE, sample as attachment};
#[allow(unused_imports)]
pub use quality::{Policy, Quality};
#[allow(unused_imports)]
pub use receipts::PARTIAL;
pub use receipts::Receipt;
mod lights;
pub mod output;
mod signals;
mod spawn;
#[allow(unused_imports)]
pub use spawn::{preview_birth,Delivery};
#[allow(unused_imports)]
pub use signals::EventView;
pub mod transition;
mod snapshot;
mod update;
mod validate;
#[cfg(test)]
mod tests_reference;
#[cfg(test)]
mod tests_transition;
use math::*;
pub use validate::valid;

pub const DT: f32 = 1. / 60.;
/// Maximum simultaneous active VFX instances (`0..=255`, packed in 8 bits of GPU `flags` and handle low byte).
pub const INSTANCES: usize = 256;
/// Legacy default event-group queue size (the active queue grows dynamically up to `MAX_EVENT_GROUPS`).
pub const EVENT_GROUPS: usize = 256;
/// Overflow-safe upper ceiling on queued event groups per tick.
pub const MAX_EVENT_GROUPS: usize = world::budgets::SAFE_MAX_COUNT;
/// Baseline receipt ring capacity before growing dynamically for additional queued bursts.
pub const REQUESTS: usize = 256;
/// Overflow-safe upper ceiling on tracked request receipts.
pub const MAX_REQUESTS: usize = world::budgets::SAFE_MAX_COUNT;
/// Legacy default per-tick birth budget (actual budget scales dynamically with `birth_budget(plan)`).
pub const BIRTH_BUDGET: u32 = SLOTS as u32;
/// Base shared spawn-program credits per tick. Scales further with large slot pools via `spawn_credits(plan)`.
/// Ordinary shapes cost no credits.
pub const SPAWN_CREDITS: u32 = 65_536;
/// Per-tick birth budget for `plan`: at least `plan.total_slots()` (and at least legacy `SLOTS`).
pub fn birth_budget(plan: &Plan) -> u32 {
    plan.total_slots().max(SLOTS as u32)
}
/// Per-tick shared spawn-program credit budget for `plan`.
pub fn spawn_credits(plan: &Plan) -> u32 {
    SPAWN_CREDITS.max(plan.total_slots().saturating_mul(32))
}
pub fn spawn_charge(plan: &Plan, e:&Emitter) -> u32 {
    e.modules[..e.module_count as usize].iter().rev()
        .take_while(|step| plan::op::initializer(step.op))
        .map(|step| 8 + plan.programs[step.mode as usize].words[1])
        .sum()
}
pub fn requires_event(e:&Emitter)->bool {
    e.modules[..e.module_count as usize].iter().any(|step|step.op==plan::op::RESPONSE)
}

pub const ACCEPTED: u32 = 1;
pub const DUPLICATE: u32 = 2;
pub const EXPIRED: u32 = 3;
pub const REJECTED: u32 = 4;
pub const MISSING: u32 = 5;
pub const FULL: u32 = 6;
pub const QUEUED: u32 = 7;

pub const PLAYING: u32 = 1;
pub const DRAINING: u32 = 2;
pub const FADING: u32 = 3;
pub const PAUSED: u32 = 4;
pub const DRAIN: u32 = 0;
pub const FADE: u32 = 1;
pub const CLEAR: u32 = 2;

const TOUCHED: u32 = 1;
const STUCK: u32 = 2;
const FOLLOWING: u32 = 4;
const BREAK: u32 = 1 << 11;
const LOCAL: u32 = 1;
const REPLACE: u32 = 2;
const BRIDGE: u32 = 4;
const WATER: u32 = 16;
const TERRAIN: u32 = 32;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u32,
    pub handle: u32,
}
fn reply(handle: u32, status: u32) -> Reply {
    Reply { handle, status }
}

#[derive(Default, Clone, Copy, Debug)]
#[repr(C)]
pub struct Stats {
    pub requested: u32,
    pub admitted: u32,
    pub dropped: u32,
    pub queue_dropped: u32,
    pub deaths: u32,
    pub contacts: u32,
    pub first_contacts: u32,
    pub child_births: u32,
    pub live: u32,
    pub peak: u32,
    pub bounds_min: Vec3,
    pub bounds_max: Vec3,
    pub min_life: f32,
    pub max_life: f32,
    pub opacity: f32,
    pub rise: f32,
    pub spread: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub recycled: u32,
    pub queued: u32,
    pub delivered: u32,
    pub birth_limited: u32,
    pub quality_dropped: u32,
    pub missing_attachments: u32,
    pub surface_misses: u32,
    pub field_misses: u32,
    pub custom_errors: u32,
    pub invalid_particles: u32,
    pub zero_opacity: u32,
    pub last_event_tick: u32,
    pub last_delivery_tick: u32,
    pub last_parent: u32,
    pub last_contact: Vec3,
    pub last_normal: Vec3,
    pub last_child: Vec3,
    pub last_contact_tick: u32,
    pub last_child_tick: u32,
}
impl Stats {
    const ZERO: Self = Self {
        requested: 0,
        admitted: 0,
        dropped: 0,
        queue_dropped: 0,
        deaths: 0,
        contacts: 0,
        first_contacts: 0,
        child_births: 0,
        live: 0,
        peak: 0,
        bounds_min: [0.; 3],
        bounds_max: [0.; 3],
        min_life: 0.,
        max_life: 0.,
        opacity: 0.,
        rise: 0.,
        spread: 0.,
        min_width: 0.,
        max_width: 0.,
        recycled: 0,
        queued: 0,
        delivered: 0,
        birth_limited: 0,
        quality_dropped: 0,
        missing_attachments: 0,
        surface_misses: 0,
        field_misses: 0,
        custom_errors: 0,
        invalid_particles: 0,
        zero_opacity: 0,
        last_event_tick: 0,
        last_delivery_tick: 0,
        last_parent: 0,
        last_contact: [0.; 3],
        last_normal: [0.; 3],
        last_child: [0.; 3],
        last_contact_tick: 0,
        last_child_tick: 0,
    };
}

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Socket {
    pub part: u32,
    pub asset: u32,
    pub node: u32,
    pub mesh_id: [u32; 8],
}
#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Anchor {
    pub position: Vec3,
    // Three world-space basis columns. Offsets are in owner space.
    pub axes: [Vec3; 3],
}
impl Anchor {
    pub const WORLD: Self = Self {
        position: [0.; 3],
        axes: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    };
    pub fn vector(&self, v: Vec3) -> Vec3 {
        add(
            add(scale(self.axes[0], v[0]), scale(self.axes[1], v[1])),
            scale(self.axes[2], v[2]),
        )
    }
    pub fn point(&self, v: Vec3) -> Vec3 {
        add(self.position, self.vector(v))
    }
}

#[derive(Clone, Copy, Default, Debug)]
#[repr(C)]
pub struct Surface {
    pub tick: u32,
    pub wet: u32,
    pub point: Vec3,
    pub normal: Vec3,
    pub velocity: Vec3,
}
pub const MAX_CASTS: u32 = 128;
pub trait Environment {
    /// Monotonic per-hook counts of submitted and quota-denied casts.
    /// Offline reference and synthetic surfaces issue no host casts.
    fn cast_counts(&self) -> [u32; 2] {
        [0; 2]
    }
    /// Return a world basis or a nonzero unavailable status. A missing input
    /// never implicitly resolves to an identity transform.
    fn anchor(&mut self, _owner: u32, _socket: &Socket) -> Result<Anchor, u32> {
        Err(MISSING)
    }
    fn pose_tick(&self) -> Option<u32> {
        None
    }
    /// The ground at a position, facing the side the particle came from.
    fn terrain(&mut self, _previous: Vec3, _position: Vec3) -> Option<Surface> {
        None
    }
    /// None means unavailable. A returned sample with wet=0 is a tested miss.
    fn sweep(
        &mut self,
        _previous: Vec3,
        _current: Vec3,
        _rule: &plan::Module,
        _owner: u32,
    ) -> Option<Surface> {
        None
    }
    fn wind(&mut self, _position: Vec3) -> Option<Vec3> {
        None
    }
}
pub struct Empty;
impl Environment for Empty {}

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Schedule {
    rate: f32,
    distance: f32,
    ordinal: u32,
    burst: u32,
    trail_break: u32,
    quality_credit: f32,
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Instance {
    pub handle: u32,
    pub effect: u32,
    pub request: u32,
    pub seed: u32,
    pub owner: u32,
    pub phase: u32,
    pub paused: u32,
    pub ticks: u32,
    pub live: u32,
    pub pending: u32,
    pub previous: Anchor,
    pub current: Anchor,
    pub offset: Vec3,
    pub speed: f32,
    pub distance: f32,
    pub attachment_status: u32,
    pub socket: Socket,
    pub surface: Surface,
    pub attachment_tick: u32,
    pub skin: Skin,
    pub quality: Quality,
    pub params: [Vec4; 16],
    pub targets: [Vec4; 16],
    fade_total: u32,
    fade_left: u32,
    reset: u32,
    has_surface: u32,
    schedule: [Schedule; EMITTERS],
}
impl Instance {
    fn selected(&self,p:&Plan,slot:u32)->usize{
        if p.magic!=plan::CHOICE_MAGIC||slot==0{return 0}
        let i=slot as usize-1;
        (self.params[i][0] as usize).min(p.names(i).len()-1)
    }
    fn curve_index(&self,p:&Plan,base:u32)->usize{
        let i=base as usize-1;
        if p.magic==plan::CHOICE_MAGIC{i+self.selected(p,p.choices.curves[i])}else{i}
    }
    fn shape_points<'a>(&self,p:&'a Plan,ei:usize,e:&Emitter)->&'a [Vec4]{
        let count=e.point_count as usize;
        let first=if p.magic==plan::CHOICE_MAGIC{self.selected(p,p.choices.shapes[ei])*count}else{0};
        &p.points[ei][first..first+count]
    }
    pub fn active(&self) -> bool {
        self.phase != 0
    }
    pub fn lifecycle(&self) -> u32 {
        if self.paused != 0 { PAUSED } else { self.phase }
    }
    pub fn position(&self) -> Vec3 {
        self.current.position
    }
    fn factor(&self, param: u32) -> f32 {
        if param == 0 {
            1.
        } else {
            self.params[param as usize - 1][0]
        }
    }
    fn fade(&self) -> f32 {
        if self.phase == FADING {
            self.fade_left.saturating_sub(1) as f32 / self.fade_total as f32
        } else {
            1.
        }
    }
    fn movement(&self) -> Vec3 {
        sub(self.current.position, self.previous.position)
    }
}

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub struct Particle {
    pub body: ir::Particle,
    pub origin: Vec3,
    pub tint: Vec4,
    pub width: f32,
    pub stretch: f32,
    pub handle: u32,
    pub flags: u32,
    /// Native light publication rank (`1..=LAMP_CAPACITY`) or suppression status (`> LAMP_CAPACITY`).
    pub light_status: u32,
    pub ticks: u32,
    pub born: u32,
    pub ordinal: u32,
    pub id: u32,
    pub parent: u32,
    pub parent_emitter: u32,
}
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Pending {
    handle: u32,
    target: u32,
    count: u32,
    tick: u32,
    parent: u32,
    parent_emitter: u32,
    event: u32,
    ordinal: u32,
    point: Vec3,
    normal: Vec3,
    velocity: Vec3,
    tint: Vec4,
    attrs: Vec4,
    inherit: f32,
    flags: u32,
}
#[derive(Clone)]
pub struct State {
    pub tick: u32,
    pub fault: u32,
    started: u32,
    generation: u32,
    serial: u32,
    budget: u32,
    lookup_budget: u32,
    next_receipt: u32,
    receipts: Vec<Receipt>,
    instances: Vec<Instance>,
    emitters: [Stats; EMITTERS],
    heads: [u32; EMITTERS],
    side: u32,
    count: u32,
    pending: [Vec<Pending>; 2],
    particles: Vec<Particle>,
    pub scene_casts: [[u32; 2]; EMITTERS],
    /// How far the origin of a streamed world has moved since the level opened.
    /// Places written in the plan are those of the opening level, so add it to them.
    pub(crate) frame: Vec3,
}
impl Default for State {
    fn default() -> Self {
        Self::EMPTY
    }
}
pub const STATE_BYTES: usize = core::mem::size_of::<State>();

fn index(handle: u32) -> usize {
    ((handle.wrapping_sub(1)) & 255) as usize
}
fn slot(e: &Emitter, head: u32, pos: u32) -> usize {
    let k = head + pos;
    (e.first + if k < e.capacity { k } else { k - e.capacity }) as usize
}
fn inc(n: &mut u32, v: u32) {
    *n = n.saturating_add(v)
}
fn emitters(plan: &Plan) -> &[Emitter] {
    &plan.emitters[..plan.emitter_count as usize]
}
pub fn emitter(plan: &Plan, key: u32) -> Option<usize> {
    emitters(plan).iter().position(|e| e.key == key)
}
pub fn param(plan: &Plan, key: u32) -> Option<usize> {
    plan.params[..plan.param_count as usize]
        .iter()
        .position(|p| p.key == key)
}

impl State {
    /// Empty simulation state with zero heap allocations until instances or slots are needed.
    pub const EMPTY: Self = Self {
        tick: 0,
        fault: 0,
        started: 0,
        generation: 0,
        serial: 0,
        budget: 0,
        lookup_budget: 0,
        next_receipt: 0,
        receipts: Vec::new(),
        instances: Vec::new(),
        emitters: [Stats::ZERO; EMITTERS],
        heads: [0; EMITTERS],
        side: 0,
        count: 0,
        pending: [Vec::new(), Vec::new()],
        particles: Vec::new(),
        scene_casts: [[0; 2]; EMITTERS],
        frame: [0.; 3],
    };
    /// Ensure the particle pool has at least `slots` addressable cells.
    pub fn ensure_slots(&mut self, slots: usize) {
        if self.particles.len() < slots {
            self.particles.resize(slots, Particle::default());
        }
    }
    /// Current allocated particle pool capacity.
    pub fn slot_capacity(&self) -> usize {
        self.particles.len()
    }
    /// Current allocated instance table length.
    pub fn instance_len(&self) -> usize {
        self.instances.len()
    }
    pub fn stats(&self, emitter: usize) -> Stats {
        self.emitters.get(emitter).copied().unwrap_or_default()
    }
    pub fn inspect(&self, handle: u32) -> Option<&Instance> {
        self.instances
            .get(index(handle))
            .filter(|i| i.handle == handle && i.active())
    }
    pub fn particle(&self, plan: &Plan, emitter: usize, pos: usize) -> Option<&Particle> {
        let e = emitters(plan).get(emitter)?;
        if pos >= self.emitters[emitter].live as usize {
            return None;
        }
        self.particles.get(slot(e, self.heads[emitter], pos as u32))
    }
    pub fn queued(&self) -> u32 {
        self.count
    }

    /// Move every place in the world. Attached instances keep their offset.
    pub fn shift(&mut self, delta: Vec3) {
        let shift = |place: &mut Vec3| *place = add(*place, delta);
        shift(&mut self.frame);
        for v in &mut self.instances {
            shift(&mut v.previous.position);
            shift(&mut v.current.position);
            if v.owner == 0 {
                shift(&mut v.offset)
            }
            if v.has_surface != 0 {
                shift(&mut v.surface.point)
            }
        }
        for s in &mut self.emitters {
            if s.max_life != 0. {
                shift(&mut s.bounds_min);
                shift(&mut s.bounds_max)
            }
            if s.last_contact_tick != 0 {
                shift(&mut s.last_contact)
            }
            if s.last_child_tick != 0 {
                shift(&mut s.last_child)
            }
        }
        for queue in &mut self.pending {
            for event in queue {
                shift(&mut event.point)
            }
        }
        for a in &mut self.particles {
            shift(&mut a.body.position);
            shift(&mut a.body.previous);
            shift(&mut a.origin)
        }
    }

    /// Programs read and write the places of the opening level, as the plan does.
    fn at_opening(frame: Vec3, b: &mut ir::Particle, run: impl FnOnce(&mut ir::Particle) -> bool) -> bool {
        if frame == [0.; 3] {
            return run(b);
        }
        let (position, previous) = (b.position, b.previous);
        b.position = sub(position, frame);
        b.previous = sub(previous, frame);
        let given = b.position;
        let done = run(b);
        b.position = if b.position == given { position } else { add(b.position, frame) };
        b.previous = previous;
        done
    }

    // Each physical cell initially owns one unique low eleven-bit token.
    // Move a retired cell's token into the hole as active slots compact.
    // Active IDs stay stable even if earlier particles have shorter lives.
    #[inline]
    fn relocate(&mut self, src: usize, dst: usize) {
        if dst != src {
            let retired = self.particles[dst].id;
            self.particles[dst] = self.particles[src];
            self.particles[src].id = retired;
        }
    }

    /// Re-observing a tick, including from a second camera or shutter
    /// sample, does not integrate a second time or advance a random stream.
    pub fn step(&mut self, plan: &Plan, tick: u32, env: &mut impl Environment) {
        if self.started != 0 && tick <= self.tick {
            return;
        }
        if self.started == 0 && !validate::valid(plan) {
            self.fault = 1;
            return;
        }
        self.ensure_slots(plan.total_slots() as usize);
        self.started = 1;
        self.tick = tick;
        self.budget = birth_budget(plan);
        self.lookup_budget = self.budget.saturating_mul(4).max(8192);
        self.prepare(plan, env);
        let old = self.side as usize;
        let prior = self.pending[old].len();
        self.side = 1 - self.side;
        self.pending[self.side as usize].clear();
        self.count = 0;
        for s in &mut self.emitters {
            s.queued = 0
        }
        // Preserve paused queues ahead of new events. All delivered children
        // see a new tick and can only enqueue their own children for later.
        for j in 0..prior {
            let event = self.pending[old][j];
            if self.inspect(event.handle).is_some_and(|i| i.paused != 0) {
                self.enqueue(event)
            }
        }
        for (ei, e) in emitters(plan).iter().enumerate() {
            if self.emitters[ei].live > 0 {
                self.advance(plan, ei, e, env)
            }
        }
        let mut credits = spawn_credits(plan);
        if self.instances.iter().any(|v|v.active()&&v.quality.priority()!=0){
            self.admit_by_priority(plan,old,prior,&mut credits);
        }else{
            for j in 0..prior {
                let event = self.pending[old][j];
                if self.inspect(event.handle).is_some_and(|i| i.paused == 0) {
                    self.deliver(plan, event, &mut credits)
                }
            }
            for (ei, e) in emitters(plan).iter().enumerate() {
                self.emit(plan, ei, e, &mut credits);
            }
        }
        self.pending[old].clear();
        self.finish(plan);
        if plan.has_lights() {
            self.select_lights(plan);
        }
    }
}
