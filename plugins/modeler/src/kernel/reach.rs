//! Parts that reach between two places on other parts: the halves of a ram, a
//! gas strut, a steering rod, a chain.
//!
//! Such a part begins at a place on its parent and turns, the shortest way
//! from how it rests, to face a place on another part. It has no joint of its
//! own. [`Reach::local`] is the only code that says where it is. Pictures,
//! checks, clips and placed models all ask it.
//!
//! One that stretches is never pulled longer, because that would draw out its
//! links and its texture. It is a row of equal pieces instead. The first
//! begins at the near place. The last one in use slides over the one before it
//! until it ends at the far place, in whole steps of the pattern, so that
//! links lie exactly on links. Pieces that are not needed yet lie in the first.
use crate::kernel::{
    doc::JointKind,
    follow,
    model::{Clip, Part, Target},
};
use glam::{DAffine3, DQuat, DVec3};
use std::collections::BTreeSet;

/// The most pieces that one stretching part may need.
pub const PIECES: usize = 24;
/// Metres that count as nothing.
const NONE: f64 = 1e-6;

#[derive(Clone, Debug, PartialEq)]
pub struct Reach {
    /// Where it begins, in the parent's space.
    pub from: DVec3,
    /// The part that it faces, which comes before it, and the place in its space.
    pub to: usize,
    pub at: DVec3,
    /// From one to the other at rest, in model space.
    pub way: DVec3,
    /// For one that stretches.
    pub run: Option<Run>,
}
/// One piece of a part that stretches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// The part that is the first piece, and the number of this one.
    pub first: usize,
    pub piece: usize,
    pub count: usize,
    /// Metres from the start of one piece to the start of the next.
    pub length: f64,
    /// Metres after which the pattern repeats, or 0.
    pub pitch: f64,
}
impl Run {
    /// How far from the near place this piece begins when the other is `far`
    /// away.
    pub fn start(&self, far: f64) -> f64 {
        let own = self.piece as f64 * self.length;
        if own >= far - NONE {
            return 0.;
        }
        let last = far - self.length;
        if own <= last {
            return own;
        }
        let last = if self.pitch > 0. { ((last - NONE) / self.pitch).ceil() * self.pitch } else { last };
        last.clamp(0., own)
    }
}
impl Reach {
    /// The transform relative to the parent, which `above` puts in the model
    /// as `other` does with the part that this one faces.
    pub fn local(&self, above: &DAffine3, other: &DAffine3) -> DAffine3 {
        let way = above.inverse().transform_point3(other.transform_point3(self.at)) - self.from;
        // At rest to the last bit, whatever rounding did on the way. A clip may
        // also shrink the parent to nothing.
        let way = if way.distance(self.way) < 1e-9 || !way.is_finite() { self.way } else { way };
        let turn = turn(self.way, way);
        let start = self.run.map_or(0., |r| r.start(way.length()));
        DAffine3::from_rotation_translation(turn, self.from + way.normalize_or_zero() * start)
    }
}

/// The shortest turn that takes one direction to another.
pub fn turn(from: DVec3, to: DVec3) -> DQuat {
    let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) else { return DQuat::IDENTITY };
    if a == b {
        return DQuat::IDENTITY;
    }
    let cos = a.dot(b);
    if cos < -1. + 1e-12 {
        // Any way is as short as another.
        let side = crate::kernel::solid::basis(a).x_axis;
        return DQuat::from_xyzw(side.x, side.y, side.z, 0.);
    }
    let axis = a.cross(b);
    DQuat::from_xyzw(axis.x, axis.y, axis.z, 1. + cos).normalize()
}
/// How an upright shape stands along `way`: leaned over the shortest way, and
/// turned over sideways first if that points down, so its front stays in
/// front. None for no direction at all.
pub fn stand(way: DVec3) -> Option<DQuat> {
    let way = way.is_finite().then_some(way).filter(|w| w.length() > NONE)?;
    let over = DQuat::from_xyzw(0., 0., 1., 0.);
    Some(if way.y < 0. { turn(-DVec3::Y, way) * over } else { turn(DVec3::Y, way) })
}

/// Where each part is. `own` gives the local transform of an ordinary one.
pub fn world(parts: &[Part], own: impl Fn(usize, &Part) -> DAffine3) -> Vec<DAffine3> {
    let mut out: Vec<DAffine3> = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        let above = p.parent.map_or(DAffine3::IDENTITY, |k| out[k]);
        let local = p.reach.as_ref().map_or_else(|| own(i, p), |r| r.local(&above, &out[r.to]));
        out.push(if p.parent.is_some() { above * local } else { local });
    }
    out
}

/// For each part the joints that it hangs on, from the root outward. One that
/// reaches hangs on those of both its ends.
pub type Paths = Vec<Vec<usize>>;
pub fn paths(parts: &[Part]) -> Vec<Paths> {
    let mut out: Vec<Paths> = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        let mut own = p.parent.map_or_else(|| vec![vec![]], |k| out[k].clone());
        if let Some(r) = &p.reach {
            own.extend(out[r.to].iter().cloned());
            own.sort_unstable();
            own.dedup();
        }
        if p.joint.is_some() {
            own.iter_mut().for_each(|path| path.push(i));
        }
        out.push(own);
    }
    out
}
/// The joints that move two parts against each other.
pub fn between(a: &Paths, b: &Paths) -> Vec<usize> {
    let all = || a.iter().chain(b);
    let shortest = all().map(Vec::len).min().unwrap_or(0);
    let same = (0..shortest).take_while(|&k| all().all(|p| p[k] == a[0][k])).count();
    all().flat_map(|p| &p[same..]).copied().collect::<BTreeSet<_>>().into_iter().collect()
}

