//! The probe grids around the player, and which probes are traced each frame.
//!
//! Three grids of growing cells follow the focus along all three axes. A
//! probe's record stays in one slot, the remainder of its world cell, while a
//! grid moves: a step replaces one plane of probes and leaves the others.
//! World cells count from where the level opened, so they stay the same when
//! a streamed world moves its origin.
//! A changed light or object restarts the probes it can reach, those are
//! traced again until their average settles, and then they rest.
//! The CPU decides all of it from the scene's own values, never from a GPU
//! readback, so a run of frames always schedules the same rays.
use art::*;
use glam::IVec3;

/// Samples a probe averages before it rests. One whose light changed stays at
/// `AROUND` on the way for its level's `hold` updates, where every new sample
/// keeps the same share. A plain mean would settle before the old light of a
/// closed room has gone through its many bounces. A new probe has no old light
/// and goes straight on: held there, its light swings with the few samples.
pub(super) const REST: u8 = 40;
/// Samples a resting probe goes on to hold from its occasional updates, which
/// steadies light from a small bright spot that few rays meet.
const MOST: u8 = 56;
/// A probe that nothing has woken for so many turns after that, about half a minute, holds
/// `MORE_HELD` samples more every `EVERY` turns, up to `STEPS` times. Its few rays would
/// otherwise keep moving the light of a still wall by a percent. What no rule below foresaw
/// then takes a minute and a half to show instead of half a minute.
const QUIET: u8 = 14;
const EVERY: u8 = 6;
const STEPS: u8 = 5;
#[cfg(test)]
const MORE_HELD: u32 = 22;
/// Sample counts a probe goes back to when the light around it changes. At
/// three, six updates replace 95 percent of the old light. At eighteen it
/// follows a slow change such as the time of day without a visible step.
pub(super) const CHANGED: u8 = 3;
pub(super) const NEAR: u8 = 5;
pub(super) const AROUND: u8 = 8;
pub(super) const DRIFT: u8 = 18;
/// The same for a moving box, close to it and farther off. It restarts the
/// probes in every frame, so at fewer samples their light would jitter. Close
/// to it they stay urgent: small shares in every frame follow it as fast as
/// large ones now and then, and flicker half as much.
pub(super) const BESIDE: u8 = 18;
pub(super) const PASSING: u8 = 20;
/// With fewer samples than this a probe goes ahead of its grid's own pace.
const URGENT: u8 = 20;
/// One in this many resting probes is traced each frame, which corrects what
/// no rule below foresaw.
const TRICKLE: u32 = 128;
/// Metres that cloud shadows travel while each resting probe of the coarse, the
/// fine and the wide grid is traced once. Their edges are far wider, so the
/// light follows them without waking.
const CLOUDS: [f32; 3] = [8., 8., 16.];
/// With more new probes than this in one frame each takes the usual rays.
const NEW_WITH_MORE_RAYS: usize = 1600;
/// How many times the usual rays a frame of a still may trace. With this many
/// nearly every probe gets its turn in every frame.
const HURRY: u32 = 8;
/// A guard at the edge of each grid, in cells, that lighting never reads: the
/// grid moves by whole cells while its reach follows the focus smoothly.
/// `grid_weight` in global.wgsl has the same numbers.
#[cfg(test)]
pub(super) const GUARD: Vec3 = Vec3::new(1., 0.75, 1.);

pub(super) struct Level {
    pub dims: [u32; 4],
    pub step: Vec3,
    /// Height of cell 0, and how far the grid's centre lies above the focus.
    ground: f32,
    lift: f32,
    /// Cells over which the next level takes over, along the ground. Two
    /// thirds of it apply to height.
    pub fade: f32,
    /// Frames between two updates of a settling probe, and the most probes
    /// updated in a frame after a large change.
    pace: u32,
    most: u32,
    hold: u8,
    /// Where the origin of a streamed world has gone: whole cells, and what
    /// is left over.
    moved: IVec3,
    over: Vec3,
}
impl Level {
    fn new([w, h]: [u32; 2], [across, up]: [f32; 2], [ground, lift, fade]: [f32; 3], [pace, most, hold]: [u32; 3]) -> Self {
        let (dims, step) = ([w, h, w, w * w * h], vec3(across, up, across));
        Self { dims, step, ground, lift, fade, pace, most, hold: hold as u8, moved: IVec3::ZERO, over: Vec3::ZERO }
    }
    fn size(&self) -> IVec3 {
        glam::ivec3(self.dims[0] as i32, self.dims[1] as i32, self.dims[2] as i32)
    }
    pub fn centre(&self, focus: Vec3) -> Vec3 {
        focus + Vec3::Y * self.lift
    }
    /// The lowest cell of the grid around `focus`. It depends on nothing else,
    /// so a path walked twice places the probes alike.
    fn first(&self, focus: Vec3) -> IVec3 {
        let c = (self.centre(focus) - self.base()) / self.step;
        (c - (self.size() - 1).as_vec3() * 0.5).round().as_ivec3() - self.moved
    }
    /// Updates after which a probe holds this many samples, and the reverse.
    fn updates(&self, samples: u8) -> u8 {
        if samples > AROUND { samples + self.hold } else { samples }
    }
    fn held(&self, updates: u8) -> u8 {
        if updates > AROUND { updates.saturating_sub(self.hold).max(AROUND) } else { updates }
    }
    /// The samples that a list entry names. Its 6 bits have no room for the largest numbers,
    /// so each one past `MOST` stands for a step of `MORE_HELD`.
    fn named(&self, updates: u8) -> u8 {
        let quiet = updates.saturating_sub(self.updates(MOST) + QUIET);
        self.held(updates).min(MOST) + quiet.div_ceil(EVERY).min(STEPS)
    }
    /// The place that cells in the frame's own coordinates count from.
    fn base(&self) -> Vec3 {
        Vec3::Y * self.ground + self.over
    }
    pub fn place(&self, cell: IVec3) -> Vec3 {
        (cell + self.moved).as_vec3() * self.step + self.base()
    }
    /// `by` is how far the level's opening place lies from where it was.
    fn shift(&mut self, by: Vec3) {
        let cells = (by.as_dvec3() / self.step.as_dvec3()).floor();
        self.moved = cells.as_ivec3();
        self.over = (by.as_dvec3() - cells * self.step.as_dvec3()).as_vec3();
    }
    /// Cell of a slot, counted from the lowest one.
    fn cell(&self, slot: usize, first: IVec3) -> IVec3 {
        let (i, w) = (slot as i32, self.dims[0] as i32);
        (glam::ivec3(i % w, i / (w * w), i / w % w) - first).rem_euclid(self.size())
    }
    fn slot(&self, cell: IVec3) -> usize {
        let s = cell.rem_euclid(self.size());
        (s.x + s.z * self.dims[0] as i32 + s.y * (self.dims[0] * self.dims[2]) as i32) as usize
    }
}

