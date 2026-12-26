//! The ways each joint can move, and where every part is when it does.
use super::sample;
use crate::kernel::{
    check::scene::Scene,
    doc::JointKind,
    follow::{self, Follow, Way},
    model::{Clip, Joint},
    solid::basis,
};
use glam::{DAffine3, DVec3};
use std::f64::consts::{PI, TAU};

/// One direction in which a joint moves. A ball joint has two.
#[derive(Clone, Debug)]
pub struct Drive {
    /// The part that owns the joint.
    pub joint: usize,
    pub axis: DVec3,
    pub slide: bool,
    /// Radians or metres, always including where the part rests.
    pub range: [f64; 2],
    /// Metres along the axis for each radian, for a screw.
    pub climb: f64,
    /// Turns without end, as a wheel does.
    pub endless: bool,
    pub ball: bool,
    /// Rubbing this close to the axis is what a hinge does.
    pub hub: f64,
    /// The joints that follow this one.
    pub riders: Vec<Rider>,
}
/// A joint that moves with the one of a drive.
#[derive(Clone, Debug)]
pub struct Rider {
    pub joint: usize,
    pub axis: DVec3,
    pub slide: bool,
    pub hub: f64,
    /// What it does for a value of the drive, one after the other.
    row: Vec<Follow>,
    /// How much faster than the drive it may go.
    steep: f64,
}
impl Rider {
    fn all(scene: &Scene, head: usize) -> Vec<Self> {
        let parts = &scene.model.parts;
        let one = |i: usize| {
            let j = parts[i].joint.as_ref()?;
            let mut row: Vec<Follow> = std::iter::successors(follow::of(&parts[i]), |f| follow::of(&parts[f.leader])).cloned().collect();
            if row.last()?.leader != head {
                return None;
            }
            row.reverse();
            let steep = row.iter().map(Follow::steepest).product();
            Some(Self { joint: i, axis: j.axis, slide: j.kind == JointKind::Slider, hub: hub(scene, i, j), row, steep })
        };
        (0..parts.len()).filter_map(one).collect()
    }
    fn motion(&self, lead: f64) -> DAffine3 {
        let x = self.row.iter().fold(lead, |x, f| f.value(x));
        if self.slide { DAffine3::from_translation(self.axis * x) } else { DAffine3::from_axis_angle(self.axis, x) }
    }
}
/// Turns of an endless joint that show all that goes slower with it.
const TURNS: f64 = 16.;

