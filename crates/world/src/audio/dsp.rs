//! Scalar signal processors. Each output occupies one sample slot, regardless
//! of fan-out. Memory grows with the requested delays and final clip, never
//! with the number of samples times the number of nodes.
use super::{graph::*, *};
use std::sync::OnceLock;

pub(super) fn sin(turns: f32) -> f32 {
    const N: usize = 4096;
    static TABLE: OnceLock<Vec<f32>> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        (0..=N)
            .map(|i| match i {
                0 | 2048 | 4096 => 0.,
                _ => Vec2::from_angle(std::f32::consts::TAU * i as f32 / N as f32).y,
            })
            .collect()
    });
    let u = (turns * N as f32).clamp(0., N as f32);
    let i = (u as usize).min(N - 1);
    t[i] + (t[i + 1] - t[i]) * (u - i as f32)
}

enum Lane {
    Fixed(f32),
    Parameter { slot: usize, scale: f32, bias: f32 },
    Curve { keys: Vec<(u32, f32)>, index: usize },
}
impl Lane {
    fn new(c: &Control) -> Self {
        match c {
            Control::Fixed(v) => Self::Fixed(*v),
            Control::Parameter(p) => Self::Parameter {
                slot: p.slot,
                scale: p.scale,
                bias: p.bias,
            },
            Control::Curve(c) => Self::Curve {
                keys: c.keys.iter().map(|[t, v]| (frames(*t), *v)).collect(),
                index: 0,
            },
        }
    }
    fn at(&mut self, i: u32, params: &[f32]) -> f32 {
        match self {
            Self::Fixed(v) => *v,
            Self::Parameter { slot, scale, bias } => params[*slot] * *scale + *bias,
            Self::Curve { keys, index } => {
                while *index + 1 < keys.len() && keys[*index + 1].0 <= i {
                    *index += 1
                }
                let (start, value) = keys[*index];
                let Some(&(end, last)) = keys.get(*index + 1) else {
                    return value;
                };
                value + (last - value) * (i.saturating_sub(start) as f32 / (end - start) as f32)
            }
        }
    }
}
fn blep(t: f32, dt: f32) -> f32 {
    if t < dt {
        let x = t / dt - 1.;
        -x * x
    } else if t > 1. - dt {
        let x = (t - 1.) / dt + 1.;
        x * x
    } else {
        0.
    }
}
fn blamp(t: f32, dt: f32) -> f32 {
    let d = t.min(1. - t);
    if d >= dt {
        return 0.;
    }
    let x = 1. - d / dt;
    dt * x * x * x / 3.
}
struct Oscillator {
    phase: f64,
    wave: Wave,
    hz: Lane,
    depth: Lane,
}
impl Oscillator {
    fn next(&mut self, i: u32, modulation: f32, params: &[f32], pitch: f32) -> Vec2 {
        let hz = ((self.hz.at(i, params) + modulation * self.depth.at(i, params)) * pitch)
            .clamp(0., 21600.);
        let dt = hz / HZ;
        let t = self.phase as f32;
        let u = if t >= 0.5 { t - 0.5 } else { t + 0.5 };
        // PolyBLEP corrects the jump in saw and pulse, and its integral
        // rounds the slope discontinuity in the triangle wave.
        let v = match self.wave {
            Wave::Sine => sin(t),
            Wave::Triangle => 1. - 4. * (t - 0.5).abs() + 4. * (blamp(t, dt) - blamp(u, dt)),
            Wave::Sawtooth => 2. * t - 1. - blep(t, dt),
            Wave::Square => (if t < 0.5 { 1. } else { -1. }) + blep(t, dt) - blep(u, dt),
        };
        self.phase += f64::from(hz) / f64::from(RATE);
        if self.phase >= 1. {
            self.phase -= 1.
        }
        Vec2::splat(v)
    }
}
struct Noise {
    state: u32,
    color: Color,
    memory: [f32; 3],
}
impl Noise {
    fn next(&mut self) -> Vec2 {
        let mut n = self.state;
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        self.state = n;
        let w = (n >> 8) as f32 * (1. / 8388608.) - 1.;
        let [a, b, c] = &mut self.memory;
        let v = match self.color {
            Color::White => w,
            Color::Pink => {
                *a = 0.99765 * *a + 0.099046 * w;
                *b = 0.963 * *b + 0.296516 * w;
                *c = 0.57 * *c + 1.05269 * w;
                (*a + *b + *c + 0.1848 * w) * 0.22
            }
            Color::Brown => {
                *a = 0.998 * *a + 0.032 * w;
                *a
            }
        };
        Vec2::splat(v)
    }
}
impl Sustain {
    fn gain(self, t: u32) -> f32 {
        let ramp = |a: u32, b: u32| (t - a) as f32 / (b - a).max(1) as f32;
        if t < self.start || t >= self.end {
            0.
        } else if t < self.peak {
            ramp(self.start, self.peak)
        } else if t < self.hold {
            1. + (self.sustain - 1.) * ramp(self.peak, self.hold)
        } else if t < self.tail {
            self.sustain
        } else {
            self.sustain * (1. - ramp(self.tail, self.end))
        }
    }
}

