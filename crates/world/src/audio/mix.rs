//! Fixed-rate timeline shared by native and Wasm. Starts, priority steals,
//! listener cuts and gain changes resolve to sample indices.
use super::*;
use dsp::Filter;
use graph::Mode;
use std::sync::Arc;

mod resample;
pub(super) use resample::Reader;
mod schedule;
pub(super) mod spatial;
use acoustics::{BLOCK, Renderer, Rooms, Scene};
use schedule::schedule;
use spatial::{Key, Location};

#[derive(Clone, Debug, Deserialize, Serialize, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Trigger {
    pub id: Option<String>,
    pub cue: String,
    pub tick: Option<u32>,
    pub sample: Option<u64>,
    pub offset_samples: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameter: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f32>,
    pub gain: Option<f32>,
    pub pitch: Option<f32>,
    pub range: Option<f32>,
    pub priority: Option<u8>,
    pub bus: Option<Bus>,
    pub at: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<SourceWindow>,
    /// Metres per second. The source leaves `at` in a straight line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spatial: Option<Emitter>,
    /// Move a playing continuous instance to `at` with a new `velocity`.
    #[serde(rename = "move", skip_serializing_if = "Option::is_none")]
    pub moved: Option<String>,
}

/// An absolute graph source offset, playback rate and exclusive mixer end.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SourceWindow {
    pub source_sample: f64,
    pub rate: f64,
    #[serde(default, rename = "loop")]
    pub looping: bool,
    pub until_sample: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Listener {
    pub sample: Option<u64>,
    pub tick: Option<u32>,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// Optional world up axis before roll. Leave absent to match legacy views.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up: Option<[f32; 3]>,
    pub roll: f32,
    pub cut: bool,
    pub tension: f32,
    pub gains: Gains,
    /// Metres per second for Doppler. Leave absent to derive it from the keys.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub velocity: Option<[f32; 3]>,
}
impl Default for Listener {
    fn default() -> Self {
        Self {
            sample: None,
            tick: None,
            eye: [0., 0., 0.],
            target: [0., 0., -1.],
            up: None,
            roll: 0.,
            cut: false,
            tension: 0.,
            gains: Default::default(),
            velocity: None,
        }
    }
}

/// The offset crops a fully evaluated prefix including delay tails,
/// sidechain ducking and the listener filter.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub samples: u32,
    pub offset: u32,
    pub events: Vec<Trigger>,
    pub listeners: Vec<Listener>,
    pub loops: bool,
    pub loop_origin: u64,
    /// Replayed sample commands before loop_origin. Derived by the host from
    /// the recorded run, and excluded from the public mix request.
    #[serde(skip)]
    pub stream_history: Vec<StreamEvent>,
    pub stem: Option<Bus>,
    /// Measured obstruction per voice, from `Probe` or written by hand.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub acoustics: Vec<Acoustic>,
    /// Where the zones tied to an entity stand, from `RoomTracker` or written
    /// by hand. Each report holds until the next.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<RoomKey>,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            samples: RATE,
            offset: 0,
            events: vec![],
            listeners: vec![],
            loops: true,
            loop_origin: 0,
            stream_history: Vec::new(),
            stem: None,
            acoustics: vec![],
            rooms: vec![],
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    pub id: String,
    pub cue: String,
    pub graph: String,
    pub start: u64,
    pub end: u64,
    pub bus: Bus,
    pub looping: bool,
    pub gain: f32,
    pub pitch: f32,
    pub priority: u8,
    pub at: Option<[f32; 3]>,
    pub range: f32,
    pub initial_pan: f32,
    pub initial_attenuation: f32,
    pub levels: Levels,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spatial: Option<Placed>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Drop {
    pub id: String,
    pub cue: String,
    pub sample: u64,
    pub reason: &'static str,
    pub by: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub rate: u32,
    pub channels: u8,
    pub offset: u32,
    pub samples: u32,
    pub stem: Option<Bus>,
    pub scheduled: usize,
    pub dropped: usize,
    pub max_active: usize,
    pub active_at_end: usize,
    pub first_signal: Option<u32>,
    pub peak: f32,
    pub rms: f32,
    pub clipped: u32,
    pub buses: BTreeMap<Bus, Levels>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverb: Option<Reverb>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continuous: Option<Value>,
    pub voices: Vec<Voice>,
    pub drops: Vec<Drop>,
    pub digest: String,
}
pub struct Mix {
    pub frames: Vec<Vec2>,
    pub report: Report,
}