/// One pose: joints with their values, or a moment of a clip.
#[derive(Clone, Debug, PartialEq)]
pub enum Moment {
    Joints(Vec<(usize, f64)>),
    Clip { name: String, time: f64 },
}
/// Radians or metres that a joint goes through. None for a slider without
/// limits, which has no end.
fn range(p: &Part) -> Option<[f64; 2]> {
    use std::f64::consts::{FRAC_PI_4, PI, TAU};
    let j = p.joint.as_ref()?;
    Some(match (j.kind, j.limits) {
        (_, Some(l)) => l,
        (JointKind::Slider, None) => return None,
        (JointKind::Hinge, None) => [-PI, PI],
        (JointKind::Ball, None) => [-FRAC_PI_4, FRAC_PI_4],
        (JointKind::Spin | JointKind::Screw, None) => [0., TAU],
    })
}
/// Values spread over the whole range of these joints, both ends of each among
/// them. More joints get fewer steps each.
fn spread(ranges: &[[f64; 2]]) -> Vec<Vec<f64>> {
    let steps = match ranges.len() {
        0 => return vec![vec![]],
        1 => 256,
        2 => 24,
        3 => 8,
        4 | 5 => 4,
        6..=8 => 2,
        _ => 1,
    };
    let mut out = vec![vec![]];
    // With very many, the later ones stay at one end or the other.
    for (k, [lo, hi]) in ranges.iter().enumerate() {
        let steps = if k >= 10 { 0 } else { steps };
        out = out.into_iter().flat_map(|v: Vec<f64>| (0..=steps).map(move |i| [v.clone(), vec![if steps == 0 { *hi } else { lo + (hi - lo) * f64::from(i) / f64::from(steps) }]].concat())).collect();
    }
    out
}
/// Every pose that matters for how two parts stand to each other, with where
/// all parts are in it. None if one of the joints has no end.
pub fn poses<T>(parts: &[Part], clips: &[Clip], a: usize, b: usize, mut see: impl FnMut(&[DAffine3], Moment) -> Option<T>) -> (Vec<T>, bool) {
    let paths = paths(parts);
    // One that follows another goes where that one takes it.
    let joints: BTreeSet<usize> = between(&paths[a], &paths[b]).into_iter().map(|j| follow::head(parts, j)).collect();
    let known: Vec<(usize, [f64; 2])> = joints.iter().filter_map(|&j| Some((j, range(&parts[j])?))).collect();
    let mut out = vec![];
    for values in spread(&known.iter().map(|k| k.1).collect::<Vec<_>>()) {
        let moved: Vec<(usize, f64)> = known.iter().map(|k| k.0).zip(values).collect();
        let values = follow::values(parts, |i| moved.iter().find(|m| m.0 == i).map_or(0., |m| m.1));
        let at = world(parts, |i, p| DAffine3::from_translation(p.origin) * p.joint.as_ref().filter(|_| values[i] != 0.).map_or(DAffine3::IDENTITY, |j| j.motion(values[i])));
        out.extend(see(&at, Moment::Joints(moved)));
    }
    for c in clips {
        let mut times: Vec<f64> = c.tracks.iter().flat_map(|t| &t.keys).map(|k| k.time).collect();
        times.sort_by(f64::total_cmp);
        times.dedup();
        times.extend(times.clone().windows(2).map(|w| (w[0] + w[1]) * 0.5));
        for time in times {
            out.extend(see(&during(parts, c, time), Moment::Clip { name: c.name.clone(), time }));
        }
    }
    (out, known.len() == joints.len())
}
/// Where every part is at one moment of a clip.
pub fn during(parts: &[Part], c: &Clip, time: f64) -> Vec<DAffine3> {
    world(parts, |i, p| c.tracks.iter().find(|t| t.target == Target::Part(i)).map_or(DAffine3::from_translation(p.origin), |t| t.at(time)))
}
/// From the near place to the far one.
pub fn distance(parts: &[Part], i: usize, at: &[DAffine3]) -> f64 {
    let (Some(r), Some(up)) = (&parts[i].reach, parts[i].parent) else { return 0. };
    at[up].transform_point3(r.from).distance(at[r.to].transform_point3(r.at))
}
/// Whether two parts reach between the same two places from either end.
pub fn halves(parts: &[Part], a: usize, b: usize) -> bool {
    let (Some(p), Some(q)) = (&parts[a].reach, &parts[b].reach) else { return false };
    let same = |x: DVec3, y: DVec3| x.distance(y) < 1e-4;
    parts[a].parent == Some(q.to) && parts[b].parent == Some(p.to) && same(p.from, q.at) && same(q.from, p.at)
}
/// How far a part's solid goes along its way, behind the near place and ahead
/// of it.
pub fn extent(p: &Part) -> [f64; 2] {
    let way = p.reach.as_ref().map_or(DVec3::Y, |r| r.way.normalize_or(DVec3::Y));
    p.solid.points.iter().map(|q| q.dot(way)).fold([0., 0.], |[lo, hi], x| [lo.min(x), hi.max(x)])
}