/// Trapezoidal-integrator state-variable filter. The feedback denominator
/// is solved each time the cut-off changes, including audio-rate sweeps.
pub(super) struct Filter {
    mode: Mode,
    k: f32,
    hz: f32,
    coeff: [f32; 3],
    first: Vec2,
    second: Vec2,
}
impl Filter {
    pub fn new(mode: Mode, q: f32) -> Self {
        Self {
            mode,
            k: 1. / q,
            hz: -1.,
            coeff: [0.; 3],
            first: Vec2::ZERO,
            second: Vec2::ZERO,
        }
    }
    pub fn process(&mut self, input: Vec2, hz: f32) -> Vec2 {
        if self.hz != hz {
            self.hz = hz;
            let u = 0.5 * hz / HZ;
            let g = sin(u) / sin(0.25 + u);
            let a = 1. / (1. + g * (g + self.k));
            self.coeff = [a, g * a, g * g * a];
        }
        let [a, b, c] = self.coeff;
        let diff = input - self.second;
        let band = self.first * a + diff * b;
        let low = self.second + self.first * b + diff * c;
        self.first = 2. * band - self.first;
        self.second = 2. * low - self.second;
        match self.mode {
            Mode::Lowpass => low,
            Mode::Highpass => input - band * self.k - low,
            Mode::Bandpass => band * self.k,
            Mode::Notch => input - band * self.k,
        }
    }
}

struct Line<T> {
    buffer: Vec<T>,
    cursor: usize,
}
impl<T: Copy + Default> Line<T> {
    fn new(n: usize) -> Self {
        Self {
            buffer: vec![T::default(); n.max(1)],
            cursor: 0,
        }
    }
    fn read(&self) -> T {
        self.buffer[self.cursor]
    }
    fn put(&mut self, v: T) {
        self.buffer[self.cursor] = v;
        self.cursor += 1;
        if self.cursor == self.buffer.len() {
            self.cursor = 0;
        }
    }
}
struct Delay {
    line: Line<Vec2>,
    feedback: f32,
    mix: Lane,
    ping_pong: bool,
}
impl Delay {
    fn process(&mut self, i: u32, input: Vec2, params: &[f32]) -> Vec2 {
        let d = self.line.read();
        let echoed = if self.ping_pong { vec2(d.y, d.x) } else { d };
        self.line.put(input + echoed * self.feedback);
        input + (d - input) * self.mix.at(i, params)
    }
}

