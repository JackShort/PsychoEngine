//! Deterministic transport for named decoded sources. Hardware cursors,
//! decoded device rates and presentation latency never feed the game.
use super::*;
use crate::{Project, plugin::entity_key as key};

#[cfg(test)]
mod tests;

/// Fractions of one source frame. One tick at rate=1 advances sourceRate / 60.
/// Quantizing once to parts per million preserves subframe phase across edits.
pub const FRACTIONS: u32 = crate::HZ * 1_000_000;

/// Half-open source intervals derived only from committed control packets.
/// The end of a finite clip can fall between simulation ticks. A looping
/// interval runs until replaced or the consumer reaches its output limit.
#[derive(Clone, Debug)]
pub struct SoundSpan {
    pub cursor: Cursor,
    pub until: f64,
}

impl SoundSpan {
    pub fn source_at(&self, tick: f64) -> Option<f64> {
        let c = &self.cursor;
        if tick < f64::from(c.tick) || tick >= self.until {
            return None;
        }
        let elapsed = (tick - f64::from(c.tick)) / f64::from(crate::HZ);
        let source = f64::from(c.source_sample)
            + f64::from(c.sample_remainder) / f64::from(FRACTIONS)
            + elapsed * c.rate * f64::from(c.source_rate);
        if c.looping {
            Some(source.rem_euclid(f64::from(c.frames)))
        } else {
            (source < f64::from(c.frames)).then_some(source)
        }
    }
}

