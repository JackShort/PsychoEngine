//! A model with wheels, set up to drive. The `vehicles` plugin gives the body
//! springs, tires, brakes and a motor, so the wheels of the model carry no
//! weight: they become children of the body that a script turns and steers.
pub mod garage;
pub mod slope;

use super::record::tidy;
use anyhow::{Result, ensure};
use glam::{DMat3, DVec3};
use crate::kernel::{doc::JointKind, model::Model};
use serde_json::{Value, json};
use std::f64::consts::TAU;

/// A comfortable car bounces about this often in a second. One on solid tires
/// hardly gives way: 5 is a centimetre.
pub const BOUNCE: f64 = 1.6;
/// Below the first it wallows, and above the last a tick is too long for it.
pub const BOUNCES: [f64; 2] = [0.8, 6.];
/// Share of the damping that would stop a bounce at once.
const DAMPING: f64 = 0.5;
const GRAVITY: f64 = 9.81;
/// Metres per second squared at full throttle and at full brake.
const PULL: f64 = 5.;
const STOP: f64 = 9.;
/// The motor and the brakes are this much stronger, so that `tune` in the
/// script can ask for more than the model was given.
const SPARE: f64 = 2.;
/// Up to this speed in metres per second the motor pulls with all its force.
const FULL: f64 = 14.;
/// The plugin takes this many wheels.
const MOST: usize = 12;
/// What doors and lids hold against, in the same unit: a hard stop in a bend.
pub const LATCH: f64 = 15.;

pub struct Wheel {
    /// Bodies of the model: the wheel, and what steers it.
    pub group: usize,
    pub hub: Option<usize>,
    /// The middle, in model space at rest.
    pub at: DVec3,
    /// To the right.
    pub axle: DVec3,
    pub radius: f64,
    /// Of the tread.
    pub width: f64,
}

/// Whether two wheels are on one axle.
fn level(a: &Wheel, b: &Wheel) -> bool {
    (a.at.z - b.at.z).abs() <= a.radius * 0.2
}
/// Every part that spins about a level axle on the base, or on a hub that turns
/// about an upright axis. `leads` has the first part of each body and `of` the
/// body of each part.
pub fn wheels(model: &Model, leads: &[usize], of: &[usize], base: Option<usize>, world: &[glam::DAffine3]) -> Result<Vec<Wheel>> {
    let joint = |g: usize| model.parts[leads[g]].joint.as_ref();
    let carrier = |g: usize| model.parts[leads[g]].parent.map(|p| of[p]).or(base).filter(|&c| c != g);
    let mut out = vec![];
    for (g, &lead) in leads.iter().enumerate() {
        let Some(j) = joint(g).filter(|j| j.kind == JointKind::Spin) else { continue };
        let axle = j.axis.normalize();
        // A steering wheel leans, and a propeller faces forward.
        if axle.x.abs() < 0.9 {
            continue;
        }
        let Some(up) = carrier(g) else { continue };
        let steers = joint(up).is_some_and(|j| j.kind == JointKind::Hinge && j.axis.normalize().y.abs() > 0.9);
        if Some(up) != base && !(steers && carrier(up) == base) {
            continue;
        }
        let points = &model.parts[lead].solid.points;
        let radius = points.iter().map(|p| p.reject_from(axle).length()).fold(0., f64::max);
        let along = points.iter().map(|p| p.dot(axle));
        let width = along.clone().fold(f64::MIN, f64::max) - along.fold(f64::MAX, f64::min);
        if radius >= 0.03 {
            out.push(Wheel { group: g, hub: steers.then_some(up), at: world[lead].translation, axle: axle * axle.x.signum(), radius, width });
        }
    }
    // Front to back and left to right, so that the two of an axle are neighbours.
    out.sort_by(|a, b| a.at.z.total_cmp(&b.at.z));
    for row in out.chunk_by_mut(level) {
        row.sort_by(|a, b| a.at.x.total_cmp(&b.at.x));
    }
    ensure!(
        out.len() >= 2 && out.len() <= MOST && base.is_some(),
        "`drive` needs 2 to {MOST} wheels at least 3 cm in radius, and this model has {}. A wheel is a part with `joint: spin({{ axis: \"x\" }})` whose parent is a part without a joint, or a hub with `hinge({{ axis: \"y\" }})` on one",
        out.len()
    );
    Ok(out)
}

/// How much of the weight each wheel bears when the car stands still.
fn loads(wheels: &[Wheel], mass: f64, centre: DVec3) -> Vec<f64> {
    let even = mass / wheels.len() as f64;
    // The smallest loads that carry the weight without tipping.
    let rows = wheels.iter().map(|w| DVec3::new(1., w.at.x - centre.x, w.at.z - centre.z));
    let sum = rows.clone().fold(DMat3::ZERO, |m, r| m + DMat3::from_cols(r * r.x, r * r.y, r * r.z));
    if sum.determinant().abs() < 1e-6 {
        return vec![even; wheels.len()];
    }
    let share = sum.inverse() * DVec3::new(mass, 0., 0.);
    rows.map(|r| r.dot(share).max(even * 0.2)).collect()
}

