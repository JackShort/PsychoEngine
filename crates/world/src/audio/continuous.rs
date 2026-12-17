//! Persistent 48 kHz sample clock. The same state machine produces Web Audio
//! buses, native previews and film stems. No wall time or device state enters DSP.
use super::graph::Plan;
use super::mix::spatial::{Key, Location};
use super::*;
use std::collections::VecDeque;
use std::sync::Arc;

pub const MAX_STREAM_COST: u64 = 96;
pub const MAX_BLOCK: usize = 4096;
const DELAY_LIMIT: u32 = RATE * 12;
const QUEUE: usize = 4096;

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
    at: Option<[f32; 3]>,
}
enum Command {
    Start(Start),
    Stop(String),
    Set(usize, f32),
    Listener(Key),
}
struct Playing {
    start: Start,
    dsp: dsp::VoiceDsp,
    since: u64,
    release: Option<u64>,
    fade: u32,
    filter: dsp::Filter,
    from: Location,
    to: Location,
    turn: u64,
}

impl Playing {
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
    params: BTreeMap<String, Parameter>,
    ramps: Vec<Ramp>,
    values: Vec<f32>,
    limit: usize,
    pending: VecDeque<(u64, Command)>,
    voices: Vec<Playing>,
    gains: Gains,
    listener: Key,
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
        let values = params.values().map(|p| p.default).collect();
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
            bindings: bank
                .bindings
                .iter()
                .filter_map(|(name, b)| {
                    let plan = &bank.plans[&b.graph];
                    plan.spec
                        .continuous
                        .then(|| (name.clone(), (b.clone(), plan.clone())))
                })
                .collect(),
            params,
            ramps,
            values,
            limit: bank.routing.voices,
            pending: VecDeque::new(),
            voices: Vec::with_capacity(bank.routing.voices),
            gains: bank.routing.gains,
            listener: Key::new(&Listener::default(), &[]).unwrap(),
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
                let (base, plan) = self
                    .bindings
                    .get(cue)
                    .ok_or_else(|| format!("unknown continuous cue {cue}"))?;
                plan.require_samples()?;
                let instance = e.instance.as_ref().unwrap_or(cue);
                let gain = e.gain.unwrap_or(1.);
                let pitch = e.pitch.unwrap_or(1.);
                let priority = e.priority.unwrap_or(base.priority);
                if e.at
                    .is_some_and(|p| p.iter().any(|v| !(-100000.0..=100000.).contains(v)))
                    || e.range.is_some_and(|r| !(0.1..=10000.).contains(&r))
                    || !valid_id(instance)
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
                Ok(Command::Start(Start {
                    binding,
                    plan: plan.clone(),
                    instance: instance.clone(),
                    at: e.at,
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
                Ok(Command::Set(slot, value))
            }
            _ => Err("expected a stream cue, a stop, or a parameter and value".into()),
        }
    }

