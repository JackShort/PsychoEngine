//! Smoke, fire and explosions on sparse bricks.
//!
//! Cells keep smoke, heat, fuel and flame at their middle and the speed on
//! their sides. A step fills sources and burns fuel, adds the forces, takes
//! out what squeezes the gas (Fedkiw, Stam and Jensen 2001) and lets
//! everything drift. After each step the card tells how much every brick
//! holds. Bricks with gas and their neighbors are simulated, one more layer
//! around them is open air, and the rest goes back to the pool.
use super::{
    device::{Gpu, Kernel, Res, Work},
    multigrid::{self, Fine, Grid, padded},
    noise,
};
use crate::{
    doc::{Body, Doc, ForceKind, Model, Noise, Shape},
    mesh::{Field, Solid, Stand},
    order::{Moment, Tally},
    volume::{self, CELLS, EDGE, Table, Volume},
};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use half::f16;
use std::collections::{BTreeSet, HashMap};
use wgpu::Buffer;

/// Cells that gas may cross in one step. More than 7 would leave the bricks
/// that a cell can see.
const CROSS: f32 = 2.5;
/// Steps in a frame at most. A frame that would need more is reported.
const STEPS: u32 = 48;
/// Less than this in every cell and a brick counts as empty: smoke, heat in
/// kelvin, fuel and flame.
const NOTHING: [f32; 4] = [1e-3, 1., 1e-3, 1e-2];
/// Memory if the recipe does not say, in MiB.
pub const MEMORY: u32 = 4096;
/// Bytes of a brick in all buffers of the finest level.
const BYTES: u64 = CELLS as u64 * (5 * 16 + 5 * 4) + 27 * 4 + 16 + 4 + 4 + 2 * 64;
/// The same for the marks of `detail`.
const MARKS: u64 = CELLS as u64 * 4 * 16;
/// Bytes that a brick needs in all. Coarse levels hold about a third as many
/// bricks where bricks are thin.
fn per_brick(marked: bool) -> u64 {
    BYTES + multigrid::COARSE / 3 + if marked { MARKS } else { 0 }
}
/// How far gas is pulled out of shape before its marks are laid anew: the
/// change of the speed over a metre, summed up over time.
const LIFE: f32 = 4.;
/// Marks stay for so many seconds at least, or their pattern would flicker.
const STAY: f32 = 0.12;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Step {
    dt: f32,
    h: f32,
    time: f32,
    ground: f32,
    origin: [f32; 4],
    wind: [f32; 4],
    counts: [u32; 4],
    gas: [f32; 4],
    more: [f32; 4],
    burn: [f32; 4],
    burn_more: [f32; 4],
    stir: [f32; 4],
    shred: [f32; 4],
    shifts: [[f32; 4]; 4],
    clear: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Thing {
    at: [f32; 4],
    size: [f32; 4],
    turn: [f32; 4],
    speed: [f32; 4],
    gives: [f32; 4],
    push: [f32; 4],
    more: [f32; 4],
    shift_a: [f32; 4],
    shift_b: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Push {
    at: [f32; 4],
    axis: [f32; 4],
    more: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Measure {
    most: [f32; 4],
    sums: [f32; 4],
    flow: [f32; 4],
    warm: [f32; 4],
}

/// How far the tatters of a model's layer go, in metres.
fn ragged(m: &Model, rough: f32, cell: f32) -> f32 {
    rough * m.layer(cell)
}
/// The fields of all models, as `field.wgsl` reads them.
pub fn packed(fields: &[&Field]) -> Vec<[u32; 4]> {
    let mut out = vec![[0u32; 4]; 2 * fields.len().max(1)];
    for (i, f) in fields.iter().enumerate() {
        let table = out.len() as u32;
        let (rows, rest) = f.table.as_chunks::<4>();
        out.extend(rows);
        let mut last = [0; 4];
        last[..rest.len()].copy_from_slice(rest);
        out.push(last);
        let cells = out.len() as u32;
        out.extend(f.cells.iter().map(|c| c.map(f32::to_bits)));
        let [x, y, z] = f.low.map(|x| x as u32);
        out[2 * i] = [x, y, z, table];
        let [x, y, z] = f.size.map(|x| x as u32);
        out[2 * i + 1] = [x, y, z, cells];
    }
    out
}

/// Why a simulation cannot go on.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// More bricks are needed than the memory holds.
    Full { bricks: usize, room: usize },
    Failed(String),
}
impl From<String> for Stop {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

/// Every active brick at one moment, exact enough to go on from.
#[derive(Clone, Default)]
struct State {
    places: Vec<[i32; 3]>,
    gas: Vec<[f16; 4]>,
    flow: Vec<[f16; 4]>,
    marks: Vec<Vec<[f16; 4]>>,
}

struct Buffers {
    room: usize,
    links: Buffer,
    places: Buffer,
    active: Buffer,
    solved: Buffer,
    gas: [Buffer; 2],
    flow: [Buffer; 2],
    spare: Buffer,
    /// Two sets of marks and their next state, if there is any `detail`.
    marks: Vec<Buffer>,
    kinds: Buffer,
    swell: Buffer,
    pressure: Buffer,
    want: Buffer,
    rest: Buffer,
    measures: Buffer,
}
impl Buffers {
    fn new(gpu: &Gpu, room: usize, wind: Vec3, marked: bool) -> Self {
        let wide = |name| gpu.buffer(name, (room * CELLS * 16) as u64);
        let thin = |name| gpu.buffer(name, (room * CELLS * 4) as u64);
        let small = |name, each: usize| gpu.buffer(name, (room * each) as u64);
        let out = Self {
            room,
            links: small("links", 27 * 4),
            places: small("places", 16),
            active: small("active", 4),
            solved: small("solved", 4),
            gas: [wide("gas"), wide("gas, next")],
            flow: [wide("flow"), wide("flow, next")],
            spare: wide("spare"),
            marks: if marked { ["marks 1", "marks 2", "marks 1, next", "marks 2, next"].map(wide).to_vec() } else { vec![] },
            kinds: thin("kinds"),
            swell: thin("swell"),
            pressure: thin("pressure"),
            want: thin("want"),
            rest: thin("rest"),
            measures: small("measures", 2 * size_of::<Measure>()),
        };
        gpu.queue.write_buffer(&out.kinds, (CELLS * 4) as u64, bytemuck::cast_slice(&[2u32; CELLS]));
        let air = vec![[wind.x, wind.y, wind.z, 0.]; CELLS];
        out.flow.iter().for_each(|b| gpu.queue.write_buffer(b, 0, bytemuck::cast_slice(&air)));
        out
    }
}

/// A model among the cells, where it stands now.
struct Standing {
    /// Which of the things it is.
    thing: usize,
    solid: std::sync::Arc<Solid>,
    /// How far around the surface it has to be known, in cells.
    band: f32,
    /// Where and in which pose it was when the field was made.
    known: Option<([f32; 4], Vec3)>,
    field: Field,
    /// Bricks that a source has to have, and the highest speed of its surface.
    bricks: Vec<[i32; 3]>,
    fastest: f32,
}

struct Kernels {
    fresh: Kernel,
    kinds: Kernel,
    matter: Kernel,
    whirl: Kernel,
    forces: Kernel,
    push: Kernel,
    before: Kernel,
    after: Kernel,
    gas_there: Kernel,
    gas_back: Kernel,
    flow_there: Kernel,
    flow_back: Kernel,
    carry: Kernel,
    carried: Kernel,
    unmarked: Kernel,
    measure: Kernel,
    pack: Kernel,
    lead: Kernel,
}

pub struct Solver<'a> {
    gpu: &'a Gpu,
    doc: Doc,
    kernels: Kernels,
    grid: Grid,
    noise: Buffer,
    models: Vec<Standing>,
    fields: Buffer,
    b: Buffers,
    /// Bricks that the memory allows, with the two that stand for the outside.
    limit: usize,
    origin: Vec3,
    pub time: f32,
    /// Bricks with gas, sorted.
    live: Vec<[i32; 3]>,
    slots: HashMap<[i32; 3], u32>,
    free: BTreeSet<u32>,
    /// All bricks in memory with their slots, sorted by place.
    active: Vec<([i32; 3], u32)>,
    solved: u32,
    measures: Vec<Measure>,
    /// Highest speed along an axis.
    speed: f32,
    /// What the next step multiplies smoke and heat with, so that drifting
    /// neither makes nor loses any.
    keep: [f32; 2],
    cycles: u32,
    /// Where the two sets of marks are in their lives. The second is half a
    /// life behind the first.
    turn: f32,
    /// Which marks the step at hand keeps.
    stay: [f32; 2],
    /// How the speed changes over a metre in the gas, on average.
    pull: f32,
    /// Lives of marks in a second, once a loop has settled for a number.
    laps: Option<f32>,
    /// Bricks that a loop wants besides its own.
    guests: Vec<[i32; 3]>,
    pub tally: Tally,
}

impl<'a> Solver<'a> {
    pub fn new(gpu: &'a Gpu, doc: &Doc) -> Res<Self> {
        let common = include_str!("../shaders/common.wgsl");
        // The number of the binding with the models, which each step has.
        let things = |binding: u32| [include_str!("../shaders/things.wgsl"), &include_str!("../shaders/field.wgsl").replace("FIELDS", &binding.to_string())].concat();
        let tile = include_str!("../shaders/noise.wgsl");
        let of = |name: &str, parts: &[&str], entry: &str, uses: &str| gpu.kernel(name, &(common.to_owned() + &parts.concat()), entry, uses);
        let drift = include_str!("../shaders/advect.wgsl");
        let project = include_str!("../shaders/project.wgsl");
        let kernels = Kernels {
            fresh: of("fresh", &[include_str!("../shaders/fresh.wgsl")], "fresh", "urrrwww"),
            kinds: of("kinds", &[&things(6), include_str!("../shaders/kinds.wgsl")], "kinds_of", "urrrwrr"),
            matter: of("matter", &[&things(11), tile, include_str!("../shaders/matter.wgsl")], "matter", "urrrrwwwrrrr"),
            whirl: of("whirl", &[include_str!("../shaders/whirl.wgsl")], "whirl_of", "urrrrw"),
            forces: of("forces", &[tile, include_str!("../shaders/forces.wgsl")], "forces_of", "urrrrrrwrr"),
            push: of("push", &[&things(8), include_str!("../shaders/flow.wgsl")], "push", "urrrrwrrr"),
            before: of("before", &[project], "before", "urrrrwrww"),
            after: of("after", &[project], "after", "urrrrwrww"),
            gas_there: of("gas there", &[drift], "gas_there", "urrrrrrwr"),
            gas_back: of("gas back", &[drift], "gas_back", "urrrrrrwr"),
            flow_there: of("flow there", &[drift], "flow_there", "urrrrrrwr"),
            flow_back: of("flow back", &[drift], "flow_back", "urrrrrrwr"),
            carry: of("carry", &[drift], "carry", "urrrrrrwrwr"),
            carried: of("carried", &[include_str!("../shaders/carried.wgsl")], "carried", "urrrrrrw"),
            unmarked: of("unmarked", &[include_str!("../shaders/unmarked.wgsl")], "unmarked", "urrrww"),
            measure: of("measure", &[include_str!("../shaders/measure.wgsl")], "measure", "urrrrrrrrwr"),
            pack: of("pack", &[include_str!("../shaders/pack.wgsl")], "pack", "urrrrrrw"),
            lead: of("lead", &[include_str!("../shaders/lead.wgsl")], "lead_to", "urrrurw"),
        };
        gpu.check()?;
        let limits = gpu.device.limits();
        let binding = limits.max_storage_buffer_binding_size.min(limits.max_buffer_size);
        let memory = u64::from(doc.memory.unwrap_or(MEMORY)) << 20;
        let marked = doc.detail.is_some();
        let limit = (memory / per_brick(marked)).min(binding / (CELLS as u64 * 16)).max(8) as usize;
        let room = limit.min(1024);
        let wind = Vec3::from(doc.wind);
        let mut models = vec![];
        for (thing, body) in doc.bodies().enumerate() {
            let Shape::Model(m) = &body.shape else { continue };
            let solid = m.solid.clone().ok_or_else(|| format!("the model `{}` was not loaded", m.name))?;
            let band = doc.sources.get(thing).map_or(2., |s| (m.layer(doc.cell) + 2. * ragged(m, s.rough, doc.cell)) / doc.cell + 2.);
            models.push(Standing { thing, solid, band, known: None, field: Field::default(), bricks: vec![], fastest: 0. });
        }
        Ok(Self {
            gpu,
            doc: doc.clone(),
            kernels,
            grid: Grid::new(gpu),
            noise: gpu.filled("noise", &noise::tile(doc.seed)),
            models,
            fields: gpu.buffer("fields", 16),
            b: Buffers::new(gpu, room, wind, marked),
            limit,
            // The ground is the side of a brick, so it cuts through no cell.
            origin: Vec3::new(0., doc.ground.unwrap_or(0.), 0.),
            time: -(doc.warm_frames() as f32) / doc.fps,
            live: vec![],
            slots: HashMap::new(),
            free: (2..room as u32).collect(),
            active: vec![],
            solved: 0,
            measures: vec![],
            speed: 0.,
            keep: [1.; 2],
            cycles: 3,
            turn: 0.,
            stay: [1.; 2],
            pull: 0.,
            laps: None,
            guests: vec![],
            tally: Tally::default(),
        })
    }
    pub fn bricks(&self) -> usize {
        self.active.len()
    }
    /// MiB that so many bricks need.
    pub fn memory(&self, bricks: usize) -> u64 {
        ((bricks + 2) as u64 * per_brick(self.doc.detail.is_some())).div_ceil(1 << 20)
    }
    /// The gas in numbers, and where there is any that shows.
    pub fn moment(&self) -> Moment {
        let cube = f64::from(self.doc.cell).powi(3);
        let most = |k: usize| self.measures.iter().map(|m| m.most[k]).fold(0f32, f32::max);
        let sum = |k: usize| self.measures.iter().map(|m| f64::from(m.sums[k])).sum::<f64>() * cube;
        // The first and the last cell that shows, in each brick that has one.
        let ends = self.active.iter().zip(&self.measures).filter(|(_, m)| m.flow[2] > 0.).flat_map(|((p, _), m)| {
            let rows = |k: usize| (m.flow[2] as u32 >> (8 * k) & 255) as u8;
            [std::array::from_fn(|k| p[k] * EDGE + rows(k).trailing_zeros() as i32), std::array::from_fn(|k| p[k] * EDGE + 7 - rows(k).leading_zeros() as i32)]
        });
        let corners = |(min, size): ([i32; 3], [i32; 3])| {
            let at = |p: [i32; 3]| (self.origin + Vec3::from(p.map(|x| x as f32)) * self.doc.cell).to_array();
            (at(min), at(std::array::from_fn(|k| min[k] + size[k])))
        };
        let visible = volume::bounds(ends).map(corners);
        let thin = shows(&self.doc) * 0.1;
        let any = self.active.iter().zip(&self.measures).filter(|(_, m)| m.flow[2] > 0. || m.most[0] > thin);
        let whole = volume::bounds(any.flat_map(|((p, _), _)| [p.map(|x| x * EDGE), p.map(|x| x * EDGE + 7)])).map(corners);
        Moment { frame: 0, bricks: self.active.len() as u32, smoke: sum(0) * f64::from(self.keep[0]), hottest: most(1) * self.keep[1], fastest: self.speed, fuel: sum(2), visible, whole }
    }

    /// The gas one frame later.
    pub fn frame(&mut self) -> Result<(), Stop> {
        let clock = std::time::Instant::now();
        let start = (self.time * self.doc.fps).round();
        let mut left = 1. / self.doc.fps;
        let mut taken = 0;
        while left > 1e-4 / self.doc.fps {
            let most = CROSS * self.doc.cell / self.expected().max(1e-3);
            // A speed that is not a number is no better than one without end.
            let needs = left / most;
            if needs.is_nan() || needs > 100. * STEPS as f32 {
                return Err(wild());
            }
            let count = ((left / most).ceil() as u32).max(1);
            if taken + count > STEPS && taken < STEPS {
                self.tally.hurried += u32::from(taken + 1 == STEPS || count > STEPS);
            }
            let dt = left / count.min((STEPS.saturating_sub(taken)).max(1)) as f32;
            self.step(dt)?;
            left -= dt;
            taken += 1;
        }
        // Frames are counted, so that times do not drift.
        self.time = (start + 1.) / self.doc.fps;
        self.tally.seconds += clock.elapsed().as_secs_f64();
        Ok(())
    }
    /// The highest speed that the next step may meet.
    fn expected(&self) -> f32 {
        let on = |s: &&crate::doc::Source| self.time + 1. / self.doc.fps >= s.start && s.stop.is_none_or(|t| self.time < t);
        let given = self.doc.sources.iter().filter(on).map(|s| {
            // From a model it only comes out of a layer.
            let wide = if let Shape::Model(m) = &s.body.shape { m.layer(self.doc.cell) * 3. } else { s.body.shape.reach() };
            let out = s.pressure.abs() * wide / 3.;
            let burning = if s.fuel > 0. { s.fuel.min(2.) * self.doc.burning.expand * self.doc.burning.rate * wide / 6. } else { 0. };
            Vec3::from(s.velocity).length() + s.spread.abs() + out + burning + s.body.place(self.time).1.length()
        });
        // The shell of a shock must not jump over cells.
        let end = self.time + 1. / self.doc.fps;
        let runs = |f: &&crate::doc::Force| f.kind == ForceKind::Shock && end >= f.start && (self.time - f.start) * f.speed < f.radius;
        let shocks = self.doc.forces.iter().filter(runs).map(|f| f.speed);
        // A wall that moves must not jump over the gas before it.
        let walls = self.models.iter().map(|m| if m.thing < self.doc.sources.len() { m.fastest } else { m.fastest * CROSS });
        given.chain(shocks).chain(walls).fold(self.speed, f32::max).max(Vec3::from(self.doc.wind).length())
    }

    fn step(&mut self, dt: f32) -> Result<(), Stop> {
        self.stand()?;
        let things = self.things(dt);
        self.lay_out(&things, dt)?;
        self.age(dt);
        let count = self.active.len() as u32;
        self.tally.steps += 1;
        self.time += dt;
        if count == 0 {
            return Ok(());
        }
        let (gpu, k, b) = (self.gpu, &self.kernels, &self.b);
        let set = gpu.uniform(&self.settings(dt));
        let things = gpu.filled("things", &if things.is_empty() { vec![Thing::default()] } else { things });
        let forces = gpu.filled("forces", &self.forces());
        let fine = Fine { links: &b.links, list: &b.solved, count: self.solved, kinds: &b.kinds, pressure: &b.pressure, want: &b.want, rest: &b.rest };
        let head = [&set, &b.links, &b.places, &b.active];
        let with = |more: &[&'_ Buffer]| -> Vec<Buffer> { head.iter().chain(more).map(|b| (*b).clone()).collect() };
        let run = |work: &mut Work, kernel: &Kernel, more: &[&Buffer], count: u32| {
            let all = with(more);
            work.bricks(kernel, &all.iter().collect::<Vec<_>>(), count);
        };
        let solved = [&set, &b.links, &b.places, &b.solved];
        let mut w = gpu.work();
        run(&mut w, &k.kinds, &[&b.kinds, &things, &self.fields], count);
        self.grid.kinds(&mut w, &fine);
        run(&mut w, &k.matter, &[&b.kinds, &b.gas[0], &b.flow[0], &b.swell, &things, &self.noise, &forces, &self.fields], count);
        run(&mut w, &k.whirl, &[&b.flow[0], &b.spare], count);
        run(&mut w, &k.forces, &[&b.gas[0], &b.flow[0], &b.spare, &b.gas[1], &forces, &self.noise], count);
        run(&mut w, &k.push, &[&b.kinds, &b.flow[0], &b.gas[1], &things, &self.fields], count);
        let mut each: Vec<&Buffer> = solved.to_vec();
        each.extend([&b.kinds, &b.flow[0], &b.swell, &b.pressure, &b.want]);
        w.bricks(&k.before, &each, self.solved);
        w.go();
        // Each on its own: eight of them over a full memory take long, and a
        // driver resets the card when one submission runs for two seconds.
        for _ in 0..self.cycles {
            let mut w = gpu.work();
            self.grid.cycle(&mut w, &fine);
            w.go();
        }
        let mut w = gpu.work();
        run(&mut w, &k.after, &[&b.kinds, &b.flow[0], &b.swell, &b.pressure, &b.want], count);
        w.go();
        let mut w = gpu.work();
        run(&mut w, &k.gas_there, &[&b.flow[0], &b.gas[0], &b.gas[0], &b.spare, &b.kinds], count);
        run(&mut w, &k.gas_back, &[&b.flow[0], &b.gas[0], &b.spare, &b.gas[1], &b.kinds], count);
        if let [one, two, next_one, next_two] = b.marks.as_slice() {
            run(&mut w, &k.carry, &[&b.flow[0], one, two, next_one, &b.kinds, next_two, &b.gas[0]], count);
        }
        run(&mut w, &k.flow_there, &[&b.flow[0], &b.flow[0], &b.flow[0], &b.spare, &b.kinds], count);
        run(&mut w, &k.flow_back, &[&b.flow[0], &b.flow[0], &b.spare, &b.flow[1], &b.kinds], count);
        run(&mut w, &k.measure, &[&b.kinds, &b.gas[1], &b.gas[0], &b.flow[0], &b.swell, &b.measures, &b.want], count);
        w.go();
        self.b.gas.swap(0, 1);
        self.b.flow.swap(0, 1);
        // The next state is the state now.
        let half = self.b.marks.len() / 2;
        self.b.marks.rotate_left(half);
        self.read_measures(count)
    }

    /// Move the marks on in their lives. They grow old by how much the gas is
    /// pulled out of shape. A loop has a whole number of lives.
    fn age(&mut self, dt: f32) {
        self.stay = [1.; 2];
        if self.doc.detail.is_none() {
            return;
        }
        if let Some(r) = &self.doc.repeat
            && self.laps.is_none()
            && self.time >= -self.doc.warm * 0.5
        {
            self.laps = Some((r.seconds * self.pull / LIFE).round().clamp(1., (r.seconds / STAY).max(1.)) / r.seconds);
        }
        let turn = self.turn + dt * self.laps.unwrap_or((self.pull / LIFE).min(1. / STAY));
        if self.turn < 0.5 && turn >= 0.5 {
            self.stay[1] = 0.;
        }
        if turn >= 1. {
            self.stay[0] = 0.;
        }
        self.turn = turn.fract();
    }

    fn read_measures(&mut self, count: u32) -> Result<(), Stop> {
        let bytes = u64::from(count) * 2 * size_of::<Measure>() as u64;
        // `want` is left as it was before the pressure, so its size tells how
        // much swelling there was to take out.
        let raw = self.gpu.fetch(&[(&self.b.measures, bytes)])?;
        let halves: Vec<Measure> = bytemuck::pod_collect_to_vec(&raw[0]);
        self.measures = halves
            .as_chunks::<2>()
            .0
            .iter()
            .map(|h| Measure {
                most: std::array::from_fn(|k| h[0].most[k].max(h[1].most[k])),
                sums: std::array::from_fn(|k| h[0].sums[k] + h[1].sums[k]),
                flow: [h[0].flow[0].max(h[1].flow[0]), h[0].flow[1] + h[1].flow[1], (h[0].flow[2] as u32 | h[1].flow[2] as u32) as f32, h[0].flow[3] + h[1].flow[3]],
                warm: std::array::from_fn(|k| h[0].warm[k] + h[1].warm[k]),
            })
            .collect();
        let sum = |f: &dyn Fn(&Measure) -> f32| self.measures.iter().map(|m| f64::from(f(m))).sum::<f64>();
        let (after, before, cells) = (sum(&|m| m.sums[0]), sum(&|m| m.sums[1]), sum(&|m| m.sums[3]).max(1.));
        self.speed = self.measures.iter().map(|m| m.flow[0]).fold(0., f32::max);
        // The largest of several numbers passes over one that is none.
        if self.measures.iter().any(|m| !m.sums.iter().chain(&m.flow).all(|x| x.is_finite())) || !self.speed.is_finite() || !after.is_finite() {
            return Err(wild());
        }
        let kept = |after: f64, before: f64| if after > 1e-6 && before > 1e-6 { (before / after) as f32 } else { 1. };
        let (keep, warm) = (kept(after, before), kept(sum(&|m| m.warm[0]), sum(&|m| m.warm[1])));
        self.keep = [keep, warm].map(|k| k.clamp(0.8, 1.25));
        let pull = (sum(&|m| m.warm[2]) / sum(&|m| m.warm[3]).max(1e-6)).sqrt() as f32;
        // A loop counts its lives from what is usual.
        self.pull = if self.doc.repeat.is_some() { self.pull + (pull - self.pull) * 0.05 } else { pull };
        let t = &mut self.tally;
        t.corrected = t.corrected.max((keep - 1.).abs());
        t.warmed = t.warmed.max((warm - 1.).abs());
        let left = (sum(&|m| m.flow[1]) / cells).sqrt() as f32 / self.doc.cell;
        let first = (sum(&|m| m.flow[3]) / cells).sqrt() as f32 / self.doc.cell;
        t.swelling = t.swelling.max(left);
        t.swelling_mean += (left - t.swelling_mean) / t.steps as f32;
        let share = if first > 1e-3 { left / first } else { 0. };
        t.swelling_share = t.swelling_share.max(share);
        // A harder problem gets more rounds in the next step.
        self.cycles = if share > 0.02 { (self.cycles + 1).min(8) } else if share < 0.004 { (self.cycles - 1).max(2) } else { self.cycles };
        t.bricks_most = t.bricks_most.max(self.active.len() as u32);
        t.cells_most = t.cells_most.max(self.active.len() as u64 * CELLS as u64);
        t.work += self.active.len() as f64 * CELLS as f64;
        t.bytes = t.bytes.max(self.b.room as u64 * (BYTES + if self.b.marks.is_empty() { 0 } else { MARKS }) + self.grid.bytes());
        Ok(())
    }

    /// Which bricks are needed now, and where each one lies in memory.
    fn lay_out(&mut self, things: &[Thing], dt: f32) -> Result<(), Stop> {
        let h = self.doc.cell;
        let edge = h * EDGE as f32;
        let mut want: BTreeSet<[i32; 3]> = self.guests.iter().copied().collect();
        for ((p, _), m) in self.active.iter().zip(&self.measures) {
            if (0..4).any(|k| m.most[k] > NOTHING[k]) {
                want.insert(*p);
            }
        }
        let sources = self.doc.sources.len();
        for (n, t) in things[..sources].iter().enumerate() {
            // Where a source works, there have to be bricks to fill.
            if t.speed[3] > 0. && let Some(m) = self.models.iter().find(|m| m.thing == n) {
                if m.bricks.len() > self.limit {
                    return Err(Stop::Full { bricks: m.bricks.len(), room: self.limit });
                }
                want.extend(&m.bricks);
            } else if t.speed[3] > 0. {
                let reach = t.speed[3] + (Vec3::new(t.speed[0], t.speed[1], t.speed[2]) * dt).length();
                let at = Vec3::new(t.at[0], t.at[1], t.at[2]) - self.origin;
                let (lo, hi) = (((at - reach) / edge).floor().as_ivec3(), ((at + reach) / edge).floor().as_ivec3());
                let many = (hi - lo + 1).as_i64vec3();
                if many.x * many.y * many.z > self.limit as i64 * 8 {
                    return Err(Stop::Full { bricks: (many.x * many.y * many.z) as usize, room: self.limit });
                }
                for z in lo.z..=hi.z {
                    for y in lo.y..=hi.y {
                        for x in lo.x..=hi.x {
                            // Corners of a ball's box are far outside of it.
                            let near = (at / edge).clamp(Vec3::new(x as f32, y as f32, z as f32), Vec3::new(x as f32 + 1., y as f32 + 1., z as f32 + 1.));
                            if (near * edge).distance(at) <= reach {
                                want.insert([x, y, z]);
                            }
                        }
                    }
                }
            }
        }
        let floor = self.doc.ground.is_some();
        let live: Vec<[i32; 3]> = want.into_iter().filter(|p| !floor || p[1] >= 0).collect();
        if live == self.live && !self.active.is_empty() {
            return Ok(());
        }
        let over = |list: Vec<[i32; 3]>| -> Vec<[i32; 3]> { list.into_iter().filter(|p| !floor || p[1] >= 0).collect() };
        let solved = over(grown(&live));
        let all = over(grown(&solved));
        if all.len() + 2 > self.limit {
            return Err(Stop::Full { bricks: all.len(), room: self.limit - 2 });
        }
        let table = Table::new(all.iter().map(|p| (*p, 0)));
        let gone: Vec<([i32; 3], u32)> = self.active.iter().copied().filter(|(p, _)| table.get(*p).is_none()).collect();
        for ((p, _), m) in self.active.iter().zip(&self.measures) {
            if table.get(*p).is_none() {
                self.tally.dropped += f64::from(m.sums[0]) * f64::from(h).powi(3);
            }
        }
        self.tally.freed += gone.len() as u64;
        for (p, slot) in gone {
            self.slots.remove(&p);
            self.free.insert(slot);
        }
        if all.len() + 2 > self.b.room {
            self.grow(all.len() + 2);
        }
        let mut fresh = vec![];
        for p in &all {
            if !self.slots.contains_key(p) {
                let slot = self.free.pop_first().ok_or_else(|| Stop::Failed("the brick pool is empty".into()))?;
                self.slots.insert(*p, slot);
                fresh.push((*p, slot));
            }
        }
        self.tally.woken += fresh.len() as u64;
        self.active = all.iter().map(|p| (*p, self.slots[p])).collect();
        self.measures.clear();
        let inner: Vec<([i32; 3], u32)> = solved.iter().map(|p| (*p, self.slots[p])).collect();
        self.solved = inner.len() as u32;
        let table = Table::new(self.active.iter().copied());
        let slots = self.active.iter().map(|a| a.1 as usize + 1).max().unwrap_or(2).max(2);
        let write = |b: &Buffer, data: &[u8]| self.gpu.queue.write_buffer(b, 0, data);
        write(&self.b.links, bytemuck::cast_slice(&multigrid::links(&self.active, &table, floor, slots)));
        let mut places = vec![[0i32; 4]; slots];
        self.active.iter().for_each(|(p, s)| places[*s as usize] = [p[0], p[1], p[2], 0]);
        inner.iter().for_each(|(_, s)| places[*s as usize][3] = 1);
        write(&self.b.places, bytemuck::cast_slice(&places));
        write(&self.b.active, bytemuck::cast_slice(&padded(&self.active, self.b.room)));
        write(&self.b.solved, bytemuck::cast_slice(&padded(&inner, self.b.room)));
        self.grid.rebuild(self.gpu, &inner, floor, self.b.room);
        if !fresh.is_empty() {
            let list = self.gpu.filled("fresh", &padded(&fresh, usize::MAX));
            let set = self.gpu.uniform(&self.settings(0.));
            let mut w = self.gpu.work();
            let b = &self.b;
            w.bricks(&self.kernels.fresh, &[&set, &b.links, &b.places, &list, &b.gas[0], &b.flow[0], &b.pressure], fresh.len() as u32);
            if let [one, two, ..] = b.marks.as_slice() {
                w.bricks(&self.kernels.unmarked, &[&set, &b.links, &b.places, &list, one, two], fresh.len() as u32);
            }
            w.go();
        }
        self.live = live;
        Ok(())
    }
    /// A larger pool with the same gas in it.
    fn grow(&mut self, need: usize) {
        let room = (need * 3 / 2).max(self.b.room * 2).min(self.limit);
        let old = std::mem::replace(&mut self.b, Buffers::new(self.gpu, room, Vec3::from(self.doc.wind), self.doc.detail.is_some()));
        let mut w = self.gpu.work();
        let marks = old.marks.iter().zip(&self.b.marks).take(2);
        for (from, to) in [(&old.gas[0], &self.b.gas[0]), (&old.flow[0], &self.b.flow[0]), (&old.pressure, &self.b.pressure)].into_iter().chain(marks) {
            w.encoder.copy_buffer_to_buffer(from, 0, to, 0, from.size());
        }
        w.go();
        self.free.extend(old.room as u32..room as u32);
    }

    fn settings(&self, dt: f32) -> Step {
        let d = &self.doc;
        let four = |a: f32, b: f32, c: f32, e: f32| [a, b, c, e];
        let wind = Vec3::from(d.wind);
        let (stir, a) = self.pattern(&d.turbulence, 0);
        let (shred, b) = self.pattern(&d.breakup, 1);
        Step {
            dt,
            h: d.cell,
            time: self.time,
            ground: d.ground.unwrap_or(-1e30),
            origin: self.origin.extend(0.).to_array(),
            wind: wind.extend(d.air).to_array(),
            counts: [d.sources.len() as u32, d.colliders.len() as u32, self.forces().iter().filter(|f| f.more[0] > 0.).count() as u32, shows(d).to_bits()],
            gas: four(d.gas.lift, d.gas.weight, d.gas.fade, d.gas.cool),
            more: four(d.gas.swirl, d.gas.drag, self.keep[0], self.keep[1]),
            burn: four(d.burning.rate, d.burning.ignition, d.burning.heat, d.burning.soot),
            burn_more: four(d.burning.expand, d.burning.flame, d.burning.glow, d.burning.smother),
            stir,
            shred,
            shifts: [a[0], a[1], b[0], b[1]],
            clear: [d.gas.clear, self.stay[0], self.stay[1], 0.],
        }
    }
    /// Two places in the noise tile and the share of the second. In a loop the
    /// patterns come back after a whole number of changes.
    fn change(&self, speed: f32, salt: u32) -> ([[f32; 4]; 2], f32) {
        let mut rate = speed;
        let mut cycle = i64::MAX;
        if let Some(r) = &self.doc.repeat {
            cycle = ((r.seconds * speed).round() as i64).max(if speed > 0. { 1 } else { i64::MAX });
            if cycle < i64::MAX {
                rate = cycle as f32 / (self.doc.frames() as f32 / self.doc.fps);
            }
        }
        let phase = self.time * rate;
        let first = phase.floor() as i64;
        let place = |i: i64| {
            let n = i.rem_euclid(cycle) as u32;
            let mut hash = blake3::Hasher::new();
            for part in [self.doc.seed, salt, n] {
                hash.update(&part.to_le_bytes());
            }
            let b = *hash.finalize().as_bytes();
            let one = |k: usize| f32::from(u16::from_le_bytes([b[k], b[k + 1]])) / 65536.;
            [one(0), one(2), one(4), 0.]
        };
        ([place(first), place(first + 1)], phase - first as f32)
    }
    fn pattern(&self, n: &Noise, salt: u32) -> ([f32; 4], [[f32; 4]; 2]) {
        let (mut shifts, share) = self.change(n.speed, salt);
        // A whirl is about two knots of the tile across. One of fewer than
        // four cells would only leave stripes.
        let tiles = 2. * noise::WHIRL as f32 / noise::EDGE as f32 / n.scale.max(4. * self.doc.cell);
        // The pattern travels with the wind, or it would comb the smoke that
        // blows through it. In a loop it goes on by whole tiles.
        let mut pace = Vec3::from(self.doc.wind) * tiles;
        if let Some(r) = &self.doc.repeat {
            pace = (pace * r.seconds).round() / r.seconds;
        }
        let way = (pace * self.time).fract();
        for s in &mut shifts {
            (0..3).for_each(|k| s[k] -= way[k]);
        }
        let left = if n.settle > 0. { (-self.time.max(0.) / n.settle).exp() } else { 1. };
        ([n.strength * left, tiles, share, 0.], shifts)
    }
    /// Work out where the models are among the cells, if they moved.
    fn stand(&mut self) -> Result<(), Stop> {
        let mut moved = false;
        for m in &mut self.models {
            let Some(body) = self.doc.bodies().nth(m.thing) else { continue };
            let Shape::Model(shape) = &body.shape else { continue };
            let (at, speed) = body.place(self.time);
            let time = if m.solid.mesh.moves() { self.time * shape.pace } else { 0. };
            let now = (at.extend(time).to_array(), speed);
            if m.known == Some(now) {
                continue;
            }
            let wall = m.thing >= self.doc.sources.len();
            let stand = Stand { solid: &m.solid, time, pace: shape.pace, scale: Vec3::from(shape.scale), turn: body.rotation(), at: at - self.origin, speed, cell: self.doc.cell };
            m.field = Field::new(&stand, m.band, wall)?;
            m.bricks = if wall { vec![] } else { m.field.within(m.band) };
            (m.known, m.fastest, moved) = (Some(now), m.field.fastest(), true);
        }
        if moved {
            let fields: Vec<&Field> = self.models.iter().map(|m| &m.field).collect();
            self.fields = self.gpu.filled("fields", &packed(&fields));
        }
        Ok(())
    }
    fn body(&self, body: &Body) -> Thing {
        let (kind, size) = match &body.shape {
            Shape::Sphere { radius } => (0., [*radius, 0., 0., 0.]),
            Shape::Box { size: [x, y, z] } => (1., [*x, *y, *z, 0.]),
            Shape::Capsule { radius, height } => (2., [*radius, *height, 0., 0.]),
            Shape::Ring { radius, thick } => (3., [*radius, *thick, 0., 0.]),
            Shape::Cone { radius, top, height } => (4., [*radius, *top, *height, 0.]),
            // Where its field begins is filled in below.
            Shape::Model(_) => (5., [0.; 4]),
        };
        let (at, speed) = body.place(self.time);
        Thing { at: at.extend(kind).to_array(), size, turn: body.rotation().conjugate().to_array(), speed: speed.extend(0.).to_array(), ..Thing::default() }
    }
    fn things(&self, dt: f32) -> Vec<Thing> {
        let mut out = vec![];
        for (n, s) in self.doc.sources.iter().enumerate() {
            let mut t = self.body(&s.body);
            let on = self.time + dt * 0.5 >= s.start && s.stop.is_none_or(|stop| self.time + dt * 0.5 < stop);
            if on {
                let model = if let Shape::Model(m) = &s.body.shape { Some(m) } else { None };
                let reach = s.body.shape.reach();
                let rough = model.map_or(s.rough * reach * 0.5, |m| ragged(m, s.rough, self.doc.cell));
                let layer = model.map_or(0., |m| m.layer(self.doc.cell));
                let grain = if s.grain > 0. { s.grain } else { reach * 0.3 };
                // The field of a model has its speed.
                let speed = if model.is_some() { Vec3::ZERO } else { Vec3::from_slice(&t.speed) };
                t.size[1] += layer;
                t.speed[3] = reach + layer + 2. * rough + 2. * self.doc.cell;
                t.gives = [s.smoke, s.heat, s.fuel, f32::from(u8::from(s.add))];
                t.push = (Vec3::from(s.velocity) + speed).extend(s.spread).to_array();
                let ([a, b], share) = self.change(s.flicker, 16 + n as u32);
                t.more = [s.pressure, rough, 2. * noise::WHIRL as f32 / noise::EDGE as f32 / grain, share];
                (t.shift_a, t.shift_b) = (a, b);
                let moves = speed != Vec3::ZERO || self.models.iter().any(|m| m.thing == n && m.fastest > 0.) || s.velocity != [0.; 3] || s.spread != 0.;
                t.shift_a[3] = f32::from(u8::from(moves));
            }
            out.push(t);
        }
        out.extend(self.doc.colliders.iter().map(|c| self.body(&c.body)));
        for (i, m) in self.models.iter().enumerate() {
            out[m.thing].size[0] = 2. * i as f32;
        }
        out
    }
    fn forces(&self) -> Vec<Push> {
        let mut out: Vec<Push> = self
            .doc
            .forces
            .iter()
            .filter(|f| self.time >= f.start && f.stop.is_none_or(|t| self.time < t))
            .map(|f| {
                let kind = match f.kind {
                    ForceKind::Push => 0.,
                    ForceKind::Vortex => 1.,
                    ForceKind::Attract => 2.,
                    ForceKind::Drag => 3.,
                    ForceKind::Shock => 4.,
                };
                let axis = Vec3::from(f.axis).normalize_or(Vec3::Y);
                let thick = (f.radius * 0.12).max(2. * self.doc.cell);
                Push { at: Vec3::from(f.at).extend(kind).to_array(), axis: axis.extend(f.strength).to_array(), more: [f.radius, (self.time - f.start).max(0.) * f.speed, thick, f.speed.max(1e-3)] }
            })
            .collect();
        if out.is_empty() {
            out.push(Push::default());
        }
        out
    }

    /// The gas as it is now, without the empty bricks.
    pub fn volume(&self) -> Res<Volume> {
        let holds = |m: &Measure| (0..4).any(|k| m.most[k] > NOTHING[k]);
        let list: Vec<([i32; 3], u32)> = self.active.iter().zip(&self.measures).filter(|(_, m)| holds(m)).map(|(a, _)| *a).collect();
        let mut out = Volume { cell: self.doc.cell, origin: self.origin.to_array(), time: self.time, places: list.iter().map(|l| l.0).collect(), ..Volume::default() };
        if list.is_empty() {
            return Ok(out);
        }
        let (gpu, b) = (self.gpu, &self.b);
        let size = (list.len() * CELLS * 16) as u64;
        let slots = gpu.filled("kept", &padded(&list, usize::MAX));
        let packed = gpu.buffer("packed", size);
        let set = gpu.uniform(&self.settings(0.));
        let mut w = gpu.work();
        w.bricks(&self.kernels.whirl, &[&set, &b.links, &b.places, &b.active, &b.flow[0], &b.spare], self.active.len() as u32);
        w.bricks(&self.kernels.pack, &[&set, &b.links, &b.places, &slots, &b.gas[0], &b.flow[0], &b.spare, &packed], list.len() as u32);
        let drifts = (list.len() * CELLS / 8 * 16) as u64;
        let carried = gpu.buffer("carried", drifts);
        if let [one, two, ..] = b.marks.as_slice() {
            w.bricks(&self.kernels.carried, &[&set, &b.links, &b.places, &slots, &b.gas[0], one, two, &carried], list.len() as u32);
            // Neither counts in the moment when its marks are laid.
            out.turns = [(self.turn * std::f32::consts::PI).sin().powi(2), (self.turn * std::f32::consts::PI).cos().powi(2)];
        }
        w.go();
        let raw = gpu.fetch(&[(&packed, size), (&carried, if b.marks.is_empty() { 0 } else { drifts })])?;
        let cells: &[[[f16; 4]; 2]] = bytemuck::try_cast_slice(&raw[0]).map_err(|e| e.to_string())?;
        out.gas = cells.iter().map(|c| c[0]).collect();
        out.motion = cells.iter().map(|c| c[1]).collect();
        out.drift = bytemuck::pod_collect_to_vec(&raw[1]);
        out.bound();
        Ok(out)
    }

    fn state(&self) -> Res<State> {
        let slots = self.active.iter().map(|a| a.1 as usize + 1).max().unwrap_or(0);
        let size = (slots * CELLS * 16) as u64;
        let marks = self.b.marks.iter().take(2);
        let raw = self.gpu.fetch(&[&self.b.gas[0], &self.b.flow[0]].into_iter().chain(marks).map(|b| (b, size)).collect::<Vec<_>>())?;
        let take = |raw: &[u8]| -> Vec<[f16; 4]> {
            let cells: Vec<[f32; 4]> = bytemuck::pod_collect_to_vec(raw);
            self.active.iter().flat_map(|(_, s)| cells[*s as usize * CELLS..][..CELLS].iter().map(|c| c.map(f16::from_f32)).collect::<Vec<_>>()).collect()
        };
        Ok(State { places: self.active.iter().map(|a| a.0).collect(), gas: take(&raw[0]), flow: take(&raw[1]), marks: raw[2..].iter().map(|r| take(r)).collect() })
    }
    /// Bring the gas closer to a state, by a share of the way.
    fn lead(&mut self, goal: &State, share: f32) -> Result<(), Stop> {
        let (gpu, b) = (self.gpu, &self.b);
        let slots = self.active.iter().map(|a| a.1 as usize + 1).max().unwrap_or(0);
        let mut gas = vec![[0f32; 4]; slots * CELLS];
        let wind = Vec3::from(self.doc.wind).extend(0.).to_array();
        let mut flow = vec![wind; slots * CELLS];
        let mut marks = vec![vec![[0f32; 4]; slots * CELLS]; goal.marks.len()];
        for (n, p) in goal.places.iter().enumerate() {
            if let Some(s) = self.slots.get(p) {
                let to = *s as usize * CELLS;
                for i in 0..CELLS {
                    gas[to + i] = goal.gas[n * CELLS + i].map(f16::to_f32);
                    flow[to + i] = goal.flow[n * CELLS + i].map(f16::to_f32);
                    for (to_, from) in marks.iter_mut().zip(&goal.marks) {
                        to_[to + i] = from[n * CELLS + i].map(f16::to_f32);
                    }
                }
            }
        }
        let share = gpu.uniform(&[share, 0f32, 0., 0.]);
        let set = gpu.uniform(&self.settings(0.));
        for (goal, now) in [(gas, &b.gas[0]), (flow, &b.flow[0])].into_iter().chain(marks.into_iter().zip(&b.marks)) {
            let goal = gpu.filled("goal", &goal);
            let mut w = gpu.work();
            w.bricks(&self.kernels.lead, &[&set, &b.links, &b.places, &b.active, &share, &goal, now], self.active.len() as u32);
            w.go();
        }
        // What each brick holds has changed.
        let mut w = gpu.work();
        w.bricks(&self.kernels.measure, &[&set, &b.links, &b.places, &b.active, &b.kinds, &b.gas[0], &b.gas[0], &b.flow[0], &b.swell, &b.measures, &b.want], self.active.len() as u32);
        w.go();
        let (keep, tally) = (self.keep, self.tally.clone());
        self.read_measures(self.active.len() as u32)?;
        (self.keep, self.tally) = (keep, tally);
        Ok(())
    }
}

/// Smoke of which the width of a brick hides a tenth.
fn shows(doc: &Doc) -> f32 {
    0.1 / (8. * doc.cell * doc.look.density.max(1e-3))
}
fn wild() -> Stop {
    Stop::Failed("the simulation left all bounds. Use smaller forces, speeds or pressures".into())
}
/// `list` with every brick that touches one of it, sorted.
fn grown(list: &[[i32; 3]]) -> Vec<[i32; 3]> {
    let Some((min, size)) = volume::bounds(list.iter().copied()) else { return vec![] };
    let size: [usize; 3] = size.map(|s| s as usize + 2);
    let steps = |p: [i32; 3]| (0..27).map(move |n| [p[0] + n / 9 - 1, p[1] + n / 3 % 3 - 1, p[2] + n % 3 - 1]);
    if size.iter().map(|&s| s as u64).product::<u64>() > 1 << 25 {
        return list.iter().flat_map(|p| steps(*p)).collect::<BTreeSet<_>>().into_iter().collect();
    }
    let mut marks = vec![false; size.iter().product()];
    for p in list {
        let i: [usize; 3] = std::array::from_fn(|k| (p[k] - min[k]) as usize);
        for x in i[0]..i[0] + 3 {
            for y in i[1]..i[1] + 3 {
                let row = (x * size[1] + y) * size[2] + i[2];
                marks[row..row + 3].fill(true);
            }
        }
    }
    let mut out = vec![];
    for (i, _) in marks.iter().enumerate().filter(|(_, m)| **m) {
        let at = [i / size[2] / size[1], i / size[2] % size[1], i % size[2]];
        out.push(std::array::from_fn(|k| at[k] as i32 + min[k] - 1));
    }
    out
}

/// A whole simulation, frame by frame, with its run-up and its loop.
pub struct Take<'a> {
    pub solver: Solver<'a>,
    /// Frames done, counted from the first picture.
    pub frame: i64,
    /// The states before the first picture, which a loop comes back to.
    earlier: Vec<State>,
    blend: i64,
}
impl<'a> Take<'a> {
    pub fn new(gpu: &'a Gpu, doc: &Doc) -> Res<Self> {
        let blend = doc.repeat.as_ref().map_or(0, |r| ((r.blend * doc.fps).round() as i64).clamp(1, i64::from(doc.frames())));
        Ok(Self { solver: Solver::new(gpu, doc)?, frame: -i64::from(doc.warm_frames()), earlier: vec![], blend })
    }
    /// One frame further. `frame` 0 is the first picture.
    pub fn advance(&mut self) -> Result<(), Stop> {
        let last = i64::from(self.solver.doc.frames());
        let turn = self.frame + 1 - (last - self.blend);
        if self.blend > 0 && turn > 0 && !self.earlier.is_empty() {
            let known = self.earlier.len() as i64;
            let goal = self.earlier[(turn - 1 - (self.blend - known)).clamp(0, known - 1) as usize].clone();
            self.solver.guests = goal.places.clone();
            self.solver.frame()?;
            let ease = |k: i64| { let t = k as f32 / self.blend as f32; t * t * (3. - 2. * t) };
            let share = if turn >= self.blend { 1. } else { 1. - (1. - ease(turn)) / (1. - ease(turn - 1)) };
            self.solver.lead(&goal, share)?;
        } else {
            self.solver.frame()?;
        }
        self.frame += 1;
        if self.blend > 0 && self.frame > -self.blend && self.frame <= 0 {
            self.earlier.push(self.solver.state()?);
        }
        Ok(())
    }
}
