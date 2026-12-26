//! Collisions through the whole range of every joint, through pairs of joints,
//! through a sample of poses with all joints moving, and through every clip.
//!
//! One joint is swept outward from rest. When two parts are apart by more than
//! the motion could cover, the sweep jumps ahead by that much, which is
//! conservative advancement (Mirtich and Canny, 1995) and cannot skip a thin
//! part. Parts already in contact, such as a door and its frame, are sampled
//! in steps smaller than the thinner of the two.
//!
//! All of it draws on one budget. Parts with the fewest joints between them and
//! the least room come first, and every pair is tried with one joint before any
//! is tried with two.
mod drive;
mod report;
mod work;

use super::{
    depth::{self, Ask},
    rest::Contacts,
    scene::{Scene, apart},
};
use crate::kernel::model::Target;
use drive::{Drive, Pose, Route};
use glam::{DAffine3, DQuat, DVec3};
use rayon::prelude::*;
use std::{cell::Cell, collections::{HashMap, HashSet}};
use work::{BUDGET, Purse, Untested};

pub use report::{NOT_TESTED, findings};
#[cfg(test)]
pub use report::within;

/// Pairs of joint values tried for one pair of parts and one pair of joints.
const TRIES: usize = 160;
/// Joints, and pairs of joints, tried for one pair of parts in one go.
const ONES: usize = 4;
const TWOS: usize = 16;
/// Looking at two parts with this many triangles costs one look more.
const DENSE: usize = 256;
/// Poses tried with every joint of a pair of parts moving, and joints that take
/// part in them at most.
const POSES: u32 = 64;
const PRIMES: [u32; 12] = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37];
/// Moments tested in each clip.
const MOMENTS: usize = 24;

/// Two parts that meet while something moves.
#[derive(Clone, Debug)]
pub struct Hit {
    pub parts: [usize; 2],
    pub cause: Cause,
    pub at: DVec3,
    /// The deepest found, and the values of the moving joints there.
    pub depth: f64,
    pub worst: Vec<f64>,
    /// The parts touch or overlap at rest already.
    pub joined: bool,
}
#[derive(Clone, Debug)]
pub enum Cause {
    /// Indices into the drives, and the first value of each that collides.
    Joints(Vec<(usize, f64)>),
    Clip { clip: usize, time: f64 },
}

/// What every pair of parts is measured against.
struct Ground<'a> {
    scene: &'a Scene<'a>,
    contacts: &'a Contacts,
    drives: &'a [Drive],
    /// The drives of each part's joint, or of the one that it follows.
    of: Vec<Vec<usize>>,
    /// Name each drive, and all that places a part, by content.
    marks: Vec<[u8; 32]>,
    chains: Vec<[u8; 32]>,
    /// For a part that reaches, the most that each drive moves it.
    paces: HashMap<(usize, usize), f64>,
}
impl<'a> Ground<'a> {
    fn new(scene: &'a Scene, contacts: &'a Contacts, drives: &'a [Drive]) -> Self {
        let mut of = vec![vec![]; scene.items.len()];
        for (d, drive) in drives.iter().enumerate() {
            drive.joints().for_each(|j| of[j].push(d));
        }
        let marks = drives.iter().enumerate().map(|(d, drive)| mark(&[], &format!("{d} {drive:?}"))).collect();
        // The parts from each part up to its root, with where they turn and how.
        let mut chains: Vec<[u8; 32]> = vec![];
        for (i, p) in scene.model.parts.iter().enumerate() {
            let joint = p.joint.as_ref().map(|j| (j.kind, j.axis, j.limits));
            let mut own = mark(p.parent.map_or(&[], |k| &chains[k]), &format!("{i} {:?} {joint:?}", p.origin));
            if let Some(r) = &p.reach {
                own = mark(&[own, chains[r.to]].concat(), &format!("{r:?}"));
            }
            chains.push(own);
        }
        // All pieces of one that stretches have the ends of the first.
        let all: Vec<(usize, usize)> = scene.solid().filter(|&i| scene.reaches(i)).flat_map(|i| drives_of(&of, &scene.items[i].joints).into_iter().map(move |d| (i, d))).collect();
        let paces = all.into_par_iter().map(|(i, d)| ((i, d), drive::reaching(scene, &drives[d], i))).collect();
        Self { scene, contacts, drives, of, marks, chains, paces }
    }
}
/// Each drive of these joints once, in their order.
fn drives_of(of: &[Vec<usize>], joints: &[usize]) -> Vec<usize> {
    let mut out: Vec<usize> = vec![];
    for &d in joints.iter().flat_map(|&j| &of[j]) {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}
fn mark(above: &[u8], own: &str) -> [u8; 32] {
    *blake3::Hasher::new().update(above).update(own.as_bytes()).finalize().as_bytes()
}

/// One pair of parts with the depth that counts as a collision.
struct Pair<'a> {
    ground: &'a Ground<'a>,
    scene: &'a Scene<'a>,
    a: usize,
    b: usize,
    limit: f64,
    joined: bool,
    /// The drives between the two, from the root outward.
    own: Vec<usize>,
    /// Joints whose axis runs through the pair. Parts may rub right there.
    hinges: Vec<(usize, DVec3, f64)>,
    /// Where one part is fastened to the other: the part, the place in its
    /// space and the room around it in which they may rub.
    pins: Vec<(usize, DVec3, f64)>,
    route: Route,
    /// The work of one look at this pair, and of all so far.
    look: u64,
    spent: Cell<u64>,
}

