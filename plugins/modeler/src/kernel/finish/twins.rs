//! Which equal parts may share their texels.
//!
//! Texels are made once, where the first of the equal parts is. That is only
//! right for another one if everything that depends on the place comes out the
//! same there: masks by height, by a near part and by cavities, dirt off the
//! ground, and the shade of the parts around it. All of this follows from the
//! recipe, so the size of the texture does too.
use super::{
    form::Sky,
    layer::{Measure, Plan},
    surface::Recipe,
};
use crate::kernel::{
    doc::JointKind,
    model::Model,
    solid::{Bounds, Solid},
    unwrap::same_shape,
};
use glam::{DVec3, Vec3};
use std::{collections::BTreeMap, sync::OnceLock};

/// Places closer than this are one: a hundredth of a millimetre.
const NEAR: f64 = 1e-5;
/// Points on a part at which its shade is compared, and rays from each.
const POINTS: usize = 96;
const RAYS: u32 = 24;
/// How far the shade of two equal parts may differ and still count as one: at
/// any point, and on average.
const MOST: f32 = 0.17;
const MEAN: f32 = 0.035;

/// What the place of a part changes in its texels.
#[derive(Clone, Debug, Default)]
pub struct Spot {
    /// One for each thing that depends on the place.
    fixed: Vec<Reach>,
    /// Widths of the masks for cavities, which other parts can make.
    cavities: Vec<f32>,
}
#[derive(Clone, Copy, Debug)]
enum Reach {
    /// The same all over the part, whatever its exact place is.
    Even(bool),
    /// It depends on where the part is, from the ground or from another part.
    At(DVec3),
}

/// `every` is set when all measures are wanted on all parts, as for the packed
/// masks of an export.
pub fn spots(model: &Model, recipes: &[Recipe], textured: &[bool], plan: &Plan, every: bool) -> Vec<Spot> {
    let world: Vec<DVec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation).collect();
    let floor = model.bounds().map_or(0., |b| b.min.y);
    let bounds: Vec<Option<Bounds>> = model.parts.iter().zip(&world).map(|(p, w)| around(&p.solid, *w)).collect();
    let one = |i: usize| {
        let part = &model.parts[i];
        let mut out = Spot::default();
        let Some(own) = &bounds[i] else { return out };
        let (low, high) = (own.min.y - floor, own.max.y - floor);
        let up = Reach::At(DVec3::Y * (world[i].y - floor));
        let mut worn: Vec<usize> = part.solid.surfaces.iter().filter_map(|s| s.material.or(part.material)).map(|m| m as usize).collect();
        worn.sort_unstable();
        worn.dedup();
        worn.retain(|&m| textured.get(m) == Some(&true));
        // Dirt splashes up from the ground, but not onto what turns.
        let spins = part.joint.as_ref().is_some_and(|j| j.kind == JointKind::Spin);
        let splash = worn.iter().map(|&m| recipes[m].splash()).fold(0., f32::max);
        out.fixed.push(if spins || low >= f64::from(splash) { Reach::Even(false) } else { up });
        if every {
            out.fixed.push(up);
        }
        let used = |k: usize| every || worn.iter().flat_map(|&m| &recipes[m].layers).any(|l| l.on.iter().chain(&l.except).any(|t| t.measure == k));
        for m in plan.measures.iter().enumerate().filter(|(k, _)| used(*k)).map(|(_, m)| m) {
            match m {
                Measure::Height { at, width, below } => {
                    let (from, to) = (f64::from(at - width * 0.5), f64::from(at + width * 0.5));
                    out.fixed.push(if high <= from { Reach::Even(*below) } else if low >= to { Reach::Even(!below) } else { up });
                }
                Measure::Near { part: there, width } => {
                    let far = bounds[*there].as_ref().is_none_or(|b| gap(own, b) >= f64::from(*width));
                    out.fixed.push(if far { Reach::Even(false) } else { Reach::At(world[i] - world[*there]) });
                }
                Measure::Cavities { width } => out.cavities.push(*width),
                Measure::Edges { .. } | Measure::Corners { .. } | Measure::Slope { .. } => {}
            }
        }
        out
    };
    (0..model.parts.len()).map(one).collect()
}
fn around(s: &Solid, at: DVec3) -> Option<Bounds> {
    s.bounds().map(|b| Bounds { min: b.min + at, max: b.max + at })
}
/// Between two boxes.
fn gap(a: &Bounds, b: &Bounds) -> f64 {
    (a.min - b.max).max(b.min - a.max).max(DVec3::ZERO).length()
}
fn same(a: &Spot, b: &Spot) -> bool {
    let one = |(a, b): (&Reach, &Reach)| match (a, b) {
        (Reach::Even(a), Reach::Even(b)) => a == b,
        (Reach::At(a), Reach::At(b)) => a.distance(*b) < NEAR,
        _ => false,
    };
    a.fixed.len() == b.fixed.len() && a.cavities == b.cavities && a.fixed.iter().zip(&b.fixed).all(one)
}

