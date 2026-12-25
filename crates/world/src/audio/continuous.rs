//! Persistent 48 kHz sample clock. The same state machine produces Web Audio
//! buses, native previews and film stems. No wall time or device state enters DSP.
use super::acoustics::{BLOCK, Head, Renderer, Rooms, Scene};
use super::graph::Plan;
use super::mix::Reader;
use super::mix::spatial::{Key, Location};
use super::quiet::{CATCH_UP, EARS, Hush, Loudness, Rest};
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
    hush: Hush,
    /// It can be heard again, but louder ones came back first.
    late: bool,
    /// Greatest amplitude of the source until its next look, and how long it rings.
    peak: (f32, u32),
    /// Where the clock and the controls of a resting voice stand.
    stands: u64,
    /// The latest input of the renderer while only the graph runs.
    recent: Vec<Vec2>,
}

impl Shot {
    /// `ratio` is the Doppler ratio.
    fn read(&self, at: f64, ratio: f32) -> Vec2 {
        let reader = match &self.moving {
            Some(moving) if ratio != 1. || !self.still.reads(at) => moving,
            _ => &self.still,
        };
        reader.read(&self.clip, at)
    }
    fn step(&self, ratio: f32) -> f64 {
        self.still.speed() * f64::from(ratio)
    }
}
impl Playing {
    fn age(&self, at: u64) -> u32 {
        (at - self.since).min(u64::from(u32::MAX - 1)) as u32
    }
    /// The graph's own sample number.
    fn index(&self, at: u64) -> u32 {
        self.age(at).saturating_add(self.start.elapsed).min(u32::MAX - 1)
    }
    /// Fade in and release. None once the release is over.
    #[inline(always)]
    fn gate(&self, age: u32, at: u64) -> Option<f32> {
        let rise = if self.shot.is_none() && age < self.fade { age as f32 / self.fade as f32 } else { 1. };
        let Some(stop) = self.release.filter(|stop| *stop <= at) else {
            return Some(rise);
        };
        let elapsed = at - stop;
        (elapsed < u64::from(self.fade)).then(|| rise * (1. - elapsed as f32 / self.fade as f32))
    }
    /// Move the clock and the controls of a resting voice up to `at`.
    #[inline(never)]
    fn pass(&mut self, at: u64, ramps: &[Ramp]) {
        let n = (at - self.stands) as u32;
        if self.hush.rest == Rest::Awake || n == 0 {
            return;
        }
        let asleep = self.hush.rest == Rest::Asleep;
        if let Some(mut dsp) = self.dsp.take_if(|_| asleep) {
            self.elapse(&mut dsp, at, ramps);
            self.dsp = Some(dsp)
        }
        if let Some(r) = &mut self.spatial {
            r.pass(n)
        }
        self.stands = at
    }
    /// Move the clocks of a graph from where this voice stands up to `at`.
    fn elapse(&self, dsp: &mut dsp::VoiceDsp, at: u64, ramps: &[Ramp]) {
        let (from, n) = (self.stands, (at - self.stands) as u32);
        if n == 0 {
            return;
        }
        let rate = |n: u32| self.spatial.as_ref().map_or(1., |r| r.rate_ahead(n));
        let pitch = self.start.binding.pitch;
        // What ends as it began was constant all the way.
        let still = rate(0) == rate(n - 1) && ramps.iter().all(|r| r.at(from) == r.at(at - 1));
        dsp.pass(self.index(from), n, still, |slot, k| ramps[slot].at(from + u64::from(k)), |k| pitch * rate(k))
    }
    /// Where the file readers of the graph are.
    fn readers(&self, at: u64, ramps: &[Ramp]) -> Option<Value> {
        let dsp = self.dsp.as_ref()?;
        if self.hush.rest != Rest::Asleep {
            return dsp.readers(&self.start.plan);
        }
        let mut clocks = dsp.clocks();
        self.elapse(&mut clocks, at, ramps);
        clocks.readers(&self.start.plan)
    }
    /// Decide whether the voice rests from this sample on. `values` and
    /// `targets` are the parameters now and at the end of their ramps, `before`
    /// those of the last sample. `level` is the gain of the bus
    /// and `floor` the amplitude that somebody could hear. `anew` says that
    /// the graph has to be asked again. Apart from the loop over all samples,
    /// which a browser runs slower the longer it is. A voice that could be
    /// heard again only says so, with how loud it is. `rise` brings it back.
    #[inline(never)]
    fn look(&mut self, at: u64, [values, targets]: [&[f32]; 2], level: f32, floor: f32, anew: bool) -> Option<(f32, Rest)> {
        let was = self.hush.rest;
        let index = self.index(at);
        match (&self.shot, &mut self.dsp) {
            _ if !anew => (),
            (Some(shot), _) => self.peak.0 = shot.clip.after(shot.travelled),
            (None, Some(dsp)) => self.peak = dsp.estimate(&self.start.plan, index, values, targets),
            _ => return None,
        }
        let ((peak, ring), steady) = (self.peak, self.shot.is_some() || self.start.plan.steady);
        let release = if self.release.is_some() { self.gate(self.age(at), at).unwrap_or(0.) } else { 1. };
        let level = level * peak * self.start.binding.gain * release;
        let loudness = match &self.spatial {
            Some(r) => r.loudness(level),
            None if self.start.at.is_some() => {
                Loudness { heard: level * self.position(at).gain.max(self.to.gain) * 2., sent: 0. }
            }
            None => Loudness { heard: level, sent: 0. },
        };
        let rest = self.hush.look(at - self.since, loudness, floor, ring, steady);
        if rest < was {
            self.hush.rest = was;
            return Some((loudness.heard.max(loudness.sent), rest));
        }
        self.late = false;
        if was == Rest::Awake && rest != was {
            self.stands = at;
            self.recent.clear();
        }
        None
    }
    /// Samples to render again before this voice can go on at `at`.
    fn behind(&self, at: u64) -> u32 {
        if self.shot.is_some() || self.hush.rest != Rest::Asleep {
            return EARS;
        }
        // `ring` is the time to fall by 80 dB. When a voice comes back 60 are enough.
        (self.peak.1.min(CATCH_UP) / 4 * 3 + EARS).min(self.age(at)).min(self.index(at))
    }
    /// Come back to `rest` from a deeper one, with filters that already ring.
    /// `before` are the parameters of the last sample.
    fn rise(&mut self, at: u64, rest: Rest, before: &[f32]) -> Result<()> {
        let (was, n) = (self.hush.rest, self.behind(at));
        self.hush.rest = rest;
        if was == Rest::Asleep {
            self.rouse(at, before, n)?
        }
        if rest == Rest::Awake {
            let first = self.recent.len().saturating_sub(EARS as usize);
            let past = &self.recent[first..];
            if let Some(r) = &mut self.spatial {
                r.warm(past)
            } else if self.start.at.is_some() {
                let here = self.position(at);
                self.filter.clear();
                past.iter().for_each(|x| {
                    here.apply(*x, &mut self.filter);
                })
            }
            // Its sound goes on somewhere in the middle.
            if std::mem::take(&mut self.late) {
                if let Some(r) = &mut self.spatial {
                    r.fade_in()
                } else {
                    (self.from, self.turn) = (Location { gain: 0., ..self.position(at) }, at)
                }
            }
        }
        Ok(())
    }
    /// Render again what the filters of the graph and the ears still know at
    /// `at`, `n` samples of it. The ears take it from `recent`.
    fn rouse(&mut self, at: u64, params: &[f32], n: u32) -> Result<()> {
        let age = self.age(at);
        let ratio = self.spatial.as_ref().map_or(1., |r| r.rate_ahead(0));
        self.recent.clear();
        let gain = self.start.binding.gain;
        if let Some(shot) = &self.shot {
            for k in (1..=EARS.min(age)).rev() {
                let from = shot.travelled - shot.step(ratio) * f64::from(k);
                self.recent.push(if from >= 0. { shot.read(from, ratio) * gain } else { Vec2::ZERO })
            }
            return Ok(());
        }
        let index = self.index(at);
        let Some(mut dsp) = self.dsp.take() else { return Ok(()) };
        let mut recent = std::mem::take(&mut self.recent);
        let done = dsp.rouse(&self.start.plan, [index, n, age], params, self.start.binding.pitch * ratio, |k, x| {
            if k + EARS >= n {
                recent.push(x * (gain * self.gate(age - (n - k), at - u64::from(n - k)).unwrap_or(0.)))
            }
        });
        (self.dsp, self.recent) = (Some(dsp), recent);
        done
    }
    /// One sample of a voice that does not rest, in the frame of the listener's
    /// own room or in `placed`. False when it has nothing to play.
    #[inline(always)]
    fn sound(
        &mut self,
        at: u64,
        gate: f32,
        values: &[f32],
        rooms: Option<&mut Rooms>,
        frame: &mut [Vec2; 5],
        placed: &mut [Vec2; 5],
    ) -> Result<bool> {
        let position = self.index(at);
        let b = &self.start.binding;
        if let (Some(shot), Some(r)) = (&mut self.shot, &mut self.spatial) {
            // As the offline mixer reads it: the source position advances
            // by the pitch and the Doppler ratio of each sample.
            let ratio = r.rate();
            let dry = shot.read(shot.travelled, ratio);
            shot.travelled += shot.step(ratio);
            placed[b.bus as usize] += r.frame(dry * (b.gain * gate), b.bus, rooms);
            return Ok(true);
        }
        let Some(dsp) = &mut self.dsp else { return Ok(false) };
        if let Some(r) = &mut self.spatial {
            let pitch = b.pitch * r.rate();
            let dry = dsp.frame(&self.start.plan, position, values, pitch, gate)?;
            placed[b.bus as usize] += r.frame(dry * b.gain, b.bus, rooms);
            return Ok(true);
        }
        let output = dsp.frame(&self.start.plan, position, values, b.pitch, gate)?;
        let output = if self.start.at.is_some() {
            self.position(at).apply(output, &mut self.filter)
        } else {
            output
        };
        frame[self.start.binding.bus as usize] += output * self.start.binding.gain;
        Ok(true)
    }
    /// One sample of a resting voice.
    #[inline(never)]
    fn idle(&mut self, at: u64, values: &[f32], gate: f32, rooms: Option<&mut Rooms>) -> Result<()> {
        let n = (at - self.stands) as u32;
        let ratio = self.spatial.as_ref().map_or(1., |r| r.rate_ahead(n));
        let (bus, gain) = (self.start.binding.bus, self.start.binding.gain);
        let asleep = self.hush.rest == Rest::Asleep;
        let position = self.index(at);
        let mut dry = Vec2::ZERO;
        if let Some(shot) = &mut self.shot {
            if !asleep {
                dry = shot.read(shot.travelled, ratio) * (gain * gate)
            }
            shot.travelled += shot.step(ratio);
        } else if let Some(dsp) = self.dsp.as_mut().filter(|_| !asleep) {
            dry = dsp.frame(&self.start.plan, position, values, self.start.binding.pitch * ratio, gate)? * gain
        }
        if asleep {
            return Ok(());
        }
        if let Some(r) = &self.spatial {
            r.feed(dry, bus, rooms, n)
        }
        // The ears take it from here when they are needed again.
        if self.recent.len() >= 2 * EARS as usize {
            self.recent.drain(..EARS as usize);
        }
        self.recent.push(dry);
        Ok(())
    }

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
    /// The values of the last sample, and where the ramps go.
    before: Vec<f32>,
    targets: Vec<f32>,
    /// A parameter or the listener changed in this sample.
    stirred: bool,
    /// Voices that nobody hears rest. A test compares with a mix without that.
    pub(super) rests: bool,
    /// Voices of this sample that could be heard again: how loud, which one
    /// and how far it comes back.
    back: Vec<(f32, usize, Rest)>,
    /// How much may still be rendered again for them until `refill`.
    spare: u32,
    refill: u64,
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
        let values = params.values().map(|p| p.default).collect::<Vec<_>>();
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
            before: values.clone(),
            targets: values.clone(),
            values,
            stirred: false,
            rests: true,
            back: vec![],
            spare: 0,
            refill: 0,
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
            hush: Hush::default(),
            late: false,
            peak: (0., 0),
            stands: self.cursor,
            recent: vec![],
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
        self.stirred = true;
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
                    for v in self.voices.iter_mut().filter(|v| v.hush.rest == Rest::Asleep) {
                        v.pass(self.cursor, &self.ramps)
                    }
                    let spec = self.params.values().nth(slot).unwrap();
                    let length = (spec.smooth_ms * 48.).round() as u32;
                    self.ramps[slot] = Ramp {
                        initial: self.ramps[slot].at(self.cursor),
                        target,
                        start: self.cursor,
                        length: length - elapsed.min(u64::from(length)) as u32,
                    };
                    self.targets[slot] = target;
                    self.stirred = true;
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
        let edge = at % u64::from(BLOCK) == 0;
        let stirred = std::mem::take(&mut self.stirred);
        self.before.copy_from_slice(&self.values);
        for (r, value) in self.ramps.iter().zip(&mut self.values) {
            *value = r.at(at)
        }
        let mut frame = [Vec2::ZERO; 5];
        let mut i = 0;
        while i < self.voices.len() {
            let voice = &mut self.voices[i];
            let due = voice.hush.due(at - voice.since);
            let resting = voice.hush.rest != Rest::Awake;
            // Nothing but the places changes how loud a clip can be.
            let look = due || resting && (edge || stirred && voice.shot.is_none());
            if resting {
                if look {
                    voice.pass(at, &self.ramps)
                } else if voice.hush.rest == Rest::Asleep && voice.release.is_none() && voice.shot.is_none() {
                    // Nothing but the clock runs until the next look.
                    i += 1;
                    continue;
                }
            }
            let age = voice.age(at);
            if voice.shot.as_ref().is_some_and(|s| s.travelled >= s.clip.samples.len() as f64) {
                self.voices.remove(i);
                continue;
            }
            let Some(gate) = voice.gate(age, at) else {
                self.voices.remove(i);
                continue;
            };
            if voice.spatial.is_some() && (age == 0 || edge) {
                let next = (at / u64::from(BLOCK) + 1) * u64::from(BLOCK);
                let (here, there, velocity) = (voice.place(at), voice.place(next), voice.start.velocity);
                let r = voice.spatial.as_mut().unwrap();
                if age == 0 {
                    r.retarget(&head.at(at), here, velocity, at, 0)
                }
                r.retarget(&head.at(next), there, velocity, at, (next - at) as u32)
            }
            if look && self.rests {
                let level = self.gains.at(voice.start.binding.bus) * self.gains.master;
                let floor = quiet::floor(self.limit);
                if let Some((level, rest)) = voice.look(at, [&self.values, &self.targets], level, floor, due || stirred) {
                    self.back.push((level, i, rest));
                    i += 1;
                    continue;
                }
            }
            if (look || resting) && voice.hush.rest != Rest::Awake {
                voice.idle(at, &self.values, gate, rooms.as_deref_mut())?;
                i += 1;
                continue;
            }
            if voice.sound(at, gate, &self.values, rooms.as_deref_mut(), &mut frame, placed)? {
                i += 1
            } else {
                self.voices.remove(i);
            }
        }
        if !self.back.is_empty() {
            self.bring_back(edge, rooms, &mut frame, placed)?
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

    /// This sample of the voices in `back`, which could be heard again. The
    /// loudest come back at once. The others wait for a block with room for
    /// what they have to render again, and fade in. Clips, whose offline mix
    /// knows no waiting, and sounds without a place never wait.
    #[inline(never)]
    fn bring_back(
        &mut self,
        edge: bool,
        mut rooms: Option<&mut Rooms>,
        frame: &mut [Vec2; 5],
        placed: &mut [Vec2; 5],
    ) -> Result<()> {
        let at = self.cursor;
        if at >= self.refill {
            (self.spare, self.refill) = (quiet::share(self.limit), at + u64::from(BLOCK))
        }
        let mut back = std::mem::take(&mut self.back);
        back.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, i, rest) in back.drain(..) {
            let voice = &mut self.voices[i];
            let gate = voice.gate(voice.age(at), at).unwrap_or(0.);
            let n = voice.behind(at);
            // A fade needs the ramps of a whole block.
            if voice.shot.is_none() && voice.start.at.is_some() && (n > self.spare || voice.late && !edge) {
                voice.late = true;
            } else {
                self.spare = self.spare.saturating_sub(n);
                voice.rise(at, rest, &self.before)?
            }
            if voice.hush.rest == Rest::Awake {
                voice.sound(at, gate, &self.values, rooms.as_deref_mut(), frame, placed)?;
            } else {
                voice.idle(at, &self.values, gate, rooms.as_deref_mut())?
            }
        }
        self.back = back;
        Ok(())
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
        match v.hush.rest{Rest::Awake=>(),Rest::Unplaced=>row["quiet"]=json!("unplaced"),Rest::Asleep=>row["quiet"]=json!("asleep")}
        if let Some(readers)=v.readers(self.cursor,&self.ramps){row["readers"]=readers}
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

    fn wild() -> Bank {
        let wav = {
            let data: Vec<u8> = (0..30000u32).flat_map(|i| (((crate::mix(i / 3) >> 17) as f32 * (i as f32 / 9000.).sin().abs()) as i16).to_le_bytes()).collect();
            let mut b = b"RIFF".to_vec();
            b.extend((36 + data.len() as u32).to_le_bytes());
            b.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0data");
            b.extend((data.len() as u32).to_le_bytes());
            b.extend(data);
            b
        };
        let mut bank = Bank::compile(&json!({
         "parameters":{"rpm":{"default":0.2,"min":0,"max":1,"smoothMs":10},"open":{"default":0,"min":0,"max":1,"smoothMs":0}},
         "graphs":{
          "motor":{"continuous":true,"gain":0.1,"fade":0.02,"nodes":[
           {"id":"tone","type":"oscillator","wave":"sawtooth","hz":{"parameter":"rpm","scale":320,"bias":110}},
           {"id":"low","type":"filter","input":"tone","hz":{"parameter":"rpm","scale":950,"bias":190}}]},
          "fire":{"continuous":true,"gain":0.3,"fade":0.02,"nodes":[
           {"id":"n","type":"noise","color":"pink","seed":4},
           {"id":"band","type":"filter","mode":"bandpass","input":"n","hz":700,"q":2}]},
          "radio":{"continuous":true,"gain":0.3,"fade":0.02,"nodes":[{"id":"r","type":"sample","file":"raw","loop":true}]},
          "hall":{"continuous":true,"gain":0.1,"nodes":[
           {"id":"n","type":"noise","seed":4},{"id":"space","type":"reverb","input":"n","room":0.7}]},
          "leak":{"continuous":true,"gain":0.3,"nodes":[
           {"id":"n","type":"noise","seed":9},{"id":"low","type":"filter","input":"n","hz":300},
           {"id":"valve","type":"gain","input":"low","gain":{"parameter":"open"}}]},
          "shot":{"duration":0.6,"gain":0.2,"nodes":[{"id":"n","type":"noise","seed":3},{"id":"f","type":"filter","input":"n","hz":1800},
           {"id":"e","type":"envelope","input":"f","sustain":0.2}]}
         },
         "graphMix":{"voices":64,"spatial":{},"zones":[{"id":"vault","center":[0,1.5,0],"halfExtents":[6,3,8],"fade":1,"send":0.6,"room":0.95,"damping":0.15}]}
        }))
        .unwrap();
        bank.bind_sample("raw", &wav).unwrap();
        bank
    }
    /// The same events with and without rest, and how many voices rested.
    fn both(bank: &Bank, rows: Value, seconds: f32) -> ([Vec<f32>; 2], usize) {
        let (mut rested, mut frames) = (0, vec![]);
        let out = [true, false].map(|rests| {
            let mut s = Stream::new(bank);
            s.rests = rests;
            s.schedule(&events(rows.clone())).unwrap();
            let mut out = vec![];
            for _ in 0..(seconds * HZ) as usize / 1024 {
                out.extend(s.render(1024, false).unwrap());
                rested += s.voices.iter().filter(|v| v.hush.rest != Rest::Awake).count()
            }
            out.extend(s.render(500, false).unwrap());
            let report = s.report();
            frames.push(report["active"].as_array().unwrap().iter().filter_map(|v| v["readers"]["r"]["frame"].as_i64()).collect::<Vec<_>>());
            out
        });
        assert!(frames[0].iter().zip(&frames[1]).all(|(a, b)| (a - b).abs() < 2), "a file is read elsewhere: {frames:?}");
        (out, rested)
    }
    fn db(v: f32) -> f32 {
        20. * v.max(1e-9).log10()
    }
    fn loud(x: &[f32]) -> [f32; 2] {
        [x.iter().fold(0f32, |m, v| m.max(v.abs())), (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()]
    }
    #[test]
    fn a_voice_that_rests_is_missed_by_nobody() {
        let bank = wild();
        let at = |x: f32, z: f32| json!([x, 40, z]);
        let ear = |sample: u64, x: f32, turn: f32, cut: bool| json!({"sample":sample,"listener":{"eye":[x,40,0],"target":[x + turn.sin(),40,-turn.cos()],"cut":cut}});
        let mut turning: Vec<Value> = (0..180).map(|t| ear(t * 800, 0., t as f32 * 0.4, false)).collect();
        let mut swinging = vec![ear(0, 0., 0., true), json!({"sample":0,"cue":"motor","at":at(0., -4.)})];
        for (i, cue) in ["motor", "fire", "radio", "hall"].iter().enumerate() {
            turning.push(json!({"sample":0,"cue":cue,"at":at(1800. + 200. * i as f32, 0.)}));
        }
        for t in 0..240u64 {
            for (i, cue) in ["motor", "fire", "radio"].iter().enumerate() {
                if t == 0 {
                    swinging.push(json!({"sample":0,"cue":cue,"instance":format!("s{i}"),"at":at(2000., 0.)}))
                }
                let far = 1100. * (1. + 0.9 * (t as f32 * 0.11 + i as f32).sin()) * (1. + i as f32);
                swinging.push(json!({"sample":t * 800,"move":format!("s{i}"),"at":at(far, 0.)}))
            }
        }
        turning.sort_by_key(|e| e["sample"].as_u64());
        swinging.sort_by_key(|e| e["sample"].as_u64());
        let cues = ["motor", "fire", "radio", "hall"];
        // Where a voice may just rest.
        let near = ["motor", "fire", "radio"].map(|cue| {
            let rests = |away: &f32| {
                let mut s = Stream::new(&bank);
                s.schedule(&events(json!([{"sample":0,"cue":cue,"at":at(*away, 0.)}]))).unwrap();
                s.render(1, false).unwrap();
                s.voices[0].hush.rest == Rest::Asleep
            };
            (0..).map(|i| 100. * 1.01f32.powi(i)).find(rests).unwrap()
        });
        println!("a motor, a fire and a radio rest from {near:.0?} m on");
        let cases: Vec<(&str, Vec<Value>, f32)> = vec![
            ("the loudest that rest", (0..63).map(|i| json!({"sample":i * 100,"cue":cues[i % 3],"instance":format!("v{i}"),"at":at(near[i % 3] + i as f32, 0.)})).collect(), 3.),
            ("all far", (0..24).map(|i| json!({"sample":i * 100,"cue":cues[i % 3],"instance":format!("v{i}"),"at":at(2500. + 60. * i as f32, 0.),"velocity":[i,0,3]})).collect(), 3.),
            ("a crowd at the threshold", (0..63).map(|i| json!({"sample":i * 100,"cue":cues[i % 3],"instance":format!("v{i}"),"at":at(1000. + 25. * i as f32, 0.)})).collect(), 3.),
            ("approach at 1000 m/s", cues.iter().enumerate().map(|(i, cue)| json!({"sample":0,"cue":cue,"at":at(3000. + 5. * i as f32, 3.),"velocity":[-1000,0,0]})).collect(), 4.),
            ("turning", turning, 3.),
            ("jump to it", vec![
                ear(0, 5000., 0., true), json!({"sample":0,"cue":"motor","at":at(0., -4.)}), json!({"sample":0,"cue":"fire","at":at(1., -4.)}),
                json!({"sample":0,"cue":"radio","at":at(2., -4.),"pitch":1.3}), json!({"sample":0,"cue":"hall","at":at(3., -4.)}), ear(48123, 0., 0., true),
                json!({"sample":38000,"cue":"shot","at":at(0., -3.)})], 2.),
            ("jump into a room", vec![
                ear(0, 5000., 0., true), json!({"sample":0,"cue":"motor","at":[2,1.5,0]}), json!({"sample":0,"cue":"radio","at":[-2,1.5,0]}),
                json!({"sample":70000,"listener":{"eye":[0,1.5,3],"target":[0,1.5,0],"cut":true}})], 3.),
            ("a sound leaves its room", vec![
                json!({"sample":0,"listener":{"eye":[0,1.5,3],"target":[0,1.5,0],"cut":true}}), json!({"sample":0,"cue":"fire","instance":"f","at":[2,1.5,0]}),
                json!({"sample":48000,"move":"f","at":[9000,1.5,0]})], 4.),
            ("around the threshold", swinging, 4.),
            ("jump to a crowd", (0..63).map(|i| json!({"sample":0,"cue":cues[i % 3],"instance":format!("v{i}"),"at":at(0., -4. - 3. * i as f32)}))
                .chain([ear(0, 5000., 0., true), ear(48123, 0., 0., true)]).collect(), 2.),
            ("a valve opens", vec![json!({"sample":0,"cue":"leak"}), json!({"sample":0,"cue":"leak","instance":"b","at":at(3., 0.)}), json!({"sample":50001,"parameter":"open","value":1}),
                json!({"sample":70000,"parameter":"open","value":0}), json!({"sample":90001,"parameter":"open","value":0.7})], 3.),
        ];
        for (name, rows, seconds) in cases {
            let ([quiet, full], rested) = both(&bank, json!(rows), seconds);
            // What waited in a crowd is the same once it is back.
            let from = if name == "jump to a crowd" { 2 * 52000 } else { 0 };
            let diff = quiet.iter().zip(&full).skip(from).map(|(a, b)| a - b).collect::<Vec<_>>();
            let ([peak, rms], [most, mean]) = (loud(&full), loud(&diff));
            let mut split = Stream::new(&bank);
            split.schedule(&events(json!(rows))).unwrap();
            let mut parts = vec![];
            for size in [1, 37, 256, 4096, 777, 128, 128].into_iter().cycle() {
                let left = quiet.len() / 2 - split.position() as usize;
                if left == 0 {
                    break;
                }
                parts.extend(split.render(size.min(left), false).unwrap())
            }
            assert!(parts == quiet, "{name}: the size of the blocks changes the mix");
            // Where nothing is near, a whole crowd may fall silent together.
            let (peaks, power) = if peak < 1e-3 { (3e-4, 1.6e-4) } else { (1e-4, 4e-5) };
            assert!(rested > 0 && most < peaks && mean < power, "{name}: {rested} at rest, {most} apart at most and {mean} on average");
            println!("{name:<25} mix peak {:6.1} rms {:6.1} dBFS, difference peak {:6.1} rms {:6.1}, voices at rest per look {:.1}", db(peak), db(rms), db(most), db(mean), rested as f32 / (seconds * HZ / 1024.));
        }
        // Of a crowd the nearest are heard at once, the others within a few blocks.
        let crowd = |far: usize| {
            let mut rows = vec![ear(0, 5000., 0., true), ear(48000, 0., 0., true)];
            rows.extend((0..far).map(|i| json!({"sample":0,"cue":cues[i % 3],"instance":format!("v{i}"),"at":at(0., -4. - 3. * ((i * 37) % 64) as f32)})));
            rows.sort_by_key(|e| e["sample"].as_u64());
            let mut s = Stream::new(&bank);
            s.schedule(&events(json!(rows))).unwrap();
            s.render(4096, false).unwrap();
            let mut left = vec![];
            while s.cursor < 60000 {
                s.render(1, false).unwrap();
                if s.cursor % 256 == 1 && s.cursor > 48000 {
                    left.push(s.voices.iter().filter(|v| v.hush.rest != Rest::Awake).map(|v| v.start.instance.clone()).collect::<Vec<_>>())
                }
            }
            left
        };
        assert!(crowd(8)[0].is_empty(), "a few voices never wait");
        let left = crowd(63);
        println!("of 63 voices still rest, block by block: {:?}", left.iter().map(Vec::len).take(9).collect::<Vec<_>>());
        assert!(!left[0].is_empty() && left[8].is_empty(), "{left:?}");
        // The nearest and the farthest.
        assert!(!left[0].contains(&"v0".into()) && left[0].contains(&"v19".into()), "{left:?}");
    }

    /// `cargo test --release -p world --features compiler --lib -- --ignored --nocapture what_rest_saves`
    #[test]
    #[ignore = "figures, not a check"]
    fn what_rest_saves() {
        let bank = wild();
        let cues = ["motor", "fire", "radio"];
        for (name, far) in [("all near", 0), ("half far", 24), ("most far", 40), ("all far", 48)] {
            let mut took = [vec![], vec![]];
            for _ in 0..6 {
                // Both mixes go side by side, so that a busy computer slows both.
                let mut streams = [false, true].map(|rests| {
                    let mut s = Stream::new(&bank);
                    s.rests = rests;
                    let start = |i: usize| {
                        let away = if i < far { 3000. } else { 15. };
                        json!({"sample":0,"cue":cues[i % 3],"instance":format!("v{i}"),"at":[away + i as f32, 40, i % 7],"velocity":[1,0,0]})
                    };
                    s.schedule(&events(json!((0..48).map(start).collect::<Vec<_>>()))).unwrap();
                    let ticks = (0..120).map(|t| json!({"sample":t * 800,"parameter":"rpm","value":0.3 + 0.004 * (t % 50) as f32})).collect::<Vec<_>>();
                    s.schedule(&events(json!(ticks))).unwrap();
                    s.render(4096, false).unwrap();
                    s
                });
                for i in 0..320 {
                    for k in [i % 2, 1 - i % 2] {
                        let from = std::time::Instant::now();
                        std::hint::black_box(streams[k].render(256, false).unwrap());
                        took[k].push(from.elapsed().as_secs_f64() * 1e9 / 256.);
                    }
                }
            }
            let [full, rest] = took.map(|mut t| {
                t.sort_by(f64::total_cmp);
                [t[t.len() / 100], t[t.len() / 10], t[t.len() / 4], t[t.len() / 2]]
            });
            println!("{name:<9} 48 voices, ns a sample (1, 10, 25, 50 % of the parts): all computed {full:.0?}, with rest {rest:.0?}, {:+.1} and {:+.1} % at 10 and 25", 100. * (rest[1] / full[1] - 1.), 100. * (rest[2] / full[2] - 1.));
        }
        // All of them come back at once, when the listener jumps to them.
        let mut took = [vec![], vec![]];
        for _ in 0..12 {
            for k in 0..2 {
                let mut s = Stream::new(&bank);
                s.rests = k == 1;
                let ear = |sample: u64, x: f32| json!({"sample":sample,"listener":{"eye":[x,40,0],"target":[x,40,-1],"cut":true}});
                let start = |i: usize| json!({"sample":0,"cue":cues[i % 3],"instance":format!("v{i}"),"at":[15 + i, 40, i % 7]});
                s.schedule(&events(json!((0..48).map(start).chain([ear(0, 5000.), ear(12700, 0.)]).collect::<Vec<_>>()))).unwrap();
                let parts = (0..110).map(|_| {
                    let from = std::time::Instant::now();
                    std::hint::black_box(s.render(128, false).unwrap());
                    from.elapsed().as_secs_f64() * 1000.
                });
                took[k].push(parts.skip(98).fold(0., f64::max))
            }
        }
        let [full, rest] = took.map(|t| t.into_iter().fold(f64::MAX, f64::min));
        println!("the longest part of 128 samples around a jump to 48 voices: {full:.2} ms, with rest {rest:.2} ms");
    }
}
