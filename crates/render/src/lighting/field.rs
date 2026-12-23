//! The probe grids around the player, and which probes are traced each frame.
//!
//! Three grids of growing cells follow the focus along all three axes. A
//! probe's record stays in one slot, the remainder of its world cell, while a
//! grid moves: a step replaces one plane of probes and leaves the others.
//! A changed light or object restarts the probes it can reach, those are
//! traced again until their average settles, and then they rest.
//! The CPU decides all of it from the scene's own values, never from a GPU
//! readback, so a run of frames always schedules the same rays.
use art::*;
use glam::IVec3;

/// Samples a probe averages before it rests. On the way it stays at `AROUND`
/// for its level's `hold` updates, where every new sample keeps the same
/// share: a plain mean would settle before the light in a closed room has
/// bounced its many times, and rest a tenth too dark.
pub(super) const REST: u8 = 40;
/// Samples a resting probe goes on to hold from its occasional updates, which
/// steadies light from a small bright spot that few rays meet.
const MOST: u8 = 56;
/// Sample counts a probe goes back to when the light around it changes. At
/// three, six updates replace 95 percent of the old light. At eighteen it
/// follows a slow change such as the time of day without a visible step.
pub(super) const CHANGED: u8 = 3;
pub(super) const NEAR: u8 = 5;
pub(super) const AROUND: u8 = 12;
pub(super) const DRIFT: u8 = 18;
/// Below this many updates a probe goes ahead of its grid's own pace.
const URGENT: u8 = 20;
/// One in this many resting probes is traced each frame, which corrects what
/// no rule below foresaw.
const TRICKLE: u32 = 128;
/// With more new probes than this in one frame each takes the usual rays.
const NEW_WITH_MORE_RAYS: usize = 1600;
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
}
impl Level {
    fn new([w, h]: [u32; 2], [across, up]: [f32; 2], [ground, lift, fade]: [f32; 3], [pace, most, hold]: [u32; 3]) -> Self {
        Self { dims: [w, h, w, w * w * h], step: vec3(across, up, across), ground, lift, fade, pace, most, hold: hold as u8 }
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
        let c = (self.centre(focus) - Vec3::Y * self.ground) / self.step;
        (c - (self.size() - 1).as_vec3() * 0.5).round().as_ivec3()
    }
    /// Updates after which a probe holds this many samples, and the reverse.
    fn updates(&self, samples: u8) -> u8 {
        if samples > AROUND { samples + self.hold } else { samples }
    }
    fn held(&self, updates: u8) -> u8 {
        if updates > AROUND { updates.saturating_sub(self.hold).max(AROUND) } else { updates }
    }
    pub fn place(&self, cell: IVec3) -> Vec3 {
        cell.as_vec3() * self.step + Vec3::Y * self.ground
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
        held => 4. / (held as f32 + 4.),
    }
}