pub(super) struct Field {
    pub levels: [Level; 3],
    /// Lowest cell now, and in the frame before, whose records the update reads.
    pub first: [IVec3; 3],
    pub before: [IVec3; 3],
    /// Whether the frame before left records for the level.
    pub ready: [bool; 3],
    placed: bool,
    /// Updates of each probe since its last restart: see `Level::held`.
    pub(super) samples: Vec<u8>,
    /// Updates of each probe since it entered, which spread its rays evenly.
    turns: Vec<u8>,
    /// Whole cells from each probe to the centre of its grid, and `EIGHTH`.
    cells: Vec<u8>,
    /// Frames a due probe has waited for its rays.
    waited: Vec<u8>,
    /// Updates left to follow an abrupt local change, including its fade.
    flash: Vec<u8>,
    /// New probes whose old record is already marked invalid.
    void: Vec<bool>,
    due: Vec<u32>,
    order: Vec<u32>,
    keys: Vec<u16>,
    /// The most rays of a frame, film aside.
    pub limit: u32,
    /// A still waits for its light, so its frames may take longer: probes that
    /// have not come to rest are due in every frame, with `HURRY` times the rays.
    pub hurry: bool,
    /// Which of the `TRICKLE` turns of each level's resting probes the cloud
    /// shadows passed over in this frame, from and up to.
    clouds: [[f32; 2]; 3],
    /// This frame's probes, packed by `entry`.
    pub list: Vec<u32>,
    /// Rays per probe before a level's factor.
    pub rays: u32,
    pub scheduled: u32,
    pub woken: u32,
}
/// The most cells a grid has along one axis.
const MOST_CELLS: usize = 24;
/// Ray factors of a list entry.
const MORE: u32 = 1;
const FEWER: u32 = 2;
/// Marks a record invalid without tracing.
const EMPTY: u32 = 3;
/// Marks one probe in eight, on every other cell along each axis.
const EIGHTH: u8 = 128;
/// Steps of the order in which due probes get their rays.
const QUEUE: usize = 380;
/// Cells by which a probe that has just entered goes ahead of one that holds light.
/// It enters at the edge of its grid, where it would otherwise come last.
const ENTERED: usize = 48;
/// A brief burst of samples near a bright step. A single urgent update
/// would hold the peak until the next sweep, after the lamp has gone.
const FLASH: u8 = 6;
/// Values past any sample count, for the fixed shares a film blends with.
const FILM: u32 = 62;
const FILM_CHANGED: u32 = 63;
/// A list entry: 16 bits for the record, 2 for the ray factor, 6 for the
/// samples held and 8 for the turn. `update_probes` in probes.wgsl reads it.
fn entry(slot: u32, factor: u32, held: u32, turn: u8) -> u32 {
    slot | factor << 16 | held << 18 | u32::from(turn) << 24
}
/// Share of the new sample. A probe holds the mean of its samples since the
/// restart, later ones counting more as the light they bounce settles too.
#[cfg(test)]
fn share(entry: u32) -> f32 {
    match entry >> 18 & 63 {
        FILM => 0.157,
        FILM_CHANGED => 0.542,
        held => 4. / ((held + held.saturating_sub(MOST.into()) * (MORE_HELD - 1)) as f32 + 4.),
    }
}