/// Replacing a voice at the same tick yields a zero-length interval.
/// Consumers clip these spans to their own render clocks and discard gaps.
pub fn sound_spans(commands: impl IntoIterator<Item = (u32, Value)>) -> Result<Vec<SoundSpan>> {
    let mut out = Vec::<SoundSpan>::new();
    let mut live = BTreeMap::<String, usize>::new();
    let mut previous = 0;
    for (tick, mut row) in commands {
        let map = row.as_object_mut().ok_or("invalid sound packet")?;
        for field in ["playing", "paused", "ended", "sourceFraction"] {
            map.remove(field);
        }
        let cursor: Cursor =
            serde_json::from_value(row).map_err(|e| format!("invalid sound cursor: {e}"))?;
        if tick < previous
            || tick != cursor.tick
            || !name(&cursor.instance)
            || !name(&cursor.cue)
            || cursor.source_rate == 0
            || cursor.frames == 0
            || cursor.source_sample > cursor.frames
            || cursor.sample_remainder >= FRACTIONS
            || speed(cursor.rate)? != cursor.rate
        {
            return Err("inconsistent sound packet clock".into());
        }
        previous = tick;
        if let Some(i) = live.remove(&cursor.instance) {
            out[i].until = out[i].until.min(f64::from(tick));
        }
        if !cursor.playing() {
            continue;
        }
        let remaining = f64::from(cursor.frames - cursor.source_sample)
            - f64::from(cursor.sample_remainder) / f64::from(FRACTIONS);
        let until = if cursor.looping {
            f64::INFINITY
        } else {
            f64::from(tick)
                + remaining * f64::from(crate::HZ) / (f64::from(cursor.source_rate) * cursor.rate)
        };
        live.insert(cursor.instance.clone(), out.len());
        out.push(SoundSpan { cursor, until });
    }
    out.retain(|v| v.until > f64::from(v.cursor.tick));
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct Sources(BTreeMap<String, Source>);

#[derive(Clone, Debug)]
struct Source {
    rate: u32,
    frames: u32,
    speed: f64,
}
impl Sources {
    /// The rate at which a tracked instance plays a cue with this pitch. `None` if it can't be tracked.
    pub(crate) fn rate(&self, cue: &str, pitch: f64) -> Option<f64> {
        speed(self.0.get(cue)?.speed * pitch).ok()
    }
    pub fn new(p: &Project) -> Self {
        let Some(play) = &p.game.play else {
            return Self::default();
        };
        Self::from_parts(&play.audio, &p.assets)
    }
    fn from_parts(config: &Value, assets: &BTreeMap<String, crate::Asset>) -> Self {
        let mut out = Self::default();
        let mut graph = |name: &str, id: &str, speed: f64| {
            let Some(duration) = config["graphs"][id]["duration"].as_f64() else {
                return;
            };
            out.0.insert(
                name.into(),
                Source {
                    rate: RATE,
                    frames: frames(duration as f32),
                    speed,
                },
            );
        };
        if let Some(graphs) = config["graphs"].as_object() {
            for id in graphs.keys() {
                graph(id, id, 1.)
            }
        }
        if let Some(cues) = config["cues"].as_object() {
            for (cue, v) in cues {
                if let Some(id) = v["graph"].as_str() {
                    graph(cue, id, v["pitch"].as_f64().unwrap_or(1.))
                }
            }
            for (cue, v) in cues {
                let Some(id) = v["file"].as_str() else {
                    continue;
                };
                let Some(file) = assets.get(id).filter(|v| v.format == "wav") else {
                    continue;
                };
                let (info, max_seconds) = if file.settings["pcm"].is_object() {
                    (&file.settings["pcm"], 180u64)
                } else if file.settings["stream"].is_object() {
                    (&file.settings["stream"], codec::MAX_SECONDS)
                } else {
                    continue;
                };
                let Some(rate) = info["sampleRate"]
                    .as_u64()
                    .filter(|r| (8000..=96000).contains(r))
                else {
                    continue;
                };

                let Some(count) = info["frames"]
                    .as_u64()
                    .filter(|n| (1..=max_seconds * rate).contains(n))
                else {
                    continue;
                };
                let speed = v["pitch"].as_f64().unwrap_or(1.);
                out.0.insert(
                    cue.clone(),
                    Source {
                        rate: rate as u32,
                        frames: count as u32,
                        speed,
                    },
                );
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transport {
    serial: u32,
    voices: BTreeMap<String, Cursor>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Playing,
    Paused,
    Ended,
    Stopped,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cursor {
    pub instance: String,
    pub cue: String,
    pub generation: u32,
    pub revision: u32,
    pub tick: u32,
    pub source_sample: u32,
    pub sample_remainder: u32,
    pub source_rate: u32,
    pub frames: u32,
    pub rate: f64,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub status: Status,
    pub frozen: bool,
    pub gain: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bus: Option<Bus>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Action {
    #[default]
    Play,
    Stop,
    Pause,
    Resume,
    Seek,
    Rate,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Command {
    instance: String,
    cue: Option<String>,
    #[serde(default)]
    action: Action,
    source_sample: Option<u32>,
    #[serde(rename = "loop")]
    looping: Option<bool>,

    rate: Option<f64>,
    gain: Option<f32>,
    bus: Option<Bus>,
    at: Option<[f32; 3]>,
}

fn speed(value: f64) -> Result<f64> {
    if !(0.22..=4.).contains(&value) {
        return Err("sound rate must be 0.22..4".into());
    }
    Ok((value * 1_000_000.).round() / 1_000_000.)
}
fn name(id: &str) -> bool {
    valid_id(id) && key(id) != 0 && !matches!(id, "constructor" | "prototype" | "__proto__")
}

impl Cursor {
    pub fn playing(&self) -> bool {
        self.status == Status::Playing && !self.frozen
    }
    pub fn ended(&self) -> bool {
        matches!(self.status, Status::Ended | Status::Stopped)
    }
    pub fn snapshot(&self) -> Value {
        let mut row = json!(self);
        row["playing"] = json!(self.playing());
        row["ended"] = json!(self.ended());
        row["paused"] = json!(self.status == Status::Paused || self.frozen && !self.ended());
        row["sourceFraction"] = json!(self.sample_remainder as f64 / FRACTIONS as f64);
        row
    }
    fn packet(&self, action: Action) -> Value {
        json!({"action":action,"cue":self.cue,"cursor":self.snapshot()})
    }
    fn advance(&mut self, tick: u32, frozen: bool) -> Result<Option<Value>> {
        let changed = self.frozen != frozen;
        self.tick = tick;
        // Finish the preceding interval before a freeze/resume transition,
        // exactly as for an explicit pause or resume control at this tick.
        if self.playing() {
            let units = (self.rate * 1_000_000.).round() as u64;
            let phase = u64::from(self.sample_remainder) + u64::from(self.source_rate) * units;
            let step = (phase / u64::from(FRACTIONS)) as u32;
            self.sample_remainder = (phase % u64::from(FRACTIONS)) as u32;
            self.source_sample += step;
            if self.source_sample >= self.frames {
                if self.looping {
                    self.source_sample = self
                        .source_sample
                        .checked_rem(self.frames)
                        .ok_or("empty source")?;
                } else {
                    self.source_sample = self.frames;
                    self.sample_remainder = 0;
                    self.status = Status::Ended;
                }
            }
        }
        self.frozen = frozen;
        if changed && self.status == Status::Playing {
            self.bump()?;
            return Ok(Some(self.packet(if frozen {
                Action::Pause
            } else {
                Action::Resume
            })));
        }
        Ok(None)
    }
    fn bump(&mut self) -> Result<()> {
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or("sound revision exhausted")?;
        Ok(())
    }
    fn control(&mut self, c: Command) -> Result<()> {
        if c.cue.as_ref().is_some_and(|name| name != &self.cue) {
            return Err("cue does not match this sound instance".into());
        }
        if c.looping.is_some() || c.gain.is_some() || c.at.is_some() || c.bus.is_some() {
            return Err("loop, gain, position and bus are play options".into());
        }
        if c.source_sample.is_some() != (c.action == Action::Seek)
            || c.rate.is_some() != (c.action == Action::Rate)
        {
            return Err("seek needs sourceSample and rate needs rate".into());
        }
        match c.action {
            Action::Stop => self.status = Status::Stopped,
            Action::Pause if self.status == Status::Playing => self.status = Status::Paused,
            Action::Resume if self.status == Status::Paused => self.status = Status::Playing,
            Action::Rate if !self.ended() => self.rate = speed(c.rate.unwrap())?,
            Action::Seek if self.status != Status::Stopped => {
                let offset = c.source_sample.unwrap();
                if offset >= self.frames {
                    return Err("seek outside the sound source".into());
                }
                self.source_sample = offset;
                self.sample_remainder = 0;
                if self.status == Status::Ended {
                    self.status = Status::Playing
                }
            }
            _ => return Err("action invalid in this sound state".into()),
        }
        self.bump()
    }
}

impl Transport {
    /// How many more instances can start now.
    pub(crate) fn room(&self) -> usize {
        MAX_VOICES.saturating_sub(self.voices.values().filter(|v| !v.ended()).count())
    }
    pub fn is_empty(&self) -> bool {
        self.voices.is_empty()
    }
    pub fn len(&self) -> usize {
        self.voices.len()
    }
    pub fn get(&self, id: &str) -> Option<&Cursor> {
        self.voices.get(id)
    }
    pub fn token(&self, id: u32) -> Option<&Cursor> {
        self.voices.values().find(|v| key(&v.instance) == id)
    }
    pub fn snapshot(&self) -> Value {
        Value::Object(
            self.voices
                .iter()
                .map(|(id, v)| (id.clone(), v.snapshot()))
                .collect(),
        )
    }
    /// The frame of a streamed level moved. Every sound stays where it is in the world.
    pub(crate) fn shift(&mut self, delta: [f32; 3]) {
        for at in self.voices.values_mut().filter_map(|v| v.at.as_mut()) {
            *at = std::array::from_fn(|i| at[i] + delta[i])
        }
    }
    pub(crate) fn advance(&mut self, tick: u32, frozen: bool) -> Result<Vec<Value>> {
        let mut commands = Vec::new();
        for cursor in self.voices.values_mut() {
            if let Some(packet) = cursor.advance(tick, frozen)? {
                commands.push(packet)
            }
        }
        Ok(commands)
    }
    pub(crate) fn command(&mut self, sources: &Sources, tick: u32, value: Value) -> Result<Value> {
        let input: Command =
            serde_json::from_value(value).map_err(|e| format!("sound instance: {e}"))?;
        let action = input.action;
        if !name(&input.instance) {
            return Err("sound requires a valid instance ID".into());
        }
        if action != Action::Play {
            let row = self
                .voices
                .get_mut(&input.instance)
                .ok_or_else(|| format!("unknown sound instance {}", input.instance))?;
            row.control(input)?;
            return Ok(row.packet(action));
        }
        let cue = input
            .cue
            .filter(|name_| name(name_))
            .ok_or("play requires a cue ID")?;
        let source=sources.0.get(&cue).ok_or_else(||format!("{cue}: tracked play requires an audio graph or a WAV cue with imported source metadata"))?;
        let rate = speed(input.rate.unwrap_or(source.speed))?;
        let gain = input.gain.unwrap_or(1.);
        let source_sample = input.source_sample.unwrap_or(0);
        if source_sample >= source.frames {
            return Err("play outside the sound source".into());
        }
        if !(0.0..=3.).contains(&gain)
            || input
                .at
                .is_some_and(|p| p.into_iter().any(|v| !(-100000.0..=100000.).contains(&v)))
        {
            return Err("invalid sound position or gain".into());
        }
        if self.voices.values().any(|v| {
            v.instance != input.instance && key(&v.instance) == key(&input.instance)
                || v.cue != cue && key(&v.cue) == key(&cue)
        }) {
            return Err("sound instance or cue token collision".into());
        }
        if self.voices.len() >= MAX_VOICES
            && !self.voices.contains_key(&input.instance)
            && let Some(stale) = self
                .voices
                .values()
                .filter(|v| v.ended())
                .min_by_key(|v| v.generation)
                .map(|v| v.instance.clone())
        {
            self.voices.remove(&stale);
        }
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or("sound generation exhausted")?;
        let row = Cursor {
            instance: input.instance,
            cue,
            generation: self.serial,
            revision: 1,
            tick,
            source_sample,
            source_rate: source.rate,
            frames: source.frames,
            sample_remainder: 0,
            rate,
            looping: input.looping.unwrap_or(false),
            gain,
            at: input.at,
            bus: input.bus,
            status: Status::Playing,
            frozen: false,
        };
        let packet = row.packet(Action::Play);
        self.voices.insert(row.instance.clone(), row);
        Ok(packet)
    }
}