fn three(v: DVec3) -> [f64; 3] {
    v.to_array().map(tidy)
}
/// The most a car may push sideways in a bend, in metres per second squared.
/// Its tires hold more, but one that is tall and narrow falls over first.
fn bend(wheels: &[Wheel], centre: DVec3) -> f64 {
    let half = |side: f64| wheels.iter().map(|w| (w.at.x - centre.x) * side).fold(0., f64::max);
    let floor = wheels.iter().map(|w| w.at.y - w.radius).fold(f64::MAX, f64::min);
    let tips = GRAVITY * half(1.).min(half(-1.)) / (centre.y - floor).max(0.05);
    // A bicycle leans, which this does not show.
    if tips < 1. { 0.6 * GRAVITY } else { (0.6 * tips).min(0.75 * GRAVITY) }
}
/// How far each wheel turns for a rack that is all the way over, and the angle
/// of the rack there. A car turns about the line through the wheels that do
/// not steer, so those far from it turn more, and those behind it the other way.
/// The last number is how far in front of that line the farthest one is.
fn steering(wheels: &[Wheel], limit: &dyn Fn(usize) -> f64) -> (Vec<f64>, f64, f64) {
    let still: Vec<f64> = wheels.iter().filter(|w| w.hub.is_none()).map(|w| w.at.z).collect();
    let all = || wheels.iter().map(|w| w.at.z).sum::<f64>() / wheels.len() as f64;
    let line = if still.is_empty() { all() } else { still.iter().sum::<f64>() / still.len() as f64 };
    let arm = |w: &Wheel| if w.hub.is_some() { line - w.at.z } else { 0. };
    let far = wheels.iter().map(|w| arm(w).abs()).fold(0., f64::max);
    if far < 1e-3 {
        return (vec![0.; wheels.len()], 0., 1.);
    }
    let share: Vec<f64> = wheels.iter().map(|w| arm(w) / far).collect();
    let most = wheels.iter().zip(&share).filter_map(|(w, s)| Some(limit(w.hub?) / s.abs().max(0.05))).fold(1.2, f64::min);
    (share, most, far)
}
/// The two wheels of one axle share a number from 1. One alone has 0.
fn axles(wheels: &[Wheel]) -> Vec<usize> {
    let mut out = vec![0; wheels.len()];
    let mut next = 1;
    for i in 1..wheels.len() {
        if out[i - 1] == 0 && level(&wheels[i - 1], &wheels[i]) && next <= MOST / 2 {
            (out[i - 1], out[i]) = (next, next);
            next += 1;
        }
    }
    out
}