impl Field {
    pub fn new(compact: bool) -> Self {
        // Coarse, fine and wide, in the order of their records.
        let levels = if compact {
            [
                Level::new([18, 10], [6.6, 2.63], [-0.23, 0., 2.], [8, 600, 20]),
                Level::new([16, 8], [1.65, 1.36], [-0.42, 0.8, 2.], [5, 700, 20]),
                Level::new([18, 8], [27., 11.], [-0.23, 4., 2.], [16, 600, 0]),
            ]
        } else {
            [
                Level::new([24, 12], [4.91, 2.16], [-0.23, 0., 3.], [8, 1400, 20]),
                Level::new([24, 12], [1.22, 1.04], [-0.42, 0.8, 2.5], [5, 2304, 20]),
                Level::new([24, 12], [20.2, 8.], [-0.23, 4., 2.], [16, 1400, 0]),
            ]
        };
        let count = levels.iter().map(|l| l.dims[3] as usize).sum();
        Self {
            levels,
            first: [IVec3::ZERO; 3],
            before: [IVec3::ZERO; 3],
            ready: [false; 3],
            placed: false,
            samples: vec![0; count],
            turns: vec![0; count],
            cells: vec![0; count],
            waited: vec![0; count],
            flash: vec![0; count],
            void: vec![false; count],
            due: vec![],
            order: vec![],
            keys: vec![],
            limit: if compact { 5_958 } else { 27_492 },
            hurry: false,
            clouds: [[0.; 2]; 3],
            list: Vec::with_capacity(count),
            rays: 0,
            scheduled: 0,
            woken: 0,
        }
    }
    pub fn count(&self) -> usize {
        self.samples.len()
    }
    /// Index of a level's first record.
    pub fn offset(&self, level: usize) -> usize {
        self.levels[..level].iter().map(|l| l.dims[3] as usize).sum()
    }
    /// Forget every record, as after a cut to another scene or a lost update.
    pub fn clear(&mut self) {
        self.placed = false;
        self.void.fill(false);
        // Or the order of the first rays would tell of the scene before.
        self.waited.fill(0);
        self.clouds = [[0.; 2]; 3];
    }
    /// Count from a new origin, `by` from the first one. Every probe keeps its
    /// cell, its record and its samples.
    pub fn shift(&mut self, by: Vec3) {
        self.levels.iter_mut().for_each(|l| l.shift(by));
    }
    /// Move the grids to `focus`. Probes that enter start without history.
    pub fn follow(&mut self, focus: Vec3) {
        self.woken = 0;
        for k in 0..3 {
            let (level, start) = (&self.levels[k], self.offset(k));
            let (old, new, size) = (self.first[k], level.first(focus), level.size());
            let kept = self.placed && (new - old).abs().cmplt(size).all();
            self.ready[k] = kept;
            self.before[k] = if kept { old } else { new };
            self.first[k] = new;
            if new != old || !self.placed {
                for (i, cells) in self.cells[start..start + level.dims[3] as usize].iter_mut().enumerate() {
                    let cell = level.cell(i, new);
                    let far = (cell * 2 - (size - 1)).as_vec3().length() * 0.5;
                    *cells = far as u8 | if (cell + new) & 1 == IVec3::ZERO { EIGHTH } else { 0 };
                }
            }
            if !kept {
                self.samples[start..start + level.dims[3] as usize].fill(0);
                self.flash[start..start + level.dims[3] as usize].fill(0);
            } else if new != old {
                for y in 0..size.y {
                    for z in 0..size.z {
                        for x in 0..size.x {
                            let cell = new + glam::ivec3(x, y, z);
                            let before = cell - old;
                            if before.cmplt(IVec3::ZERO).any() || before.cmpge(size).any() {
                                let slot = start + level.slot(cell);
                                self.samples[slot] = 0;
                                self.flash[slot] = 0;
                            }
                        }
                    }
                }
            }
        }
        self.placed = true;
    }
    pub fn wake_all(&mut self, samples: u8) {
        if samples < DRIFT {
            self.woken = self.count() as u32;
        }
        for k in 0..3 {
            let (start, count) = (self.offset(k), self.levels[k].dims[3] as usize);
            let to = self.levels[k].updates(samples);
            for n in &mut self.samples[start..start + count] {
                *n = (*n).min(to);
            }
        }
    }
    /// Let resting probes follow cloud shadows that travelled so many metres
    /// since the last frame.
    pub fn slide(&mut self, metres: f32) {
        for (k, [from, to]) in self.clouds.iter_mut().enumerate() {
            *from = if *to >= TRICKLE as f32 { *to - TRICKLE as f32 } else { *to };
            *to = *from + (metres / CLOUDS[k]).min(1.) * TRICKLE as f32;
        }
    }
    /// Whether a level has probes within `margin` metres of a box, about.
    pub fn reaches(&self, k: usize, lo: Vec3, hi: Vec3, margin: f32) -> bool {
        let level = &self.levels[k];
        let (first, last) = (level.place(self.first[k]), level.place(self.first[k] + level.size() - 1));
        (lo - margin).cmple(last).all() && (hi + margin).cmpge(first).all()
    }
    /// Restart the probes of a level within `margin` metres of a box.
    pub fn wake(&mut self, k: usize, lo: Vec3, hi: Vec3, margin: f32, samples: u8) {
        let start = self.offset(k);
        let level = &self.levels[k];
        let (base, size, first) = (level.base(), level.size(), self.first[k] + level.moved);
        let samples = level.updates(samples);
        let from = ((lo - margin - base) / level.step).ceil().as_ivec3().max(first) - first;
        let to = ((hi + margin - base) / level.step).floor().as_ivec3().min(first + size - 1) - first;
        // Outside on any one axis leaves no samples on the other two.
        if from.cmpgt(to).any() {
            return;
        }
        // The square of the distance along each axis, and the part of the slot.
        let strides = [1, size.x * size.z, size.x];
        let mut axes = [[(0f32, 0usize); MOST_CELLS]; 3];
        for a in 0..3 {
            for i in from[a]..=to[a] {
                let cell = first[a] + i;
                let p = cell as f32 * level.step[a] + base[a];
                let d = p - p.clamp(lo[a], hi[a]);
                axes[a][i as usize] = (d * d, ((cell - level.moved[a]).rem_euclid(size[a]) * strides[a]) as usize);
            }
        }
        for y in from.y..=to.y {
            let (dy, y) = axes[1][y as usize];
            for z in from.z..=to.z {
                let (dz, z) = axes[2][z as usize];
                if dy + dz > margin * margin {
                    continue;
                }
                for x in from.x..=to.x {
                    let (dx, x) = axes[0][x as usize];
                    let n = &mut self.samples[start + y + z + x];
                    if *n > samples && dx + dy + dz <= margin * margin {
                        self.woken += 1;
                        *n = samples;
                    }
                }
            }
        }
    }
    /// Ask for the eight probes around a bright change, plus the four below
    /// that often see it reflected off the ground. Leave the wide grid, the
    /// history blend and the total ray limit alone. Positions outside a level
    /// must never wrap to probes on its other side.
    pub(super) fn flash(&mut self, p: Vec3) {
        for k in 0..2 {
            let (level, first, offset) = (&self.levels[k], self.first[k], self.offset(k));
            let low = level.place(first);
            let cell = ((p - low) / level.step).floor().as_ivec3();
            let size = level.size();
            if cell.cmplt(-IVec3::ONE).any() || cell.cmpge(size + IVec3::Y).any() {
                continue;
            }
            let lo = (cell - IVec3::Y).max(IVec3::ZERO);
            let hi = (cell + 1).min(size - 1);
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    for x in lo.x..=hi.x {
                        self.flash[offset + level.slot(first + glam::ivec3(x, y, z))] = FLASH;
                    }
                }
            }
        }
    }
    /// A bit for each slot of a level whose probe stands within one of these spheres.
    fn shone_on(&self, k: usize, spheres: &[Vec4]) -> Vec<u64> {
        if spheres.is_empty() {
            return vec![];
        }
        let (level, first) = (&self.levels[k], self.first[k]);
        let mut bits = vec![0u64; (level.dims[3] as usize).div_ceil(64)];
        let (low, last) = (level.place(first), level.size() - 1);
        for s in spheres {
            let (centre, square) = (s.truncate(), s.w * s.w);
            // One cell more than the sphere needs, so that rounding leaves none out.
            let from = ((centre - s.w - low) / level.step).floor().as_ivec3().max(IVec3::ZERO);
            let to = ((centre + s.w - low) / level.step).ceil().as_ivec3().min(last);
            for y in from.y..=to.y {
                for z in from.z..=to.z {
                    for x in from.x..=to.x {
                        let cell = first + glam::ivec3(x, y, z);
                        if centre.distance_squared(level.place(cell)) < square {
                            let slot = level.slot(cell);
                            bits[slot / 64] |= 1 << (slot % 64);
                        }
                    }
                }
            }
        }
        bits
    }
    /// Choose this frame's probes. `film` traces every probe with that many
    /// rays, as an offline frame has no budget and must not depend on what
    /// was drawn before it. Fine probes within the spheres of `bright` ask for
    /// four times the rays.
    /// Any other frame keeps to `self.limit` rays, or to `HURRY` times that. Probes that do not fit
    /// stay due, and go first by how near they are and how long they waited.
    pub fn schedule(&mut self, frame: u32, rays: u32, film: bool, bright: &[Vec4]) {
        self.list.clear();
        self.rays = rays;
        self.scheduled = 0;
        if film {
            return self.film(rays);
        }
        let new = self.samples.iter().filter(|n| **n == 0).count();
        let mut due = std::mem::take(&mut self.due);
        due.clear();
        let mut extra = 0;
        let mut start = 0;
        let shone = self.shone_on(1, bright);
        for k in 0..3 {
            let level = &self.levels[k];
            let count = level.dims[3] as usize;
            let samples = &self.samples[start..start + count];
            let waited = &self.waited[start..start + count];
            let urgent = samples.iter().filter(|n| level.held(**n) < URGENT).count() as u32;
            let rest = level.updates(REST);
            let spread = urgent.div_ceil(level.most).max(1);
            let [from, to] = self.clouds[k];
            let under_clouds = |turn: f32| turn >= from && turn < to || turn + (TRICKLE as f32) < to;
            for (i, (n, waited)) in samples.iter().zip(waited).enumerate() {
                let i = i as u32;
                // Neighbours along every axis take their turns apart.
                let turn = i.wrapping_add(i / level.dims[0] * 3).wrapping_add(frame);
                let ready = match *n {
                    0 => true,
                    v if level.held(v) < URGENT => self.hurry || turn % spread == 0,
                    v if v < rest => self.hurry || turn % level.pace == 0,
                    _ => turn % TRICKLE == 0 || under_clouds((turn.wrapping_sub(frame) % TRICKLE) as f32),
                };
                if !ready && *waited == 0 && self.flash[start + i as usize] == 0 {
                    continue;
                }
                let wants = if *n == 0 && new <= NEW_WITH_MORE_RAYS {
                    true
                } else {
                    k == 1 && shone.get(i as usize / 64).is_some_and(|w| w >> (i % 64) & 1 != 0)
                };
                extra += u32::from(wants);
                due.push((start as u32 + i) | u32::from(wants) << 16);
            }
            start += count;
        }
        let limit = if self.hurry { self.limit * HURRY } else { self.limit };
        let most = (limit / rays.max(1)) as usize;
        if due.len() > most {
            self.queue(&mut due, new > NEW_WITH_MORE_RAYS);
        }
        // What the plain rays leave goes to those that asked for more.
        let taken = due.len().min(most);
        let mut spare = (most - taken) as u32 / 3;
        if extra > spare && due.len() <= most {
            self.queue(&mut due, false);
        }
        for v in &due[..taken] {
            let factor = if v >> 16 != 0 && spare > 0 {
                spare -= 1;
                MORE
            } else {
                0
            };
            self.take((v & 0xFFFF) as usize, factor);
        }
        for v in &due[taken..] {
            let i = (v & 0xFFFF) as usize;
            self.waited[i] = self.waited[i].saturating_add(1);
            // The record of a probe that just entered belongs to another place.
            if self.samples[i] == 0 && !std::mem::replace(&mut self.void[i], true) {
                self.list.push(entry(i as u32, EMPTY, 0, 0));
            }
        }
        self.due = due;
    }
    /// Update one probe with `rays` times its factor.
    fn take(&mut self, i: usize, factor: u32) {
        let k = self.level(i);
        let level = &self.levels[k];
        let n = &mut self.samples[i];
        let turn = &mut self.turns[i];
        *turn = if *n == 0 { 0 } else { turn.wrapping_add(1) };
        let [from, to] = self.clouds[k];
        let (held, last) = if to > from {
            (level.held(*n).min(REST), level.updates(MOST))
        } else {
            (level.named(*n), level.updates(MOST) + QUIET + EVERY * STEPS)
        };
        let before = *n;
        *n += if factor == MORE && *n < AROUND { 3 } else { 1 };
        // Fewer updates than this since it entered: nothing has changed since.
        if before <= AROUND && *n > AROUND && *turn <= AROUND {
            *n += level.hold;
        }
        *n = (*n).min(last);
        self.waited[i] = 0;
        self.flash[i] = self.flash[i].saturating_sub(1);
        self.void[i] = false;
        self.scheduled += if factor == MORE { self.rays * 4 } else { self.rays };
        self.list.push(entry(i as u32, factor, held.into(), *turn));
    }
    fn film(&mut self, rays: u32) {
        let mut start = 0;
        for (k, level) in self.levels.iter().enumerate() {
            // Distant light varies slowly, and a film traces many rays.
            let (factor, each) = if k == 2 && rays >= 48 { (FEWER, rays / 4) } else { (0, rays) };
            for i in start..start + level.dims[3] as usize {
                let n = &mut self.samples[i];
                let held = match *n {
                    0 => 0,
                    v if v <= AROUND => FILM_CHANGED,
                    _ => FILM,
                };
                let turn = &mut self.turns[i];
                *turn = if *n == 0 { 0 } else { turn.wrapping_add(1) };
                *n = level.updates(REST);
                self.scheduled += each;
                self.list.push(entry(i as u32, factor, held, *turn));
            }
            start += level.dims[3] as usize;
        }
        self.waited.fill(0);
        self.flash.fill(0);
        self.void.fill(false);
    }
    /// Level of a record.
    fn level(&self, i: usize) -> usize {
        let coarse = self.levels[0].dims[3] as usize;
        usize::from(i >= coarse) + usize::from(i >= coarse + self.levels[1].dims[3] as usize)
    }
    /// Put probes in the order in which they get their rays: by cells from
    /// the centre of their grid, less a cell for every frame waited. Probes
    /// that hold most of their light stand behind those that changed. `cold`
    /// is a field that starts over. One in eight probes of the larger grids
    /// goes first there, so that every place has light from the first frame.
    fn queue(&mut self, due: &mut Vec<u32>, cold: bool) {
        let mut ends = [0u32; QUEUE];
        let rest = self.levels.each_ref().map(|l| l.updates(REST));
        self.keys.clear();
        for v in due.iter() {
            let i = (v & 0xFFFF) as usize;
            let k = self.level(i);
            let (n, cells) = (self.samples[i], self.cells[i]);
            let key = if cold && n == 0 && k != 1 && cells & EIGHTH != 0 {
                usize::from(k == 0)
            } else {
                let settled = usize::from(self.levels[k].held(n) >= URGENT) * 6 + usize::from(n >= rest[k]) * 6;
                let entered = usize::from(n == 0) * ENTERED;
                let priority = if n == 0 || self.flash[i] == 0 { 0 } else { 10 + 2 * usize::from(self.flash[i]) };
                258 + ENTERED + usize::from(cells & !EIGHTH) + settled - entered - priority - usize::from(self.waited[i])
            };
            ends[key] += 1;
            self.keys.push(key as u16);
        }
        let mut at = 0;
        for n in &mut ends {
            at += std::mem::replace(n, at);
        }
        self.order.resize(due.len(), 0);
        for (v, key) in due.iter().zip(&self.keys) {
            let place = &mut ends[*key as usize];
            self.order[*place as usize] = *v;
            *place += 1;
        }
        std::mem::swap(due, &mut self.order);
    }
    /// Update nothing, for a frozen field.
    pub fn hold(&mut self) {
        self.list.clear();
        self.scheduled = 0;
    }
    /// Whether a still should be drawn again, because its light has not come to rest.
    pub fn settling(&self) -> bool {
        self.hurry && self.scheduled > 0 && self.awake() > 0
    }
    /// Probes that have not come to rest.
    pub fn awake(&self) -> usize {
        (0..3)
            .map(|k| {
                let (start, level) = (self.offset(k), &self.levels[k]);
                let rest = level.updates(REST);
                self.samples[start..start + level.dims[3] as usize].iter().filter(|n| **n < rest).count()
            })
            .sum()
    }
}