impl Field {
    pub fn new(compact: bool) -> Self {
        // Coarse, fine and wide, in the order of their records.
        let levels = if compact {
            [
                Level::new([18, 10], [6.6, 2.63], [-0.23, 0., 2.], [8, 600, 16]),
                Level::new([16, 8], [1.65, 1.36], [-0.42, 0.8, 2.], [5, 700, 32]),
                Level::new([18, 8], [27., 11.], [-0.23, 4., 2.], [16, 600, 0]),
            ]
        } else {
            [
                Level::new([24, 12], [4.91, 2.16], [-0.23, 0., 3.], [8, 1400, 16]),
                Level::new([24, 12], [1.22, 1.04], [-0.42, 0.8, 2.5], [5, 2304, 32]),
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
            if !kept {
                self.samples[start..start + level.dims[3] as usize].fill(0);
            } else if new != old {
                for y in 0..size.y {
                    for z in 0..size.z {
                        for x in 0..size.x {
                            let cell = new + glam::ivec3(x, y, z);
                            let before = cell - old;
                            if before.cmplt(IVec3::ZERO).any() || before.cmpge(size).any() {
                                self.samples[start + level.slot(cell)] = 0;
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
        let (base, size, first) = (Vec3::Y * level.ground, level.size(), self.first[k]);
        let samples = level.updates(samples);
        let from = ((lo - margin - base) / level.step).ceil().as_ivec3().max(first) - first;
        let to = ((hi + margin - base) / level.step).floor().as_ivec3().min(first + size - 1) - first;
        // The square of the distance along each axis, and the part of the slot.
        let strides = [1, size.x * size.z, size.x];
        let mut axes = [[(0f32, 0usize); MOST_CELLS]; 3];
        for a in 0..3 {
            for i in from[a]..=to[a] {
                let cell = first[a] + i;
                let p = cell as f32 * level.step[a] + base[a];
                let d = p - p.clamp(lo[a], hi[a]);
                axes[a][i as usize] = (d * d, (cell.rem_euclid(size[a]) * strides[a]) as usize);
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
    /// Choose this frame's probes. `film` traces every probe with that many
    /// rays, as an offline frame has no budget and must not depend on what
    /// was drawn before it. `more` asks for four times the rays at a place.
    pub fn schedule(&mut self, frame: u32, rays: u32, film: bool, more: impl Fn(Vec3) -> bool) {
        self.list.clear();
        self.rays = rays;
        self.scheduled = 0;
        let new = self.samples.iter().filter(|n| **n == 0).count();
        let mut start = 0;
        for k in 0..3 {
            let level = &self.levels[k];
            let (count, w) = (level.dims[3] as usize, level.dims[0]);
            let samples = &mut self.samples[start..start + count];
            let turns = &mut self.turns[start..start + count];
            let urgent = samples.iter().filter(|n| **n < URGENT).count() as u32;
            let rest = level.updates(REST);
            let spread = urgent.div_ceil(level.most).max(1);
            for (i, n) in samples.iter_mut().enumerate() {
                let i = i as u32;
                // Neighbours along every axis take their turns apart.
                let turn = i.wrapping_add(i / w * 3).wrapping_add(frame);
                let due = match *n {
                    _ if film => true,
                    0 => true,
                    v if v < URGENT => turn % spread == 0,
                    v if v < rest => turn % level.pace == 0,
                    _ => turn % TRICKLE == 0,
                };
                if !due {
                    continue;
                }
                let mut factor = 0;
                if film {
                    // Distant light varies slowly, and a film traces many rays.
                    if k == 2 && rays >= 48 {
                        factor = FEWER;
                    }
                } else if *n == 0 && new <= NEW_WITH_MORE_RAYS {
                    factor = MORE;
                } else if k == 1 {
                    let s = glam::ivec3((i % w) as i32, (i / (w * w)) as i32, (i / w % w) as i32);
                    let cell = self.first[k] + (s - self.first[k]).rem_euclid(level.size());
                    if more(level.place(cell)) {
                        factor = MORE;
                    }
                }
                let held = match *n {
                    v if !film || v == 0 => u32::from(level.held(v)),
                    v if v <= AROUND => FILM_CHANGED,
                    _ => FILM,
                };
                let taken = &mut turns[i as usize];
                *taken = if *n == 0 { 0 } else { taken.wrapping_add(1) };
                *n = if film { rest } else { (*n + if factor == MORE && *n < AROUND { 3 } else { 1 }).min(level.updates(MOST)) };
                self.scheduled += match factor {
                    MORE => rays * 4,
                    FEWER => rays / 4,
                    _ => rays,
                };
                self.list.push(entry(start as u32 + i, factor, held, *taken));
            }
            start += count;
        }
    }
    /// Update nothing, for a frozen field.
    pub fn hold(&mut self) {
        self.list.clear();
        self.scheduled = 0;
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
                f.schedule(i, 12, false, |_| false);
                f.scheduled
            })
            .collect()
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
    fn a_still_scene_rests_below_a_tenth_and_a_change_is_back_in_half_a_second() {
        for compact in [false, true] {
            let mut f = Field::new(compact);
            let at = vec3(0.4, 30.6, 2.);
            let begin = run(&mut f, at, 0..1200);
            assert_eq!(begin[0], f.count() as u32 * 12, "the first frame traces every probe");
            // The grids before this one traced about 27,500 rays a frame.
            let rest = *run(&mut f, at, 1200..1500).iter().max().unwrap();
            assert!(rest < 2750, "{rest}");
            assert_eq!(f.awake(), 0);
            f.wake_all(CHANGED);
            let mut old = vec![1f32; f.count()];
            for i in 1500..1530 {
                f.follow(at);
                f.schedule(i, 12, false, |_| false);
                for e in &f.list {
                    old[(e & 0xFFFF) as usize] *= 1. - share(*e);
                }
            }
            for k in 0..3 {
                let s = f.offset(k);
                let worst = old[s..s + f.levels[k].dims[3] as usize].iter().cloned().fold(0., f32::max);
                assert!(worst < 0.12, "level {k} keeps {worst}");
            }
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
            f.schedule(1200 + i, 12, false, |_| false);
            if i > 100 {
                most = f.list.iter().map(|e| share(*e)).fold(most, f32::max);
            }
        }
        assert!(most < 0.19, "{most}");
        // Every probe took part within a short time of the end.
        assert!(f.awake() > f.count() * 3 / 4);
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
            f.schedule(0, 96, true, |_| false);
        }
        assert_eq!(a.list, b.list);
        assert_eq!(a.list.len(), a.count());
        a.follow(Vec3::ONE);
        a.schedule(1, 96, true, |_| false);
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
        f.schedule(600, 12, false, |_| false);
        assert!(f.list.len() >= f.levels[1].dims[3] as usize);
        f.clear();
        f.follow(Vec3::X * 60.);
        assert_eq!(f.ready, [false; 3]);
    }
}