    /// Validate a complete packet before changing the timeline. Time ties
    /// retain submission order, including across separate queue calls.
    pub fn schedule(&mut self, rows: &[StreamEvent]) -> Result<()> {
        if rows.len() + self.pending.len() > QUEUE {
            return Err("continuous queue exceeds 4096 events".into());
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
        if history.len() > 65_536
            || history.iter().any(|row| row.sample >= until)
            || until > u64::from(crate::MAX_TICKS) * u64::from(TICK)
        {
            return Err(
                "invalid continuous replay history or history exceeds 65536 commands".into(),
            );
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

    fn admit(&mut self, start: Start) {
        let mut count = 1;
        let mut work = start.plan.live_cost;
        let mut delay = start.plan.delay_frames;
        let mut remove = 0u32;
        for (i, v) in self.voices.iter().enumerate() {
            if v.start.instance == start.instance {
                remove |= 1u32 << i;
                continue;
            }
            work += v.start.plan.live_cost;
            delay += v.start.plan.delay_frames;
            count += 1;
        }
        let mut steals = 0;
        while count > self.limit || work > MAX_STREAM_COST || delay > DELAY_LIMIT {
            let Some((i, v)) = self
                .voices
                .iter()
                .enumerate()
                .filter(|(i, v)| {
                    remove & (1u32 << i) == 0 && v.start.binding.priority < start.binding.priority
                })
                .min_by_key(|(_, v)| (v.start.binding.priority, v.since))
            else {
                self.dropped += 1;
                self.last_drop = Some(start.instance);
                return;
            };
            remove |= 1u32 << i;
            steals += 1;
            work -= v.start.plan.live_cost;
            delay -= v.start.plan.delay_frames;
            count -= 1;
        }
        for i in (0..self.voices.len()).rev() {
            if remove & (1u32 << i) != 0 {
                self.voices.remove(i);
            }
        }
        let fade = frames(start.plan.spec.fade);
        let dsp = dsp::VoiceDsp::new(&start.plan);
        let to = self.listener.locate(start.at, start.binding.range);
        self.voices.push(Playing {
            start,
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
    pub(super) fn listener(&mut self, key: Key) {
        for v in &mut self.voices {
            if v.start.at.is_none() {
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
    fn apply(&mut self) {
        while self.pending.front().is_some_and(|(s, _)| *s == self.cursor) {
            let (_, op) = self.pending.pop_front().unwrap();
            match op {
                Command::Listener(key) => self.listener(key),
                Command::Start(voice) => self.admit(voice),
                Command::Stop(instance) => {
                    for v in &mut self.voices {
                        if v.start.instance == instance && v.release.is_none() {
                            v.release = Some(self.cursor);
                            self.stops += 1;
                        }
                    }
                }
                Command::Set(slot, target) => {
                    let spec = self.params.values().nth(slot).unwrap();
                    self.ramps[slot] = Ramp {
                        initial: self.ramps[slot].at(self.cursor),
                        target,
                        start: self.cursor,
                        length: (spec.smooth_ms * 48.).round() as u32,
                    };
                    self.edits += 1;
                }
            }
        }
    }

    pub(super) fn frame(&mut self) -> Result<[Vec2; 5]> {
        self.apply();
        let at = self.cursor;
        for (r, value) in self.ramps.iter().zip(&mut self.values) {
            *value = r.at(at)
        }
        let mut frame = [Vec2::ZERO; 5];
        let mut i = 0;
        while i < self.voices.len() {
            let voice = &mut self.voices[i];
            let age = (at - voice.since).min(u64::from(u32::MAX - 1)) as u32;
            let mut gate = if age < voice.fade {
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
            let b = &voice.start.binding;
            let output = voice
                .dsp
                .frame(&voice.start.plan, age, &self.values, b.pitch, gate)?;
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
            stereo += frame[bus as usize] * self.gains.at(bus);
        }
        stereo *= self.gains.master;
        self.peak = self.peak.max(stereo.abs().max_element());
        self.clipped += u64::from(stereo.x.abs() > 1.) + u64::from(stereo.y.abs() > 1.);
        self.cursor += 1;
        Ok(frame)
    }

    /// Frame-major interleaved stereo, or five stereo lanes in Bus::ALL order.
    /// Graph routing gains are applied once before the device or stem mixer.
    pub fn render(&mut self, block: usize, separate: bool) -> Result<Vec<f32>> {
        if !(1..=MAX_BLOCK).contains(&block) {
            return Err("stream packet must contain 1–4096 frames".into());
        }
        let mut out = Vec::with_capacity(block * if separate { 10 } else { 2 });
        for _ in 0..block {
            let raw = self.frame()?;
            let mut stereo = Vec2::ZERO;
            for bus in Bus::ALL {
                let pair = raw[bus as usize] * self.gains.at(bus);
                stereo += pair;
                if separate {
                    out.extend((pair * self.gains.master).to_array());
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
            "start":v.since,"age":self.cursor-v.since,"stop":v.release,"cost":v.start.plan.live_cost
        });
        if let Some(readers)=v.dsp.readers(&v.start.plan){row["readers"]=readers}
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
}
