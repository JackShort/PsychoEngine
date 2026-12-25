//! Scalar signal processors. Each output occupies one sample slot, regardless
//! of fan-out. Memory grows with the requested delays and final clip, never
//! with the number of samples times the number of nodes.
//!
//! `inline(always)` marks what every sample of every voice goes through. The
//! browser's build is made for size and would call it, which costs a fifth.
use super::{graph::*, *};
use std::sync::OnceLock;

#[inline(always)]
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

#[derive(Clone)]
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
    #[inline(always)]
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
    /// Lowest and highest value from sample `i` to `j`, while the parameters
    /// go from `now` to `then`.
    fn span(&self, i: u32, j: u32, now: &[f32], then: &[f32]) -> [f32; 2] {
        match self {
            Self::Fixed(v) => [*v; 2],
            Self::Parameter { slot, scale, bias } => {
                let [a, b] = [now, then].map(|p| p[*slot] * *scale + *bias);
                [a.min(b), a.max(b)]
            }
            Self::Curve { keys, .. } => {
                let value = |t: u32| {
                    let next = keys.partition_point(|k| k.0 <= t);
                    match (next.checked_sub(1).map(|k| keys[k]), keys.get(next)) {
                        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * ((t - a.0) as f32 / (b.0 - a.0) as f32),
                        (Some(k), None) => k.1,
                        (None, _) => keys[0].1,
                    }
                };
                let between = keys.iter().filter(|k| i < k.0 && k.0 < j).map(|k| k.1);
                [i, j].map(value).into_iter().chain(between).fold([f32::MAX, f32::MIN], |[a, b], v| [a.min(v), b.max(v)])
            }
        }
    }
    /// The value `k` samples after `i`, where `param` knows the parameters.
    fn ahead(&mut self, i: u32, k: u32, param: &impl Fn(usize, u32) -> f32) -> f32 {
        match self {
            Self::Parameter { slot, scale, bias } => param(*slot, k) * *scale + *bias,
            _ => self.at(i.saturating_add(k), &[]),
        }
    }
    /// Whether it keeps its value from sample `i` to `j` with constant parameters.
    fn holds(&self, i: u32, j: u32) -> bool {
        match self {
            Self::Curve { keys, .. } => j <= keys[0].0 || keys[keys.len() - 1].0 <= i,
            _ => true,
        }
    }
    /// The next sample may be an earlier one.
    fn rewind(&mut self) {
        if let Self::Curve { index, .. } = self {
            *index = 0
        }
    }
}
/// A tail that has fallen by 80 dB is over: time constants until then.
const FADED: f32 = 9.21;
/// Samples until feedback of `gain` every `length` samples has faded.
fn echoes(length: usize, gain: f32) -> f32 {
    let gain = gain.abs();
    length as f32 * if gain < 1e-4 { 1. } else { 1. + (FADED / -gain.ln()).ceil() }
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
    /// Go on by a sum of the frequencies of each sample, or back.
    fn go(&mut self, hz: f64) {
        self.phase = (self.phase + hz / f64::from(RATE)).rem_euclid(1.);
        // The remainder of a tiny negative number rounds to the whole.
        if self.phase >= 1. {
            self.phase = 0.
        }
    }
}
struct Noise {
    seed: u32,
    state: u32,
    color: Color,
    memory: [f32; 3],
}
fn scramble(mut n: u32) -> u32 {
    n ^= n << 13;
    n ^= n >> 17;
    n ^= n << 5;
    n
}
/// The state `n` steps after `state`. A step is linear in the bits, so the
/// table holds what 1, 2, 4 and so on steps make of each bit.
fn leap(mut state: u32, n: u32) -> u32 {
    static STEPS: OnceLock<[[u32; 32]; 32]> = OnceLock::new();
    let go = |rows: &[u32; 32], x: u32| (0..32).filter(|b| x >> b & 1 == 1).fold(0, |sum, b| sum ^ rows[b]);
    let steps = STEPS.get_or_init(|| {
        let mut out = [std::array::from_fn(|b| scramble(1 << b)); 32];
        for k in 1..32 {
            out[k] = out[k - 1].map(|x| go(&out[k - 1], x))
        }
        out
    });
    for (k, rows) in steps.iter().enumerate() {
        if n >> k & 1 == 1 {
            state = go(rows, state)
        }
    }
    state
}
impl Noise {
    /// Coloured noise forgets its past in this many samples, but for 60 dB.
    const PAST: u32 = 3500;
    /// As it is after its first `n` samples.
    fn seek(&mut self, n: u32) {
        let past = if matches!(self.color, Color::White) { 0 } else { n.min(Self::PAST) };
        self.state = leap(self.seed, n - past);
        self.memory = [0.; 3];
        for _ in 0..past {
            self.next();
        }
    }
    #[inline(always)]
    fn next(&mut self) -> Vec2 {
        let n = scramble(self.state);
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
    /// The greatest gain from sample `i` to `j`.
    fn loudest(self, i: u32, j: u32) -> f32 {
        let corners = [self.start, self.peak, self.hold, self.tail].into_iter().filter(|t| i < *t && *t < j);
        corners.chain([i, j]).map(|t| self.gain(t)).fold(0., f32::max)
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
    /// Forget every sample so far.
    pub fn clear(&mut self) {
        (self.first, self.second) = (Vec2::ZERO, Vec2::ZERO)
    }
    /// How much louder than its input it can be at its resonance.
    fn boost(&self) -> f32 {
        match self.mode {
            Mode::Lowpass => (1. / self.k).max(1.),
            Mode::Highpass => (1. / self.k).max(1.) * 1.3,
            Mode::Bandpass => 1.,
            Mode::Notch => 1.3,
        }
    }
    /// Samples it rings on with its corner at `hz`.
    fn ring(&self, hz: f32) -> f32 {
        let half = self.k * 0.5;
        // Below critical damping the slower of its two poles counts.
        let slow = if half > 1. { half - (half * half - 1.).sqrt() } else { half };
        FADED * HZ / (std::f32::consts::TAU * hz * slow)
    }
    #[inline(always)]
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
    fn clear(&mut self) {
        self.buffer.fill(T::default())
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
                    seed: crate::mix(override_seed.unwrap_or(hash)).max(1),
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

/// How much louder than its input a reverb can be. The largest room without
/// damping makes a tone that it resonates with 7.6 times as loud, and noise 3.1 times.
pub(super) const WET: f32 = 8.;
impl Processor {
    /// Greatest amplitude and samples of ringing that leave this node from
    /// sample `i` to `j`. `slots` holds the same of the nodes before it.
    fn estimate(&self, slots: &[Vec2], refs: &[usize], [i, j]: [u32; 2], now: &[f32], then: &[f32]) -> Vec2 {
        let v = |j: usize| slots[refs[j]];
        let span = |lane: &Lane| lane.span(i, j, now, then);
        let most = |lane: &Lane| span(lane).into_iter().fold(0f32, |m, v| m.max(v.abs()));
        match self {
            Self::Sample(head, _) => vec2(head.loudest(), 0.),
            Self::Oscillator(_) | Self::Noise(_) => vec2(1., 0.),
            Self::Gain(g, pan) => {
                let side = if most(pan) == 0. { 1. } else { std::f32::consts::SQRT_2 };
                vec2(v(0).x * most(g) * side, v(0).y)
            }
            Self::Multiply => vec2(v(0).x * v(1).x, v(0).y.max(v(1).y)),
            Self::Mix => refs.iter().fold(Vec2::ZERO, |sum, &j| vec2(sum.x + slots[j].x, sum.y.max(slots[j].y))),
            Self::Envelope(env) => vec2(v(0).x * env.loudest(i, j), v(0).y),
            Self::Filter(f, hz) => vec2(v(0).x * f.boost(), v(0).y + f.ring(span(hz)[0])),
            Self::Delay(d) => {
                let [dry, wet] = span(&d.mix);
                let gain = 1. - dry + wet / (1. - d.feedback.abs());
                vec2(v(0).x * gain, v(0).y + echoes(d.line.buffer.len(), d.feedback))
            }
            Self::Reverb(room) => {
                let (mix, ring) = match &room.0 {
                    ReverbKind::Algorithmic(room) => (&room.mix, echoes(2383, room.gain)),
                    ReverbKind::Convolution { conv, mix } => (mix, conv.tail_frames() as f32),
                };
                let [dry, wet] = span(mix);
                vec2(v(0).x * (1. - dry + wet * WET), v(0).y + ring)
            }
            Self::Drive(amount, mix) => {
                let (x, k) = (v(0).x, most(amount));
                vec2(x + (x * (1. + k) / (1. + x * k) - x).max(0.) * most(mix), v(0).y)
            }
        }
    }
    /// `n` samples pass from `i` on. `still` says that parameters and pitch are constant.
    fn pass(&mut self, i: u32, n: u32, still: bool, param: &impl Fn(usize, u32) -> f32, pitch: &impl Fn(u32) -> f32) {
        let end = i.saturating_add(n);
        // One sample counts for all when nothing changes.
        let each = |lane: &Lane| if still && lane.holds(i, end) { (1, n) } else { (n, 1) };
        match self {
            Self::Sample(head, rate) => {
                let (steps, times) = each(rate);
                let way = (0..steps).map(|k| head.step(rate.ahead(i, k, param), pitch(k))).sum::<u64>();
                head.go(u128::from(way) * u128::from(times))
            }
            Self::Oscillator(osc) => {
                let (steps, times) = each(&osc.hz);
                let hz = |k| f64::from((osc.hz.ahead(i, k, param) * pitch(k)).clamp(0., 21600.));
                let sum = (0..steps).map(hz).sum::<f64>();
                osc.go(sum * f64::from(times))
            }
            _ => (),
        }
    }
    /// Back to `n` samples before `i`, when `age` samples had passed since
    /// the start, with nothing in its filters.
    fn rewind(&mut self, i: u32, n: u32, age: u32, params: &[f32], pitch: f32) {
        let lanes = |lanes: [&mut Lane; 2]| lanes.into_iter().for_each(Lane::rewind);
        match self {
            Self::Sample(head, rate) => {
                rate.rewind();
                head.back(n, rate.at(i - n, params), pitch)
            }
            Self::Oscillator(osc) => {
                lanes([&mut osc.hz, &mut osc.depth]);
                let hz = (osc.hz.at(i - n, params) * pitch).clamp(0., 21600.);
                osc.go(-f64::from(hz) * f64::from(n))
            }
            Self::Noise(noise) => noise.seek(age - n),
            Self::Gain(a, b) | Self::Drive(a, b) => lanes([a, b]),
            Self::Filter(f, hz) => {
                hz.rewind();
                f.clear()
            }
            Self::Delay(d) => {
                d.mix.rewind();
                d.line.clear()
            }
            // A graph with a reverb never sleeps.
            Self::Reverb(_) | Self::Multiply | Self::Mix | Self::Envelope(_) => (),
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
    /// Its file readers alone, to look at where they are at another time.
    pub(super) fn clocks(&self) -> Self {
        let nodes = self.nodes.iter().map(|node| match node {
            Processor::Sample(head, rate) => Processor::Sample(head.clone(), rate.clone()),
            _ => Processor::Mix,
        });
        Self { nodes: nodes.collect(), slots: vec![] }
    }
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
    /// Greatest amplitude from sample `i` on, for one control block and while
    /// the parameters go from `now` to `then`, and how long the graph rings.
    pub(super) fn estimate(&mut self, plan: &Plan, i: u32, now: &[f32], then: &[f32]) -> (f32, u32) {
        let end = i.saturating_add(acoustics::BLOCK);
        for (slot, node) in self.nodes.iter().enumerate() {
            // The next frame writes every slot before it reads it.
            self.slots[slot] = node.estimate(&self.slots, &plan.inputs[slot], [i, end], now, then)
        }
        let out = self.slots[self.slots.len() - 1];
        let side = if plan.spec.pan == 0. { 1. } else { std::f32::consts::SQRT_2 };
        (out.x * side * plan.spec.gain, out.y.min(1e9) as u32)
    }
    /// `n` samples pass from `i` on that nobody renders. Readers and
    /// oscillators keep their place in time. `param` gives a parameter and
    /// `pitch` the pitch so many samples after `i`, `still` that all stay the same.
    pub(super) fn pass(&mut self, i: u32, n: u32, still: bool, param: impl Fn(usize, u32) -> f32, pitch: impl Fn(u32) -> f32) {
        self.nodes.iter_mut().for_each(|node| node.pass(i, n, still, &param, &pitch))
    }
    /// Render the `n` samples before `i` again after a rest, `age` samples
    /// after the start. The clocks then stand exactly where they stood.
    pub(super) fn rouse(
        &mut self,
        plan: &Plan,
        [i, n, age]: [u32; 3],
        params: &[f32],
        pitch: f32,
        mut out: impl FnMut(u32, Vec2),
    ) -> Result<()> {
        let mut clocks = Vec::with_capacity(self.nodes.len());
        for node in &mut self.nodes {
            clocks.push(match node {
                Processor::Sample(head, _) => (0., head.clock()),
                Processor::Oscillator(osc) => (osc.phase, (0, 0)),
                _ => Default::default(),
            });
            node.rewind(i, n, age, params, pitch)
        }
        for k in 0..n {
            out(k, self.frame(plan, i - n + k, params, pitch, 1.)?)
        }
        for (node, (phase, clock)) in self.nodes.iter_mut().zip(clocks) {
            match node {
                Processor::Sample(head, _) => head.set_clock(clock),
                Processor::Oscillator(osc) => osc.phase = phase,
                _ => (),
            }
        }
        Ok(())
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