/// Four incommensurate delays with orthogonal feedback. Room size controls
/// return gain. The one-pole loss in each leg damps the high frequencies.
pub(super) struct Room {
    lines: [Line<f32>; 4],
    loss: [f32; 4],
    gain: f32,
    damp: f32,
    mix: Lane,
}
impl Room {
    pub(super) fn zone() -> Self {
        Self::sized(zone::ROOM, zone::DAMPING)
    }
    /// A fully wet return of the given size and damping.
    pub(super) fn sized(room: f32, damp: f32) -> Self {
        Self::new(room, damp, Lane::Fixed(1.))
    }
    fn new(room: f32, damp: f32, mix: Lane) -> Self {
        Self {
            lines: [1499, 1747, 2003, 2383].map(Line::new),
            loss: [0.; 4],
            gain: 0.52 + 0.445 * room,
            damp: 0.04 + 0.91 * damp,
            mix,
        }
    }
    pub(super) fn process(&mut self, i: u32, input: Vec2) -> Vec2 {
        self.process_params(i, input, &[])
    }
    fn process_params(&mut self, i: u32, input: Vec2, params: &[f32]) -> Vec2 {
        for (x, line) in self.loss.iter_mut().zip(&self.lines) {
            *x += (line.read() - *x) * (1. - self.damp)
        }
        let [a, b, c, d] = self.loss;
        let reflection = [a + b + c + d, a - b + c - d, a + b - c - d, a - b - c + d];
        let [l, r] = input.to_array();
        let early = [l, r, -r, l];
        for j in 0..4 {
            self.lines[j].put(0.5 * (early[j] + reflection[j] * self.gain))
        }
        let wet = vec2(a - c, b + d) * 0.61;
        input + (wet - input) * self.mix.at(i, params)
    }
}
enum ReverbKind {
    Algorithmic(Room),
    Convolution {
        conv: Box<convolve::Convolver>,
        mix: Lane,
    },
}

/// Unified reverb backend: either the built-in 4-line algorithmic feedback
/// network or a deterministic zero-latency partitioned stereo convolver.
pub(super) struct ReverbEngine(ReverbKind);
impl ReverbEngine {
    pub(super) fn zone(z: &Zone) -> Self {
        if let Some(ir) = z.compiled.get() {
            Self(ReverbKind::Convolution {
                conv: Box::new(convolve::Convolver::new(ir.clone())),
                mix: Lane::Fixed(1.),
            })
        } else {
            Self(ReverbKind::Algorithmic(Room::sized(
                z.room.unwrap_or(zone::ROOM),
                z.damping.unwrap_or(zone::DAMPING),
            )))
        }
    }
    pub(super) fn tail_frames(&self) -> u32 {
        match &self.0 {
            ReverbKind::Algorithmic(_) => 0,
            ReverbKind::Convolution { conv, .. } => conv.tail_frames(),
        }
    }
    pub(super) fn process(&mut self, i: u32, input: Vec2) -> Vec2 {
        self.process_params(i, input, &[])
    }
    fn process_params(&mut self, i: u32, input: Vec2, params: &[f32]) -> Vec2 {
        match &mut self.0 {
            ReverbKind::Algorithmic(room) => room.process_params(i, input, params),
            ReverbKind::Convolution { conv, mix } => {
                let wet = conv.process_sample(input);
                let m = mix.at(i, params);
                if m == 1. {
                    wet
                } else {
                    input + (wet - input) * m
                }
            }
        }
    }
}
/// Equal-power source balance. At centre, stereo channels pass unchanged.
fn balance(v: Vec2, pan: f32) -> Vec2 {
    if pan == 0. {
        return v;
    }
    let p = pan.clamp(-1., 1.);
    vec2(v.x * (1. - p).sqrt(), v.y * (1. + p).sqrt())
}

