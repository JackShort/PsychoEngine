//! Zones tied to an entity. A `RoomTracker` beside the game reports where each
//! room stands every tick, and the mixers place their zones by those reports.
//! Fixed zones never pass through here.
use super::*;
use glam::Quat;

/// Ticks a room takes to come in when its entity appears and to go when it leaves.
const FADE: f32 = 15.;
/// An entity that covers more metres per second was put somewhere else.
const JUMP: f32 = 120.;

fn upright() -> [f32; 4] {
    [0., 0., 0., 1.]
}
fn whole() -> f32 {
    1.
}
fn still(v: &[f32; 3]) -> bool {
    *v == [0.; 3]
}

/// Where the entity of one tied zone stands. A report holds every room that is
/// heard. A tied zone it leaves out is gone.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomPose {
    pub zone: String,
    pub at: [f32; 3],
    #[serde(default = "upright")]
    pub rotation: [f32; 4],
    /// Metres per second, to carry the room on until the next report.
    #[serde(default, skip_serializing_if = "still")]
    pub velocity: [f32; 3],
    /// How far the room has come in, 0–1.
    #[serde(default = "whole")]
    pub level: f32,
}

/// One report on the clock of an offline mix.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomKey {
    pub sample: Option<u64>,
    pub tick: Option<u32>,
    pub rooms: Vec<RoomPose>,
}

#[derive(Clone, Copy)]
struct Place {
    at: Vec3,
    turn: Quat,
    velocity: Vec3,
    level: f32,
    /// On its way out. The reverb keeps the direction and level it has now.
    leaving: bool,
}
/// The tied zones at one instant, by zone index. Empty when none is tied.
#[derive(Clone, Default)]
pub(super) struct Places {
    rows: Vec<Option<Place>>,
    since: u64,
}
impl Places {
    pub fn new(zones: &[Zone]) -> Self {
        if zones.iter().all(|z| z.entity.is_none()) {
            return Self::default();
        }
        let gone = Place { at: Vec3::ZERO, turn: Quat::IDENTITY, velocity: Vec3::ZERO, level: 0., leaving: true };
        Self { rows: zones.iter().map(|z| z.entity.as_ref().map(|_| gone)).collect(), since: 0 }
    }
    pub fn any(&self) -> bool {
        !self.rows.is_empty()
    }
    pub fn check(zones: &[Zone], rooms: &[RoomPose]) -> Result<()> {
        let mut seen = BTreeSet::new();
        for r in rooms {
            let q = Quat::from_array(r.rotation);
            if !zones.iter().any(|z| z.id == r.zone && z.entity.is_some()) || !seen.insert(&r.zone) {
                return Err(format!("room {} must name a graphMix.zones entry with an entity, once per report", r.zone));
            }
            if !r.at.iter().all(|v| v.abs() <= REACH)
                || !q.is_finite()
                || q.length_squared() < 1e-6
                || !r.velocity.iter().all(|v| v.abs() <= 1000.)
                || !(0.0..=1.).contains(&r.level)
            {
                return Err(format!("invalid room {} (at, rotation quaternion, velocity up to 1000 m/s, level 0–1)", r.zone));
            }
        }
        Ok(())
    }
    pub fn set(&mut self, zones: &[Zone], rooms: &[RoomPose], sample: u64) {
        self.since = sample;
        for (z, slot) in zones.iter().zip(&mut self.rows) {
            let Some(place) = slot else { continue };
            *place = match rooms.iter().find(|r| r.zone == z.id) {
                Some(r) => Place {
                    at: r.at.into(),
                    turn: Quat::from_array(r.rotation).normalize(),
                    velocity: r.velocity.into(),
                    level: r.level,
                    leaving: r.level < place.level || place.leaving && r.level == place.level,
                },
                None => Place { velocity: Vec3::ZERO, level: 0., leaving: true, ..*place },
            }
        }
    }
    /// Carry moving rooms on to `sample`. False when they all stand still.
    pub fn settle(&mut self, sample: u64) -> bool {
        let t = sample.saturating_sub(self.since) as f32 / HZ;
        self.since = sample;
        let mut moved = false;
        for place in self.rows.iter_mut().flatten().filter(|p| p.velocity != Vec3::ZERO) {
            place.at += place.velocity * t;
            moved = true;
        }
        moved
    }
    fn place(&self, zone: usize) -> Option<&Place> {
        self.rows.get(zone)?.as_ref()
    }
    /// 1 for a fixed zone and for the outside.
    pub fn level(&self, zone: usize) -> f32 {
        self.place(zone).map_or(1., |p| p.level)
    }
    pub fn leaving(&self, zone: usize) -> bool {
        self.place(zone).is_some_and(|p| p.leaving)
    }
    pub fn tied(&self, zone: usize) -> bool {
        self.place(zone).is_some()
    }
    /// A world point in the space the zone's box is given in, and back.
    pub fn local(&self, zone: usize, p: Vec3) -> Vec3 {
        self.place(zone).map_or(p, |r| r.turn.inverse() * (p - r.at))
    }
    pub fn world(&self, zone: usize, p: Vec3) -> Vec3 {
        self.place(zone).map_or(p, |r| r.at + r.turn * p)
    }
    /// How far a point is in each tied zone, 0–1.
    pub fn weigh(&self, zones: &[Zone], at: Vec3, weights: &mut [f32]) {
        for (i, (z, w)) in zones.iter().zip(weights).enumerate() {
            if self.tied(i) && z.send > 0. {
                *w = self.level(i) * z.amount(self.local(i, at).to_array()) / z.send
            }
        }
    }
    /// Add the tied zones to the sends of a voice that already has the fixed ones.
    pub fn add(&self, zones: &[Zone], at: Vec3, sends: &mut [f32]) {
        if self.any() {
            let mut weights = [0.; zone::MAX_ZONES];
            self.weigh(zones, at, &mut weights);
            join(zones, &weights, sends, &mut 0.)
        }
    }
}