impl<'a> Pair<'a> {
    fn new(ground: &'a Ground, a: usize, b: usize) -> Self {
        let (scene, contacts) = (ground.scene, ground.contacts);
        let small = scene.items[a].diagonal.min(scene.items[b].diagonal);
        let thin = |i: usize| scene.items[i].bounds.map_or(0., |b| b.size().min_element());
        // Two thin rods can only ever be half their thickness deep.
        let base = (small * 2e-3).clamp(3e-4, 3e-3).min(thin(a).min(thin(b)) * 0.2).max(scene.touch * 2.);
        let rest = contacts.depth(a, b);
        let limit = if scene.intended(a, b) { rest * 2. + base * 3. } else { rest * 1.5 + base };
        let between = scene.between(a, b);
        let own = drives_of(&ground.of, &between);
        let hinges = own
            .iter()
            .map(|&d| &ground.drives[d])
            .flat_map(|d| [(d.joint, d.axis, d.hub, d.slide)].into_iter().chain(d.riders.iter().map(|r| (r.joint, r.axis, r.hub, r.slide))))
            .filter(|(j, _, _, slide)| !slide && between.contains(j))
            .map(|(j, axis, hub, _)| (j, axis, hub))
            .collect();
        let joined = contacts.pair(a, b).is_some_and(|c| c.touching(scene));
        let route = Route::new(scene, a, b);
        let triangles = scene.items[a].body.triangles.len() + scene.items[b].body.triangles.len();
        let look = (1 + route.len() / 16 + triangles / DENSE) as u64;
        let pins = [(a, b), (b, a)]
            .into_iter()
            .filter_map(|(i, on)| Some((scene.part(i), scene.part(i).reach.as_ref()?, on)))
            .flat_map(|(p, r, on)| {
                let way = r.way.normalize_or_zero();
                let thick = p.solid.points.iter().map(|q| q.reject_from_normalized(way).length()).fold(0., f64::max);
                [(p.parent == Some(on)).then_some((on, r.from, thick * 1.5)), (r.to == on).then_some((on, r.at, thick * 1.5 + r.run.map_or(0., |r| r.pitch)))].into_iter().flatten()
            })
            .collect();
        Self { ground, scene, a, b, limit, joined, own, hinges, pins, route, look, spent: Cell::new(0) }
    }
    /// Metres that any point of one part can travel against the other for one
    /// unit of a drive, while the joints in `free` move too.
    fn pace(&self, d: usize, free: &[usize]) -> f64 {
        let drive = &self.ground.drives[d];
        let [a, b] = [self.a, self.b].map(|i| &self.scene.items[i].joints);
        let has = |i: usize| drive.joints().any(|j| self.scene.items[i].joints.contains(&j));
        if !self.scene.reaches(self.a) && !self.scene.reaches(self.b) {
            if drive.riders.is_empty() {
                return drive.speed(self.scene, if has(self.a) { self.a } else { self.b }, free, &[]);
            }
            let both: Vec<usize> = a.iter().copied().filter(|j| b.contains(j)).collect();
            return drive.speed(self.scene, self.a, free, &both) + drive.speed(self.scene, self.b, free, &both);
        }
        let one = |i: usize| match self.ground.paces.get(&(self.scene.first(i), d)) {
            // Another joint may bring the ends nearer to each other.
            Some(pace) => pace * if free.len() > 1 { 2. } else { 1. },
            None if has(i) => drive.speed(self.scene, i, free, &[]),
            None => 0.,
        };
        one(self.a) + one(self.b)
    }
    /// Count one look.
    fn pay(&self) {
        self.spent.set(self.spent.get() + self.look);
    }
    fn pose(&self, moved: &[(&Drive, f64)]) -> Pose<'_> {
        Pose::new(self.scene, &self.route, moved)
    }
    fn place(&self, pose: &Pose) -> DAffine3 {
        self.pay();
        pose.part(self.a).inverse() * pose.part(self.b)
    }
    /// How deep the pair is in `pose`, when over the limit. `full` measures
    /// the true depth and otherwise the first point over the limit will do.
    fn deep(&self, pose: &Pose, full: bool) -> Option<depth::Depth> {
        let place = self.place(pose);
        let back = pose.part(self.a).inverse();
        let lines: Vec<(DVec3, DVec3, f64)> = self
            .hinges
            .iter()
            .map(|&(j, axis, hub)| {
                let m = back * pose.part(j);
                (m.translation, m.transform_vector3(axis), hub)
            })
            .collect();
        let pins: Vec<(DVec3, f64)> = self.pins.iter().map(|&(i, at, room)| ((back * pose.part(i)).transform_point3(at), room)).collect();
        let hub = |p: DVec3| lines.iter().any(|&(at, axis, r)| (p - at).reject_from(axis).length() < r) || pins.iter().any(|&(at, room)| p.distance(at) < room);
        let ask = Ask {
            slack: self.limit * 0.5,
            enough: if full { f64::INFINITY } else { self.limit },
            thorough: false,
            skip: Some(&hub),
        };
        let (a, b) = (&self.scene.items[self.a].body, &self.scene.items[self.b].body);
        depth::depth(a, b, &place, &ask).filter(|d| d.depth > self.limit)
    }
    /// Distance in `pose`, or None when it is over `limit`.
    fn gap(&self, pose: &Pose, limit: f64) -> Option<f64> {
        let (a, b) = (&self.scene.items[self.a].body, &self.scene.items[self.b].body);
        a.gap(b, &self.place(pose), limit).map(|g| g.distance)
    }
    /// Whether the parts are nearer than `limit` in `pose`.
    fn near(&self, pose: &Pose, limit: f64) -> bool {
        let (a, b) = (&self.scene.items[self.a].body, &self.scene.items[self.b].body);
        a.within(b, &self.place(pose), limit)
    }
    fn hit(&self, pose: &Pose, cause: Cause, worst: Vec<f64>, depth: f64, at: Option<DVec3>) -> Hit {
        let at = pose.part(self.a).transform_point3(at.unwrap_or_default());
        Hit { parts: [self.a, self.b], cause, at, depth, worst, joined: self.joined }
    }

    fn triangles(&self) -> usize {
        self.scene.items[self.a].body.triangles.len() + self.scene.items[self.b].body.triangles.len()
    }
    /// The most steps in one sweep.
    fn steps(&self) -> f64 {
        (400_000. / self.triangles() as f64).clamp(96., 2000.)
    }

    /// Move one joint from rest toward `end` and return the first collision.
    fn sweep(&self, d: usize, end: f64) -> Option<Hit> {
        let drives = self.ground.drives;
        let drive = &drives[d];
        let start = drive.rest();
        let way = (end - start).signum();
        let total = (end - start).abs();
        if total < 1e-9 {
            return None;
        }
        let speed = self.pace(d, &[]).max(1e-9);
        let thin = |i: usize| self.scene.items[i].bounds.map_or(0., |b| b.size().min_element());
        let stride = (thin(self.a).min(thin(self.b)) * 0.5).max(self.limit);
        // Light meshes can afford fine steps, which matter for thin rods.
        let steps = (total * speed / stride).ceil().clamp(16., self.steps());
        let step = total / steps;
        let pose = |x: f64| self.pose(&[(drive, start + way * x)]);
        let (mut x, mut idle) = (0., 0);
        let (free, found) = loop {
            if x >= total {
                return None;
            }
            if idle == 0 {
                let gap = self.gap(&pose(x), (total - x) * speed)?;
                if gap > step * speed {
                    x += gap / speed * 0.999;
                    continue;
                }
                idle = 6;
            }
            idle -= 1;
            let next = (x + step).min(total);
            if self.deep(&pose(next), false).is_some() {
                break (x, next);
            }
            x = next;
        };
        let (mut lo, mut hi) = (free, found);
        for _ in 0..9 {
            let middle = (lo + hi) * 0.5;
            if self.deep(&pose(middle), false).is_some() { hi = middle } else { lo = middle }
        }
        let first = pose(hi);
        let mut best = self.deep(&first, true)?;
        let (at, mut worst) = (best.at, hi);
        // Close by for something it only brushes, and out to the far end.
        let near = (0..6).map(|k| hi + step * f64::from(1 << k));
        for x in near.chain((1..=4).map(|k| hi + (total - hi) * f64::from(k) / 4.)).filter(|&x| x <= total) {
            if let Some(d) = self.deep(&pose(x), true).filter(|d| d.depth > best.depth) {
                (best, worst) = (d, x);
            }
        }
        let cause = Cause::Joints(vec![(d, start + way * hi)]);
        Some(self.hit(&first, cause, vec![start + way * worst], best.depth, Some(at)))
    }

    /// Whether one part is sunk into the other on purpose and only slides
    /// deeper into it or back out, as a recoiling barrel does in a solid gun.
    /// Nothing of that shows, unless it comes out at another side, which is
    /// `Some(false)`. None when the pair is not like this at all.
    fn telescopes(&self) -> Option<bool> {
        let &[d] = &self.own[..] else { return None };
        if self.scene.reaches(self.a) || self.scene.reaches(self.b) {
            return None;
        }
        let drive = &self.ground.drives[d];
        // Stages that come out together are several joints and one drive.
        let between = self.scene.between(self.a, self.b);
        let slides = between.iter().all(|&j| self.scene.part(j).joint.as_ref().is_some_and(|j| j.kind == crate::kernel::doc::JointKind::Slider));
        let joint = *between.last()?;
        let sunk = self.ground.contacts.depth(self.a, self.b) > self.scene.touch * 4.;
        if !slides || !sunk || !self.scene.intended(self.a, self.b) {
            return None;
        }
        let inner = if self.scene.items[self.a].joints.contains(&joint) { self.a } else { self.b };
        let outer = self.a + self.b - inner;
        let (mover, host) = (&self.scene.items[inner].body, &self.scene.items[outer].body);
        let points = &self.scene.part(inner).solid.points;
        let at = |x: f64| {
            let pose = self.pose(&[(drive, x)]);
            pose.part(outer).inverse() * pose.part(inner)
        };
        let back = at(drive.rest()).inverse();
        let within = |p: DVec3| host.nearest(p, f64::INFINITY).filter(|n| n.signed < -self.limit * 0.1);
        let pokes_out = |end: f64| {
            let places: Vec<DAffine3> =
                (0..=16).map(|k| at(drive.rest() + (end - drive.rest()) * f64::from(k) / 16.)).collect();
            points.iter().step_by(points.len().div_ceil(300)).any(|&p| {
                places.windows(2).any(|w| {
                    let [from, to] = [w[0], w[1]].map(|m| m.transform_point3(p));
                    if within(from).is_none() || within(to).is_some() {
                        return false;
                    }
                    // Leaving through the opening it already fills is fine.
                    let way = to - from;
                    let length = way.length().max(1e-12);
                    let door = host.ray(from, way / length, 0., length).map_or(to, |h| from + way / length * h.distance);
                    mover.nearest(back.transform_point3(door), f64::INFINITY).is_none_or(|n| n.signed > self.limit)
                })
            })
        };
        Some(!drive.range.into_iter().any(pokes_out))
    }

    /// The first collisions while its joints move, one at a time, for one
    /// turn's share of the joints. Also what `telescopes` says.
    fn ones(&mut self, turn: usize) -> (Option<bool>, Vec<Hit>) {
        let inside = self.telescopes();
        if inside == Some(true) {
            return (inside, vec![]);
        }
        self.excuse(inside);
        let mut hits: Vec<Hit> = vec![];
        for &d in self.own.iter().skip(turn * ONES).take(ONES) {
            let [lo, hi] = self.ground.drives[d].range;
            hits.extend([hi, lo].into_iter().filter_map(|end| self.sweep(d, end)));
        }
        (inside, hits)
    }
    /// Declared contact excuses depth, but not coming out behind.
    fn excuse(&mut self, inside: Option<bool>) {
        if inside == Some(false) {
            self.limit = self.ground.contacts.depth(self.a, self.b) * 1.2 + self.scene.touch * 2.;
        }
    }
    /// The first collision with two joints moving, among one turn's share of
    /// the pairs of joints.
    fn twos(&self, turn: usize) -> Option<Hit> {
        let drives = self.ground.drives;
        let all = self.own.iter().enumerate().flat_map(|(i, &x)| self.own[i + 1..].iter().map(move |&y| [x, y]));
        all.filter(|&[x, y]| crossed(&drives[x], &drives[y])).skip(turn * TWOS).take(TWOS).find_map(|d| self.cross(drives, d))
    }
    /// A result for this pair and its work, unless an earlier check had the
    /// same. It depends on the joints from the root down to both parts, on how
    /// deep they already are in each other and on `more`.
    fn kept<T: Clone + Send + Sync + 'static>(mut self, what: &'static str, more: &dyn std::fmt::Debug, make: impl FnOnce(&mut Self) -> T) -> (T, u64) {
        let (a, b, scene, ground) = (self.a, self.b, self.scene, self.ground);
        let set = (a, b, self.limit, self.joined, scene.touch, scene.intended(a, b), ground.contacts.depth(a, b), more);
        let mut rest = format!("{set:?}").into_bytes();
        rest.extend(ground.chains[a].iter().chain(&ground.chains[b]));
        rest.extend(self.own.iter().flat_map(|&d| &ground.marks[d]));
        scene.kept(what, &[a, b], &rest, || (make(&mut self), self.spent.get()))
    }

    /// Search two joints at once, near rest first. A region is dropped when
    /// the parts are further apart in its middle than they can move within it.
    fn cross(&self, drives: &[Drive], d: [usize; 2]) -> Option<Hit> {
        let pair = d.map(|i| &drives[i]);
        let all = d.map(|i| drives[i].joint);
        let speed = d.map(|i| self.pace(i, &all));
        let pose = |x: [f64; 2]| self.pose(&[(pair[0], x[0]), (pair[1], x[1])]);
        let mut open = vec![(pair.map(|p| p.range), 0u32)];
        let mut tries = 0;
        let rest = pair.map(|p| p.rest());
        while let Some((region, level)) = open.pop() {
            let middle = region.map(|[a, b]| (a + b) * 0.5);
            let half = region.map(|[a, b]| (b - a) * 0.5);
            tries += 1;
            if tries > TRIES {
                return None;
            }
            let at = pose(middle);
            if !self.near(&at, half[0] * speed[0] + half[1] * speed[1]) {
                continue;
            }
            if self.deep(&at, false).is_some() {
                // Walk back toward rest to the first collision.
                let mix = |t: f64| [0, 1].map(|k| rest[k] + (middle[k] - rest[k]) * t);
                let (mut lo, mut hi) = (0., 1.);
                for _ in 0..8 {
                    let t = (lo + hi) * 0.5;
                    if self.deep(&pose(mix(t)), false).is_some() { hi = t } else { lo = t }
                }
                let x = mix(hi);
                let (first, end) = (pose(x), self.deep(&at, true)?);
                let near = self.deep(&first, true)?;
                // Further the same way it usually gets worse.
                let far = [0, 1].map(|k| pair[k].range[usize::from(middle[k] > rest[k])]);
                let far = self.deep(&pose(far), true).map_or(0., |d| d.depth);
                let cause = Cause::Joints(vec![(d[0], x[0]), (d[1], x[1])]);
                return Some(self.hit(&first, cause, middle.to_vec(), end.depth.max(near.depth).max(far), Some(near.at)));
            }
            if level >= 8 {
                continue;
            }
            let k = usize::from(half[1] * speed[1] > half[0] * speed[0]);
            let mut parts = [region, region];
            parts[0][k][1] = middle[k];
            parts[1][k][0] = middle[k];
            let off = |r: &[[f64; 2]; 2]| ((r[k][0] + r[k][1]) * 0.5 - rest[k]).abs();
            if off(&parts[0]) < off(&parts[1]) {
                parts.swap(0, 1);
            }
            open.extend(parts.map(|r| (r, level + 1)));
        }
        None
    }

    /// Poses with every joint moving, spread evenly by Halton's sequence (1960)
    /// and drawn toward the limits, where parts meet. The same model always
    /// gets the same ones. Joints that turn out to have no part in a collision
    /// go back to rest, so that the pose shows only what matters.
    fn together(&self) -> Option<Hit> {
        let drives = self.ground.drives;
        let mut own = self.own.clone();
        // Wheels turn together or not at all, so one of them is enough.
        let first = own.iter().copied().find(|&d| drives[d].endless);
        own.retain(|&d| !drives[d].endless || Some(d) == first);
        own.truncate(PRIMES.len());
        if own.len() < 3 {
            return None;
        }
        let rest: Vec<f64> = own.iter().map(|&d| drives[d].rest()).collect();
        let pose = |x: &[f64]| self.pose(&own.iter().zip(x).map(|(&d, &x)| (&drives[d], x)).collect::<Vec<_>>());
        let hits = |x: &[f64]| self.deep(&pose(x), false).is_some();
        let mut found = (1..=POSES).find_map(|i| {
            let x: Vec<f64> = own
                .iter()
                .zip(PRIMES)
                .map(|(&d, base)| {
                    let share = 0.5 - 0.5 * libm::cos(std::f64::consts::PI * halton(i, base));
                    let [a, b] = drives[d].range;
                    a + (b - a) * share
                })
                .collect();
            hits(&x).then_some(x)
        })?;
        for k in 0..own.len() {
            let kept = std::mem::replace(&mut found[k], rest[k]);
            if !hits(&found) {
                found[k] = kept;
            }
        }
        // Walk back toward rest to the first collision.
        let mix = |t: f64| -> Vec<f64> { rest.iter().zip(&found).map(|(r, x)| r + (x - r) * t).collect() };
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..8 {
            let t = (lo + hi) * 0.5;
            if hits(&mix(t)) { hi = t } else { lo = t }
        }
        let start = mix(hi);
        let near = self.deep(&pose(&start), true)?;
        let deepest = self.deep(&pose(&found), true).map_or(0., |d| d.depth).max(near.depth);
        let moved = |k: &usize| (found[*k] - rest[*k]).abs() > 1e-9;
        let values = (0..own.len()).filter(moved).map(|k| (own[k], start[k])).collect();
        let worst = (0..own.len()).filter(moved).map(|k| found[k]).collect();
        Some(self.hit(&pose(&start), Cause::Joints(values), worst, deepest, Some(near.at)))
    }
}
/// The digits of `i` in `base`, mirrored about the point.
fn halton(mut i: u32, base: u32) -> f64 {
    let (mut out, mut share) = (0., 1.);
    while i > 0 {
        share /= f64::from(base);
        out += share * f64::from(i % base);
        i /= base;
    }
    out
}

