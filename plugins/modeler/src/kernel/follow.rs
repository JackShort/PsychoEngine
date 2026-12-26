//! Joints that move with another one: the driver and the followers of a
//! linkage, gears, the two leaves of a door, a scissor lift.
//!
//! Only a joint that follows none has a value of its own. [`values`] gives the
//! others theirs. Pictures, checks, clips and placed models all ask it, so a
//! linkage stands the same everywhere.
use crate::kernel::{doc::JointKind, model::Part};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

#[derive(Clone, Debug, PartialEq)]
pub struct Follow {
    /// The part whose joint leads.
    pub leader: usize,
    pub way: Way,
    /// The leader turns without end, so its values begin again after a turn.
    pub round: bool,
    /// The part that reaches and whose length this keeps.
    pub keeps: Option<usize>,
}
/// What this joint does for each value of the leader. Radians or metres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Way {
    Times(f64),
    /// Pairs of the leader's value and this one's, with straight lines between.
    Values(Vec<[f64; 2]>),
    /// The same and how steep it is there. Smooth between them.
    Curve(Vec<[f64; 3]>),
}

impl Way {
    fn ends(&self) -> Option<[[f64; 2]; 2]> {
        Some(match self {
            Self::Times(_) => return None,
            Self::Values(p) => [*p.first()?, *p.last()?],
            Self::Curve(p) => [p.first()?, p.last()?].map(|&[x, y, _]| [x, y]),
        })
    }
    /// Beyond its first and last pair it holds still.
    fn at(&self, x: f64) -> f64 {
        match self {
            Self::Times(k) => k * x,
            Self::Values(p) => {
                let i = p.partition_point(|q| q[0] <= x);
                match (i.checked_sub(1).map(|k| p[k]), p.get(i)) {
                    (Some(a), Some(b)) => a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]),
                    (Some(a), None) => a[1],
                    (None, b) => b.map_or(0., |b| b[1]),
                }
            }
            Self::Curve(p) => {
                let i = p.partition_point(|q| q[0] <= x);
                match (i.checked_sub(1).map(|k| p[k]), p.get(i)) {
                    (Some(a), Some(b)) => bend(a, *b, x),
                    (Some(a), None) => a[1],
                    (None, b) => b.map_or(0., |b| b[1]),
                }
            }
        }
    }
}
/// The cubic through two points with these slopes.
pub(in crate::kernel) fn bend([x0, y0, s0]: [f64; 3], [x1, y1, s1]: [f64; 3], x: f64) -> f64 {
    let h = x1 - x0;
    let t = (x - x0) / h;
    let (a, b) = (t * t * (3. - 2. * t), t * (1. - t));
    y0 + (y1 - y0) * a + h * b * ((1. - t) * s0 - t * s1)
}

impl Follow {
    /// What a whole turn of the leader adds.
    pub fn rise(&self) -> f64 {
        match (&self.way, self.way.ends()) {
            (Way::Times(k), _) => k * TAU,
            (_, Some([a, b])) if self.round => b[1] - a[1],
            _ => 0.,
        }
    }
    pub fn value(&self, leader: f64) -> f64 {
        match self.way.ends() {
            Some([first, _]) if self.round => {
                let turns = ((leader - first[0]) / TAU).floor();
                self.way.at(leader - turns * TAU) + turns * self.rise()
            }
            _ => self.way.at(leader),
        }
    }
    /// The least and the greatest value while the leader goes from one end to
    /// the other.
    pub fn range(&self, [lo, hi]: [f64; 2]) -> [f64; 2] {
        let all = self.looks([lo, hi]).into_iter().map(|x| self.value(x));
        all.fold([f64::INFINITY, f64::NEG_INFINITY], |[a, b], y| [a.min(y), b.max(y)])
    }
    /// How much faster than the leader it may move.
    pub fn steepest(&self) -> f64 {
        match &self.way {
            Way::Times(k) => k.abs(),
            Way::Values(p) => p.windows(2).map(|w| ((w[1][1] - w[0][1]) / (w[1][0] - w[0][0])).abs()).fold(0., f64::max),
            Way::Curve(p) => {
                // A cubic is steepest at an end or in its middle.
                let one = |w: &[[f64; 3]]| {
                    let secant = (w[1][1] - w[0][1]) / (w[1][0] - w[0][0]);
                    [w[0][2], w[1][2], 1.5 * secant - (w[0][2] + w[1][2]) * 0.25].map(f64::abs).into_iter().fold(0., f64::max)
                };
                p.windows(2).map(one).fold(0., f64::max) * 1.05
            }
        }
    }
    /// Values of the leader that show everything this one does.
    fn looks(&self, [lo, hi]: [f64; 2]) -> Vec<f64> {
        let mut out = vec![lo, hi];
        let between: Vec<f64> = match &self.way {
            Way::Times(_) => vec![],
            Way::Values(p) => p.iter().map(|q| q[0]).collect(),
            Way::Curve(p) => p.windows(2).flat_map(|w| (0..=8).map(|k| w[0][0] + (w[1][0] - w[0][0]) * f64::from(k) / 8.)).collect(),
        };
        let turns = if self.round { ((lo / TAU).floor() as i64 - 1)..=((hi / TAU).ceil() as i64) } else { 0..=0 };
        out.extend(turns.take(64).flat_map(|n| between.iter().map(move |x| x + n as f64 * TAU)).filter(|x| (lo..=hi).contains(x)));
        out
    }
}

pub fn of(p: &Part) -> Option<&Follow> {
    p.joint.as_ref()?.follows.as_ref()
}
/// The joint at the head of the row that this one follows, or itself.
pub fn head(parts: &[Part], i: usize) -> usize {
    std::iter::successors(Some(i), |&k| of(&parts[k]).map(|f| f.leader)).last().unwrap_or(i)
}
/// Every joint's value, when `own` gives it for those that follow none.
pub fn values(parts: &[Part], own: impl Fn(usize) -> f64) -> Vec<f64> {
    fn one(parts: &[Part], i: usize, own: &dyn Fn(usize) -> f64) -> f64 {
        of(&parts[i]).map_or_else(|| own(i), |f| f.value(one(parts, f.leader, own)))
    }
    (0..parts.len()).map(|i| if parts[i].joint.is_some() { one(parts, i, &own) } else { 0. }).collect()
}
/// The value of `leader` that brings `part` nearest to `goal`, for telling a
/// caller which joint to move.
pub fn back(parts: &[Part], part: usize, goal: f64) -> Option<(usize, f64)> {
    let head = head(parts, part);
    let j = parts[head].joint.as_ref()?;
    let [lo, hi] = j.limits.unwrap_or(if j.kind == JointKind::Slider { [-1., 1.] } else { [0., TAU] });
    let at = |x: f64| (values(parts, |i| if i == head { x } else { 0. })[part] - goal).abs();
    let near = (0..=720).map(|k| lo + (hi - lo) * f64::from(k) / 720.).min_by(|a, b| at(*a).total_cmp(&at(*b)).then(a.abs().total_cmp(&b.abs())))?;
    Some((head, near))
}

#[cfg(test)]
mod tests;