/// Mix weighed tied zones into sends that `zone_sends` made for the fixed ones,
/// at equal power. With every weight 0 the sends stay as they are.
pub(super) fn join(zones: &[Zone], weights: &[f32], sends: &mut [f32], raw: &mut f32) {
    if weights.iter().all(|w| *w == 0.) {
        return;
    }
    let mut power = 0.;
    for ((z, w), s) in zones.iter().zip(weights).zip(sends.iter_mut()) {
        if *w > 0. {
            *s = w * z.send;
            *raw = raw.max(*s);
        }
        if z.send > 0. {
            power += (*s / z.send) * (*s / z.send)
        }
    }
    if power > 1. {
        let scale = 1. / power.sqrt();
        for s in sends.iter_mut().take(zones.len()) {
            *s *= scale
        }
    }
}

/// The strongest tied room around a listener: its zone and send.
pub fn room_send(zones: &[Zone], rooms: &[RoomPose], eye: [f32; 3]) -> Option<(String, f32)> {
    let mut places = Places::new(zones);
    places.set(zones, rooms, 0);
    let mut weights = vec![0.; zones.len()];
    places.weigh(zones, eye.into(), &mut weights);
    zones
        .iter()
        .zip(weights)
        .map(|(z, w)| (z.id.clone(), w * z.send))
        .filter(|r| r.1 > 0.)
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

/// Reads the rooms of a running game. It changes nothing in the game. A tick
/// earlier than the last one, as after a restart or restore, starts it afresh.
pub struct RoomTracker {
    pub zones: Vec<Zone>,
    /// The game went on in another level this tick, so the listener jumps
    /// there with the rooms instead of gliding.
    pub shifted: bool,
    rooms: Vec<(String, Option<RoomPose>)>,
    tick: Option<u32>,
    /// The level visit the poses were read in.
    visit: Option<u32>,
}
impl RoomTracker {
    /// Nothing when no zone is tied to an entity.
    pub fn new(zones: &[Zone]) -> Option<Self> {
        let rooms = zones.iter().filter_map(|z| Some((z.entity.clone()?, None))).collect::<Vec<_>>();
        let zones = zones.iter().filter(|z| z.entity.is_some()).cloned().collect();
        (!rooms.is_empty()).then_some(Self { zones, shifted: false, rooms, tick: None, visit: None })
    }
    /// Go on after the tick that `run` is at, for which another tracker of the same zones
    /// reported `rooms`.
    pub fn resume(&mut self, run: &crate::Run, rooms: &[RoomPose]) {
        for (z, (_, room)) in self.zones.iter().zip(&mut self.rooms) {
            *room = rooms.iter().find(|r| r.zone == z.id).cloned();
        }
        self.tick = Some(run.state.tick);
        self.visit = run.state.play.as_ref().and_then(|g| g.level.as_ref()).map(|l| l.serial);
    }
    /// Poses count from where the level opened, like the places of sounds.
    pub fn tick(&mut self, run: &crate::Run, tick: u32) -> Vec<RoomPose> {
        let Some(game) = &run.state.play else { return vec![] };
        let shift = Vec3::from(run.frame_shift());
        let visit = game.level.as_ref().map(|l| l.serial);
        let passed = self.tick.and_then(|t| tick.checked_sub(t));
        let step = passed.map_or(1., |n| n as f32 / FADE);
        // Poses of another level can't be compared.
        let cut = passed.is_none() || visit != self.visit;
        for (z, (entity, room)) in self.zones.iter().zip(&mut self.rooms) {
            let last = room.take();
            let level = last.as_ref().map_or(0., |r| r.level);
            *room = match (game.standing(entity), last) {
                (Some((at, rotation)), last) => {
                    let at = (Vec3::from(at) - shift).to_array();
                    let velocity = match (&last, passed) {
                        (Some(old), Some(0)) => Vec3::from(old.velocity),
                        (Some(old), Some(n)) if !cut => (Vec3::from(at) - Vec3::from(old.at)) * (crate::HZ as f32 / n as f32),
                        _ => Vec3::ZERO,
                    };
                    let velocity = if velocity.length() < JUMP { velocity.to_array() } else { [0.; 3] };
                    Some(RoomPose { zone: z.id.clone(), at, rotation, velocity, level: (level + step).min(1.) })
                }
                (None, Some(old)) if !cut && level > step => {
                    Some(RoomPose { velocity: [0.; 3], level: level - step, ..old })
                }
                _ => None,
            };
        }
        self.shifted = passed.is_some() && cut;
        self.tick = Some(tick);
        self.visit = visit;
        self.rooms.iter().filter_map(|r| r.1.clone()).collect()
    }
}

/// The reports of an offline mix in time order, and the listener's own sends
/// into the tied zones.
pub(super) struct Track {
    keys: Vec<(u64, Vec<RoomPose>)>,
    next: usize,
    pub places: Places,
    now: Vec<f32>,
    step: Vec<f32>,
    to: Vec<f32>,
}
impl Track {
    pub fn new(zones: &[Zone], rows: &[RoomKey]) -> Result<Option<Self>> {
        let places = Places::new(zones);
        let mut keys = Vec::with_capacity(rows.len());
        for row in rows {
            Places::check(zones, &row.rooms)?;
            keys.push((mix::when(row.sample, row.tick)?, row.rooms.clone()));
        }
        if keys.windows(2).any(|w| w[1].0 <= w[0].0) {
            return Err("mix.rooms must be strictly increasing in time".into());
        }
        if !places.any() {
            return if keys.is_empty() { Ok(None) } else { Err("mix.rooms requires a graphMix.zones entry with an entity".into()) };
        }
        let flat = vec![0.; zones.len()];
        Ok(Some(Self { keys, next: 0, places, now: flat.clone(), step: flat.clone(), to: flat }))
    }
    /// Come to `sample`, one at a time. `eye` is the listener at a later one.
    /// True when a room has moved since the sample before.
    pub fn advance(&mut self, zones: &[Zone], sample: u64, eye: impl Fn(u64) -> Vec3) -> bool {
        let mut moved = false;
        while let Some((_, rooms)) = self.keys.get(self.next).filter(|k| k.0 <= sample) {
            self.places.set(zones, rooms, sample);
            self.next += 1;
            moved = true;
        }
        let block = u64::from(acoustics::BLOCK);
        if sample % block != 0 {
            for (now, step) in self.now.iter_mut().zip(&self.step) {
                *now += step
            }
            return moved;
        }
        self.now.copy_from_slice(&self.to);
        moved |= self.places.settle(sample + block);
        self.places.weigh(zones, eye(sample + block), &mut self.to);
        if sample == 0 {
            self.now.copy_from_slice(&self.to);
        }
        for ((step, now), to) in self.step.iter_mut().zip(&self.now).zip(&self.to) {
            *step = (to - now) / block as f32
        }
        moved
    }
    pub fn join(&self, zones: &[Zone], sends: &mut [f32], raw: &mut f32) {
        // A ramp down to nothing can end a rounding error below it.
        if self.now.iter().any(|w| *w > 1e-6) {
            join(zones, &self.now, sends, raw)
        }
    }
}