/// Compares parts that have the same shape.
pub struct Twins<'a> {
    model: &'a Model,
    spots: &'a [Spot],
    shade: &'a Sky,
    world: Vec<DVec3>,
    bounds: Vec<Option<Bounds>>,
    open: Vec<OnceLock<Vec<f32>>>,
}
impl<'a> Twins<'a> {
    pub fn new(model: &'a Model, spots: &'a [Spot], shade: &'a Sky) -> Self {
        let world: Vec<DVec3> = model.world(&BTreeMap::new()).iter().map(|m| m.translation).collect();
        let bounds = model.parts.iter().zip(&world).map(|(p, w)| around(&p.solid, *w)).collect();
        Self { model, spots, shade, world, bounds, open: model.parts.iter().map(|_| OnceLock::new()).collect() }
    }
    pub fn alike(&self, i: usize, j: usize) -> bool {
        // The pieces of a stretching part slide over each other, so they must
        // look the same wherever they rest.
        let run = |i: usize| self.model.parts[i].reach.as_ref().and_then(|r| r.run).map(|r| r.first);
        if run(i).is_some() && run(i) == run(j) {
            return true;
        }
        same(&self.spots[i], &self.spots[j])
            && self.spots[i].cavities.iter().all(|w| self.company(i, j, f64::from(*w)))
            && self.shaded(i, j)
    }
    /// Whether the same parts stand around both, as far as `width`.
    fn company(&self, i: usize, j: usize, width: f64) -> bool {
        let list = |i: usize| -> Vec<usize> {
            let near = |k: &usize| *k != i && self.shade.together(i, *k) && matches!((&self.bounds[i], &self.bounds[*k]), (Some(a), Some(b)) if gap(a, b) < width);
            (0..self.world.len()).filter(near).collect()
        };
        let (a, b) = (list(i), list(j));
        let twin = |k: usize, l: usize| {
            let (p, q) = (&self.model.parts[k], &self.model.parts[l]);
            (self.world[k] - self.world[i]).distance(self.world[l] - self.world[j]) < NEAR && same_shape(&p.solid, &q.solid) && p.material == q.material
        };
        a.len() == b.len() && a.iter().all(|&k| b.iter().any(|&l| twin(k, l)))
    }
    fn shaded(&self, i: usize, j: usize) -> bool {
        let of = |i: usize| self.open[i].get_or_init(|| self.shade.open(i, &points(&self.model.parts[i].solid, self.world[i]), RAYS));
        let (a, b) = (of(i), of(j));
        let off = || a.iter().zip(b).map(|(a, b)| (a - b).abs());
        off().fold(0., f32::max) <= MOST && off().sum::<f32>() <= MEAN * a.len().max(1) as f32
    }
}
/// Points spread evenly over the surface, with the way out.
fn points(s: &Solid, at: DVec3) -> Vec<(Vec3, Vec3)> {
    let mut sums: Vec<f64> = Vec::with_capacity(s.triangles.len());
    let mut sum = 0.;
    for t in 0..s.triangles.len() {
        sum += s.cross(t).length();
        sums.push(sum);
    }
    if sum <= 0. {
        return vec![];
    }
    (0..POINTS)
        .map(|k| {
            // Off the round numbers, where rounding would pick the triangle.
            let share = (k as f64 + 0.4387) / POINTS as f64 * sum;
            let t = sums.partition_point(|x| *x < share).min(sums.len() - 1);
            let (u, v) = ((k as f64 * 0.754_877_666 + 0.5).fract(), (k as f64 * 0.569_840_291 + 0.5).fract());
            let (u, v) = if u + v > 1. { (1. - u, 1. - v) } else { (u, v) };
            let [a, b, c] = s.corners(t);
            ((a + (b - a) * u + (c - a) * v + at).as_vec3(), s.normal(t).as_vec3())
        })
        .collect()
}
