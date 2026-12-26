//! Actors that fly by themselves, from one message to the end of the way.
//!
//! A shell, a rocket, a thrown piece of rubble or a spark follows a way that is known when it
//! starts. `flight` in an actor change says it once: a cubic curve, or a velocity and an
//! acceleration, and how many seconds it takes. Each tick then places the actor. The script has
//! nothing to compute, hand over or remember for it.
use super::{Change, Lens, Presentation, Result, Stage};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// The longest flight, in seconds.
const LONGEST: f32 = 3600.;
/// The farthest that a flight may reach, in metres.
const FAR: f32 = 100_000.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Face {
    /// +Z points along the way and +Y up.
    Way,
    /// +Y points back along the way and +Z as far toward the camera as it can. For a card with a
    /// flame or a streak on it.
    Camera,
}
/// What a script writes.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Order {
    curve: Option<[[f32; 3]; 4]>,
    velocity: Option<[f32; 3]>,
    acceleration: Option<[f32; 3]>,
    seconds: Option<f32>,
    at: Option<f32>,
    hold: Option<bool>,
    face: Option<Face>,
    #[serde(default)]
    spin: [f32; 3],
    #[serde(default)]
    offset: [f32; 3],
    #[serde(default)]
    hide: bool,
}
/// An actor on its way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flight {
    /// The four points of a cubic Bézier curve.
    curve: [[f32; 3]; 4],
    seconds: f32,
    /// How much of it was over in the tick `since`.
    at: f32,
    since: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hold: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    face: Option<Face>,
    /// How it was turned when it started.
    rotation: [f32; 4],
    /// Radians a second about its own axes.
    #[serde(default, skip_serializing_if = "still")]
    spin: [f32; 3],
    /// Metres beside the way, in the frame of [`Face::Way`].
    #[serde(default, skip_serializing_if = "still")]
    offset: [f32; 3],
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hide: bool,
}
crate::refill!(Flight);
fn still(v: &[f32; 3]) -> bool {
    *v == [0.; 3]
}
impl Flight {
    fn new(order: Order, tick: u32, from: [f32; 3], rotation: [f32; 4]) -> Result<Self> {
        let Order { curve, velocity, acceleration, seconds, at, hold, face, spin, offset, hide } = order;
        let (seconds, at, hold) = (seconds.ok_or("flight needs seconds")?, at.unwrap_or(0.), hold.unwrap_or(false));
        if !(1e-3..=LONGEST).contains(&seconds) {
            return Err(format!("flight.seconds must be between 0.001 and {LONGEST}"));
        }
        if !(0. ..=seconds).contains(&at) {
            return Err("flight.at must be between 0 and flight.seconds".into());
        }
        let curve = match (curve, velocity) {
            (Some(curve), None) if acceleration.is_none() => curve,
            (None, Some(v)) => {
                // Even acceleration is a curve of the second degree, written here as one of the third.
                let [p, v, a] = [from, v, acceleration.unwrap_or_default()].map(Vec3::from_array);
                let (third, sixth) = (v * seconds / 3., a * seconds * seconds / 6.);
                [p, p + third, p + third * 2. + sixth, p + third * 3. + sixth * 3.].map(|p| p.to_array())
            }
            _ => return Err("flight needs either a curve of four points or a velocity, which can have an acceleration".into()),
        };
        let within = |list: &[f32], far: f32| list.iter().all(|x| x.abs() <= far);
        if !within(curve.as_flattened(), FAR) || !within(&offset, FAR) || !within(&spin, 1000.) {
            return Err("flight leaves the world: its points must stay within 100000 metres, and its spin within 1000 radians a second".into());
        }
        Ok(Self { curve, seconds, at, since: tick, hold, face, rotation, spin, offset, hide })
    }
    fn age(&self, tick: u32) -> f32 {
        if self.hold {
            return self.at;
        }
        (self.at + tick.saturating_sub(self.since) as f32 / crate::HZ as f32).min(self.seconds)
    }
    fn over(&self, tick: u32) -> bool {
        !self.hold && self.age(tick) >= self.seconds
    }
    /// Where the actor is in a tick, and how it is turned.
    fn pose(&self, tick: u32, camera: &Lens) -> ([f32; 3], [f32; 4]) {
        let age = self.age(tick);
        let (u, [a, b, c, d]) = (age / self.seconds, self.curve.map(Vec3::from_array));
        let h = 1. - u;
        let mut place = a * (h * h * h) + b * (3. * h * h * u) + c * (3. * h * u * u) + d * (u * u * u);
        let mut turn = Quat::from_array(self.rotation);
        if self.face.is_some() || !still(&self.offset) {
            let speed = (b - a) * (h * h) + (c - b) * (2. * h * u) + (d - c) * (u * u);
            // Two points in the same place leave the end without a direction of its own.
            let way = [speed, d - a].into_iter().find_map(Vec3::try_normalize).unwrap_or(Vec3::Z);
            let across = |v: Vec3, to: Vec3| v.cross(to).try_normalize().unwrap_or_else(|| to.any_orthonormal_vector());
            let x = across(Vec3::Y, way);
            let frame = Mat3::from_cols(x, way.cross(x), way);
            place += frame * Vec3::from_array(self.offset);
            turn = match self.face {
                None => turn,
                Some(Face::Way) => Quat::from_mat3(&frame),
                Some(Face::Camera) => {
                    let toward = Vec3::from_array(camera.eye) - place;
                    let x = across(-way, if toward.length_squared() > 1e-6 { toward.normalize() } else { Vec3::Z });
                    Quat::from_mat3(&Mat3::from_cols(x, -way, x.cross(-way)))
                }
            };
        }
        if !still(&self.spin) {
            turn *= Quat::from_scaled_axis(Vec3::from_array(self.spin) * age);
        }
        (place.to_array(), turn.normalize().to_array())
    }
    pub(crate) fn shift(&mut self, delta: [f32; 3]) {
        for p in &mut self.curve {
            for i in 0..3 {
                p[i] += delta[i];
            }
        }
    }
    /// What shows, shines or smokes there no longer does.
    fn end(pose: &mut Presentation) {
        pose.visible = false;
        if let Some(e) = &mut pose.emitter {
            e.rate = 0.;
        }
        if let Some(l) = &mut pose.light {
            l.lumens = 0.;
        }
    }
}
impl super::Arcade {
    /// Take the flight out of a change. What is left places the actor where that starts.
    pub(super) fn start_flight(&mut self, id: &str, tick: u32, change: &mut Change) -> Result<()> {
        let Some(order) = change.flight.take() else {
            // Whoever places an actor takes it off its way.
            if (change.translation.is_some() || change.navigate.is_some()) && self.flights.contains_key(id) {
                self.flights.remove(id);
            }
            return Ok(());
        };
        let Some(order) = order else {
            self.flights.remove(id);
            return Ok(());
        };
        if let Order { curve: None, velocity: None, acceleration: None, seconds: None, at: None, hold: Some(hold), .. } = order {
            // It may have ended in the meantime.
            if let Some(flight) = self.flights.get_mut(id) {
                (flight.at, flight.since, flight.hold) = (flight.age(tick), tick, hold);
                let (translation, rotation) = flight.pose(tick, &self.camera);
                (change.translation, change.rotation) = (Some(translation), Some(rotation));
            }
            return Ok(());
        }
        if change.navigate.is_some() || self.physics.body(id).is_some_and(|b| b.kind == super::BodyKind::Dynamic) {
            return Err("flight needs an actor that neither navigates nor has a dynamic Body".into());
        }
        let pose = self.poses.get(id).ok_or_else(|| format!("unknown driver {id}"))?;
        let (at, turned) = match self.locals.get(id) {
            Some(local) => (local.translation, local.rotation),
            None => (pose.translation, pose.rotation),
        };
        let turned = Quat::from_array(change.rotation.unwrap_or(turned));
        if !turned.is_finite() || turned.length_squared() < 1e-6 {
            return Err("degenerate quaternion".into());
        }
        let flight = Flight::new(order, tick, change.translation.unwrap_or(at), turned.normalize().to_array())?;
        let (translation, rotation) = flight.pose(tick, &self.camera);
        (change.translation, change.rotation) = (Some(translation), Some(rotation));
        self.flights.insert(id.to_string(), flight);
        Ok(())
    }
    /// Move everything that is on its way to where it is in this tick.
    pub(super) fn fly(&mut self, stage: &Stage, tick: u32, locks: &super::Locks) -> Result<()> {
        if self.flights.is_empty() {
            return Ok(());
        }
        let (mut over, mut led) = (vec![], vec![]);
        let (sdk, physics, held) = (self.sdk.as_ref(), !self.physics.is_empty(), locks.has("physics"));
        // Most flights belong to the same family. Seek to its first actor
        // rather than comparing every static pose before it on every tick.
        let first = self.flights.keys().next().expect("checked above");
        let mut poses = self.poses.range_mut::<String,_>(first..).peekable();
        let mut members = sdk.map(|s| crate::shared::Along::from(&s.members, first));
        for (id, flight) in self.flights.iter() {
            while poses.next_if(|(key, _)| *key < id).is_some() {}
            let Some((_, pose)) = poses.next_if(|(key, _)| *key == id).filter(|_| members.as_mut().is_none_or(|m| m.get(id).is_some())) else {
                over.push(id.clone());
                continue;
            };
            let body = physics && self.physics.body(id).is_some();
            if locks.actors.contains(id) || held && body {
                continue;
            }
            // The change that started it has already placed it. One that is held can only turn with the camera.
            if flight.since < tick && (!flight.hold || flight.face == Some(Face::Camera)) {
                let (translation, rotation) = flight.pose(tick, &self.camera);
                if body || stage.hierarchy.enabled && stage.hierarchy.parent(id).is_some() {
                    led.push((id.clone(), translation, rotation));
                } else {
                    (pose.translation, pose.rotation) = (translation, rotation);
                }
            }
            if flight.over(tick) {
                if flight.hide {
                    Flight::end(pose);
                }
                over.push(id.clone());
            }
        }
        drop(poses);
        for (id, translation, rotation) in led {
            let change = Change { translation: Some(translation), rotation: Some(rotation), ..Default::default() };
            self.apply_in_stage(stage, &id, change, &mut Default::default()).map_err(|e| format!("actors.{id}: {e}"))?;
        }
        for id in over {
            self.flights.remove(&id);
        }
        Ok(())
    }
}
