//! Persistent 48 kHz sample clock. The same state machine produces Web Audio
//! buses, native previews and film stems. No wall time or device state enters DSP.
use super::acoustics::{BLOCK, Head, Renderer, Rooms, Scene};
use super::graph::Plan;
use super::mix::Reader;
use super::mix::spatial::{Key, Location};
use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

pub const MAX_STREAM_COST: u64 = super::MAX_WORK;
pub const MAX_BLOCK: usize = 4096;
const DELAY_LIMIT: u32 = u32::MAX / 2;
const QUEUE: usize = super::MAX_EVENTS;
/// Processing units of a one-shot clip voice: a resampler and its renderer.
const SHOT_COST: u64 = 2;
/// A one-shot is resampled, so its Doppler range is fixed when it starts:
/// its own speed, and a listener no faster than this, in metres per second.
const LISTENER_SPEED: f32 = 60.;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct StreamEvent {
    pub sample: u64,
    pub cue: Option<String>,
    pub instance: Option<String>,
    pub stop: Option<String>,
    pub parameter: Option<String>,
    pub value: Option<f32>,
    pub gain: Option<f32>,
    pub pitch: Option<f32>,
    pub bus: Option<Bus>,
    pub priority: Option<u8>,
    pub listener: Option<Listener>,
    pub at: Option<[f32; 3]>,
    pub range: Option<f32>,
    /// Metres per second of a positional start or move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spatial: Option<Emitter>,
    /// Instance to move to `at` with `velocity`.
    #[serde(rename = "move", skip_serializing_if = "Option::is_none")]
    pub moved: Option<String>,
    /// A name for this one start, which an obstruction can then address. An
    /// instance that starts again shares its name with its own release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// Measured transmission and corner of the direct path of `voice`, or of
    /// the latest start of `instance`, then of its path through a portal.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub obstruction: Option<[f32; 4]>,
    /// Optional diffracted path around a blocking obstacle edge for that voice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diffraction: Option<DiffractionPath>,
    /// Samples ago that a continuous start or parameter change happened, for
    /// a host that joins late. A start still fades in from `sample`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub elapsed: Option<u64>,
    /// Where the zones tied to an entity stand from `sample` on, all of them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rooms: Option<Vec<RoomPose>>,
    /// With `rooms`: they and the listener are in another frame from here on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

#[derive(Clone, Copy)]
struct Ramp {
    initial: f32,
    target: f32,
    start: u64,
    length: u32,
}
impl Ramp {
    fn at(&self, at: u64) -> f32 {
        let n = at.saturating_sub(self.start);
        if n >= u64::from(self.length) {
            self.target
        } else {
            self.initial + (self.target - self.initial) * (n as f32 / self.length as f32)
        }
    }
}

struct Start {
    binding: Binding,
    plan: Arc<Plan>,
    instance: String,
    voice: Option<String>,
    at: Option<[f32; 3]>,
    velocity: Vec3,
    /// The baked clip of a finite cue, played once through the 3D renderer.
    clip: Option<Arc<Clip>>,
    /// Samples of the graph that passed before this voice was heard.
    elapsed: u32,
}
impl Start {
    /// Processing units and delay memory this voice holds while it plays.
    fn load(&self) -> (u64, u32) {
        match self.clip {
            Some(_) => (SHOT_COST, 0),
            None => (self.plan.live_cost, self.plan.delay_frames),
        }
    }
}
/// A finite clip read at the voice's pitch and Doppler rate. While nothing
/// moves it is read as the offline mixer reads a still voice, sample for
/// sample. `moving` reserves the passband of the fastest Doppler rate.
struct Shot {
    clip: Arc<Clip>,
    still: Reader,
    moving: Option<Reader>,
    travelled: f64,
}
enum Target {
    /// One start, by its own name.
    Voice(String),
    /// The latest start of an instance.
    Instance(String),
}
enum Command {
    Start(Start),
    Stop(String),
    Set(usize, f32, u64),
    Listener(Key),
    Move(String, Option<Vec3>, Vec3),
    Obstruct(Target, [f32; 4], Option<DiffractionPath>),
    Rooms(Vec<RoomPose>, bool),
}
/// The listener of the 3D renderer, gliding from one report to the next.
#[derive(Clone, Copy)]
struct Glide {
    from: Head,
    to: Head,
    turn: u64,
    span: u64,
}
impl Glide {
    fn at(&self, sample: u64) -> Head {
        let elapsed = sample.saturating_sub(self.turn);
        if elapsed >= self.span {
            self.to
        } else {
            self.from.lerp(&self.to, elapsed as f32 / self.span as f32)
        }
    }
}
struct Playing {
    start: Start,
    /// Its instance has started again. Only the release is left to hear, and
    /// moves and stops go to the new start.
    replaced: bool,
    dsp: Option<dsp::VoiceDsp>,
    shot: Option<Shot>,
    since: u64,
    release: Option<u64>,
    fade: u32,
    filter: dsp::Filter,
    from: Location,
    to: Location,
    turn: u64,
    spatial: Option<Box<Renderer>>,
    origin: Vec3,
    moved: u64,
}

impl Playing {
    fn place(&self, sample: u64) -> Vec3 {
        self.origin + self.start.velocity * (sample.saturating_sub(self.moved) as f32 / HZ)
    }
    fn position(&self, at: u64) -> Location {
        self.from.interpolate(
            self.to,
            (at.saturating_sub(self.turn) as f32 / 240.).min(1.),
        )
    }
}
pub struct Stream {
    cursor: u64,
    bindings: BTreeMap<String, (Binding, Arc<Plan>)>,
    /// Finite cues a positional trigger may play once under graphMix.spatial.
    shots: BTreeMap<String, (Binding, Arc<Plan>)>,
    params: BTreeMap<String, Parameter>,
    ramps: Vec<Ramp>,
    values: Vec<f32>,
    limit: usize,
    pending: VecDeque<(u64, Command)>,
    voices: Vec<Playing>,
    gains: Gains,
    listener: Key,
    scene: Option<Arc<Scene>>,
    rooms: Option<Rooms>,
    head: Glide,
    heard: Option<u64>,
    /// When the frame last shifted.
    shifted: Option<u64>,
    starts: u64,
    stops: u64,
    edits: u64,
    stolen: u64,
    dropped: u64,
    high_water: usize,
    last_drop: Option<String>,
    peak: f32,
    clipped: u64,
}
impl Stream {
    pub fn new(bank: &Bank) -> Self {
        let params = bank.parameters.clone();
        let listener = Key::new(&Listener::default(), &[]).unwrap();
        let scene = Scene::new(&bank.routing);
        let values = params.values().map(|p| p.default).collect();
        let pick = |continuous: bool| {
            bank.bindings
                .iter()
                .filter_map(|(name, b)| {
                    let plan = &bank.plans[&b.graph];
                    (plan.spec.continuous == continuous).then(|| (name.clone(), (b.clone(), plan.clone())))
                })
                .collect::<BTreeMap<_, _>>()
        };
        let ramps = params
            .values()
            .map(|p| Ramp {
                initial: p.default,
                target: p.default,
                start: 0,
                length: 0,
            })
            .collect();
        Self {
            cursor: 0,
            bindings: pick(true),
            shots: if scene.is_some() { pick(false) } else { BTreeMap::new() },
            params,
            ramps,
            values,
            limit: bank.routing.voices,
            pending: VecDeque::new(),
            voices: Vec::with_capacity(bank.routing.voices),
            gains: bank.routing.gains,
            listener,
            rooms: scene.as_ref().and_then(Rooms::new),
            scene,
            head: Glide { from: listener.still(), to: listener.still(), turn: 0, span: 0 },
            heard: None,
            shifted: None,
            starts: 0,
            stops: 0,
            edits: 0,
            stolen: 0,
            dropped: 0,
            high_water: 0,
            last_drop: None,
            peak: 0.,
            clipped: 0,
        }
    }

    fn command(&self, e: &StreamEvent) -> Result<Command> {
        if e.sample < self.cursor {
            return Err(format!(
                "audio command for {}, already rendered through {}",
                e.sample, self.cursor
            ));
        }
        if e.sample > u64::from(u32::MAX) * u64::from(TICK) {
            return Err("audio timestamp exceeds simulation range".into());
        }
        let attrs = e.gain.is_some()
            || e.pitch.is_some()
            || e.bus.is_some()
            || e.priority.is_some()
            || e.instance.is_some()
            || e.at.is_some()
            || e.range.is_some();
        if e.voice.as_ref().is_some_and(|v| v.is_empty() || v.len() > 128 || (e.cue.is_none() && e.obstruction.is_none())) {
            return Err("voice names a start or the start an obstruction belongs to, in 1–128 bytes".into());
        }
        let point = |p: [f32; 3], limit: f32| p.iter().all(|v| v.abs() <= limit);
        if e.velocity.is_some_and(|v| !point(v, 1000.)) {
            return Err("velocity exceeds 1000 m/s".into());
        }
        let other = e.cue.is_some() || e.stop.is_some() || e.parameter.is_some() || e.value.is_some();
        if e.elapsed.is_some() && e.cue.is_none() && e.parameter.is_none() {
            return Err("elapsed takes a continuous cue or a parameter".into());
        }
        if let Some(rooms) = &e.rooms {
            if attrs || other || e.moved.is_some() || e.voice.is_some() || e.obstruction.is_some() || e.listener.is_some() {
                return Err("rooms come in a command of their own".into());
            }
            if let Some(scene) = &self.scene {
                Places::check(&scene.zones, rooms)?
            }
            return Ok(Command::Rooms(rooms.clone(), e.cut));
        }
        if e.cut {
            return Err("cut comes with rooms".into());
        }
        if let Some(id) = &e.moved {
            let plain = e.gain.is_none() && e.pitch.is_none() && e.bus.is_none() && e.priority.is_none();
            if other
                || !plain
                || e.instance.is_some()
                || e.range.is_some()
                || e.spatial.is_some()
                || e.obstruction.is_some()
                || e.diffraction.is_some()
                || e.listener.is_some()
                || !valid_id(id)
                || e.at.is_some_and(|p| !point(p, REACH))
            {
                return Err("move takes an instance, at and velocity".into());
            }
            return Ok(Command::Move(
                id.clone(),
                e.at.map(Vec3::from),
                e.velocity.unwrap_or_default().into(),
            ));
        }
        if let Some(row) = e.obstruction {
            let valid = (0.0..=1.).contains(&row[0])
                && (0.0..=1.).contains(&row[2])
                && (20.0..=20000.).contains(&row[1])
                && (20.0..=20000.).contains(&row[3]);
            if let Some(diff) = &e.diffraction {
                diff.validate()?;
            }
            let target = match (&e.voice, &e.instance) {
                (Some(id), None) => Some(Target::Voice(id.clone())),
                (None, Some(id)) => Some(Target::Instance(id.clone())),
                _ => None,
            };
            return match target {
                Some(target) if valid && !other && e.listener.is_none() && e.at.is_none() => {
                    Ok(Command::Obstruct(target, row, e.diffraction))
                }
                _ => Err("obstruction takes a voice or an instance and [transmission 0–1, lowpass Hz, portal transmission, portal lowpass]".into()),
            };
        }
        if e.diffraction.is_some() {
            return Err("diffraction requires an obstruction measurement on the same event".into());
        }
        let attrs = attrs || e.velocity.is_some() || e.spatial.is_some();
        if let Some(listener) = &e.listener {
            if attrs
                || e.cue.is_some()
                || e.stop.is_some()
                || e.parameter.is_some()
                || e.value.is_some()
                || listener.tick.is_some()
                || listener.sample.is_some()
            {
                return Err(
                    "listener command cannot include voice controls or a nested timestamp".into(),
                );
            }
            return Key::new(listener, &[]).map(Command::Listener);
        }
        match (&e.cue, &e.stop, &e.parameter, e.value) {
            (Some(cue), None, None, None) => {
                // A positional trigger of a finite cue plays its clip once.
                let shot = self.shots.get(cue).filter(|_| e.at.is_some() && !self.bindings.contains_key(cue));
                let (base, plan) = shot
                    .or_else(|| self.bindings.get(cue))
                    .ok_or_else(|| format!("unknown continuous cue {cue}"))?;
                if shot.is_some() && e.elapsed.is_some() {
                    return Err(format!("elapsed cannot join finite cue {cue}"));
                }
                // A clip the host handed over needs none of the graph's samples.
                let clip = match shot {
                    Some(_) => Some(plan.clip().map_err(|e| format!("graph {}: {e}", base.graph))?),
                    None => {
                        plan.require_samples()?;
                        None
                    }
                };
                let unnamed = String::new();
                let instance = match (&e.instance, shot) {
                    (Some(id), _) => id,
                    (None, Some(_)) => &unnamed,
                    (None, None) => cue,
                };
                let gain = e.gain.unwrap_or(1.);
                let pitch = e.pitch.unwrap_or(1.);
                let priority = e.priority.unwrap_or(base.priority);
                if e.at
                    .is_some_and(|p| !point(p, REACH))
                    || e.range.is_some_and(|r| !(0.1..=10000.).contains(&r))
                    || !(valid_id(instance) || (shot.is_some() && e.instance.is_none()))
                    || !(0.0..=3.).contains(&gain)
                    || !(0.22..=4.).contains(&pitch)
                    || priority > 5
                {
                    return Err(format!("invalid continuous start {cue}"));
                }
                let mut binding = base.clone();
                binding.gain = (base.gain * gain).min(3.);
                binding.pitch = (base.pitch * pitch).clamp(0.22, 4.);
                binding.bus = e.bus.unwrap_or(base.bus);
                binding.priority = priority;
                binding.range = e.range.unwrap_or(base.range);
                if let Some(spatial) = &e.spatial {
                    spatial.validate()?;
                    binding.spatial = spatial.over(&base.spatial);
                }
                Ok(Command::Start(Start {
                    binding,
                    plan: plan.clone(),
                    instance: instance.clone(),
                    voice: e.voice.clone(),
                    at: e.at,
                    velocity: e.velocity.unwrap_or_default().into(),
                    clip,
                    elapsed: e.elapsed.unwrap_or(0).min(u64::from(u32::MAX - 1)) as u32,
                }))
            }
            (None, Some(id), None, None) if !attrs && valid_id(id) => Ok(Command::Stop(id.clone())),
            (None, None, Some(name), Some(value)) if !attrs => {
                let (slot, (_, p)) = self
                    .params
                    .iter()
                    .enumerate()
                    .find(|(_, (n, _))| *n == name)
                    .ok_or_else(|| format!("unknown audio parameter {name}"))?;
                if !p.accepts(value) {
                    return Err(format!(
                        "audio parameter {name} outside {}..{}",
                        p.min, p.max
                    ));
                }
                Ok(Command::Set(slot, value, e.elapsed.unwrap_or(0)))
            }
            _ => Err("expected a stream cue, a stop, or a parameter and value".into()),
        }
    }

    /// Validate a complete packet before changing the timeline. Time ties
    /// retain submission order, including across separate queue calls.
    pub fn schedule(&mut self, rows: &[StreamEvent]) -> Result<()> {
        if rows.len() + self.pending.len() > QUEUE {
            return Err(format!("continuous queue exceeds {QUEUE} events"));
        }
        let commands = rows
            .iter()
            .map(|e| Ok((e.sample, self.command(e)?)))
            .collect::<Result<Vec<_>>>()?;
        for (sample, command) in commands {
            if self.pending.back().is_none_or(|(s, _)| *s <= sample) {
                self.pending.push_back((sample, command))
            } else {
                let index = self.pending.partition_point(|(s, _)| *s <= sample);
                self.pending.insert(index, (sample, command))
            }
        }
        Ok(())
    }
    pub fn position(&self) -> u64 {
        self.cursor
    }

    /// Advance a private mixer through a replay prefix. Gaps with no active
    /// processors are skipped exactly. Ramps are functions of absolute sample.
    pub(super) fn preroll(&mut self, history: &[StreamEvent], until: u64) -> Result<()> {
        if history.len() > crate::budgets::SAFE_MAX_COUNT
            || history.iter().any(|row| row.sample >= until)
            || until > u64::from(crate::MAX_PLAY_TICKS) * u64::from(TICK)
        {
            return Err(format!(
                "invalid continuous replay history or history exceeds {} commands",
                crate::budgets::SAFE_MAX_COUNT
            ));
        }
        let mut ordered = history.to_vec();
        ordered.sort_by_key(|e| e.sample);
        let mut rows = ordered.as_slice();
        while self.cursor < until {
            if self.voices.is_empty() {
                self.cursor = rows.first().map_or(until, |e| e.sample);
            }
            if self.cursor >= until {
                break;
            }
            if rows.first().is_some_and(|e| e.sample == self.cursor) {
                let count = rows.partition_point(|e| e.sample == self.cursor);
                self.schedule(&rows[..count])?;
                rows = &rows[count..];
            }
            self.frame()?;
        }
        Ok(())
    }
    pub fn active(&self) -> usize {
        self.voices.len()
    }

    fn admit(&mut self, mut start: Start) {
        if start.instance.is_empty() {
            // An unnamed one-shot never replaces another voice.
            start.instance = format!("shot-{}", self.starts + self.dropped);
        }
        let mut count = 1;
        let (mut work, mut delay) = start.load();
        let mut remove = vec![false; self.voices.len()];
        for (i, v) in self.voices.iter_mut().enumerate() {
            if v.start.instance == start.instance {
                // A stopped sound rings out beside its successor. One that
                // was never stopped makes way for it.
                if v.release.is_none() {
                    remove[i] = true;
                    continue;
                }
                v.replaced = true;
            }
            let (cost, memory) = v.start.load();
            work += cost;
            delay += memory;
            count += 1;
        }
        let mut steals = 0;
        while count > self.limit || work > MAX_STREAM_COST || delay > DELAY_LIMIT {
            // Releases that lost their name never keep another sound out.
            let spent = (self.voices.iter().enumerate())
                .filter(|(i, v)| !remove[*i] && v.replaced)
                .min_by_key(|(_, v)| v.release);
            if let Some((i, v)) = spent {
                remove[i] = true;
                let (cost, memory) = v.start.load();
                work -= cost;
                delay -= memory;
                count -= 1;
                continue;
            }
            let Some((i, v)) = self
                .voices
                .iter()
                .enumerate()
                .filter(|(i, v)| {
                    !remove[*i] && v.start.binding.priority < start.binding.priority
                })
                .min_by_key(|(_, v)| (v.start.binding.priority, v.since))
            else {
                self.dropped += 1;
                self.last_drop = Some(start.instance);
                return;
            };
            remove[i] = true;
            steals += 1;
            let (cost, memory) = v.start.load();
            work -= cost;
            delay -= memory;
            count -= 1;
        }
        for i in (0..self.voices.len()).rev() {
            if remove[i] {
                self.voices.remove(i);
            }
        }
        let fade = frames(start.plan.spec.fade);
        let to = self.listener.locate(start.at, start.binding.range);
        // Speeds are not known ahead of a live stream. A continuous voice
        // shifts its oscillators and readers directly and allows the full range.
        let speeds = match start.clip {
            Some(_) => [start.velocity.length(), LISTENER_SPEED],
            None => [1000.; 2],
        };
        let spatial = self.scene.as_ref().filter(|_| start.at.is_some()).map(|scene| {
            Box::new(Renderer::new(scene, &start.binding.spatial, start.binding.range, speeds[0], speeds[1]))
        });
        // The clip was baked with its own fades and with no pitch applied.
        let shot = start.clip.clone().map(|clip| {
            let rate = f64::from(start.binding.pitch);
            let fastest = spatial.as_ref().map_or(1., |r| r.bounds()[1]);
            Shot {
                clip,
                still: Reader::new(rate, false, 0.),
                moving: (fastest != 1.).then(|| Reader::moving(rate, rate * f64::from(fastest), false, 0.)),
                travelled: 0.,
            }
        });
        let dsp = shot.is_none().then(|| {
            let mut voice = dsp::VoiceDsp::new(&start.plan);
            if start.elapsed > 0 {
                let params = self.ramps.iter().map(|r| r.at(self.cursor)).collect::<Vec<_>>();
                voice.skip(start.elapsed, &params, start.binding.pitch);
            }
            voice
        });
        self.voices.push(Playing {
            shot,
            origin: start.at.unwrap_or_default().into(),
            moved: self.cursor,
            spatial,
            start,
            replaced: false,
            dsp,
            since: self.cursor,
            release: None,
            fade,
            filter: dsp::Filter::new(graph::Mode::Lowpass, std::f32::consts::FRAC_1_SQRT_2),
            turn: self.cursor,
            from: to,
            to,
        });
        self.starts += 1;
        self.stolen += steals;
        self.high_water = self.high_water.max(self.voices.len());
    }
    /// `next` is the following key when the whole path is known, as in an
    /// offline mix. A live listener glides to each report as it arrives.
    pub(super) fn listener(&mut self, mut key: Key, next: Option<&Key>) {
        key.cut |= self.shifted == Some(self.cursor);
        if self.scene.is_some() {
            let now = self.cursor;
            self.head = match next {
                Some(next) => {
                    let (from, to) = Key::span(&key, next);
                    Glide { from, to, turn: now, span: next.sample.saturating_sub(key.sample) }
                }
                None => {
                    let from = self.head.at(now);
                    let gap = self.heard.map_or(0, |t| now - t).min(u64::from(RATE / 10));
                    let mut to = key.still();
                    if key.cut || gap == 0 {
                        Glide { from: to, to, turn: now, span: 0 }
                    } else {
                        if !key.moving() {
                            to.velocity = (to.eye - self.head.to.eye) * (HZ / gap as f32);
                        }
                        Glide { from, to, turn: now, span: gap.max(240) }
                    }
                }
            };
            self.heard = Some(now);
        }
        for v in &mut self.voices {
            if v.start.at.is_none() || v.spatial.is_some() {
                continue;
            }
            let target = key.locate(v.start.at, v.start.binding.range);
            v.from = if key.cut || v.since == self.cursor {
                target
            } else {
                v.position(self.cursor)
            };
            v.to = target;
            v.turn = self.cursor;
        }
        self.listener = key;
    }
    /// The rooms stand elsewhere from now on. The caller tells its `Rooms`.
    pub(super) fn enter(&mut self, scene: &Arc<Scene>) {
        for r in self.voices.iter_mut().filter_map(|v| v.spatial.as_mut()) {
            r.enter(scene)
        }
        self.scene = Some(scene.clone());
    }
    fn apply(&mut self) {
        while self.pending.front().is_some_and(|(s, _)| *s == self.cursor) {
            let (_, op) = self.pending.pop_front().unwrap();
            match op {
                Command::Listener(key) => self.listener(key, None),
                Command::Rooms(rooms, cut) => {
                    // The listener of this sample came just before or comes next.
                    if cut {
                        let mut to = self.head.to;
                        to.velocity = Vec3::ZERO;
                        self.head = Glide { from: to, to, turn: self.cursor, span: 0 };
                        self.shifted = Some(self.cursor)
                    }
                    if let Some(scene) = &self.scene {
                        let mut places = scene.places.clone();
                        places.set(&scene.zones, &rooms, self.cursor);
                        let scene = scene.with(&places);
                        self.enter(&scene)
                    }
                }
                Command::Move(instance, at, velocity) => {
                    let now = self.cursor;
                    for v in &mut self.voices {
                        if v.start.instance == instance && !v.replaced && v.start.at.is_some() {
                            v.origin = at.unwrap_or_else(|| v.place(now));
                            v.start.velocity = velocity;
                            v.moved = now;
                        }
                    }
                }
                Command::Obstruct(target, row, diff) => {
                    let now = self.cursor;
                    for v in &mut self.voices {
                        let meant = match &target {
                            Target::Voice(id) => v.start.voice.as_ref() == Some(id),
                            Target::Instance(id) => v.start.instance == *id && !v.replaced,
                        };
                        if meant
                            && let Some(r) = &mut v.spatial
                        {
                            r.obstruct(now, row);
                            r.diffract(now, diff);
                        }
                    }
                }
                Command::Start(voice) => self.admit(voice),
                Command::Stop(instance) => {
                    for v in &mut self.voices {
                        if v.start.instance == instance && v.release.is_none() {
                            v.release = Some(self.cursor);
                            self.stops += 1;
                        }
                    }
                }
                Command::Set(slot, target, elapsed) => {
                    let spec = self.params.values().nth(slot).unwrap();
                    let length = (spec.smooth_ms * 48.).round() as u32;
                    self.ramps[slot] = Ramp {
                        initial: self.ramps[slot].at(self.cursor),
                        target,
                        start: self.cursor,
                        length: length - elapsed.min(u64::from(length)) as u32,
                    };
                    self.edits += 1;
                }
            }
        }
    }

    /// One frame with this stream's own rooms, as a live device hears it.
    pub(super) fn frame(&mut self) -> Result<[Vec2; 5]> {
        let (mut frame, placed) = self.frame_split()?;
        // A stream with no spatial block has nothing placed. Leave its
        // samples exactly as they were.
        if self.scene.is_some() {
            for bus in 0..5 {
                frame[bus] += placed[bus]
            }
        }
        Ok(frame)
    }
    /// The same frame in two parts: voices for the listener's own room send,
    /// then the 3D voices and zone returns, which already carry their rooms.
    fn frame_split(&mut self) -> Result<([Vec2; 5], [Vec2; 5])> {
        let mut placed = [Vec2::ZERO; 5];
        if self.scene.is_none() {
            return Ok((self.frame_into(None, &mut placed)?, placed));
        }
        let mut rooms = self.rooms.take();
        self.apply();
        if let Some(rooms) = &mut rooms
            && self.cursor % u64::from(BLOCK) == 0
        {
            if let Some(scene) = self.scene.clone().filter(|s| s.places.any()) {
                let mut places = scene.places.clone();
                if places.settle(self.cursor + u64::from(BLOCK)) {
                    self.enter(&scene.with(&places))
                }
                rooms.enter(self.scene.as_ref().unwrap_or(&scene));
            }
            rooms.retarget(&self.head.at(self.cursor + u64::from(BLOCK)), BLOCK)
        }
        let result = self.frame_into(rooms.as_mut(), &mut placed);
        if let Some(rooms) = &mut rooms {
            rooms.frame(&mut placed)
        }
        self.rooms = rooms;
        Ok((result?, placed))
    }
    /// Voices of the 3D renderer go to `placed`, which the caller adds after
    /// its own room send, and feed the caller's rooms.
    pub(super) fn frame_into(
        &mut self,
        mut rooms: Option<&mut Rooms>,
        placed: &mut [Vec2; 5],
    ) -> Result<[Vec2; 5]> {
        self.apply();
        let at = self.cursor;
        let head = self.head;
        for (r, value) in self.ramps.iter().zip(&mut self.values) {
            *value = r.at(at)
        }
        let mut frame = [Vec2::ZERO; 5];
        let mut i = 0;
        while i < self.voices.len() {
            let voice = &mut self.voices[i];
            let age = (at - voice.since).min(u64::from(u32::MAX - 1)) as u32;
            if voice.shot.as_ref().is_some_and(|s| s.travelled >= s.clip.samples.len() as f64) {
                self.voices.remove(i);
                continue;
            }
            let mut gate = if voice.shot.is_some() {
                1.
            } else if age < voice.fade {
                age as f32 / voice.fade as f32
            } else {
                1.
            };
            if let Some(stop) = voice.release {
                let elapsed = at - stop;
                if elapsed >= u64::from(voice.fade) {
                    self.voices.remove(i);
                    continue;
                }
                gate *= 1. - elapsed as f32 / voice.fade as f32;
            }
            if voice.spatial.is_some() && (age == 0 || at % u64::from(BLOCK) == 0) {
                let next = (at / u64::from(BLOCK) + 1) * u64::from(BLOCK);
                let (here, there, velocity) = (voice.place(at), voice.place(next), voice.start.velocity);
                let r = voice.spatial.as_mut().unwrap();
                if age == 0 {
                    r.retarget(&head.at(at), here, velocity, at, 0)
                }
                r.retarget(&head.at(next), there, velocity, at, (next - at) as u32)
            }
            let b = &voice.start.binding;
            if let (Some(shot), Some(r)) = (&mut voice.shot, &mut voice.spatial) {
                // As the offline mixer reads it: the source position advances
                // by the pitch and the Doppler ratio of each sample.
                let ratio = r.rate();
                let reader = match &shot.moving {
                    Some(moving) if ratio != 1. || !shot.still.reads(shot.travelled) => moving,
                    _ => &shot.still,
                };
                let dry = reader.read(&shot.clip, shot.travelled);
                shot.travelled += shot.still.speed() * f64::from(ratio);
                placed[b.bus as usize] += r.frame(dry * (b.gain * gate), b.bus, rooms.as_deref_mut());
                i += 1;
                continue;
            }
            let position = age.saturating_add(voice.start.elapsed).min(u32::MAX - 1);
            let Some(dsp) = &mut voice.dsp else {
                self.voices.remove(i);
                continue;
            };
            if let Some(r) = &mut voice.spatial {
                let pitch = b.pitch * r.rate();
                let dry = dsp.frame(&voice.start.plan, position, &self.values, pitch, gate)?;
                placed[b.bus as usize] += r.frame(dry * b.gain, b.bus, rooms.as_deref_mut());
                i += 1;
                continue;
            }
            let output = dsp.frame(&voice.start.plan, position, &self.values, b.pitch, gate)?;
            let output = if voice.start.at.is_some() {
                voice.position(at).apply(output, &mut voice.filter)
            } else {
                output
            };
            frame[b.bus as usize] += output * b.gain;
            i += 1;
        }
        // These counters describe the stream itself, through graph routing
        // gains, before any listener or final device processing.
        let mut stereo = Vec2::ZERO;
        for bus in Bus::ALL {
            stereo += (frame[bus as usize] + placed[bus as usize]) * self.gains.at(bus);
        }
        stereo *= self.gains.master;
        self.peak = self.peak.max(stereo.abs().max_element());
        self.clipped += u64::from(stereo.x.abs() > 1.) + u64::from(stereo.y.abs() > 1.);
        self.cursor += 1;
        Ok(frame)
    }

    /// Stereo lanes in each frame of `render(_, true)`: five buses, and with
    /// graphMix.spatial five more for the 3D voices and zone returns. A host
    /// adds the second five after its own room send, never into it.
    pub fn lanes(&self) -> usize {
        if self.scene.is_some() { 10 } else { 5 }
    }
    /// Frame-major interleaved stereo, or the stereo lanes of `lanes` in
    /// Bus::ALL order. Graph routing gains are applied once before the device
    /// or stem mixer.
    pub fn render(&mut self, block: usize, separate: bool) -> Result<Vec<f32>> {
        if !(1..=MAX_BLOCK).contains(&block) {
            return Err("stream packet must contain 1–4096 frames".into());
        }
        let wide = separate && self.scene.is_some();
        let merged = !separate && self.scene.is_some();
        let mut out = Vec::with_capacity(block * if separate { 2 * self.lanes() } else { 2 });
        for _ in 0..block {
            let (raw, placed) = self.frame_split()?;
            let mut stereo = Vec2::ZERO;
            for bus in Bus::ALL {
                let lane = if merged { raw[bus as usize] + placed[bus as usize] } else { raw[bus as usize] };
                let pair = lane * self.gains.at(bus);
                stereo += pair;
                if separate {
                    out.extend((pair * self.gains.master).to_array());
                }
            }
            if wide {
                for bus in Bus::ALL {
                    out.extend((placed[bus as usize] * (self.gains.at(bus) * self.gains.master)).to_array());
                }
            }
            stereo *= self.gains.master;
            if !separate {
                out.extend(stereo.to_array());
            }
        }
        Ok(out)
    }

    pub fn report(&self) -> Value {
        let params=self.params.keys().zip(&self.ramps).map(|(key,r)|
            (key.as_str(),json!({"value":r.at(self.cursor),"target":r.target,"endSample":r.start+u64::from(r.length)}))
        ).collect::<BTreeMap<_,_>>();
        let voices=self.voices.iter().map(|v|{let mut row=json!({
            "instance":v.start.instance,"graph":v.start.binding.graph,"bus":v.start.binding.bus,
            "start":v.since,"age":self.cursor-v.since,"stop":v.release,"cost":v.start.load().0
        });
        if v.shot.is_some(){row["once"]=json!(true)}
        if let Some(name)=&v.start.voice{row["voice"]=json!(name)}
        if let Some(r)=&v.spatial{row["obstruction"]=json!(r.heard())}
        if let Some(readers)=v.dsp.as_ref().and_then(|d|d.readers(&v.start.plan)){row["readers"]=readers}
        row}).collect::<Vec<_>>();
        json!({"rate":RATE,"sample":self.cursor,"starts":self.starts,"stops":self.stops,
             "edits":self.edits,"pending":self.pending.len(),"maxActive":self.high_water,
             "active":voices,"stolen":self.stolen,"dropped":self.dropped,"lastDrop":self.last_drop,
             "parameters":params,"peak":self.peak,"clipped":self.clipped,
             "limits":{"voices":self.limit,"cost":MAX_STREAM_COST,"delayFrames":DELAY_LIMIT,"queue":QUEUE}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bank() -> Bank {
        Bank::compile(&json!({
   "parameters":{"speed":{"default":0,"min":0,"max":1,"smoothMs":10}},
   "graphs":{"wind":{"continuous":true,"fade":0,"nodes":[
    {"id":"osc","type":"oscillator","hz":{"parameter":"speed","scale":510,"bias":150}},
    {"id":"grain","type":"noise","seed":71},
    {"id":"sum","type":"mix","inputs":["osc","grain"]},
    {"id":"tone","type":"filter","input":"sum","hz":{"parameter":"speed","scale":1200,"bias":180}},
    {"id":"tail","type":"delay","input":"tone","seconds":0.005,"feedback":0.57},
    {"id":"space","type":"reverb","input":"tail"}
   ]}},
   "graphMix":{"voices":2}
  })).unwrap()
    }
    fn events(v: Value) -> Vec<StreamEvent> {
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn continuous_dsp_preserves_phase_history_and_cursor_across_render_blocks() {
        let mut whole = Stream::new(&bank());
        let events = events(json!([
          {"sample":29,"cue":"wind","instance":"a"},
          {"sample":411,"parameter":"speed","value":1},
          {"sample":651,"parameter":"speed","value":0},
          {"sample":775,"cue":"wind","instance":"b","pitch":1.4},
          {"sample":2300,"stop":"b"},
          {"sample":4051,"stop":"a"}
        ]));
        whole.schedule(&events).unwrap();
        let reference = whole.render(4096, false).unwrap();
        assert!(reference[..58].iter().all(|v| *v == 0.));
        assert!(reference[58..8102].iter().any(|v| v.abs() > 0.02));
        assert!(reference[8102..].iter().all(|v| *v == 0.));

        let mut split = Stream::new(&bank());
        split.schedule(&events[1..]).unwrap();
        split.schedule(&events[..1]).unwrap();
        let mut bytes = Vec::new();
        for end in [1, 128, 399, 411, 604, 651, 891, 997, 1131, 3104, 4096] {
            bytes.extend(
                split
                    .render(end - split.position() as usize, false)
                    .unwrap(),
            );
            let p = &split.report()["parameters"]["speed"]["value"];
            match end {
                411 | 1131 => assert_eq!(p, 0.),
                651 => assert_eq!(p, 0.5),
                891 => assert_eq!(p, 0.25),
                _ => (),
            }
        }
        assert_eq!(bytes, reference);
        assert_eq!(split.report(), whole.report());
        assert_eq!(split.active(), 0);
    }
    #[test]
    fn invalid_packets_do_not_partially_change_live_stream_and_priority_is_stable() {
        let mut s = Stream::new(&bank());
        assert!(s
            .schedule(&events(json!([
             {"sample":0,"cue":"wind"},{"sample":17,"parameter":"speed","value":1.1}
            ])))
            .is_err());
        assert_eq!(s.report()["pending"], 0);
        s.schedule(&events(json!([
         {"sample":0,"cue":"wind","instance":"a","priority":2},
         {"sample":0,"cue":"wind","instance":"b","priority":1},
         {"sample":1,"cue":"wind","instance":"c","priority":1},
         {"sample":1,"cue":"wind","instance":"d","priority":3}
        ])))
        .unwrap();
        assert!(s.render(MAX_BLOCK + 1, true).is_err());
        assert_eq!(s.render(2, true).unwrap().len(), 20);
        assert_eq!(s.report()["dropped"], 1);
        assert_eq!(s.report()["stolen"], 1);
        assert_eq!(s.report()["active"][0]["instance"], "a");
        assert_eq!(s.report()["active"][1]["instance"], "d");
        assert!(s
            .schedule(&events(json!([{"sample":0,"stop":"a"}])))
            .is_err());
    }
    #[test]
    fn a_late_start_joins_where_the_sound_has_reached() {
        let bank = Bank::compile(&json!({
         "parameters":{"speed":{"default":0,"min":0,"max":1,"smoothMs":10}},
         "graphs":{"tone":{"continuous":true,"fade":0,"nodes":[
          {"id":"osc","type":"oscillator","hz":{"parameter":"speed","scale":510,"bias":150}},
          {"id":"swell","type":"gain","input":"osc","gain":{"keys":[[0,0.2],[0.09,0.9]]}}
         ]},"once":{"duration":0.1,"nodes":[{"id":"osc","type":"oscillator","hz":150}]}}
        }))
        .unwrap();
        let play = |rows: Value, count: usize| {
            let mut s = Stream::new(&bank);
            s.schedule(&events(rows)).unwrap();
            s.render(count, false).unwrap()
        };
        let whole = play(json!([{"sample":0,"cue":"tone"}]), 4096);
        let late = play(json!([{"sample":0,"cue":"tone","elapsed":4000}]), 96);
        assert!(late.iter().any(|v| v.abs() > 0.01));
        assert!(whole[8000..].iter().zip(&late).all(|(a, b)| (a - b).abs() < 1e-3));
        let mut s = Stream::new(&bank);
        s.schedule(&events(json!([{"sample":0,"parameter":"speed","value":1,"elapsed":240}]))).unwrap();
        s.render(1, false).unwrap();
        assert_eq!(s.report()["parameters"]["speed"]["endSample"], 240);
        assert!(s.schedule(&events(json!([{"sample":9,"cue":"once","at":[0,0,0],"elapsed":1}]))).is_err());
        assert!(s.schedule(&events(json!([{"sample":9,"stop":"tone","elapsed":1}]))).is_err());
    }
    #[test]
    fn more_than_32_voices_play_and_are_replaced_and_stolen_by_name() {
        let bank = Bank::compile(&json!({
         "graphs":{"tone":{"continuous":true,"fade":0,"nodes":[{"id":"osc","type":"oscillator","hz":150}]}},
         "graphMix":{"voices":40}
        }))
        .unwrap();
        let mut s = Stream::new(&bank);
        let mut rows: Vec<Value> = (0..40)
            .map(|i| json!({"sample":0,"cue":"tone","instance":format!("v{i}"),"priority":if i == 38 { 0 } else { 1 }}))
            .collect();
        rows.push(json!({"sample":1,"cue":"tone","instance":"v37","priority":1}));
        rows.push(json!({"sample":2,"cue":"tone","instance":"new","priority":1}));
        s.schedule(&events(json!(rows))).unwrap();
        s.render(8, false).unwrap();
        let report = s.report();
        let names: Vec<&str> = report["active"].as_array().unwrap().iter().map(|v| v["instance"].as_str().unwrap()).collect();
        let expected: Vec<String> = (0..37).map(|i| format!("v{i}")).chain(["v39", "v37", "new"].map(String::from)).collect();
        assert_eq!(names, expected);
        assert_eq!((report["stolen"].as_u64(), report["dropped"].as_u64()), (Some(1), Some(0)));
    }
    #[test]
    fn a_restart_keeps_the_release_but_never_at_the_cost_of_a_voice() {
        let bank = Bank::compile(&json!({
         "graphs":{"tone":{"continuous":true,"fade":0.5,"nodes":[{"id":"osc","type":"oscillator","hz":150}]}},
         "graphMix":{"voices":3}
        }))
        .unwrap();
        let mut s = Stream::new(&bank);
        let mut rows = vec![json!({"sample":0,"cue":"tone","instance":"bed","priority":2})];
        for i in 0..4 {
            rows.push(json!({"sample":100 * i,"cue":"tone","instance":"gun","priority":1}));
            rows.push(json!({"sample":100 * i + 50,"stop":"gun"}));
        }
        s.schedule(&events(json!(rows))).unwrap();
        s.render(320, false).unwrap();
        let heard = |s: &Stream| s.report()["active"].as_array().unwrap().iter()
            .map(|v| (v["instance"].as_str().unwrap().to_string(), v["start"].as_u64().unwrap())).collect::<Vec<_>>();
        // The oldest release yields first and nothing counts as stolen.
        assert_eq!(heard(&s), [("bed".into(), 0), ("gun".into(), 200), ("gun".into(), 300)]);
        // Even a quieter sound takes the place of a release that lost its name.
        s.schedule(&events(json!([{"sample":320,"cue":"tone","instance":"low","priority":0}]))).unwrap();
        s.render(1, false).unwrap();
        assert_eq!(heard(&s), [("bed".into(), 0), ("gun".into(), 300), ("low".into(), 320)]);
        assert_eq!((s.report()["stolen"].as_u64(), s.report()["dropped"].as_u64()), (Some(0), Some(0)));
        // A sound that was never stopped is replaced, as before.
        s.schedule(&events(json!([{"sample":321,"cue":"tone","instance":"bed","priority":2}]))).unwrap();
        s.render(1, false).unwrap();
        assert_eq!(heard(&s), [("gun".into(), 300), ("low".into(), 320), ("bed".into(), 321)]);
        for bad in [json!([{"sample":400,"stop":"bed","voice":"x"}]), json!([{"sample":400,"voice":"x","instance":"bed","obstruction":[1,900,1,900]}])] {
            assert!(s.schedule(&events(bad)).is_err());
        }
    }
}
