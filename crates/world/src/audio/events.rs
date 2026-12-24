//! Sound choices and sample scheduling use the simulation clock. Device
//! latency and voice mix limits never feed back into these decisions.
use super::*;
use std::collections::VecDeque;
mod selection;
#[cfg(test)]
mod tests;

/// Default live voice budgets when `play.audio.voiceLimits` is omitted.
#[allow(dead_code)]
pub const DEFAULT_TRACKED_VOICES: usize = 32;
#[allow(dead_code)]
pub const DEFAULT_ACTIVE_VOICES: usize = 44;

const MAX_PENDING: usize = usize::MAX / 2;
const MAX_RECENT: usize = 128;
const WINDOW: u64 = RATE as u64 * 30;
const STRIDE: u64 = TICK as u64;

fn one() -> f32 {
    1.
}
fn unit() -> u32 {
    1
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EventSpec {
    layers: Vec<Layer>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Layer {
    #[serde(default)]
    after_samples: u32,
    #[serde(default)]
    no_repeat: bool,
    when: Option<Condition>,
    variants: Vec<Variant>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Condition {
    parameter: String,
    min: Option<f32>,
    max: Option<f32>,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Variant {
    cue: String,
    #[serde(default = "unit")]
    weight: u32,
    #[serde(default = "one")]
    gain: f32,
    #[serde(default = "one")]
    pitch: f32,
    #[serde(default)]
    gain_spread: f32,
    #[serde(default)]
    pitch_spread: f32,
    bus: Option<Bus>,
    priority: Option<u8>,
    when: Option<Condition>,
}

#[derive(Default, Clone, Debug)]
pub struct EventBank {
    events: BTreeMap<String, EventSpec>,
    parameters: BTreeMap<String, Parameter>,
    continuous: BTreeSet<String>,
}
impl EventBank {
    pub fn compile(audio: &Value) -> Result<Self> {
        if let Some(limits) = audio.get("voiceLimits") {
            let max = MAX_VOICES as u64;
            for (k, v) in limits.as_object().ok_or("voiceLimits must be an object")? {
                match k.as_str() {
                    "tracked" | "active" => {}
                    _ => return Err(format!("unknown voice limit {k}")),
                }
                if !v.as_u64().is_some_and(|n| (1..=max).contains(&n)) {
                    return Err(format!("voiceLimits.{k} requires 1..{max}"));
                }
            }
        }
        let mut plan = Self {
            parameters: parameters(audio)?,
            ..Self::default()
        };
        let continuous = |id: &str| audio["graphs"][id]["continuous"] == true;
        if let Some(graphs) = audio["graphs"].as_object() {
            for id in graphs.keys().filter(|id| continuous(id)) {
                plan.continuous.insert(id.clone());
            }
        }
        if let Some(cues) = audio["cues"].as_object() {
            for (id, spec) in cues {
                if spec["graph"].as_str().is_some_and(continuous) {
                    plan.continuous.insert(id.clone());
                }
            }
        }
        let Some(raw) = audio.get("soundEvents") else {
            return Ok(plan);
        };
        if !raw.is_object() {
            return Err("soundEvents must be a named object".into());
        }
        let events: BTreeMap<String, EventSpec> = serde_json::from_value(raw.clone())
            .map_err(|e| format!("play.audio.soundEvents: {e}"))?;
        for (id, spec) in &events {
            if !valid_id(id) || spec.layers.is_empty() {
                return Err(format!(
                    "invalid sound event {id}, expected a name and at least 1 layer"
                ));
            }
            for (i, layer) in spec.layers.iter().enumerate() {
                layer
                    .validate(audio, &plan)
                    .map_err(|e| format!("soundEvents.{id}.layers[{i}]: {e}"))?;
            }
        }
        plan.events = events;
        Ok(plan)
    }
    pub fn has_parameters(&self) -> bool {
        !self.parameters.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct EventCall {
    event: String,
    id: Option<String>,
    #[serde(default = "one")]
    gain: f32,
    #[serde(default = "one")]
    pitch: f32,
    bus: Option<Bus>,
    priority: Option<u8>,
    at: Option<[f32; 3]>,
    range: Option<f32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
enum Action {
    Packet(Value),
    Select(EventCall, usize),
    Set(String, f32),
    Stop(String),
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Scheduled {
    sample: u64,
    action: Action,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Ramp {
    start: u64,
    from: f32,
    to: f32,
    frames: u32,
}
impl Ramp {
    fn value(&self, sample: u64) -> f32 {
        let elapsed = sample.saturating_sub(self.start);
        if elapsed >= self.frames as u64 {
            return self.to;
        }
        self.from + (self.to - self.from) * (elapsed as f32 / self.frames as f32)
    }
}
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SoundTimeline {
    pending: Vec<Scheduled>,
    values: BTreeMap<String, Ramp>,
    history: BTreeMap<String, selection::Choice>,
    streams: BTreeMap<String, String>,
    recent: VecDeque<String>,
}
fn start_sample(map: &mut serde_json::Map<String, Value>, base: u64) -> Result<u64> {
    if let Some(absolute) = map.remove("sample") {
        if map.contains_key("offsetSamples") {
            return Err("choose sample or offsetSamples".into());
        }
        return absolute
            .as_u64()
            .filter(|n| (base..=base + WINDOW).contains(n))
            .ok_or_else(|| "sample must be within 30 seconds of this tick".into());
    }
    let offset = match map.remove("offsetSamples") {
        Some(v) => v
            .as_u64()
            .filter(|&n| n < STRIDE)
            .ok_or("offsetSamples must be an integer in 0..799")?,
        None => 0,
    };
    Ok(base + offset)
}
impl SoundTimeline {
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
            && self.values.is_empty()
            && self.history.is_empty()
            && self.streams.is_empty()
            && self.recent.is_empty()
    }
    fn value(&self, plan: &EventBank, key: &str, sample: u64) -> f32 {
        self.values
            .get(key)
            .map_or_else(|| plan.parameters[key].default, |v| v.value(sample))
    }
    pub fn parameters(&self, plan: &EventBank, tick: u32) -> Value {
        let sample = tick as u64 * STRIDE;
        Value::Object(
            plan.parameters
                .keys()
                .map(|k| (k.to_owned(), json!(self.value(plan, k, sample))))
                .collect(),
        )
    }
    pub fn inspect(&self, plan: &EventBank, tick: u32) -> Value {
        let start = tick as u64 * STRIDE;
        json!({"rate":RATE,"samplesPerTick":TICK,"tick":tick,"committedRange":[start,start+STRIDE],
            "parameters":self.parameters(plan,tick+1),"ramps":self.values,"streams":self.streams,
            "pending":self.pending.len(),"nextSample":self.pending.first().map(|v|v.sample),
            "history":self.history,"recent":self.recent.len()})
    }
    fn push(&mut self, sample: u64, action: Action) -> Result<()> {
        if self.pending.len() >= MAX_PENDING {
            return Err(format!("sound schedule exceeds {MAX_PENDING} entries"));
        }
        self.pending.push(Scheduled { sample, action });
        Ok(())
    }
    fn enqueue(&mut self, plan: &EventBank, base: u64, mut packet: Value) -> Result<()> {
        let obj = packet.as_object_mut().ok_or("expected sound command")?;
        let sample = start_sample(obj, base)?;
        if obj.contains_key("event") {
            let call: EventCall =
                serde_json::from_value(packet).map_err(|e| format!("invalid sound event: {e}"))?;
            let def = plan
                .events
                .get(&call.event)
                .ok_or_else(|| format!("unknown sound event {}", call.event))?;
            if !(0.0..=3.).contains(&call.gain)
                || !(0.22..=4.).contains(&call.pitch)
                || call.priority.is_some_and(|v| v > 5)
                || call
                    .at
                    .is_some_and(|v| v.into_iter().any(|n| !(-REACH..=REACH).contains(&n)))
                || call.range.is_some_and(|v| !(0.1..=10000.).contains(&v))
            {
                return Err("invalid sound event position, range, gain, priority or pitch".into());
            }
            if let Some(id) = &call.id {
                if !valid_id(id) {
                    return Err("sound event requires a stable ID".into());
                }
                if self.recent.contains(id) {
                    return Ok(());
                }
                if self.recent.len() == MAX_RECENT {
                    self.recent.pop_front();
                }
                self.recent.push_back(id.clone())
            }
            for (i, layer) in def.layers.iter().enumerate() {
                let due = sample + layer.after_samples as u64;
                if due > base + WINDOW {
                    return Err("sound sequence exceeds 30 seconds".into());
                }
                self.push(due, Action::Select(call.clone(), i))?;
            }
            return Ok(());
        }
        if obj.contains_key("parameter") {
            let name = packet["parameter"]
                .as_str()
                .ok_or("expected audio parameter name")?;
            let p = plan
                .parameters
                .get(name)
                .ok_or_else(|| format!("unknown audio parameter {name}"))?;
            let v = packet["value"]
                .as_f64()
                .ok_or("expected audio parameter number")? as f32;
            if !p.accepts(v) || packet.as_object().unwrap().len() != 2 {
                return Err(format!("invalid parameter change {name}"));
            }
            return self.push(sample, Action::Set(name.into(), v));
        }
        if obj.contains_key("stop") {
            let id = packet["stop"]
                .as_str()
                .filter(|v| valid_id(v))
                .ok_or("invalid stream ID")?;
            if packet.as_object().unwrap().len() != 1 {
                return Err("unexpected fields on stream stop".into());
            }
            return self.push(sample, Action::Stop(id.into()));
        }
        if obj.contains_key("move") {
            let t: Trigger = serde_json::from_value(packet.clone())
                .map_err(|e| format!("invalid sound move: {e}"))?;
            t.placement()?;
            let fields = 1 + usize::from(t.at.is_some()) + usize::from(t.velocity.is_some());
            if !t.moved.as_deref().is_some_and(valid_id)
                || packet.as_object().unwrap().len() != fields
                || t.at
                    .is_some_and(|v| v.into_iter().any(|n| !(-REACH..=REACH).contains(&n)))
            {
                return Err("a sound move takes an instance, at and velocity".into());
            }
            return self.push(sample, Action::Packet(packet));
        }
        if obj.contains_key("velocity") || obj.contains_key("spatial") {
            serde_json::from_value::<Trigger>(packet.clone())
                .map_err(|e| format!("invalid sound placement: {e}"))?
                .placement()?;
        }
        let cue = packet["cue"].as_str().unwrap_or_default();
        if plan.continuous.contains(cue) {
            let id = packet["instance"]
                .as_str()
                .filter(|id| valid_id(id))
                .ok_or("continuous graph requires a named instance")?;
            if !valid_id(cue)
                || id == "constructor"
                || id == "prototype"
                || packet.get("action").is_some()
            {
                return Err("invalid continuous graph start, use stopSound to end it".into());
            }
            let mut opts = packet.clone();
            opts.as_object_mut().unwrap().remove("instance");
            let t: Trigger =
                serde_json::from_value(opts).map_err(|e| format!("stream start: {e}"))?;
            if t.tick.is_some()
                || t.value.is_some()
                || t.window.is_some()
                || t.pitch.is_some()
                || t.gain.is_some_and(|g| !(0.0..=3.).contains(&g))
                || t.range.is_some_and(|r| !(0.1..=10000.).contains(&r))
                || t.priority.is_some_and(|p| p > 5)
                || t.at
                    .is_some_and(|v| v.into_iter().any(|n| !(-100000.0..=100000.).contains(&n)))
            {
                return Err("invalid continuous sound options".into());
            }
        } else if packet.get("instance").is_some() {
            if sample != base {
                return Err("tracked cursor commands use whole ticks".into());
            }
        } else if !valid_id(cue) {
            return Err("invalid sound cue".into());
        }
        self.push(sample, Action::Packet(packet))
    }
    /// The frame of a streamed level moved, and sounds that wait for their time move along.
    pub(crate) fn shift(&mut self, delta: [f32; 3]) {
        for task in &mut self.pending {
            match &mut task.action {
                Action::Packet(packet) => carry(packet, delta.map(f64::from)),
                Action::Select(call, _) => {
                    if let Some(at) = &mut call.at {
                        *at = std::array::from_fn(|i| at[i] + delta[i])
                    }
                }
                Action::Set(..) | Action::Stop(_) => {}
            }
        }
    }
    /// Called on the tick's private candidate. A failed packet rejects the
    /// entire change, including parameters, RNG history and pending actions.
    pub(crate) fn tick(
        &mut self,
        stage: &crate::arcade::Stage,
        transport: &mut Transport,
        tick: u32,
        seed: u32,
        locked: bool,
        commands: Vec<Value>,
    ) -> Result<Vec<Value>> {
        if locked {
            for task in &mut self.pending {
                task.sample += STRIDE
            }
            for ramp in self.values.values_mut() {
                ramp.start += STRIDE
            }
            return Ok(vec![]);
        }
        if commands.is_empty() && self.pending.is_empty() {
            return Ok(vec![]);
        }
        let base = tick as u64 * STRIDE;
        let plan = stage.sound_bank.as_ref().map_err(Clone::clone)?;
        for mut data in commands {
            if data.is_string() {
                data = json!({"cue":data})
            }
            if data.to_string().len() > 512 || data.get("cursor").is_some() {
                return Err("invalid sound cue".into());
            }
            self.enqueue(plan, base, data)?;
        }
        // Stable sort retains issuance order for simultaneous writes, including
        // events scheduled during previous ticks, before advancing later cues.
        self.pending.sort_by_key(|v| v.sample);
        let count = self.pending.partition_point(|v| v.sample < base + STRIDE);
        if count > 32 {
            return Err("over 32 scheduled sounds in one tick".into());
        }
        let mut result = Vec::with_capacity(count);
        let due = self.pending.drain(..count).collect::<Vec<_>>();
        for Scheduled { sample, action } in due {
            let mut data = match action {
                Action::Set(name, target) => {
                    let p = plan
                        .parameters
                        .get(&name)
                        .ok_or("scheduled parameter was removed")?;
                    if !p.accepts(target) {
                        return Err("scheduled parameter out of range".into());
                    }
                    let ramp = Ramp {
                        start: sample,
                        from: self.value(plan, &name, sample),
                        to: target,
                        frames: (p.smooth_ms * 48.).round() as u32,
                    };
                    self.values.insert(name.clone(), ramp);
                    json!({"parameter":name,"value":target})
                }
                Action::Stop(id) => {
                    if self.streams.remove(&id).is_none() {
                        return Err(format!("unknown continuous sound instance {id}"));
                    }
                    json!({"stop":id})
                }
                Action::Select(call, i) => {
                    let Some(choice) = self.select(plan, call, i, seed, sample)? else {
                        continue;
                    };
                    choice
                }
                Action::Packet(p) => {
                    if let Some(id) = p["move"].as_str()
                        && !self.streams.contains_key(id)
                    {
                        return Err(format!("unknown continuous sound instance {id}"));
                    }
                    if let Some(id) = p["instance"].as_str() {
                        if self.streams.contains_key(id) {
                            return Err(format!("stream {id} is already playing"));
                        }
                        if let Some(cue) =
                            p["cue"].as_str().filter(|c| plan.continuous.contains(*c))
                        {
                            if transport.get(id).is_some() || self.streams.len() >= MAX_VOICES {
                                return Err(
                                    "stream conflicts with cursor or exceeds voice limit".into()
                                );
                            }
                            self.streams.insert(id.into(), cue.into());
                        } else {
                            result.push(transport.command(&stage.audio, tick, p)?);
                            continue;
                        }
                    }
                    p
                }
            };
            if sample > base {
                data["offsetSamples"] = json!(sample - base)
            }
            result.push(data)
        }
        Ok(result)
    }
}