impl Mix {
    pub fn interleaved(&self) -> &[f32] {
        bytemuck::cast_slice(&self.frames)
    }
    /// Stereo PCM16 with no wall time or metadata in the header.
    pub fn wav(&self) -> Vec<u8> {
        let n = self.frames.len() as u32 * 4;
        let mut bytes = Vec::with_capacity(44 + n as usize);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + n).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&RATE.to_le_bytes());
        bytes.extend_from_slice(&(4 * RATE).to_le_bytes());
        bytes.extend_from_slice(&4u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&n.to_le_bytes());
        for v in self.interleaved() {
            let quantized = (v.clamp(-1., 1.) * 32768.).round() as i16;
            bytes.extend_from_slice(&quantized.to_le_bytes());
        }
        bytes
    }
}

pub(in crate::audio) fn when(sample: Option<u64>, tick: Option<u32>) -> Result<u64> {
    match (sample, tick) {
        (Some(_), Some(_)) => Err("choose either tick or sample".into()),
        (Some(n), _) => Ok(n),
        (_, tick) => u64::from(tick.unwrap_or(0))
            .checked_mul(u64::from(TICK))
            .ok_or_else(|| "audio timestamp overflow".into()),
    }
}
fn point(v: [f32; 3]) -> bool {
    v.into_iter().all(|v| v.abs() <= 100000.)
}
fn lerp(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

impl Trigger {
    /// Check the 3D fields a simulation may attach to any sound.
    pub(super) fn placement(&self) -> Result<()> {
        if self.velocity.is_some_and(|v| !v.iter().all(|x| x.abs() <= 1000.)) {
            return Err("sound velocity exceeds 1000 m/s".into());
        }
        self.spatial.as_ref().map_or(Ok(()), Emitter::validate)
    }
    pub fn stream_event(&self, bank: &Bank) -> Result<Option<StreamEvent>> {
        if self.parameter.is_none()
            && self.value.is_none()
            && self.stop.is_none()
            && self.moved.is_none()
            && !bank.is_continuous(&self.cue)
        {
            return Ok(None);
        }
        if self.offset_samples >= TICK || self.window.is_some() {
            return Err("continuous controls use sample/tick plus offsetSamples 0–799, without finite seek windows".into());
        }
        let sample = when(self.sample, self.tick)?
            .checked_add(u64::from(self.offset_samples))
            .ok_or("continuous clock overflow")?;
        Ok(Some(StreamEvent {
            sample,
            instance: self.instance.clone(),
            cue: (!self.cue.is_empty()).then(|| self.cue.clone()),
            stop: self.stop.clone(),
            parameter: self.parameter.clone(),
            value: self.value,
            gain: self.gain,
            pitch: self.pitch,
            bus: self.bus,
            priority: self.priority,
            listener: None,
            at: self.at,
            range: self.range,
            velocity: self.velocity,
            spatial: self.spatial.clone(),
            moved: self.moved.clone(),
            obstruction: None,
            diffraction: None,
            elapsed: None,
            voice: None,
            rooms: None,
            cut: false,
        }))
    }
}

/// Every start of each continuous sound in one request. A name can start
/// again while the release of its last start still sounds, so a start is
/// told apart by its place among the starts of that name in time order.
pub(in crate::audio) struct Starts {
    numbers: BTreeMap<usize, (String, u32)>,
    samples: BTreeMap<String, Vec<u64>>,
}
impl Starts {
    pub fn new(bank: &Bank, request: &Request) -> Result<Self> {
        let mut order = vec![];
        for (i, e) in request.events.iter().enumerate() {
            if e.moved.is_none() && e.stop.is_none() && e.parameter.is_none() && bank.is_continuous(&e.cue) {
                let sample = when(e.sample, e.tick)?.saturating_add(u64::from(e.offset_samples));
                order.push((sample, i, e.instance.as_ref().unwrap_or(&e.cue)))
            }
        }
        order.sort_by_key(|row| row.0);
        let mut starts = Self { numbers: BTreeMap::new(), samples: BTreeMap::new() };
        for (sample, i, name) in order {
            let list = starts.samples.entry(name.clone()).or_default();
            starts.numbers.insert(i, (name.clone(), list.len() as u32));
            list.push(sample)
        }
        Ok(starts)
    }
    /// Which start of its name event `i` is, when it starts a continuous sound.
    pub fn number(&self, i: usize) -> Option<u32> {
        self.numbers.get(&i).map(|n| n.1)
    }
    pub fn repeats(&self, name: &str) -> bool {
        self.samples.get(name).is_some_and(|s| s.len() > 1)
    }
    fn tag(&self, name: &str, number: u32) -> Option<String> {
        self.repeats(name).then(|| format!("{name}#{number}"))
    }
    /// The stream's own name for the start that event `i` makes.
    fn voice(&self, i: usize) -> Option<String> {
        self.numbers.get(&i).and_then(|(name, n)| self.tag(name, *n))
    }
    /// The start each row measures, refusing two rows of one start at once.
    fn rows(&self, rows: &[Acoustic]) -> Result<Vec<Option<String>>> {
        let mut seen = BTreeSet::new();
        let mut names = vec![];
        for row in rows {
            let sample = when(row.sample, row.tick)?;
            let list = self.samples.get(&row.voice).map(Vec::as_slice).unwrap_or(&[]);
            let start = match row.start {
                Some(n) if n as usize >= list.len() => {
                    return Err(format!("mix.acoustics names start {n} of {}, which starts {} times", row.voice, list.len()));
                }
                Some(n) => Some(n),
                None => list.partition_point(|s| *s <= sample).checked_sub(1).map(|n| n as u32),
            };
            if !seen.insert((row.voice.as_str(), start, sample)) {
                return Err("mix.acoustics repeats a sample for one voice".into());
            }
            names.push(start.and_then(|n| self.tag(&row.voice, n)))
        }
        Ok(names)
    }
}
pub fn render(bank: &mut Bank, request: &Request) -> Result<Mix> {
    let stop = request
        .offset
        .checked_add(request.samples)
        .ok_or("mix clock overflow")?;
    if request.samples == 0 || stop > MAX_SAMPLES {
        return Err(format!(
            "render 1–{MAX_SAMPLES} sample frames including the optional offset"
        ));
    }
    if request.loop_origin > u64::from(crate::MAX_PLAY_TICKS) * u64::from(TICK) {
        return Err("loopOrigin exceeds the simulation clock".into());
    }
    bank.require_zone_irs()?;
    let keys = Key::keys(&request.listeners, &bank.routing.zones)?;
    let mut room = (!bank.routing.zones.is_empty()).then(|| zone::Return::new(&bank.routing.zones));
    let mut scene = Scene::new(&bank.routing);
    let mut track = follow::Track::new(&bank.routing.zones, &request.rooms)?;
    let mut rooms = scene.as_ref().and_then(Rooms::new);
    if scene.is_none() && !request.acoustics.is_empty() {
        return Err("mix.acoustics requires graphMix.spatial".into());
    }
    if request.events.len() > MAX_EVENTS {
        return Err(format!("at most {MAX_EVENTS} commands per mix"));
    }
    let mut live = vec![];
    let mut finite = request.clone();
    finite.events.clear();
    let starts = Starts::new(bank, request)?;
    let measured = starts.rows(&request.acoustics)?;
    for (i, row) in request.events.iter().enumerate() {
        if let Some(mut command) = row.stream_event(bank)? {
            command.voice = starts.voice(i);
            if command.sample >= stop.into() {
                return Err("continuous command starts beyond mix range".into());
            }
            live.push(command)
        } else {
            finite.events.push(row.clone())
        }
    }
    let (mut jobs, drops) = schedule(bank, &finite, stop, scene.as_ref(), &keys)?;
    // Rows that name no finite voice belong to a continuous instance.
    for (row, voice) in request.acoustics.iter().zip(measured) {
        if bank.has_streams() && !jobs.iter().any(|j| j.voice.id == row.voice) {
            live.push(StreamEvent {
                sample: when(row.sample, row.tick)?,
                instance: voice.is_none().then(|| row.voice.clone()),
                voice,
                obstruction: Some(row.row()?),
                diffraction: row.diffraction,
                ..Default::default()
            })
        }
    }
    live.sort_by_key(|e| e.sample);
    let mut dsp = if !live.is_empty() || !request.stream_history.is_empty() {
        let mut stream = Stream::new(bank);
        if !request.stream_history.is_empty() {
            stream.preroll(&request.stream_history, request.loop_origin)?;
            for e in &mut live {
                e.sample = e
                    .sample
                    .checked_add(request.loop_origin)
                    .ok_or("continuous clock overflow")?;
            }
        }
        stream.schedule(&live)?;
        Some(stream)
    } else {
        None
    };
    let mut channels = [Meter::default(); 5];
    let mut master = Meter::default();
    let mut data = Vec::with_capacity(request.samples as usize);
    let mut active = Vec::<usize>::with_capacity(bank.routing.voices);
    let (mut next, mut key, mut max_active) = (0, 0, 0);
    let mut first_signal = None;
    let mut duck = 1.;
    // Beds follow the tension of the latest key as slowly as in play.
    let mut tension = keys[0].tension;
    let swell = 1. / (1. + HZ * 0.31);
    let mut i = 0;
    while i < stop {
        let now = u64::from(i);
        while key + 1 < keys.len() && keys[key + 1].sample <= now {
            key += 1
        }
        let left = &keys[key];
        let right = keys.get(key + 1).unwrap_or(left);
        active.retain(|&j| jobs[j].voice.end > now);
        while next < jobs.len() && jobs[next].voice.start <= now {
            if jobs[next].voice.end > now {
                active.push(next);
                if let (Some(_), Some(scene), Some(r)) = (&track, &scene, &mut jobs[next].spatial) {
                    r.enter(scene)
                }
            }
            next += 1;
        }
        max_active = max_active.max(active.len());
        // The active set, listener segment and ducking target are constant
        // through this interval. No sorting or allocation in the sample loop.
        let mut end = stop;
        if key + 1 < keys.len() {
            end = end.min(right.sample.min(u64::from(stop)) as u32)
        }
        if let Some(future) = jobs.get(next) {
            end = end.min(future.voice.start.min(u64::from(stop)) as u32)
        }
        for &j in &active {
            end = end.min(jobs[j].voice.end.min(u64::from(stop)) as u32);
            jobs[j].orient(left, right);
        }
        let ducking = active.iter().any(|&j| jobs[j].duck);
        let target = if ducking { bank.routing.duck } else { 1. };
        let speed = 1. / (1. + HZ * if ducking { 0.036 } else { 0.285 });
        let span = right.sample.saturating_sub(left.sample);
        let reciprocal = if right.cut || span == 0 {
            0.
        } else {
            1. / span as f32
        };
        let gains = bank.routing.gains;
        while i < end {
            let now = u64::from(i);
            let metered = i >= request.offset;
            let a = now.saturating_sub(left.sample) as f32 * reciprocal;
            tension += (left.tension - tension) * swell;
            // Voices of the 3D renderer bring their own room. They join the
            // buses after the listener's send so they are not sent twice.
            let mut placed = [Vec2::ZERO; 5];
            if let Some(track) = &mut track
                && track.advance(&bank.routing.zones, now, |at| Key::ahead(&keys, now, at).eye)
                && let Some(scene) = &mut scene
            {
                *scene = scene.with(&track.places);
                if let Some(rooms) = &mut rooms {
                    rooms.enter(scene)
                }
                if let Some(stream) = &mut dsp {
                    stream.enter(scene)
                }
                for &j in &active {
                    if let Some(r) = &mut jobs[j].spatial {
                        r.enter(scene)
                    }
                }
            }
            if let Some(rooms) = &mut rooms
                && (i == 0 || i % BLOCK == 0)
            {
                let next = u64::from((i / BLOCK + 1) * BLOCK);
                let head = if track.is_some() { Key::ahead(&keys, now, next) } else { Key::at(&keys, next) };
                rooms.retarget(&head, (next - now) as u32);
            }
            let mut buses = if let Some(stream) = &mut dsp {
                if now == left.sample {
                    stream.listener(*left, keys.get(key + 1));
                }
                stream.frame_into(rooms.as_mut(), &mut placed)?
            } else {
                [Vec2::ZERO; 5]
            };
            for &j in &active {
                let job = &mut jobs[j];
                let lane = if job.placed() { &mut placed } else { &mut buses };
                lane[job.voice.bus as usize] += job.mix(i, a, tension, metered, &keys, rooms.as_mut())
            }
            if let Some(rooms) = &mut rooms {
                rooms.frame(&mut placed)
            }
            duck += (target - duck) * speed;
            if metered || room.is_some() || scene.is_some() {
                buses[Bus::Music as usize] *= duck;
                placed[Bus::Music as usize] *= duck;
                for bus in Bus::ALL {
                    let level = gains.at(bus) * lerp(left.gains.at(bus), right.gains.at(bus), a);
                    buses[bus as usize] *= level;
                    placed[bus as usize] *= level;
                }
                if let Some(room) = &mut room {
                    let mut zone_sends = [0.0f32; zone::MAX_ZONES];
                    for z in 0..bank.routing.zones.len() {
                        zone_sends[z] = lerp(left.zone_sends[z], right.zone_sends[z], a);
                    }
                    let mut send = lerp(left.send, right.send, a);
                    if let Some(track) = &track {
                        track.join(&bank.routing.zones, &mut zone_sends, &mut send)
                    }
                    room.process(
                        i,
                        request.offset,
                        &mut buses,
                        send,
                        &zone_sends[..bank.routing.zones.len()],
                    );
                }
                if scene.is_some() {
                    for bus in Bus::ALL {
                        buses[bus as usize] += placed[bus as usize]
                    }
                }
            }
            if metered {
                let mut stereo = Vec2::ZERO;
                for bus in Bus::ALL {
                    let k = bus as usize;
                    let v = buses[k];
                    channels[k].measure(v);
                    if request.stem.is_none_or(|stem| stem == bus) {
                        stereo += v
                    }
                }
                stereo *= gains.master * lerp(left.gains.master, right.gains.master, a);
                if !stereo.is_finite() {
                    return Err(format!("non-finite mix at sample {i}"));
                }
                if first_signal.is_none() && stereo.abs().max_element() > 1e-7 {
                    first_signal = Some(i)
                }
                master.measure(stereo);
                data.push(stereo)
            }
            i += 1;
        }
    }
    let levels = master.read();
    let voices = jobs
        .into_iter()
        .map(|mut j| {
            j.voice.levels = j.meter.read();
            j.voice.spatial = j.spatial.take().map(|r| r.placed);
            j.voice
        })
        .collect::<Vec<_>>();
    let report = Report {
        rate: RATE,
        channels: 2,
        offset: request.offset,
        samples: request.samples,
        stem: request.stem,
        scheduled: voices.len(),
        dropped: drops.len(),
        reverb: room.map(|v| v.levels),
        continuous: dsp.map(|s| s.report()),
        max_active,
        active_at_end: voices
            .iter()
            .filter(|v| v.end > u64::from(stop) || v.looping && v.end == u64::from(stop))
            .count(),
        peak: levels.peak,
        rms: levels.rms,
        clipped: levels.clipped,
        first_signal,
        buses: Bus::ALL
            .into_iter()
            .map(|b| (b, channels[b as usize].read()))
            .collect(),
        voices,
        drops,
        digest: crate::digest(bytemuck::cast_slice(&data)),
    };
    Ok(Mix {
        frames: data,
        report,
    })
}

#[cfg(test)]
mod continuous_tests {
    use super::*;
    #[test]
    fn offset_render_advances_history_before_crop_and_stems_match() {
        let audio = json!({"parameters":{"bend":{"default":0.0,"min":0,"max":1,"smoothMs":8}},"graphs":{"effect":{"continuous":true,"nodes":[
           {"type":"oscillator","id":"tone","hz":{"parameter":"bend","scale":400,"bias":120}},
           {"type":"delay","id":"tail","input":"tone","seconds":0.02}
        ]}}});
        let mut bank = Bank::compile(&audio).unwrap();
        let mut request: Request = serde_json::from_value(json!({
          "samples":8000,
          "events":[
            {"tick":0,"offsetSamples":3,"cue":"effect","instance":"high","bus":"music"},
            {"tick":3,"parameter":"bend","value":0.87,"offsetSamples":271},
            {"tick":6,"stop":"high","offsetSamples":200}
          ]
        }))
        .unwrap();
        let master = render(&mut bank, &request).unwrap();
        request.offset = 3504;
        request.samples -= request.offset;
        request.stem = Some(Bus::Music);
        let stem = render(&mut bank, &request).unwrap();
        assert_eq!(&master.frames[3504..], stem.frames.as_slice());
        assert!(master.report.rms > 0.01);
        assert!(master.frames[5120..].iter().all(|f| f == &Vec2::ZERO));
        assert_eq!(
            master.report.continuous.as_ref().unwrap()["active"],
            json!([])
        );

        // Reconstruct starts and automation from the replay before the requested
        // origin. Position in source samples, feedback and fade must all match.
        request.loop_origin = u64::from(request.offset);
        request.offset = 0;
        let mut tail = request.events.pop().unwrap();
        tail.sample = Some(5000 - request.loop_origin);
        tail.tick = None;
        tail.offset_samples = 0;
        request.stream_history = request
            .events
            .drain(..)
            .map(|e| e.stream_event(&bank).unwrap().unwrap())
            .collect();
        request.events.push(tail);
        let cropped = render(&mut bank, &request).unwrap();
        assert_eq!(cropped.frames, stem.frames);
    }

    #[test]
    fn mix_and_resampled_loops_operate_past_u32_sample_boundary() {
        // 6,000,000 ticks (~27.78 hours) -> 4,800,000,000 samples (> u32::MAX = 4,294,967,295).
        let long_tick: u32 = 6_000_000;
        assert!(long_tick <= crate::MAX_PLAY_TICKS);
        let loop_origin: u64 = u64::from(long_tick) * u64::from(TICK);
        assert!(loop_origin > u64::from(u32::MAX));

        let audio = json!({
            "graphs": {
                "bed_exact": {"duration": 0.25, "nodes": [{"type": "oscillator", "id": "o", "hz": 220}]},
                "bed_pitched": {"duration": 0.25, "nodes": [{"type": "oscillator", "id": "o", "hz": 220}]},
                "drone": {"continuous": true, "nodes": [{"type": "oscillator", "id": "o", "hz": 110}]}
            },
            "music": {"graph": "bed_exact", "gain": 0.4},
            "ambient": [{"graph": "bed_pitched", "pitch": 1.25, "gain": 0.3}]
        });
        let mut bank = Bank::compile(&audio).unwrap();
        let mut request: Request = serde_json::from_value(json!({
            "samples": 2400,
            "loopOrigin": loop_origin,
            "events": [
                {"tick": 1, "cue": "drone", "instance": "d", "bus": "effects"},
                {"tick": 2, "stop": "d"}
            ]
        }))
        .unwrap();
        // Preroll a historical continuous stream event right before loop_origin (> u32::MAX).
        let pre: Trigger = serde_json::from_value(json!({
            "sample": loop_origin - 1600,
            "cue": "drone",
            "instance": "hist",
            "bus": "ambient"
        }))
        .unwrap();
        request.stream_history.push(pre.stream_event(&bank).unwrap().unwrap());
        let mix = render(&mut bank, &request).unwrap();
        assert_eq!(mix.frames.len(), 2400);
        assert!(mix.report.rms > 0.05 && mix.report.peak.is_finite());
        // Verify exact period equivalence for an integer-period multiple past u32::MAX.
        let mut zero_req = request.clone();
        zero_req.loop_origin = 0;
        zero_req.stream_history.clear();
        zero_req.events.clear();
        let ref_mix = render(&mut bank, &zero_req).unwrap();
        let period_samples: u64 = 12_000; // 0.25 s at 48 kHz
        // Pick a multiple of 4 * 12,000 above u32::MAX so both pitch=1.0 and pitch=1.25 align exactly.
        let aligned_origin = ((u64::from(u32::MAX) / (period_samples * 4)) + 2) * period_samples * 4;
        assert!(aligned_origin > u64::from(u32::MAX));
        zero_req.loop_origin = aligned_origin;
        let shifted = render(&mut bank, &zero_req).unwrap();
        for (a, b) in ref_mix.frames.iter().zip(&shifted.frames) {
            assert!((*a - *b).length() < 1e-4, "drift past u32::MAX: {a:?} vs {b:?}");
        }
    }
}