impl Drive {
    /// Every way the model's joints move. A slider without limits has none.
    pub fn all(scene: &Scene) -> Vec<Self> {
        let mut out = vec![];
        for (i, p) in scene.model.parts.iter().enumerate() {
            let Some(j) = p.joint.as_ref().filter(|j| j.follows.is_none()) else { continue };
            let riders = Rider::all(scene, i);
            // An hour hand needs twelve turns of the minute hand to go round.
            let slow = riders.iter().filter(|r| r.row.iter().all(|f| matches!(f.way, Way::Times(_)))).map(|r| r.steep).filter(|&k| k < 1.);
            let turns = slow.map(|k| (1. / k - 1e-9).ceil()).fold(1., f64::max).min(TURNS);
            let one = |axis: DVec3, range: [f64; 2]| Self {
                joint: i,
                axis,
                slide: j.kind == JointKind::Slider,
                range: [range[0].min(range[1]).min(0.), range[0].max(range[1]).max(0.)],
                climb: j.climb(1.),
                endless: j.kind == JointKind::Spin && j.limits.is_none(),
                ball: j.kind == JointKind::Ball,
                hub: hub(scene, i, j),
                riders: riders.clone(),
            };
            match (j.kind, j.limits) {
                (JointKind::Slider, None) => {}
                (JointKind::Spin | JointKind::Screw, None) => out.push(one(j.axis, [0., TAU * turns])),
                (JointKind::Hinge, None) => out.push(one(j.axis, [-PI, PI])),
                (JointKind::Ball, limits) => {
                    let lean = limits.map_or(PI / 4., |l| l[1].abs());
                    let m = basis(j.axis);
                    out.push(one(m.x_axis, [-lean, lean]));
                    out.push(one(m.z_axis, [-lean, lean]));
                }
                (_, Some(limits)) => out.push(one(j.axis, limits)),
            }
        }
        out
    }
    pub fn rest(&self) -> f64 {
        0f64.clamp(self.range[0], self.range[1])
    }
    fn motion(&self, value: f64) -> DAffine3 {
        if self.slide {
            DAffine3::from_translation(self.axis * value)
        } else {
            DAffine3::from_translation(self.axis * self.climb * value) * DAffine3::from_axis_angle(self.axis, value)
        }
    }
    /// Every joint that moves with this drive, its own first.
    pub fn joints(&self) -> impl Iterator<Item = usize> + '_ {
        [self.joint].into_iter().chain(self.riders.iter().map(|r| r.joint))
    }
    /// What it does to the joint of `part`, if anything.
    fn carry(&self, part: usize, value: f64) -> Option<DAffine3> {
        if part == self.joint {
            return Some(self.motion(value));
        }
        self.riders.iter().find(|r| r.joint == part).map(|r| r.motion(value))
    }
    /// The furthest any point of `part` travels for one unit of this joint,
    /// whatever the joints in `free` below it do. Joints that `not` lists carry
    /// the other part of a pair as well.
    pub fn speed(&self, scene: &Scene, part: usize, free: &[usize], not: &[usize]) -> f64 {
        let on = |j: usize| scene.items[part].joints.contains(&j) && !not.contains(&j);
        let own = if on(self.joint) || self.riders.is_empty() { self.alone(scene, part, free) } else { 0. };
        if self.riders.is_empty() {
            return own;
        }
        let free: Vec<usize> = free.iter().copied().chain(self.joints()).collect();
        let own = if own > 0. { self.alone(scene, part, &free) } else { 0. };
        let rides = self.riders.iter().filter(|r| on(r.joint)).map(|r| {
            let one = Self { joint: r.joint, axis: r.axis, slide: r.slide, climb: 0., riders: vec![], ..self.clone() };
            r.steep * one.alone(scene, part, &free)
        });
        own + rides.sum::<f64>()
    }
    fn alone(&self, scene: &Scene, part: usize, free: &[usize]) -> f64 {
        if self.slide {
            return 1.;
        }
        let Some(b) = scene.items[part].bounds else { return 0. };
        let corners = (0..8).map(|i| {
            let pick = |bit: i32, lo: f64, hi: f64| if i & bit > 0 { hi } else { lo };
            DVec3::new(pick(1, b.min.x, b.max.x), pick(2, b.min.y, b.max.y), pick(4, b.min.z, b.max.z))
        });
        // Down the chain, each joint that also moves may straighten the arm.
        let chain: Vec<usize> = scene.items[part]
            .joints
            .iter()
            .copied()
            .skip_while(|&j| j != self.joint)
            .filter(|&j| j == self.joint || free.contains(&j))
            .collect();
        let origin = |j: usize| scene.world[j].translation;
        let last = chain.last().map_or(DVec3::ZERO, |&j| origin(j));
        if chain.len() <= 1 {
            return corners.map(|c| (c - last).reject_from(self.axis).length()).fold(0., f64::max) + self.climb.abs();
        }
        let arm: f64 = chain.windows(2).map(|w| origin(w[0]).distance(origin(w[1]))).sum();
        let slack: f64 = chain
            .iter()
            .filter_map(|&j| scene.part(j).joint.as_ref())
            .filter_map(|j| Some((j.limits?, if j.kind == JointKind::Slider { 1. } else { j.climb(1.).abs() })))
            .map(|(l, way)| l[0].abs().max(l[1].abs()) * way)
            .sum();
        self.climb.abs() + arm + slack + corners.map(|c| c.distance(last)).fold(0., f64::max)
    }
}

/// The same for a part that reaches: how fast its two places move, and what
/// lies beyond them. Looked at in a row of poses, with some room to spare.
pub fn reaching(scene: &Scene, drive: &Drive, part: usize) -> f64 {
    const LOOKS: usize = 48;
    let p = scene.part(part);
    let (Some(r), Some(up)) = (&p.reach, p.parent) else { return 0. };
    let route = Route::new(scene, part, part);
    let ends: Vec<[DVec3; 2]> = (0..=LOOKS)
        .map(|k| {
            let x = drive.range[0] + (drive.range[1] - drive.range[0]) * k as f64 / LOOKS as f64;
            let pose = Pose::new(scene, &route, &[(drive, x)]);
            [pose.part(up).transform_point3(r.from), pose.part(r.to).transform_point3(r.at)]
        })
        .collect();
    let near = ends.iter().map(|[a, b]| a.distance(*b)).fold(f64::INFINITY, f64::min).max(1e-3);
    let far = p.solid.points.iter().map(|q| q.length()).fold(0., f64::max);
    let step = (drive.range[1] - drive.range[0]).max(1e-9) / LOOKS as f64;
    let most = ends.windows(2).map(|w| w[0][0].distance(w[1][0]) + w[0][1].distance(w[1][1])).fold(0., f64::max);
    most / step * (far / near).max(1.) * 1.5
}