/// Whether moving two joints at once says something new. Two wheels or gears
/// turn together or not at all.
fn crossed(p: &Drive, q: &Drive) -> bool {
    p.joint != q.joint && !(p.endless && q.endless)
}
/// How many pairs of joints `Pair::twos` goes through, without listing them.
fn crossings(drives: &[Drive], own: &[usize]) -> usize {
    let two = |n: usize| n * n.saturating_sub(1) / 2;
    let same = own.windows(2).filter(|w| drives[w[0]].joint == drives[w[1]].joint).count();
    two(own.len()) - same - two(own.iter().filter(|&&d| drives[d].endless).count())
}

/// Two parts, the drives between them and the room between their boxes at rest.
type Near = (u32, f32, [u32; 2]);
/// Pairs of solid parts, likeliest to meet first.
fn nearest(ground: &Ground, solid: &[usize]) -> Vec<Near> {
    let scene = ground.scene;
    let joints = |i: usize| &scene.items[i].joints;
    let drives: Vec<usize> = scene.items.iter().map(|i| i.joints.iter().map(|&j| ground.of[j].len()).sum()).collect();
    // Two joints may then hang on one drive.
    let led = ground.drives.iter().any(|d| !d.riders.is_empty());
    let mut out: Vec<Near> = solid
        .par_iter()
        .enumerate()
        .flat_map_iter(|(k, &a)| {
            let drives = &drives;
            solid[k + 1..].iter().map(move |&b| {
                let between = if led || scene.reaches(a) || scene.reaches(b) {
                    if scene.nested(a, b) { 0 } else { drives_of(&ground.of, &scene.between(a, b)).len() }
                } else {
                    // The last joint that carries both.
                    let shared = joints(a).iter().zip(joints(b)).take_while(|(x, y)| x == y).last();
                    drives[a] + drives[b] - 2 * shared.map_or(0, |(&j, _)| drives[j])
                };
                let room = scene.items[a].bounds.zip(scene.items[b].bounds).map_or(0., |(p, q)| apart(p, q).max(0.));
                (between as u32, room as f32, [a as u32, b as u32])
            })
        })
        .collect();
    out.par_sort_unstable_by(|p, q| p.0.cmp(&q.0).then(p.1.total_cmp(&q.1)).then(p.2.cmp(&q.2)));
    out
}

