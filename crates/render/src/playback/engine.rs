//! The output graph the page builds from Web Audio nodes, as one software
//! mixer: voices into five buses, music ducking, room sends, master gain and
//! the limiter. It runs at the rate of the first device, on a thread of its own.
//! Nothing here feeds the simulation.
use super::desk::{Command, Knob, Report, StreamState, VoiceState};
use super::dsp::{Biquad, Convolver, Limiter, Param, normalization, pan};
use super::streamed::Playhead;
use crate::audio::SoundBank;
use std::{collections::VecDeque, f32::consts::TAU, sync::Arc};

pub const BUSES: [&str; 5] = ["music", "ambient", "effects", "dialogue", "ui"];
pub const MUSIC: usize = 0;
pub const EFFECTS: usize = 2;
/// The engine's sound graphs render at this rate.
pub const SOURCE_RATE: f64 = 48000.;
/// Maximum queued stream events in live playback.
pub const LIVE_QUEUE_CAPACITY: usize = 65_536;
/// Maximum queued stream events in deterministic offline rendering.
pub const OFFLINE_QUEUE_CAPACITY: usize = 1_048_576;
const QUANTUM: usize = 128;

/// Decoded PCM, interleaved, at its own rate.
pub struct Clip {
    pub channels: usize,
    pub rate: f64,
    pub frames: usize,
    pub data: Vec<f32>,
}
impl Clip {
    pub fn duration(&self) -> f64 {
        self.frames as f64 / self.rate
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Wave {
    Sine,
    Triangle,
    Sawtooth,
    Square,
}
impl Wave {
    pub fn named(name: &str) -> Self {
        match name {
            "triangle" => Self::Triangle,
            "sawtooth" => Self::Sawtooth,
            "square" => Self::Square,
            _ => Self::Sine,
        }
    }
    #[inline]
    fn at(self, phase: f32) -> f32 {
        match self {
            Self::Sine => (phase * TAU).sin(),
            Self::Triangle => 1. - 4. * ((phase + 0.25).fract() - 0.5).abs(),
            Self::Sawtooth => 2. * (phase + 0.5).fract() - 1.,
            Self::Square => {
                if phase < 0.5 {
                    1.
                } else {
                    -1.
                }
            }
        }
    }
}

/// Rise linearly to a peak, then decay toward silence.
pub struct Envelope {
    pub attack: f64,
    pub peak: f32,
    pub decay: f64,
}
pub enum Generator {
    Clip {
        clip: Arc<Clip>,
        /// Position in source frames.
        position: f64,
        /// Source frames per second of output, before the device rate.
        pitch: f64,
        looping: bool,
    },
    /// Cooked ADPCM or FLAC decoded as a file cue, tracked voice or looping bed plays.
    Stream {
        playhead: Playhead,
        /// Position in source frames.
        position: f64,
        pitch: f64,
        looping: bool,
    },
    Tone {
        wave: Wave,
        phase: f32,
    },
    Noise {
        position: usize,
        filter: Biquad,
        q: f32,
    },
}
/// One scheduled sound inside a voice.
pub struct Source {
    pub generator: Generator,
    pub start: u64,
    pub stop: Option<u64>,
    /// Start and end frequency of a sweep that takes `sweep` seconds.
    pub hz: (f32, f32),
    pub sweep: f64,
    pub envelope: Option<Envelope>,
    /// A fixed level and slow frequency wobble for texture beds.
    pub level: f32,
    pub wobble: Option<(f32, f32)>,
    pub pan: f32,
    /// It belongs to a place in time. When it comes late, the start is skipped.
    pub follows: bool,
    done: bool,
}
impl Source {
    pub fn new(generator: Generator, start: u64) -> Self {
        Self {
            generator,
            start,
            stop: None,
            hz: (440., 440.),
            sweep: 0.,
            envelope: None,
            level: 1.,
            wobble: None,
            pan: 0.,
            follows: false,
            done: false,
        }
    }
}

pub struct Placement {
    pub pan: Param,
    pub cutoff: Param,
    filter: Biquad,
}
impl Placement {
    pub fn new(pan: f32, cutoff: f32) -> Self {
        Self {
            pan: Param::new(pan),
            cutoff: Param::new(cutoff),
            filter: Biquad::default(),
        }
    }
}
pub struct Voice {
    pub id: u64,
    pub bus: usize,
    pub gain: Param,
    pub placement: Option<Placement>,
    pub sources: Vec<Source>,
}

/// The engine's continuous graphs: one Rust sound bank for all five buses,
/// rendered at 48 kHz and resampled linearly to the device.
pub struct Stream {
    bank: SoundBank,
    /// Samples in each source frame: five stereo lanes, and under
    /// graphMix.spatial five more for the 3D voices and zone returns.
    width: usize,
    ratio: f64,
    phase: f64,
    carry: Vec<f32>,
    /// Source frames rendered so far.
    pub cursor: u64,
    /// The bank's sample zero on the device clock, in source frames.
    pub origin: u64,
    pending: Vec<serde_json::Value>,
    /// True during deterministic offline rendering (raises queue ceiling to `OFFLINE_QUEUE_CAPACITY`).
    pub offline: bool,
    pub late: u64,
    pub error: Option<String>,
}
impl Stream {
    pub fn new(bank: SoundBank, device_rate: f64, wide: bool) -> Self {
        Self {
            bank,
            width: if wide { 20 } else { 10 },
            ratio: SOURCE_RATE / device_rate,
            phase: 0.,
            carry: vec![],
            cursor: 0,
            origin: 0,
            pending: vec![],
            offline: false,
            late: 0,
            error: None,
        }
    }
    /// Whether the bank returns the five lanes of graphMix.spatial too.
    pub fn wide(&self) -> bool {
        self.width == 20
    }
    /// Start a fresh transport whose sample zero is the given device frame.
    pub fn reset(&mut self, device_frame: u64) {
        self.bank.reset_stream();
        self.pending.clear();
        self.carry.clear();
        self.phase = 0.;
        self.cursor = 0;
        self.origin = (device_frame as f64 * self.ratio).round() as u64;
    }
    pub fn inspect(&self) -> String {
        self.bank.stream_inspect()
    }
    /// Move every queued command later by one amount so the earliest is
    /// not before `soon`, on the device clock in source frames.
    pub fn shift(&mut self, soon: u64) {
        let Some(earliest) = self.pending.iter().filter_map(|r| r["sample"].as_u64()).min() else {
            return;
        };
        let shift = soon.saturating_sub(earliest);
        for row in &mut self.pending {
            if let Some(sample) = row["sample"].as_u64() {
                row["sample"] = (sample + shift).into();
            }
        }
    }
    /// Maximum pending rows accepted before reporting a stream queue overflow.
    pub fn queue_capacity(&self) -> usize {
        if self.offline { OFFLINE_QUEUE_CAPACITY } else { LIVE_QUEUE_CAPACITY }
    }
    /// `sample` in each row is on the bank's 48 kHz clock.
    pub fn queue(&mut self, row: serde_json::Value) {
        if self.pending.len() >= self.queue_capacity() {
            self.error = Some("Stream queue overflow".into());
        } else {
            self.pending.push(row);
        }
    }
    fn render(&mut self, buses: &mut [[Vec<f32>; 2]; 5], placed: &mut [[Vec<f32>; 2]; 5], count: usize) {
        if self.error.is_some() {
            return;
        }
        let next = self.phase + count as f64 * self.ratio;
        let consumed = next.floor() as usize;
        let need = if self.ratio == 1. { count } else { consumed.max((next - self.ratio).floor() as usize + 2) };
        let width = self.width;
        let prior = self.carry.len() / width;
        let n = need.saturating_sub(prior);
        let mut events = String::new();
        if !self.pending.is_empty() {
            for item in &mut self.pending {
                // Commands arrive on the device clock. A late one plays now.
                let sample = item["sample"].as_u64().unwrap_or(0).saturating_sub(self.origin);
                if sample < self.cursor {
                    self.late += 1;
                }
                item["sample"] = sample.max(self.cursor).into();
            }
            events = serde_json::Value::Array(std::mem::take(&mut self.pending)).to_string();
        }
        let mut buffer = std::mem::take(&mut self.carry);
        let mut events = Some(events);
        let mut left = n;
        while left > 0 {
            let part = left.min(4096);
            match self.bank.stream_buses(&events.take().unwrap_or_default(), part) {
                Ok(pcm) if pcm.len() == part * width => buffer.extend_from_slice(&pcm),
                Ok(_) => {
                    self.error = Some("Stream lanes do not match the sound bank".into());
                    return;
                }
                Err(e) => {
                    self.error = Some(super::fault(e));
                    return;
                }
            }
            left -= part;
        }
        self.cursor += n as u64;
        for i in 0..count {
            let x = self.phase + i as f64 * self.ratio;
            let j = x.floor() as usize;
            let t = (x - j as f64) as f32;
            for k in 0..width {
                let a = buffer[j * width + k];
                let b = buffer.get((j + 1) * width + k).copied().unwrap_or(a);
                let lane = if k < 10 { &mut buses[k >> 1] } else { &mut placed[(k - 10) >> 1] };
                lane[k & 1][i] += a + t * (b - a);
            }
        }
        buffer.drain(..(consumed * width).min(buffer.len()));
        self.carry = buffer;
        self.phase = next - consumed as f64;
    }
}

pub struct Engine {
    pub rate: f64,
    /// Device frames rendered since the output opened.
    pub frame: u64,
    pub voices: Vec<Voice>,
    pub bus: [Param; 5],
    pub master: Param,
    pub duck: Param,
    /// Fixed sends into the page's small room, for effects and music.
    pub wet: [f32; 2],
    room: Convolver,
    /// The listener-controlled send into the engine's zone room.
    pub zone_send: Param,
    zone: Option<Convolver>,
    limiter: Limiter,
    /// When true, skip the interactive look-ahead limiter (used by offline WAV mixing).
    pub bypass_limiter: bool,
    pub stream: Option<Stream>,
    noise: Vec<f32>,
    ready: VecDeque<[f32; 2]>,
    scratch: [Vec<f32>; 2],
    lanes: [[Vec<f32>; 2]; 5],
    /// The stream's 3D voices and zone returns by bus. They carry their own
    /// reverb, so they take each bus's level and skip both room sends.
    placed: [[Vec<f32>; 2]; 5],
    pub peak: f32,
    /// Largest output sample since the engine was created.
    pub loudest: f32,
    /// Channels over full scale after device limiting.
    pub clipped: u64,
    pub callbacks: u64,
    /// Voices that have come to their end since someone last took these.
    pub ended: Vec<u64>,
    /// Voices that came after their time.
    late: u64,
}

impl Engine {
    pub(super) fn clear_output(&mut self) {
        self.ready.clear();
        self.limiter = Limiter::new(self.rate as f32);
        self.room.clear();
        if let Some(zone) = &mut self.zone {
            zone.clear();
        }
    }
    pub fn new(rate: f64, reverb: f32) -> Self {
        // The same generator and decay as the page, so both rooms share a response.
        let length = Self::noise_frames(rate);
        let mut seed = 0x7ab7u32;
        let noise: Vec<f32> = (0..length)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (seed as f64 / 2147483648. - 1.) as f32
            })
            .collect();
        let frames = (1.62 * rate).floor() as usize;
        let mut impulse = vec![0f32; frames * 2];
        for channel in 0..2 {
            for j in (0.019 * rate).floor() as usize..frames {
                impulse[j * 2 + channel] =
                    noise[j + channel * frames] * (1. - j as f32 / frames as f32).powf(3.7);
            }
        }
        let scale = normalization(&impulse, 2, rate as f32);
        let buffer = || [vec![0.; QUANTUM], vec![0.; QUANTUM]];
        Self {
            rate,
            frame: 0,
            voices: vec![],
            bus: std::array::from_fn(|_| Param::new(1.)),
            master: Param::new(0.),
            duck: Param::new(1.),
            wet: [reverb, reverb * 0.7],
            room: Convolver::new(&impulse, 2, scale),
            zone_send: Param::new(0.),
            zone: None,
            limiter: Limiter::new(rate as f32),
            bypass_limiter: false,
            stream: None,
            noise,
            ready: VecDeque::new(),
            scratch: buffer(),
            lanes: std::array::from_fn(|_| buffer()),
            placed: std::array::from_fn(|_| buffer()),
            peak: 0.,
            loudest: 0.,
            clipped: 0,
            callbacks: 0,
            ended: vec![],
            late: 0,
        }
    }
    pub fn noise_frames(rate: f64) -> usize {
        (3.77 * rate).floor() as usize
    }
    pub fn apply(&mut self, command: Command) {
        match command {
            Command::Turn(knob, at, turn) => {
                let param = match knob {
                    Knob::Master => Some(&mut self.master),
                    Knob::Bus(i) => Some(&mut self.bus[i]),
                    Knob::Duck => Some(&mut self.duck),
                    Knob::Zone => Some(&mut self.zone_send),
                    Knob::Gain(id) | Knob::Pan(id) | Knob::Cutoff(id) => {
                        self.voices.iter_mut().find(|v| v.id == id).and_then(|v| match (knob, &mut v.placement) {
                            (Knob::Pan(_), Some(p)) => Some(&mut p.pan),
                            (Knob::Cutoff(_), Some(p)) => Some(&mut p.cutoff),
                            (Knob::Gain(_), _) => Some(&mut v.gain),
                            _ => None,
                        })
                    }
                };
                if let Some(param) = param {
                    param.turn(at, turn);
                }
            }
            Command::Voice(voice) => self.start(voice),
            Command::Release(id, at) => {
                let from = self.frame.max(at);
                let stop = from + (0.084 * self.rate).round() as u64;
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
                    v.gain.cancel(from);
                    v.gain.approach(0., from, 0.018);
                    for s in &mut v.sources {
                        s.stop = Some(s.stop.map_or(stop, |old| old.min(stop)));
                    }
                }
            }
            Command::Remove(id) => self.voices.retain(|v| v.id != id),
            Command::Install(stream, zone) => {
                self.stream = stream.map(|s| *s);
                if let Some(stream) = &mut self.stream {
                    stream.reset(self.frame);
                }
                self.zone = zone.map(|z| *z);
            }
            Command::ResetStream => {
                if let Some(stream) = &mut self.stream {
                    stream.reset(self.frame);
                }
            }
            Command::Row(row) => {
                if let Some(stream) = &mut self.stream {
                    stream.queue(row);
                }
            }
            Command::ShiftRows(soon) => {
                if let Some(stream) = &mut self.stream {
                    stream.shift(soon);
                }
            }
            // Only for the frames on their way.
            Command::Cut => {}
            Command::Offline => {
                self.bypass_limiter = true;
                if let Some(stream) = &mut self.stream {
                    stream.offline = true;
                }
            }
        }
    }
    /// A voice that the game sent too late starts now and keeps its length. A
    /// loop or a sound that follows the game goes on where it should be.
    fn start(&mut self, mut voice: Voice) {
        let first = voice.sources.iter().map(|s| s.start).min().unwrap_or(self.frame);
        let late = self.frame.saturating_sub(first);
        if late > 0 {
            self.late += 1;
            for s in &mut voice.sources {
                if s.follows {
                    let missed = self.frame.saturating_sub(s.start) as f64 / self.rate;
                    match &mut s.generator {
                        Generator::Clip { clip, position, pitch, .. } => *position += missed * *pitch * clip.rate,
                        Generator::Stream { playhead, position, pitch, .. } => *position += missed * *pitch * playhead.stream.rate,
                        _ => {}
                    }
                    continue;
                }
                s.start += late;
                s.stop = s.stop.map(|stop| stop + late);
            }
        }
        self.voices.push(voice);
    }
    pub fn report(&self) -> Report {
        Report {
            peak: self.peak,
            loudest: self.loudest,
            clipped: self.clipped,
            reduction: self.limiter.reduction,
            callbacks: self.callbacks,
            master: self.master.value,
            buses: std::array::from_fn(|i| self.bus[i].value),
            zone: self.zone_send.value,
            late: self.late,
            voices: self
                .voices
                .iter()
                .map(|v| VoiceState { id: v.id, gain: v.gain.value, pan: v.placement.as_ref().map(|p| p.pan.value), layers: v.sources.len() })
                .collect(),
            stream: self.stream.as_ref().map(|s| StreamState { error: s.error.clone(), state: s.inspect(), late: s.late, cursor: s.cursor }),
        }
    }
    /// A 48 kHz true-stereo response, scaled in time to this device with
    /// its area preserved. Used unnormalized, as the page does.
    pub fn zone(rate: f64, impulse: &[f32]) -> Convolver {
        let scale = rate / SOURCE_RATE;
        let frames = impulse.len() / 4;
        let length = (frames as f64 * scale).ceil() as usize;
        let mut response = vec![0f32; length * 4];
        for i in 0..frames {
            let x = i as f64 * scale;
            let (k, u) = (x.floor() as usize, x.fract() as f32);
            for c in 0..4 {
                let value = impulse[4 * i + c];
                response[k * 4 + c] += value * (1. - u);
                if k + 1 < length {
                    response[(k + 1) * 4 + c] += value * u;
                }
            }
        }
        Convolver::new(&response, 4, 1.)
    }
    fn voice(&mut self, voice: &mut Voice, count: usize) {
        let (rate, start) = (self.rate, self.frame);
        let [left, right] = &mut self.scratch;
        left[..count].fill(0.);
        right[..count].fill(0.);
        for source in &mut voice.sources {
            if source.done || source.start >= start + count as u64 {
                continue;
            }
            for i in 0..count {
                let frame = start + i as u64;
                if frame < source.start {
                    continue;
                }
                if source.stop.is_some_and(|stop| frame >= stop) {
                    source.done = true;
                    break;
                }
                let age = (frame - source.start) as f64 / rate;
                let mut hz = if source.sweep > 0. && source.hz.0 != source.hz.1 {
                    let u = (age / source.sweep).min(1.) as f32;
                    source.hz.0 * (source.hz.1 / source.hz.0).powf(u)
                } else {
                    source.hz.0
                };
                if let Some((speed, depth)) = source.wobble {
                    hz += source.hz.0 * depth * (age as f32 * speed * TAU).sin();
                }
                let (mut l, mut r) = match &mut source.generator {
                    Generator::Clip { clip, position, pitch, looping } => {
                        let frames = clip.frames as f64;
                        if *position >= frames {
                            if !*looping {
                                source.done = true;
                                break;
                            }
                            *position %= frames;
                        }
                        let j = position.floor() as usize;
                        let t = (*position - j as f64) as f32;
                        let k = if j + 1 < clip.frames { j + 1 } else if *looping { 0 } else { j };
                        let sample = |c: usize| {
                            let (a, b) = (clip.data[j * clip.channels + c], clip.data[k * clip.channels + c]);
                            a + t * (b - a)
                        };
                        *position += *pitch * clip.rate / rate;
                        if clip.channels == 1 { (sample(0), sample(0)) } else { (sample(0), sample(1)) }
                    }
                    Generator::Stream { playhead, position, pitch, looping } => {
                        let (frames, source_rate) = (playhead.stream.frames, playhead.stream.rate);
                        if *position >= frames as f64 {
                            if !*looping {
                                source.done = true;
                                break;
                            }
                            *position %= frames as f64;
                        }
                        let j = position.floor() as usize;
                        let t = (*position - j as f64) as f32;
                        let a = playhead.at(j);
                        let b = playhead.at(if j + 1 < frames { j + 1 } else if *looping { 0 } else { j });
                        *position += *pitch * source_rate / rate;
                        (a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1]))
                    }
                    Generator::Tone { wave, phase } => {
                        let v = wave.at(*phase);
                        *phase = (*phase + hz / rate as f32).fract();
                        (v, v)
                    }
                    Generator::Noise { position, filter, q } => {
                        if i % 16 == 0 || frame == source.start {
                            filter.bandpass(hz, *q, rate as f32);
                        }
                        let v = filter.run(0, self.noise[*position]);
                        *position = (*position + 1) % self.noise.len();
                        (v, v)
                    }
                };
                let mut level = source.level;
                if let Some(e) = &source.envelope {
                    level *= if age < e.attack {
                        e.peak * (age / e.attack) as f32
                    } else {
                        e.peak * (-(age - e.attack) / e.decay).exp() as f32
                    };
                }
                l *= level;
                r *= level;
                if source.pan != 0. {
                    (l, r) = pan(l, r, source.pan);
                }
                left[i] += l;
                right[i] += r;
            }
        }
        voice.sources.retain(|s| !s.done);
        let [out_l, out_r] = &mut self.lanes[voice.bus];
        for i in 0..count {
            let frame = start + i as u64;
            let gain = voice.gain.tick(frame, rate as f32);
            let (mut l, mut r) = (left[i] * gain, right[i] * gain);
            if let Some(p) = &mut voice.placement {
                let cutoff = p.cutoff.tick(frame, rate as f32);
                if i % 16 == 0 {
                    p.filter.lowpass(cutoff, rate as f32);
                }
                l = p.filter.run(0, l);
                r = p.filter.run(1, r);
                (l, r) = pan(l, r, p.pan.tick(frame, rate as f32));
            }
            out_l[i] += l;
            out_r[i] += r;
        }
    }
    fn sources(&mut self) {
        let n = QUANTUM;
        for lane in self.lanes.iter_mut().chain(&mut self.placed) {
            lane[0].fill(0.);
            lane[1].fill(0.);
        }
        if let Some(mut stream) = self.stream.take() {
            stream.render(&mut self.lanes, &mut self.placed, n);
            self.stream = Some(stream);
        }
        let mut voices = std::mem::take(&mut self.voices);
        for voice in &mut voices {
            self.voice(voice, n);
        }
        // A voice lives until its last source has finished.
        let ended = &mut self.ended;
        voices.retain(|v| {
            if v.sources.is_empty() {
                ended.push(v.id);
            }
            !v.sources.is_empty()
        });
        voices.append(&mut self.voices);
        self.voices = voices;
    }
    fn quantum(&mut self, mut guest: Option<&mut Engine>) {
        let n = QUANTUM;
        let rate = self.rate as f32;
        self.sources();
        // A preview owns its sources and stream clock only. Join them before
        // sends, faders, placement, ducking and the one device limiter.
        if let Some(other) = guest.as_deref_mut() {
            other.sources();
            for (dst, src) in self.lanes.iter_mut().chain(&mut self.placed)
                .zip(other.lanes.iter().chain(&other.placed))
            {
                for ch in 0..2 {
                    for (x, y) in dst[ch].iter_mut().zip(&src[ch]) {
                        *x += *y;
                    }
                }
            }
        }
        let (mut room_l, mut room_r) = (vec![0f32; n], vec![0f32; n]);
        let (mut zone_l, mut zone_r) = (vec![0f32; n], vec![0f32; n]);
        let (mut mix_l, mut mix_r) = (vec![0f32; n], vec![0f32; n]);
        for i in 0..n {
            let frame = self.frame + i as u64;
            let mut duck = self.duck.tick(frame, rate);
            if let Some(other) = guest.as_deref_mut() {
                duck = duck.min(other.duck.tick(other.frame + i as u64, rate));
            }
            let send = self.zone_send.tick(frame, rate);
            for (b, lane) in self.lanes.iter_mut().enumerate() {
                let gain = self.bus[b].tick(frame, rate);
                let (mut l, mut r) = (lane[0][i] * gain, lane[1][i] * gain);
                let mut placed = [self.placed[b][0][i] * gain, self.placed[b][1][i] * gain];
                if b == MUSIC {
                    placed = placed.map(|x| x * duck);
                    room_l[i] += l * self.wet[1];
                    room_r[i] += r * self.wet[1];
                    l *= duck;
                    r *= duck;
                    zone_l[i] += l * 0.7 * send;
                    zone_r[i] += r * 0.7 * send;
                } else if b == EFFECTS {
                    room_l[i] += l * self.wet[0];
                    room_r[i] += r * self.wet[0];
                    zone_l[i] += l * send;
                    zone_r[i] += r * send;
                }
                // Retain this block's post-fader dry samples for device taps,
                // including the unconsumed tail of a short packet.
                lane[0][i] = l + placed[0];
                lane[1][i] = r + placed[1];
                mix_l[i] += lane[0][i];
                mix_r[i] += lane[1][i];
            }
        }
        self.room.process(&mut room_l, &mut room_r);
        if let Some(zone) = &mut self.zone {
            zone.process(&mut zone_l, &mut zone_r);
        } else {
            zone_l.fill(0.);
            zone_r.fill(0.);
        }
        self.peak = 0.;
        for i in 0..n {
            let master = self.master.tick(self.frame + i as u64, rate);
            let l = (mix_l[i] + room_l[i] + zone_l[i]) * master;
            let r = (mix_r[i] + room_r[i] + zone_r[i]) * master;
            let (l, r) = if self.bypass_limiter { (l, r) } else { self.limiter.run(l, r) };
            self.peak = self.peak.max(l.abs()).max(r.abs());
            self.ready.push_back([l, r]);
        }
        if self.peak > 1. {
            self.clipped += self.ready.iter().rev().take(n).flatten().filter(|x| x.abs() > 1.).count() as u64;
        }
        self.loudest = self.loudest.max(self.peak);
        self.frame += n as u64;
        if let Some(other) = guest {
            other.frame += n as u64;
        }
    }
    /// Fill interleaved device frames. Extra channels stay silent and a
    /// single channel carries the average.
    pub fn render(&mut self, out: &mut [f32], channels: usize) {
        self.packet(out, channels, false, None)
    }
    pub(super) fn packet(&mut self, out: &mut [f32], channels: usize, taps: bool, mut guest: Option<&mut Engine>) {
        self.callbacks += 1;
        for frame in out.chunks_mut(channels) {
            if self.ready.is_empty() {
                self.quantum(guest.as_deref_mut());
            }
            let [l, r] = self.ready.pop_front().unwrap_or_default();
            frame.fill(0.);
            if channels == 1 {
                frame[0] = (l + r) * 0.5;
            } else {
                frame[0] = l;
                frame[1] = r;
                if taps {
                    let i = QUANTUM - self.ready.len() - 1;
                    for (pair, lane) in frame[2..].chunks_exact_mut(2).zip(&self.lanes) {
                        pair[0] = lane[0][i];
                        pair[1] = lane[1][i];
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stream_queue_capacities_lift_live_and_offline_limits() {
        assert_eq!(LIVE_QUEUE_CAPACITY, 65_536);
        assert_eq!(OFFLINE_QUEUE_CAPACITY, 1_048_576);
        let bank = SoundBank::new(
            r#"{"graphs":{"hum":{"continuous":true,"gain":0.1,"fade":0,"nodes":[{"id":"n","type":"noise","seed":1}]}}}"#,
        )
        .unwrap();
        let mut stream = Stream::new(bank, SOURCE_RATE, false);
        assert_eq!(stream.queue_capacity(), LIVE_QUEUE_CAPACITY);
        for i in 0..8192u64 {
            stream.queue(json!({"sample": i}));
        }
        assert!(stream.error.is_none(), "live stream must accept >4096 queued commands");
        stream.offline = true;
        assert_eq!(stream.queue_capacity(), OFFLINE_QUEUE_CAPACITY);
    }
}