enum Processor {
    Sample(sample::Head, Lane),
    Oscillator(Oscillator),
    Noise(Noise),
    Gain(Lane, Lane),
    Multiply,
    Mix,
    Envelope(Sustain),
    Filter(Filter, Lane),
    Delay(Delay),
    Reverb(Box<ReverbEngine>),
    Drive(Lane, Lane),
}
impl Processor {
    fn new(node: &Node, len: u32, seed: u32) -> Self {
        match &node.op {
            Op::Sample {
                clip,
                start,
                end,
                looping,
                rate,
                ..
            } => {
                let pcm = clip.get().expect("validated source binding");
                Self::Sample(
                    sample::Head::new(pcm.clone(), *start, *end, *looping),
                    Lane::new(rate),
                )
            }
            Op::Oscillator {
                wave,
                hz,
                phase,
                depth,
                ..
            } => Self::Oscillator(Oscillator {
                phase: f64::from(*phase).fract(),
                wave: *wave,
                hz: Lane::new(hz),
                depth: Lane::new(depth),
            }),
            Op::Noise {
                color,
                seed: override_seed,
            } => {
                let hash = node
                    .id
                    .bytes()
                    .fold(seed, |a, b| crate::mix(a ^ u32::from(b)));
                Self::Noise(Noise {
                    state: crate::mix(override_seed.unwrap_or(hash)).max(1),
                    color: *color,
                    memory: [0.; 3],
                })
            }
            Op::Gain { gain, pan, .. } => Self::Gain(Lane::new(gain), Lane::new(pan)),
            Op::Multiply { .. } => Self::Multiply,
            Op::Mix { .. } => Self::Mix,
            Op::Envelope { .. } => {
                Self::Envelope(node.op.envelope(len).expect("validated envelope"))
            }
            Op::Filter { mode, hz, q, .. } => Self::Filter(Filter::new(*mode, *q), Lane::new(hz)),
            Op::Delay {
                seconds,
                feedback,
                mix,
                ping_pong,
                ..
            } => Self::Delay(Delay {
                line: Line::new(frames(*seconds) as usize),
                feedback: *feedback,
                mix: Lane::new(mix),
                ping_pong: *ping_pong,
            }),
            Op::Reverb {
                room,
                damping,
                mix,
                ir,
                compiled,
                ..
            } => {
                let engine = if ir.is_some()
                    && let Some(compiled_ir) = compiled.get()
                {
                    ReverbEngine(ReverbKind::Convolution {
                        conv: Box::new(convolve::Convolver::new(compiled_ir.clone())),
                        mix: Lane::new(mix),
                    })
                } else {
                    ReverbEngine(ReverbKind::Algorithmic(Room::new(
                        *room,
                        *damping,
                        Lane::new(mix),
                    )))
                };
                Self::Reverb(Box::new(engine))
            }
            Op::Drive { amount, mix, .. } => Self::Drive(Lane::new(amount), Lane::new(mix)),
        }
    }
    fn next(&mut self, i: u32, slots: &[Vec2], refs: &[usize], params: &[f32], pitch: f32) -> Vec2 {
        let v = |j: usize| slots[refs[j]];
        match self {
            Self::Sample(head, rate) => head.next(rate.at(i, params), pitch),
            Self::Oscillator(osc) => osc.next(
                i,
                if refs.is_empty() {
                    0.
                } else {
                    (v(0).x + v(0).y) * 0.5
                },
                params,
                pitch,
            ),
            Self::Noise(n) => n.next(),
            Self::Gain(g, pan) => balance(v(0) * g.at(i, params), pan.at(i, params)),
            Self::Multiply => v(0) * v(1),
            Self::Mix => refs.iter().fold(Vec2::ZERO, |acc, &j| acc + slots[j]),
            Self::Envelope(env) => v(0) * env.gain(i),
            Self::Filter(f, hz) => f.process(v(0), hz.at(i, params)),
            Self::Delay(line) => line.process(i, v(0), params),
            Self::Reverb(room) => room.process_params(i, v(0), params),
            Self::Drive(amount, mix) => {
                let k = amount.at(i, params);
                let x = v(0);
                let shaped = x * (1. + k) / (Vec2::ONE + x.abs() * k);
                x + (shaped - x) * mix.at(i, params)
            }
        }
    }
}