/// Every collision, one for each pair of parts and cause, and what there was no
/// budget for.
pub(super) fn find(scene: &Scene, contacts: &Contacts, drives: &[Drive], budget: u64) -> (Vec<Hit>, Untested) {
    let ground = Ground::new(scene, contacts, drives);
    let solid: Vec<usize> = scene.shown().filter(|&i| scene.items[i].body.closed).collect();
    let near = nearest(&ground, &solid);
    let pairs: Vec<[usize; 2]> = near.iter().filter(|n| n.0 > 0).map(|n| n.2.map(|i| i as usize)).collect();
    let own = |[a, b]: [usize; 2]| drives_of(&ground.of, &scene.between(a, b));
    let mut purse = Purse::new(budget);
    let mut missed = Untested { pairs: pairs.len(), ..Untested::default() };

    // Every sweep takes a look, so more tasks than that are never reached.
    let turns = |n: &Near| {
        let (parts, count) = (n.2.map(|i| i as usize), (n.0 as usize).div_ceil(ONES));
        (0..count).map(move |turn| (parts, turn))
    };
    let tasks: Vec<([usize; 2], usize)> = near.iter().flat_map(turns).take(budget as usize).collect();
    let most = |&([a, b], _): &([usize; 2], usize)| {
        let p = Pair::new(&ground, a, b);
        (ONES as f64 * (p.steps() * 4. + 80.)) as u64 * p.look
    };
    let ones = purse.spend(budget / 2, &tasks, most, |&([a, b], turn)| {
        Pair::new(&ground, a, b).kept("modeler check sweep", &turn, |p| p.ones(turn))
    });

    // The rest is for pairs that no single joint brings together.
    struct Open {
        parts: [usize; 2],
        inside: Option<bool>,
        turns: usize,
        hit: Option<Hit>,
    }
    let pair = |o: &Open| {
        let mut p = Pair::new(&ground, o.parts[0], o.parts[1]);
        p.excuse(o.inside);
        p
    };
    let mut open: Vec<Open> = vec![];
    let (mut hits, mut inside): (Vec<Hit>, Vec<[usize; 2]>) = (vec![], vec![]);
    let mut ones = ones.into_iter().zip(&tasks).peekable();
    let mut whole = 0;
    while let Some(((sunk, mut found), &(parts, _))) = ones.next() {
        let mut count = 1;
        while let Some(((_, more), _)) = ones.next_if(|o| o.1.0 == parts) {
            found.extend(more);
            count += 1;
        }
        let own = own(parts);
        if count * ONES < own.len() {
            hits.extend(found);
            break;
        }
        whole += 1;
        if sunk == Some(true) {
            inside.push(parts);
        } else if found.is_empty() {
            open.push(Open { parts, inside: sunk, turns: crossings(drives, &own).div_ceil(TWOS), hit: None });
        } else {
            hits.extend(found);
        }
    }
    missed.one = pairs.len() - whole;
    missed.example = pairs.get(whole).copied();
    let floor = purse.left() / 2;
    let mut waiting: Vec<usize> = (0..open.len()).filter(|&i| open[i].turns > 0).collect();
    for turn in 0.. {
        let most = |&i: &usize| (TWOS * (TRIES * 2 + 12)) as u64 * pair(&open[i]).look;
        let found = purse.spend(floor, &waiting, most, |&i| pair(&open[i]).kept("modeler check twos", &turn, |p| p.twos(turn)));
        let done = found.len();
        for (&i, hit) in waiting.iter().zip(found) {
            open[i].hit = hit;
        }
        let late = waiting.split_off(done);
        waiting.retain(|&i| open[i].hit.is_none() && open[i].turns > turn + 1);
        if !late.is_empty() || waiting.is_empty() {
            waiting.extend(late);
            break;
        }
    }
    missed.two = waiting.len();
    missed.example = missed.example.or(waiting.iter().min().map(|&i| open[i].parts));

    let last: Vec<usize> = (0..open.len()).filter(|&i| open[i].hit.is_none() && open[i].turns > 0).collect();
    let floor = purse.left() / 2;
    let most = |&i: &usize| (u64::from(POSES) + 30) * pair(&open[i]).look;
    let found = purse.spend(floor, &last, most, |&i| pair(&open[i]).kept("modeler check all", &(), |p| p.together()));
    missed.all = last.len() - found.len();
    missed.example = missed.example.or(last.get(found.len()).map(|&i| open[i].parts));
    hits.extend(open.into_iter().filter_map(|o| o.hit).chain(found.into_iter().flatten()));
    // As the model lists its parts, whatever came first here.
    hits.sort_by_key(|h| h.parts);
    let known: HashSet<[usize; 2]> = hits.iter().map(|h| h.parts).chain(inside).collect();
    hits.extend(clips(&ground, &near, known, &mut purse, &mut missed));
    (hits, missed)
}

