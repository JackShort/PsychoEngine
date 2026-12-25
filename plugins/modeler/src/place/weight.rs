//! What the bodies of a model weigh, and which joints that would move.
use super::{Group, tidy};
use glam::{DAffine3, DVec3};
use crate::kernel::{Solid, doc::JointKind, model::Model, weight::shares};

pub(super) const GRAVITY: f64 = 9.81;

/// Kilograms per cubic metre that only metals reach.
const METAL: f64 = 2500.;
/// Most that a part may be thick on average, in metres, and still pass for
/// sheet, bar or plate that somebody meant to draw as thick as it is.
const SHEET: f64 = 0.02;
/// Kilograms of thick metal that raise the question. The anvils and weights
/// that people handle stay below.
const SOLID: f64 = 300.;
/// Kilograms of metal in a part that is drawn as a thick solid. A recipe that
/// states a mass has thought of it.
pub(super) fn thick(model: &Model, i: usize) -> f64 {
    let p = &model.parts[i];
    let volume = p.solid.volume().abs();
    if p.mass.is_some() || volume * 2. < p.solid.area() * SHEET {
        return 0.;
    }
    shares(model, i).iter().filter(|s| s.1 > METAL).map(|s| s.1 * s.2 * volume).sum()
}
/// Whether that much metal is meant. A body panel drawn as one block weighs
/// tonnes, and only a person knows it from a real block. `rows` has bodies
/// with their weight, and the thick metal of each part.
pub(super) fn doubt(model: &Model, rows: &[(String, f64, Vec<(usize, f64)>)]) -> Option<String> {
    let rows: Vec<_> = rows.iter().filter(|r| r.2.iter().map(|p| p.1).sum::<f64>() >= SOLID).collect();
    let (i, metal) = rows.iter().flat_map(|r| &r.2).copied().max_by(|a, b| a.1.total_cmp(&b.1))?;
    let bodies: Vec<String> = rows.iter().take(3).map(|r| format!("`{}` weighs {:.0} kg", r.0, r.1)).collect();
    let more = if rows.len() > 3 { format!(", and {} more are heavy", rows.len() - 3) } else { String::new() };
    let name = &model.parts[i].name;
    Some(format!(
        "{}{more}, because metal counts as solid all through: {metal:.0} kg of it in `{name}`. Is it solid? If it is hollow or sheet metal, \
         give the part the weight of the real thing, `part(\"{name}\", shape, {{ mass: ... }})` in kilograms, or hollow it with `shape.shell(...)`.",
        bodies.join(", ")
    ))
}

pub(super) fn centroid(solid: &Solid) -> DVec3 {
    let (mut six, mut sum) = (0., DVec3::ZERO);
    for t in 0..solid.triangles.len() {
        let [a, b, c] = solid.corners(t);
        let v = a.dot(b.cross(c));
        six += v;
        sum += (a + b + c) * v / 4.;
    }
    if six.abs() > 1e-15 { sum / six } else { solid.bounds().map_or(DVec3::ZERO, |b| b.center()) }
}
/// The weight of a body and of everything that hangs on it.
pub(super) fn carried(list: &[Group], model: &Model, of: &[usize], weights: &[(f64, DVec3)], root: usize) -> Vec<(f64, DVec3)> {
    let above = |g: usize| model.parts[list[g].lead].parent.map(|p| of[p]).filter(|a| *a != g);
    (0..list.len())
        .filter(|&g| std::iter::successors(Some(g), |&g| above(g)).take(list.len()).any(|g| g == root))
        .map(|g| weights[g])
        .collect()
}
/// Friction for a joint that gravity would move out of the pose it was
/// modelled in, such as the arm of a desk lamp. One that hangs, rests on its
/// stop or turns about an upright axis stays free. A level slider rubs.
pub(super) fn hold(j: &crate::kernel::model::Joint, pivot: DVec3, load: &[(f64, DVec3)]) -> Option<(&'static str, f64)> {
    const SPARE: f64 = 1.5;
    /// Metal on metal.
    const RUB: f64 = 0.3;
    if ["motorSpeed", "maxTorque", "maxForce", "spring"].iter().any(|k| j.physics.contains_key(*k)) {
        return None;
    }
    let kilograms: f64 = load.iter().map(|l| l.0).sum();
    // Which way gravity pushes, and whether a stop is already there.
    let stopped = |push: f64, close: f64| j.limits.is_some_and(|[lo, hi]| if push > 0. { hi < close } else { lo > -close });
    match j.kind {
        JointKind::Slider => {
            let push = -kilograms * GRAVITY * j.axis.y;
            if push.abs() < 0.02 * kilograms * GRAVITY {
                // Nothing holds a level one, and a nudge would send it to its end.
                return Some(("maxForce", kilograms * GRAVITY * RUB));
            }
            (!stopped(push, 1e-3)).then_some(("maxForce", push.abs() * SPARE))
        }
        JointKind::Hinge => {
            let flat = (1. - j.axis.y * j.axis.y).max(0.).sqrt();
            let most: f64 = load.iter().map(|(m, at)| m * GRAVITY * (*at - pivot).reject_from(j.axis).length()).sum::<f64>() * flat;
            let push: f64 = load.iter().map(|(m, at)| (*at - pivot).cross(DVec3::NEG_Y * m * GRAVITY).dot(j.axis)).sum();
            let height: f64 = load.iter().map(|(m, at)| m * (*at - pivot).reject_from(j.axis).y).sum();
            let moves = if push.abs() > 0.03 * most { !stopped(push, 0.02) } else { height > 0. };
            (most > 1e-3 && moves).then_some(("maxTorque", most * SPARE))
        }
        // A thread rubs, so a screw stays where it is left.
        JointKind::Screw => Some(("maxTorque", (kilograms * GRAVITY * 0.03).max(0.05))),
        _ => None,
    }
}
/// How hard some parts are to turn about each axis, as a block of their size.
pub(super) fn boxed(model: &Model, parts: &[usize], world: &[DAffine3], mass: f64, scale: DVec3) -> [f64; 3] {
    let points = parts.iter().flat_map(|&i| model.parts[i].solid.points.iter().map(move |&p| world[i].translation + p));
    let (lo, hi) = points.fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
    let s = (scale * (hi - lo)).max(DVec3::splat(0.02)).powf(2.);
    [s.y + s.z, s.x + s.z, s.x + s.y].map(|x| tidy(x * mass / 12.).max(1e-6))
}