/// A door turns about a corner of its own thickness, and that corner rubs the
/// frame. The hub covers it. A fan's hub covers only its middle.
fn hub(scene: &Scene, part: usize, joint: &Joint) -> f64 {
    let m = basis(joint.axis).transpose();
    let points = scene.part(part).solid.points.iter().map(|&p| m * p);
    let (mut lo, mut hi, mut far) = (DVec3::INFINITY, DVec3::NEG_INFINITY, 0f64);
    for p in points {
        (lo, hi) = (lo.min(p), hi.max(p));
        far = far.max(p.x.hypot(p.z));
    }
    if far == 0. {
        return 0.;
    }
    let near = |a: f64, b: f64| a.abs().min(b.abs());
    (near(lo.x, hi.x).hypot(near(lo.z, hi.z)) * 1.1).min(far * 0.25)
}

/// The parts that move when the joints between two parts do: those above
/// either, but not above both. The rest stay where they are.
pub struct Route(Vec<usize>);
impl Route {
    pub fn new(scene: &Scene, a: usize, b: usize) -> Self {
        if scene.reaches(a) || scene.reaches(b) {
            // It hangs on two others, so everything above may matter.
            let mut out = std::collections::BTreeSet::new();
            let mut open = vec![a, b];
            while let Some(i) = open.pop() {
                if out.insert(i) {
                    let p = scene.part(i);
                    open.extend(p.parent.into_iter().chain(p.reach.as_ref().map(|r| r.to)));
                }
            }
            return Self(out.into_iter().collect());
        }
        let (mut a, mut b) = (Some(a), Some(b));
        let mut out = vec![];
        // A part comes after its parent, so the later of two is never above
        // the other.
        while a != b {
            let late = if a > b { &mut a } else { &mut b };
            let Some(i) = *late else { break };
            out.push(i);
            *late = scene.part(i).parent;
        }
        out.reverse();
        Self(out)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
}

/// Where parts are while some joints or a clip move.
pub struct Pose<'a> {
    /// At rest.
    world: &'a [DAffine3],
    /// The parts that are not, in order, or none for all of them.
    route: &'a [usize],
    moved: Vec<DAffine3>,
}
impl<'a> Pose<'a> {
    /// `moved` holds joints on the route only.
    pub fn new(scene: &'a Scene, route: &'a Route, moved: &[(&Drive, f64)]) -> Self {
        let mut pose = Self { world: &scene.world, route: &route.0, moved: Vec::with_capacity(route.0.len()) };
        for &i in &route.0 {
            let p = scene.part(i);
            if let Some(r) = &p.reach {
                let above = p.parent.map_or(DAffine3::IDENTITY, |k| pose.part(k));
                pose.moved.push(above * r.local(&above, &pose.part(r.to)));
                continue;
            }
            let rest = DAffine3::from_translation(p.origin);
            let own = moved.iter().filter_map(|(d, x)| d.carry(i, *x)).fold(rest, |m, t| m * t);
            pose.moved.push(p.parent.map_or(own, |k| pose.part(k) * own));
        }
        pose
    }
    /// `tracks` lists the clip's tracks for each part.
    pub fn clip(scene: &'a Scene, clip: &Clip, tracks: &[Vec<usize>], time: f64) -> Self {
        let mut out: Vec<DAffine3> = Vec::with_capacity(scene.items.len());
        for (i, p) in scene.model.parts.iter().enumerate() {
            let track = tracks[i].first().map(|&k| &clip.tracks[k]);
            let own = track.and_then(|t| sample(&t.keys, time)).unwrap_or(DAffine3::from_translation(p.origin));
            out.push(p.parent.map_or(own, |k| out[k] * own));
        }
        Self { world: &scene.world, route: &[], moved: out }
    }
    pub fn part(&self, i: usize) -> DAffine3 {
        if self.route.is_empty() {
            return self.moved.get(i).copied().unwrap_or(self.world[i]);
        }
        // While a pose is made it holds only the first parts of its route.
        self.route.binary_search(&i).ok().and_then(|k| self.moved.get(k)).copied().unwrap_or(self.world[i])
    }
}