/// One processor set per voice. All oscillators, delay lines, noise seeds,
/// automation positions and filter history persist across output packets.
pub(super) struct VoiceDsp {
    nodes: Vec<Processor>,
    slots: Vec<Vec2>,
}
impl VoiceDsp {
    pub(super) fn readers(&self, plan: &Plan) -> Option<Value> {
        let mut readers = serde_json::Map::new();
        for (j, op) in self.nodes.iter().enumerate() {
            if let Processor::Sample(head, _) = op {
                let node = &plan.spec.nodes[plan.order[j]];
                let mut item = head.describe();
                if let Op::Sample { file, .. } = &node.op {
                    item["file"] = json!(file)
                }
                readers.insert(node.id.clone(), item);
            }
        }
        (!readers.is_empty()).then_some(Value::Object(readers))
    }
    pub(super) fn new(plan: &Plan) -> Self {
        let g = &plan.spec;
        let extent = if g.continuous { u32::MAX } else { plan.samples };
        let nodes = plan
            .order
            .iter()
            .map(|&i| Processor::new(&g.nodes[i], extent, g.seed))
            .collect::<Vec<_>>();
        Self {
            slots: vec![Vec2::ZERO; nodes.len()],
            nodes,
        }
    }
    /// Move file readers and oscillators to where they are after `n` samples,
    /// without rendering them. Their controls are taken as constant at the
    /// value they have by then. Filters, delays and noise start fresh.
    pub(super) fn skip(&mut self, n: u32, params: &[f32], pitch: f32) {
        for node in &mut self.nodes {
            match node {
                Processor::Sample(head, rate) => head.skip(n, rate.at(n, params), pitch),
                Processor::Oscillator(osc) => {
                    let hz = (osc.hz.at(n, params) * pitch).clamp(0., 21600.);
                    osc.phase = (osc.phase + f64::from(hz) / f64::from(RATE) * f64::from(n)).fract();
                }
                _ => (),
            }
        }
    }
    pub(super) fn frame(
        &mut self,
        plan: &Plan,
        i: u32,
        params: &[f32],
        pitch: f32,
        gate: f32,
    ) -> Result<Vec2> {
        for (slot, node) in self.nodes.iter_mut().enumerate() {
            let v = node.next(i, &self.slots, &plan.inputs[slot], params, pitch);
            // Never let a non-finite junction circulate through feedback.
            if !v.is_finite() || v.abs().max_element() > 65536. {
                return Err(format!(
                    "{}: signal overflow at sample {i}",
                    plan.spec.nodes[plan.order[slot]].id
                ));
            }
            self.slots[slot] = v;
        }
        Ok(balance(self.slots[self.slots.len() - 1], plan.spec.pan) * (plan.spec.gain * gate))
    }
}

/// Take a clip another bank of the same config baked, as a live stream's
/// bank does on the audio thread, where baking would stall the device.
pub(super) fn adopt(plan: &Plan, samples: &[f32]) -> Result<Clip> {
    if plan.spec.continuous || samples.len() != 2 * plan.samples as usize || samples.iter().any(|x| !x.is_finite()) {
        return Err("a clip must hold every frame of a finite graph".into());
    }
    let mut levels = Meter::default();
    let data: Vec<Vec2> = samples.chunks_exact(2).map(|p| vec2(p[0], p[1])).collect();
    for frame in &data {
        levels.measure(*frame)
    }
    Ok(Clip::new(data, levels.read()))
}
pub(super) fn bake(plan: &Plan) -> Result<Clip> {
    if plan.spec.continuous {
        return Err("a continuous graph needs a sample-clock stream".into());
    }
    plan.require_samples()?;
    let mut voice = VoiceDsp::new(plan);
    let mut data = Vec::with_capacity(plan.samples as usize);
    let fade = frames(plan.spec.fade);
    let mut levels = Meter::default();
    for i in 0..plan.samples {
        let edge = i.min(plan.samples - 1 - i);
        let gate = if edge < fade {
            edge as f32 / fade as f32
        } else {
            1.
        };
        let frame = voice.frame(plan, i, &[], 1., gate)?;
        levels.measure(frame);
        data.push(frame);
    }
    Ok(Clip::new(data, levels.read()))
}