fn clips(ground: &Ground, near: &[Near], mut known: HashSet<[usize; 2]>, purse: &mut Purse, missed: &mut Untested) -> Vec<Hit> {
    let scene = ground.scene;
    let mut found: Vec<Hit> = vec![];
    let count = scene.model.clips.len();
    // Whatever moves, parts that rest close by meet first.
    let mut close: Vec<&Near> = if count > 0 { near.iter().collect() } else { vec![] };
    close.par_sort_unstable_by(|p, q| p.1.total_cmp(&q.1).then(p.2.cmp(&q.2)));
    for (clip, c) in scene.model.clips.iter().enumerate() {
        // Each clip has an equal share of what the ones before it left.
        let floor = purse.left() - purse.left() / (count - clip) as u64;
        // What the clip does to each part and all above it.
        let mut moves: Vec<Option<[u8; 32]>> = vec![];
        let mut tracks: Vec<Vec<usize>> = vec![vec![]; scene.items.len()];
        for (k, t) in c.tracks.iter().enumerate() {
            if let Target::Part(i) = t.target {
                tracks[i].push(k);
            }
        }
        for (i, p) in scene.model.parts.iter().enumerate() {
            let above = p.parent.and_then(|k| moves[k]);
            moves.push(tracks[i].iter().fold(above, |above, &k| {
                Some(mark(above.as_ref().map_or(&[], |a| &a[..]), &format!("{i} {:?}", c.tracks[k].keys)))
            }));
        }
        let pairs: Vec<[usize; 2]> = close
            .iter()
            .map(|n| n.2.map(|i| i as usize))
            .filter(|p| moves[p[0]] != moves[p[1]] && !known.contains(p) && !scene.nested(p[0], p[1]))
            .collect();
        if pairs.is_empty() {
            continue;
        }
        purse.pay(((MOMENTS + 1) * scene.items.len() / 16 + close.len() / 64) as u64);
        let moments: Vec<(f64, Pose)> = if purse.left() <= floor {
            vec![]
        } else {
            let times = (0..=MOMENTS).map(|k| c.seconds * k as f64 / MOMENTS as f64);
            times.map(|t| (t, Pose::clip(scene, c, &tracks, t))).collect()
        };
        let rest = |a: usize, b: usize| Scene::place(&scene.world, a, b);
        let most = |_: &[usize; 2]| (MOMENTS + 1) as u64 * 4;
        let hits = purse.spend(floor, &pairs, most, |&[a, b]| {
            let more = (clip, c.seconds, &moves[a], &moves[b]);
            Pair::new(ground, a, b).kept("modeler check clip", &more, |pair| {
                moments.iter().find_map(|(time, pose)| {
                    let place = pair.place(pose);
                    // Depth in a stretched space means nothing.
                    let stretched = (place.matrix3.determinant() - 1.).abs() > 1e-6;
                    if stretched || place.abs_diff_eq(rest(a, b), 1e-9) {
                        return None;
                    }
                    pair.deep(pose, false)?;
                    let d = pair.deep(pose, true)?;
                    Some(pair.hit(pose, Cause::Clip { clip, time: *time }, vec![], d.depth, Some(d.at)))
                })
            })
        });
        if hits.len() < pairs.len() {
            missed.clips.push((clip, pairs.len() - hits.len()));
            missed.example = missed.example.or(Some(pairs[hits.len()]));
        }
        let mut hits: Vec<Hit> = hits.into_iter().flatten().collect();
        hits.sort_by_key(|h| h.parts);
        known.extend(hits.iter().map(|h| h.parts));
        found.extend(hits);
    }
    found
}

/// The transform a track holds at one moment.
fn sample(keys: &[crate::kernel::model::Key], time: f64) -> Option<DAffine3> {
    let next = keys.partition_point(|k| k.time <= time);
    let a = keys.get(next.saturating_sub(1))?;
    let b = keys.get(next).unwrap_or(a);
    let span = b.time - a.time;
    let t = if span > 0. { ((time - a.time) / span).clamp(0., 1.) } else { 0. };
    let rotation: DQuat = a.rotation.slerp(b.rotation, t);
    Some(DAffine3::from_scale_rotation_translation(
        a.scale.lerp(b.scale, t),
        rotation,
        a.translation.lerp(b.translation, t),
    ))
}