/// Values the whole field depends on, against those at the last restart. A
/// slow change is never lost between frames, however small each step is.
#[derive(Default)]
pub(super) struct Drift {
    seen: Vec<f32>,
}
impl Drift {
    /// `now` lists values with the smallest change that matters. Answers with
    /// the samples to restart at, if any.
    pub fn check(&mut self, now: &[(f32, f32)]) -> Option<u8> {
        let most = if self.seen.len() == now.len() {
            self.seen.iter().zip(now).map(|(old, (v, least))| (v - old).abs() / least.max(1e-6)).fold(0., f32::max)
        } else {
            f32::MAX
        };
        if most < 1. {
            return None;
        }
        self.seen.clear();
        self.seen.extend(now.iter().map(|v| v.0));
        Some(if most > 10. { CHANGED } else { DRIFT })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(f: &mut Field, focus: Vec3, frames: std::ops::Range<u32>) -> Vec<u32> {
        frames
            .map(|i| {
                f.follow(focus);
                f.schedule(i, 12, false, &[]);
                f.scheduled
            })
            .collect()
    }
    /// Distance of a record's probe from the centre of its grid, in cells.
    fn cells_from_centre(f: &Field, i: usize) -> f32 {
        let level = &f.levels[f.level(i)];
        let cell = level.cell(i - f.offset(f.level(i)), f.first[f.level(i)]);
        (cell * 2 - (level.size() - 1)).as_vec3().length() * 0.5
    }
    #[test]
    fn strong_lamp_changes_get_local_updates_in_a_full_queue() {
        use art::scene::Radiance;
        let p = vec3(2.1, 1.98, 2.7);
        let lamp = |power| Radiance { pos_radius: p.extend(16.).to_array(), color_watts: [1., 0.6, 0.3, power], ..Default::default() };
        let (a, b) = (lamp(300.), lamp(280.));
        for compact in [true, false] {
            let mut f = Field::new(compact);
            let rays = if compact { 9 } else { 12 };
            f.follow(Vec3::Y);
            f.samples.fill(AROUND);
            for i in 0..32 {
                f.wake_all(AROUND);
                f.schedule(i, rays, false, &[]);
            }
            f.flash(p + vec3(500., 0., 0.));
            super::super::wake_lamps(&mut f, &[&a, &b], 1); // gradual fade
            let mut sway = b;
            sway.pos_radius[0] += 0.24;
            super::super::wake_lamps(&mut f, &[&a, &sway], 1);
            assert!(f.flash.iter().all(|n| *n == 0));
            super::super::wake_lamps(&mut f, &[&a, &sway], 0); // both new
            assert!(f.flash.iter().any(|n| *n != 0));
            f.flash.fill(0);
            super::super::wake_lamps(&mut f, &[&a], 1);
            let slots: Vec<_> = (0..f.count()).filter(|i| f.flash[*i] != 0).collect();
            assert_eq!(slots.len(), 24);
            assert!(slots.iter().all(|i| f.level(*i) != 2));
            for frame in 0..FLASH {
                f.wake_all(AROUND);
                f.schedule(32 + u32::from(frame), rays, false, &[p.extend(13.)]);
                assert!(f.scheduled <= f.limit);
                for &i in &slots {
                    assert_eq!(f.flash[i], FLASH - frame - 1);
                    assert!(f.list.iter().any(|e| (*e & 0xffff) as usize == i));
                }
            }
            f.flash(p);
            f.follow(Vec3::X * 500.);
            assert!(f.flash.iter().all(|n| *n == 0));
        }
    }
    #[test]
    fn a_probe_asks_for_more_rays_exactly_where_a_bright_sphere_reaches() {
        let mut f = Field::new(false);
        for focus in [vec3(0., 0., 0.), vec3(37.3, 4.1, -81.7), vec3(-900.2, 60., 412.9)] {
            f.follow(focus);
            let far = focus + vec3(500., 0., 0.);
            let spheres = [focus.extend(6.), (focus + vec3(9.3, 1.2, -20.4)).extend(13.), far.extend(13.), (focus - vec3(30., 8., 30.)).extend(0.4)];
            let (level, bits) = (&f.levels[1], f.shone_on(1, &spheres));
            let mut found = 0;
            for i in 0..level.dims[3] as usize {
                let p = level.place(f.first[1] + level.cell(i, f.first[1]));
                let within = spheres.iter().any(|b| b.truncate().distance_squared(p) < b.w * b.w);
                assert_eq!(bits[i / 64] >> (i % 64) & 1 != 0, within, "slot {i}");
                found += usize::from(within);
            }
            assert!(found > 0);
        }
    }
    #[test]
    fn a_frame_never_traces_more_than_the_limit_and_no_probe_waits_for_ever() {
        for (compact, rays) in [(false, 12), (true, 9)] {
            let mut f = Field::new(compact);
            let mut last = vec![0; f.count()];
            let mut longest = 0;
            for i in 0..900u32 {
                // A crowd of lorries around a running player, lamps and all.
                let at = vec3(i as f32 * 0.1, 1., 0.);
                f.follow(at);
                for k in 0..3 {
                    f.wake(k, at - 9., at + 9., 40., AROUND);
                    f.wake(k, at - 3., at + 3., 2., NEAR);
                }
                f.schedule(i, rays, false, &[at.extend(6.)]);
                assert!(f.scheduled <= f.limit && f.scheduled + rays > f.limit, "{}", f.scheduled);
                for e in f.list.iter().filter(|e| *e >> 16 & 3 != EMPTY) {
                    let slot = (e & 0xFFFF) as usize;
                    longest = longest.max(i - last[slot]);
                    last[slot] = i;
                }
            }
            longest = longest.max(last.iter().map(|n| 900 - n).max().unwrap());
            // A resting probe is traced once in 128 frames anyway.
            assert!(longest < 160, "{longest}");
            // A still may take longer over each frame, so its light rests within a second.
            let mut f = Field::new(compact);
            f.hurry = true;
            let mut frames = 0;
            while frames == 0 || f.settling() {
                f.follow(Vec3::Y);
                f.schedule(frames, rays, false, &[]);
                assert!(f.scheduled <= f.limit * HURRY);
                frames += 1;
            }
            assert!(f.awake() == 0 && (REST.into()..80).contains(&frames), "{frames}");
            // Without bounce light there is nothing to wait for.
            f.hold();
            f.wake_all(CHANGED);
            assert!(!f.settling());
        }
    }
    #[test]
    fn a_cold_field_lights_every_place_at_once_and_voids_what_must_wait() {
        for (compact, rays) in [(false, 12), (true, 9)] {
            let mut f = Field::new(compact);
            let mut valid = vec![true; f.count()];
            let mut full = 0;
            for i in 0..40u32 {
                f.follow(Vec3::Y);
                f.schedule(i, rays, false, &[]);
                for e in &f.list {
                    valid[(e & 0xFFFF) as usize] = e >> 16 & 3 != EMPTY;
                }
                // No record of another place is ever read.
                assert!((0..f.count()).all(|n| valid[n] == (f.samples[n] > 0)));
                if i == 0 {
                    let level = &f.levels[2];
                    let lit = (f.offset(2)..f.count()).filter(|n| valid[*n]).count() as u32;
                    assert!(lit >= level.dims[3] / 8, "one wide probe of each eight, not {lit}");
                }
                if full == 0 && valid.iter().all(|v| *v) {
                    full = i + 1;
                }
            }
            assert!((9..=20).contains(&full), "{full}");
        }
    }
    #[test]
    fn the_nearest_probes_go_first() {
        let mut f = Field::new(false);
        run(&mut f, Vec3::ZERO, 0..1200);
        f.wake_all(CHANGED);
        let mut done = vec![0; f.count()];
        for i in 1200..1230 {
            f.follow(Vec3::ZERO);
            f.schedule(i, 12, false, &[]);
            for e in &f.list {
                done[(e & 0xFFFF) as usize] += 1;
            }
        }
        let mean = |from: f32, to: f32| {
            let all: Vec<_> = (0..f.count()).filter(|i| (from..to).contains(&cells_from_centre(&f, *i))).map(|i| done[i]).collect();
            all.iter().sum::<i32>() as f32 / all.len() as f32
        };
        assert!(mean(0., 5.) > 2. * mean(10., 99.));
    }
    #[test]
    fn the_grids_reach_two_hundred_metres_and_the_street_below_a_tenth_floor() {
        for compact in [false, true] {
            let f = Field::new(compact);
            let reach = |l: &Level| ((l.size() - 1).as_vec3() * 0.5 - GUARD) * l.step;
            let wide = reach(&f.levels[2]);
            assert!(wide.x * 2. >= 400., "{}", wide.x * 2.);
            if !compact {
                assert!(wide.y - f.levels[2].lift > 30.);
            }
            // The floor under a player and the ceiling above lie in the fine grid.
            let fine = reach(&f.levels[1]);
            assert!(fine.y - f.levels[1].lift > 1.7 && fine.y + f.levels[1].lift > 3.);
            assert!(f.count() < 1 << 16);
        }
        assert!(include_str!("../shaders/global.wgsl").contains("-vec3f(1.,.75,1.)"));
        let shader = include_str!("../shaders/probes.wgsl");
        assert!(shader.contains(&format!("select(select(4./(held+4.),.157,held=={FILM}.),.542,held=={FILM_CHANGED}.)")));
        assert!(shader.contains(&format!("select(0.,(named-{MOST}.)*{}.,named>{MOST}.&&named<{FILM}.)", MORE_HELD - 1)));
    }
    #[test]
    fn a_new_probe_averages_straight_on_and_a_relit_one_forgets_first() {
        let mut f = Field::new(false);
        let fine = f.offset(1) as u32..f.offset(2) as u32;
        let mut updates = |from: u32| {
            let mut n = 0;
            for i in from..from + 1200 {
                f.follow(Vec3::Y);
                f.schedule(i, 12, false, &[]);
                n += f.list.iter().filter(|e| fine.contains(&(**e & 0xFFFF)) && share(**e) >= 4. / REST as f32).count() as u32;
            }
            assert_eq!(f.awake(), 0);
            f.wake_all(CHANGED);
            n / fine.len() as u32
        };
        let (new, relit) = (updates(0), updates(1200));
        assert_eq!(relit + CHANGED as u32, new + 20, "{new} {relit}");
    }
    #[test]
    fn a_step_along_any_axis_replaces_one_plane() {
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            let mut f = Field::new(false);
            let start = vec3(3.1, 31.2, -7.7);
            run(&mut f, start, 0..400);
            let step = f.levels[1].step;
            let before = f.first[1];
            f.follow(start + axis * step);
            assert_eq!(f.first[1] - before, axis.as_ivec3());
            assert_eq!(f.before[1], before);
            let at = f.offset(1);
            let fresh = f.samples[at..at + f.levels[1].dims[3] as usize].iter().filter(|n| **n == 0).count();
            let d = f.levels[1].dims;
            assert_eq!(fresh as u32, if axis == Vec3::Y { d[0] * d[2] } else { d[1] * d[2] });
            // Each cell keeps its slot, and no two cells share one.
            let level = &f.levels[1];
            let mut used = vec![false; level.dims[3] as usize];
            for y in 0..d[1] as i32 {
                for z in 0..d[2] as i32 {
                    for x in 0..d[0] as i32 {
                        let s = level.slot(f.first[1] + glam::ivec3(x, y, z));
                        assert!(!std::mem::replace(&mut used[s], true));
                    }
                }
            }
        }
    }
    #[test]
    fn a_moved_origin_keeps_every_probe() {
        for compact in [false, true] {
            let (mut still, mut moving) = (Field::new(compact), Field::new(compact));
            for i in 0..1200u32 {
                // A walk through cells of 64 metres, up a tower at the end.
                let at = vec3(i as f32 * 0.3931, 1.6171 + (i.saturating_sub(900) as f32) * 0.2917, i as f32 * -0.1277);
                let by = (at / 64.).round() * -64.;
                moving.shift(by);
                still.follow(at);
                moving.follow(at + by);
                if i % 90 == 0 {
                    let (lo, hi) = (at - 2., at + vec3(1., 3., 2.));
                    for k in 0..3 {
                        still.wake(k, lo, hi, 9., NEAR);
                        moving.wake(k, lo + by, hi + by, 9., NEAR);
                    }
                }
                let lamp = (at + 1.).extend(5.);
                still.schedule(i, 12, false, &[lamp]);
                moving.schedule(i, 12, false, &[lamp + by.extend(0.)]);
                assert_eq!((still.first, still.before, still.ready), (moving.first, moving.before, moving.ready), "frame {i}");
                assert_eq!(still.list, moving.list, "frame {i}");
                for (a, b) in still.levels.iter().zip(&moving.levels) {
                    for cell in [IVec3::ZERO, still.first[1]] {
                        assert!((a.place(cell) + by).distance(b.place(cell)) < 1e-3, "frame {i}");
                    }
                }
            }
        }
    }
    #[test]
    fn a_still_scene_rests_below_a_tenth_and_a_change_is_back_in_half_a_second() {
        for compact in [false, true] {
            let mut f = Field::new(compact);
            let at = vec3(0.4, 30.6, 2.);
            let begin = run(&mut f, at, 0..1200);
            assert!(begin.iter().all(|n| *n <= f.limit));
            let rest = *run(&mut f, at, 1200..1500).iter().max().unwrap();
            assert!(rest < 2750, "{rest}");
            assert_eq!(f.awake(), 0);
            // After two quiet minutes every probe holds three times as much, for the same
            // rays, and that makes none of them slower to follow what wakes it.
            let quiet = *run(&mut f, at, 1500..9000).iter().max().unwrap();
            assert!(quiet <= rest, "{quiet}");
            f.list.iter().for_each(|e| assert!((0.02..0.025).contains(&share(*e)), "{}", share(*e)));
            f.wake_all(CHANGED);
            let mut old = vec![1f32; f.count()];
            let mut keeps = vec![];
            let rays = if compact { 9 } else { 12 };
            for i in 9000..9090 {
                f.follow(at);
                f.schedule(i, rays, false, &[]);
                assert!(f.scheduled <= f.limit);
                for e in &f.list {
                    old[(e & 0xFFFF) as usize] *= 1. - share(*e);
                }
                // The most old light left within so many cells of the centre.
                let left = |cells: f32| {
                    let far = |i: usize| cells_from_centre(&f, i) > cells;
                    old.iter().enumerate().filter(|(i, _)| !far(*i)).map(|(_, v)| *v).fold(0., f32::max)
                };
                if [9029, 9059, 9089].contains(&i) {
                    keeps.push([left(4.), left(8.), left(99.)]);
                }
            }
            // The probes around the focus have the new light after half a
            // second, those they see after a second, and then all of them.
            assert!(keeps[0][0] < 0.13 && keeps[1][1] < 0.08 && keeps[2][2] < 0.08, "{compact} {keeps:?}");
        }
    }
    #[test]
    fn a_probe_that_enters_gets_its_rays_before_the_others() {
        // The grids move on while everything around them changes, so that far
        // more probes are due than a frame has rays for.
        let mut f = Field::new(false);
        run(&mut f, Vec3::ZERO, 0..60);
        for i in 0..40 {
            f.follow(vec3(i as f32 * 2.5, 0., 0.));
            f.wake_all(CHANGED);
            f.schedule(60 + i, 12, false, &[]);
            assert!(f.list.iter().all(|e| e >> 16 & 3 != EMPTY), "frame {i}");
            assert_eq!(f.samples.iter().filter(|n| **n == 0).count(), 0, "frame {i}");
        }
    }
    #[test]
    fn a_slow_change_keeps_the_probes_awake_and_never_restarts_them() {
        let mut f = Field::new(false);
        let mut drift = Drift::default();
        let at = Vec3::Y;
        assert_eq!(drift.check(&[(0., 0.002)]), Some(CHANGED));
        run(&mut f, at, 0..1200);
        let mut most = 0.;
        for i in 0..2000u32 {
            if let Some(n) = drift.check(&[(i as f32 * 0.00008, 0.002)]) {
                assert_eq!(n, DRIFT);
                f.wake_all(n);
            }
            f.follow(at);
            f.schedule(1200 + i, 12, false, &[]);
            if i > 100 {
                most = f.list.iter().map(|e| share(*e)).fold(most, f32::max);
            }
        }
        assert!(most < 0.19, "{most}");
        // Every probe took part within a short time of the end.
        assert!(f.awake() > f.count() * 3 / 4);
        // Cloud shadows at 15 m/s wake nothing. Each resting probe takes its
        // turn in the time they need for a few metres.
        run(&mut f, at, 3200..4400);
        let mut turns = vec![0; f.count()];
        let mut most = 0;
        for i in 4400..4656 {
            f.follow(at);
            f.slide(0.25);
            f.schedule(i, 12, false, &[]);
            most = most.max(f.scheduled);
            f.list.iter().for_each(|e| turns[(e & 0xFFFF) as usize] += 1);
            assert!(f.list.iter().all(|e| share(*e) < 0.1));
        }
        assert_eq!(f.awake(), 0);
        assert!(most < f.limit * 2 / 5, "{most}");
        let wide = f.offset(2);
        assert!(turns[..wide].iter().all(|n| (8..=11).contains(n)) && turns[wide..].iter().all(|n| (4..=7).contains(n)));
    }
    #[test]
    fn a_change_wakes_the_probes_around_it_only() {
        let mut f = Field::new(false);
        run(&mut f, Vec3::ZERO, 0..1200);
        f.wake(1, vec3(-0.5, 0., -0.5), vec3(0.5, 1.8, 0.5), 1.22, NEAR);
        let woken = f.awake();
        assert!((8..120).contains(&woken), "{woken}");
        assert_eq!(f.woken as usize, woken);
        // A box outside the grid wakes nothing.
        f.wake(1, vec3(500., 0., 0.), vec3(501., 1., 1.), 2., NEAR);
        assert_eq!(f.awake(), woken);
    }
    #[test]
    fn a_box_wakes_exactly_the_probes_within_its_margin() {
        for compact in [false, true] {
            let mut f = Field::new(compact);
            let focus = vec3(103., 7., -41.);
            run(&mut f, focus, 0..1200);
            f.follow(focus);
            let mut plain = f.samples.clone();
            let before = plain.clone();
            for i in 0..240u32 {
                let r = |n: u32| (i.wrapping_mul(2654435761).rotate_left(n * 5) % 1000) as f32 / 1000.;
                let k = i as usize % 3;
                let lo = focus + (vec3(r(0), r(1), r(2)) - 0.5) * f.levels[k].step * 26.;
                let hi = lo + vec3(r(3), r(4), r(5)) * 9.;
                let margin = r(6) * f.levels[k].step.x * 9.;
                let samples = [NEAR, AROUND, DRIFT][(i / 3) as usize % 3];
                f.wake(k, lo, hi, margin, samples);
                let (level, start) = (&f.levels[k], f.offset(k));
                for (x, y, z) in (0..level.dims[0]).flat_map(|x| (0..level.dims[1]).flat_map(move |y| (0..level.dims[2]).map(move |z| (x, y, z)))) {
                    let cell = f.first[k] + glam::uvec3(x, y, z).as_ivec3();
                    let p = level.place(cell);
                    if p.distance_squared(p.clamp(lo, hi)) <= margin * margin {
                        let n = &mut plain[start + level.slot(cell)];
                        *n = (*n).min(level.updates(samples));
                    }
                }
                assert!(f.samples == plain, "{compact} {i}");
            }
            assert!(f.samples != before);
        }
    }
    #[test]
    fn a_film_traces_every_probe_and_forgets_how_the_field_was_reached() {
        let mut a = Field::new(false);
        let mut b = Field::new(false);
        run(&mut a, Vec3::ZERO, 0..77);
        run(&mut b, vec3(9., 4., 1.), 0..500);
        for f in [&mut a, &mut b] {
            f.clear();
            f.follow(Vec3::ONE);
            f.schedule(0, 96, true, &[]);
        }
        assert_eq!(a.list, b.list);
        assert_eq!(a.list.len(), a.count());
        a.follow(Vec3::ONE);
        a.schedule(1, 96, true, &[]);
        assert!(a.list.iter().all(|e| share(*e) == 0.157 && e >> 24 == 1));
    }
    #[test]
    fn fine_probes_reach_into_a_room_below_the_ground() {
        for compact in [false, true] {
            let f = Field::new(compact);
            let level = &f.levels[1];
            for y in [30., 28.5, 27.5] {
                let low = level.first(vec3(24., y, 12.4));
                let high = low + level.size() - 1;
                assert!(level.place(low).y < y - 3. && level.place(high).y > y + 2., "{compact} {y}");
            }
            // The coarse grid still counts on that room's floor when the
            // focus is in the air, eight metres above it.
            let coarse = &f.levels[0];
            assert!(((coarse.size().y - 1) as f32 * 0.5 - GUARD.y) * coarse.step.y - coarse.lift > 9., "{compact}");
        }
    }
    #[test]
    fn a_jump_and_a_lost_frame_start_over() {
        let mut f = Field::new(false);
        run(&mut f, Vec3::ZERO, 0..600);
        f.follow(Vec3::X * 60.);
        assert_eq!(f.ready, [true, false, true]);
        f.schedule(600, 12, false, &[]);
        assert!(f.list.len() >= f.levels[1].dims[3] as usize);
        f.clear();
        f.follow(Vec3::X * 60.);
        assert_eq!(f.ready, [false; 3]);
        // Probes that still wait for their first rays are forgotten as well:
        // the frames that follow are those of a new field.
        run(&mut f, Vec3::X * 60., 0..3);
        assert!(f.waited.iter().any(|n| *n > 0));
        f.clear();
        let mut new = Field::new(false);
        for i in 0..40 {
            run(&mut f, Vec3::X * 60., i..i + 1);
            run(&mut new, Vec3::X * 60., i..i + 1);
            assert!(f.list == new.list, "{i}");
        }
    }
}