/// A model that is ready to drive.
#[derive(Clone)]
pub struct Car {
    /// What the `vehicle` script needs, in the body's own space.
    pub script: Value,
    /// The components of the `vehicles` plugin.
    pub parts: [(&'static str, Value); 2],
}
/// The springs are chosen so that it stands as it was modelled, and bounces
/// `bounce` times in a second.
#[allow(clippy::too_many_arguments)]
pub fn table(model: &Model, leads: &[usize], wheels: &[Wheel], name: &dyn Fn(usize) -> String, mass: f64, centre: DVec3, world: &[glam::DAffine3], bounce: f64) -> Car {
    let bounce = bounce.clamp(BOUNCES[0], BOUNCES[1]);
    let sag = GRAVITY / (TAU * bounce).powi(2);
    let (travel, rest) = (sag * 2.2, sag * 2.6);
    let limit = |g: usize| model.parts[leads[g]].joint.as_ref().and_then(|j| j.limits).map_or(0.55, |[lo, hi]| lo.abs().min(hi.abs()));
    let (share, lock, base) = steering(wheels, &limit);
    let row = |w: &Wheel| {
        // `stand` is the length of the spring under the car's own weight.
        let mut row = json!({"id":name(w.group),"at":three(w.at),"axle":three(w.axle),"stand":tidy(rest - sag)});
        if let Some(h) = w.hub {
            row["hub"] = json!(name(h));
            row["pivot"] = json!(three(world[leads[h]].translation));
        }
        row
    };
    let rows: Vec<Value> = wheels.iter().map(row).collect();
    let size = model.bounds().map_or(DVec3::ONE, |b| b.size());
    let radius = wheels.iter().map(|w| w.radius).sum::<f64>() / wheels.len() as f64;

    let (mut mounts, mut struts, mut rubber, mut roles) = (vec![], vec![], vec![], vec![]);
    let loads = loads(wheels, mass, centre);
    for ((w, load), share) in wheels.iter().zip(&loads).zip(share) {
        let stiffness = load * GRAVITY / sag;
        mounts.push(json!([tidy(w.at.x), tidy(w.at.y + rest - sag), tidy(w.at.z), tidy(w.radius)]));
        struts.push(json!([tidy(rest), tidy(travel), stiffness.round(), (2. * DAMPING * (stiffness * load).sqrt()).round()]));
        // A wheel weighs about a twentieth of what it carries.
        rubber.push(json!([tidy((load * 0.04 * w.radius * w.radius).clamp(0.01, 300.)), 1.1, 14, 17]));
        roles.push(json!([tidy(share), 1, tidy(load / mass * wheels.len() as f64), 1]));
    }
    let (pull, stop) = (mass * PULL * SPARE, mass * STOP * SPARE * radius);
    let gear = 9.;
    let pairs = axles(wheels);
    let roll: Vec<f64> = (1..=MOST / 2)
        .map(|n| pairs.iter().position(|p| *p == n).map_or(0., |i| (loads[i] * GRAVITY / sag * 0.25).round().min(1e5)))
        .collect();
    let vehicle = json!({"count":wheels.len(),"mounts":full(mounts),"struts":full(struts),"rubber":full(rubber),"roles":full(roles),"antiRoll":roll,
        "steerLimit":tidy(lock),"speedFade":0,"motorTorque":tidy(pull * radius / gear),"reduction":gear,"efficiency":1,"powerKW":tidy(pull * FULL / 1000.),
        "rpmLimit":50000,"brakeTorque":stop.round(),"parkTorque":stop.round(),"aero":[tidy(size.x * size.y * 0.35), 0]});
    let ground = json!({"widths":full(wheels.iter().map(|w| json!(tidy(w.width.clamp(0.01, 3.)))).collect()),"axle":full(pairs.iter().map(|p| json!(p)).collect())});
    Car { script: json!({"size":three(size),"lock":tidy(lock),"base":tidy(base),"bend":tidy(bend(wheels, centre)),"bounce":bounce,"wheels":rows}), parts: [("vehicles.Vehicle", vehicle), ("vehicles.Ground", ground)] }
}
/// The plugin's lists always have a place for every wheel it can take.
fn full(mut rows: Vec<Value>) -> Value {
    let last = rows.last().cloned().unwrap_or_default();
    rows.resize(MOST, last);
    json!(rows)
}
/// The wheel in the driver's hands: a hinge on the base about an axis that
/// points at the driver, and that turns both ways.
pub fn helm(model: &Model, leads: &[usize], of: &[usize], base: Option<usize>) -> Option<usize> {
    leads.iter().enumerate().find_map(|(g, &lead)| {
        let part = &model.parts[lead];
        let j = part.joint.as_ref().filter(|j| matches!(j.kind, JointKind::Hinge | JointKind::Spin))?;
        let both = j.limits.is_none_or(|[lo, hi]| lo < -0.2 && hi > 0.2);
        // Nothing may hang on it, since it stops being a body.
        let alone = !model.parts.iter().enumerate().any(|(i, p)| of[i] != g && p.parent.is_some_and(|up| of[up] == g));
        (both && alone && j.axis.normalize().z.abs() > 0.5 && part.parent.map(|p| of[p]).or(base) == base).then_some(g)
    })
}
/// How far the driver's wheel turns with the front wheels.
pub fn turned(model: &Model, lead: usize, name: &str, world: &[glam::DAffine3]) -> Value {
    let j = model.parts[lead].joint.as_ref();
    let axis = j.map_or(DVec3::Z, |j| j.axis.normalize());
    let far = j.and_then(|j| j.limits).map_or(2.4, |[lo, hi]| lo.abs().min(hi.abs()).min(2.4));
    json!({"id":name,"at":three(world[lead].translation),"axis":three(axis * axis.z.signum()),"turn":tidy(far)})
}
/// Doors that a key opens: hinges on the car about an upright axis, with a stop
/// at the closed pose. `joints` are the joints as they were placed.
pub fn doors(model: &Model, leads: &[usize], joints: &[Value], name: &dyn Fn(usize) -> String) -> Value {
    let row = |(g, &lead): (usize, &usize)| {
        let j = model.parts[lead].joint.as_ref()?;
        let [lo, hi] = j.limits.filter(|_| j.kind == JointKind::Hinge && j.axis.normalize().y.abs() > 0.9)?;
        let way = if hi > 0.2 && lo > -0.05 { 1. } else if lo < -0.2 && hi < 0.05 { -1. } else { return None };
        let placed = joints.iter().find(|p| p["id"] == name(g))?;
        Some(json!({"id":name(g),"way":way,"torque":placed["kind"]["maxTorque"].as_f64().unwrap_or(200.)}))
    };
    leads.iter().enumerate().filter_map(row).collect()
}
