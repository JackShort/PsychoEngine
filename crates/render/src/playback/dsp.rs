//! Small signal blocks for the output graph: scheduled parameters, the two
//! filters the page's adapter uses, a partitioned convolver for the rooms and
//! the output limiter.
use super::desk::Turn;
use std::f32::consts::PI;

/// A value that follows scheduled changes, like an `AudioParam`.
#[derive(Clone)]
pub struct Param {
    pub value: f32,
    target: f32,
    /// Per-frame approach factor toward `target`. Zero holds the value.
    step: f32,
    /// A straight line to `target`: its last frame and its slope.
    line: Option<(u64, f32)>,
    events: Vec<(u64, Change)>,
}
#[derive(Clone, Copy)]
enum Change {
    Set(f32),
    /// Approach a level exponentially with a time constant in seconds.
    Target(f32, f32),
    /// Reach a level in a straight line at a frame.
    Line(f32, u64),
}
impl Param {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            target: value,
            step: 0.,
            line: None,
            events: vec![],
        }
    }
    fn push(&mut self, at: u64, change: Change) {
        let i = self.events.partition_point(|e| e.0 <= at);
        self.events.insert(i, (at, change));
    }
    pub fn set(&mut self, value: f32, at: u64) {
        self.push(at, Change::Set(value));
    }
    pub fn approach(&mut self, target: f32, at: u64, seconds: f32) {
        self.push(at, Change::Target(target, seconds));
    }
    pub fn line(&mut self, target: f32, at: u64, end: u64) {
        self.push(at, Change::Line(target, end));
    }
    pub fn cancel(&mut self, at: u64) {
        self.events.retain(|e| e.0 < at);
    }
    pub fn turn(&mut self, at: u64, turn: Turn) {
        match turn {
            Turn::Cancel => self.cancel(at),
            Turn::Set(v) => self.set(v, at),
            Turn::Approach(v, seconds) => self.approach(v, at, seconds),
            Turn::Line(v, end) => self.line(v, at, end),
        }
    }
    /// The level this parameter is heading for once its schedule has run.
    #[cfg(test)]
    pub fn goal(&self) -> f32 {
        match self.events.last() {
            Some((_, Change::Set(v) | Change::Target(v, _) | Change::Line(v, _))) => *v,
            None if self.step > 0. || self.line.is_some() => self.target,
            None => self.value,
        }
    }
    #[inline]
    pub fn tick(&mut self, frame: u64, rate: f32) -> f32 {
        while let Some(&(at, change)) = self.events.first() {
            if at > frame {
                break;
            }
            self.events.remove(0);
            self.line = None;
            match change {
                Change::Set(v) => {
                    self.value = v;
                    self.target = v;
                    self.step = 0.;
                }
                Change::Target(v, seconds) => {
                    self.target = v;
                    self.step = 1. - (-1. / (seconds.max(1e-5) * rate)).exp();
                }
                Change::Line(v, end) => {
                    self.target = v;
                    self.step = 0.;
                    self.line = Some((end, (v - self.value) / end.saturating_sub(at).max(1) as f32));
                }
            }
        }
        if let Some((end, slope)) = self.line {
            if frame < end {
                self.value += slope;
            } else {
                self.value = self.target;
                self.line = None;
            }
        } else if self.step > 0. {
            self.value += (self.target - self.value) * self.step;
        }
        self.value
    }
}

#[derive(Clone, Copy, Default)]
pub struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
    z: [[f32; 2]; 2],
}
impl Biquad {
    fn coefficients(&mut self, b: [f32; 3], a: [f32; 3]) {
        self.b = [b[0] / a[0], b[1] / a[0], b[2] / a[0]];
        self.a = [a[1] / a[0], a[2] / a[0]];
    }
    /// Constant 0 dB peak band-pass.
    pub fn bandpass(&mut self, hz: f32, q: f32, rate: f32) {
        let w = 2. * PI * (hz / rate).clamp(1e-5, 0.4999);
        let alpha = w.sin() / (2. * q.max(1e-4));
        self.coefficients([alpha, 0., -alpha], [1. + alpha, -2. * w.cos(), 1. - alpha]);
    }
    /// Low-pass with the page's default resonance of 1 dB.
    pub fn lowpass(&mut self, hz: f32, rate: f32) {
        let w = 2. * PI * (hz / rate).clamp(1e-5, 0.4999);
        let alpha = w.sin() / (2. * 10f32.powf(1. / 20.));
        let c = w.cos();
        self.coefficients(
            [(1. - c) / 2., 1. - c, (1. - c) / 2.],
            [1. + alpha, -2. * c, 1. - alpha],
        );
    }
    #[inline]
    pub fn run(&mut self, channel: usize, x: f32) -> f32 {
        let z = &mut self.z[channel];
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        // Keep a decayed tail from lingering as denormals.
        if z[0].abs() < 1e-20 {
            z[0] = 0.;
        }
        if z[1].abs() < 1e-20 {
            z[1] = 0.;
        }
        y
    }
}

/// Equal-power stereo placement of a stereo signal.
#[inline]
pub fn pan(l: f32, r: f32, pan: f32) -> (f32, f32) {
    let pan = pan.clamp(-1., 1.);
    let x = if pan <= 0. { pan + 1. } else { pan } * PI / 2.;
    let (gl, gr) = (x.cos(), x.sin());
    if pan <= 0. {
        (l + r * gl, r * gr)
    } else {
        (l * gl, r + l * gr)
    }
}

/// Runs `$body` with the widest registers there are. The operations and their
/// order stay the same, and with them every bit of the result.
macro_rules! wide {
    ($(#[$doc:meta])* fn $name:ident($($arg:ident: $of:ty),* $(,)?) $body:block) => {
        $(#[$doc])*
        fn $name($($arg: $of),*) {
            #[inline(always)]
            fn plain($($arg: $of),*) $body
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                fn avx2($($arg: $of),*) {
                    plain($($arg),*)
                }
                if std::is_x86_feature_detected!("avx2") {
                    // SAFETY: the processor has just said that it can.
                    return unsafe { avx2($($arg),*) };
                }
            }
            plain($($arg),*)
        }
    };
}

struct Fft {
    n: usize,
    reverse: Vec<usize>,
    /// The turns of each stage, one stage after the other.
    cos: Vec<f32>,
    sin: Vec<f32>,
}
impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        // The platform may round separate sin/cos calls differently from
        // a fused sincos. Share the same scalar coefficients on every host.
        let (sin, cos): (Vec<_>, Vec<_>) = (0..n / 2)
            .map(|i| libm::sincosf(2. * PI * i as f32 / n as f32))
            .unzip();
        let turns = |whole: &[f32]| {
            let mut steps = Vec::with_capacity(n - 1);
            let mut half = 1;
            while half < n {
                steps.extend(whole.iter().copied().step_by(n / (2 * half)));
                half *= 2;
            }
            steps
        };
        Self {
            n,
            reverse: (0..n)
                .map(|i| i.reverse_bits() >> (usize::BITS - bits))
                .collect(),
            cos: turns(&cos),
            sin: turns(&sin),
        }
    }
    fn run(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.reverse[i];
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut half = 1;
        while half < n {
            let of = half - 1..2 * half - 1;
            stage(re, im, &self.cos[of.clone()], &self.sin[of], inverse);
            half *= 2;
        }
        if inverse {
            let k = 1. / n as f32;
            re.iter_mut().chain(im.iter_mut()).for_each(|v| *v *= k);
        }
    }
}
wide! {
    /// One round of a transform, over pairs as far apart as there are turns.
    fn stage(re: &mut [f32], im: &mut [f32], cos: &[f32], sin: &[f32], inverse: bool) {
        let half = cos.len();
        for (re, im) in re.chunks_exact_mut(2 * half).zip(im.chunks_exact_mut(2 * half)) {
            let ((ra, rb), (ia, ib)) = (re.split_at_mut(half), im.split_at_mut(half));
            let (ia, ib, sin) = (&mut ia[..half], &mut ib[..half], &sin[..half]);
            let (ra, rb) = (&mut ra[..half], &mut rb[..half]);
            for k in 0..half {
                let (c, s) = (cos[k], if inverse { sin[k] } else { -sin[k] });
                let (tr, ti) = (rb[k] * c - ib[k] * s, rb[k] * s + ib[k] * c);
                rb[k] = ra[k] - tr;
                ib[k] = ia[k] - ti;
                ra[k] += tr;
                ia[k] += ti;
            }
        }
    }
}
wide! {
    /// Adds the product of two spectra to a third.
    fn accumulate(to: &mut [Vec<f32>; 2], x: [&[f32]; 2], h: [&[f32]; 2]) {
        let [re, im] = to;
        let (re, im) = (&mut re[..BINS], &mut im[..BINS]);
        let ([xr, xi], [hr, hi]) = (x.map(|v| &v[..BINS]), h.map(|v| &v[..BINS]));
        for b in 0..BINS {
            re[b] += xr[b] * hr[b] - xi[b] * hi[b];
            im[b] += xr[b] * hi[b] + xi[b] * hr[b];
        }
    }
}

const BLOCK: usize = 512;
const BINS: usize = BLOCK + 1;

/// One impulse response, cut into equal partitions in the frequency domain.
struct Response {
    re: Vec<f32>,
    im: Vec<f32>,
}
/// Uniformly partitioned convolution of a stereo signal with a stereo or
/// true-stereo impulse response. The return arrives one block late, less
/// any leading silence already in the response.
pub struct Convolver {
    fft: Fft,
    /// Input → output paths: left→left, left→right, right→left, right→right.
    paths: [Option<Response>; 4],
    parts: usize,
    history: [Vec<f32>; 4],
    /// Which blocks of each input's history hold any sound.
    loud: [Vec<bool>; 2],
    cursor: usize,
    frame: [Vec<f32>; 2],
    fill: usize,
    ready: [Vec<f32>; 2],
    /// Blocks of silence since the last non-zero input.
    quiet: usize,
}
impl Convolver {
    /// Discard the old timeline without rebuilding the room response.
    pub(super) fn clear(&mut self) {
        for flags in &mut self.loud {
            flags.fill(false);
        }
        for buffer in self.frame.iter_mut().chain(&mut self.ready) {
            buffer.fill(0.);
        }
        self.cursor = 0;
        self.fill = 0;
        self.quiet = usize::MAX / 2;
    }

    /// `channels` is 2 (left and right responses) or 4 (true stereo), with
    /// `impulse` interleaved by frame.
    pub fn new(impulse: &[f32], channels: usize, scale: f32) -> Self {
        let frames = impulse.len() / channels;
        // Leading silence in the response pays for the block of latency.
        let lead = (0..frames.min(BLOCK))
            .take_while(|i| impulse[i * channels..(i + 1) * channels].iter().all(|v| *v == 0.))
            .count();
        let frames = frames - lead;
        let parts = frames.div_ceil(BLOCK).max(1);
        let fft = Fft::new(2 * BLOCK);
        let response = |channel: usize| {
            let (mut re, mut im) = (vec![0.; parts * BINS], vec![0.; parts * BINS]);
            let (mut a, mut b) = (vec![0.; 2 * BLOCK], vec![0.; 2 * BLOCK]);
            for p in 0..parts {
                a.fill(0.);
                b.fill(0.);
                for i in 0..BLOCK.min(frames - p * BLOCK) {
                    a[i] = impulse[(lead + p * BLOCK + i) * channels + channel] * scale;
                }
                fft.run(&mut a, &mut b, false);
                re[p * BINS..(p + 1) * BINS].copy_from_slice(&a[..BINS]);
                im[p * BINS..(p + 1) * BINS].copy_from_slice(&b[..BINS]);
            }
            Some(Response { re, im })
        };
        let paths = if channels == 4 {
            [response(0), response(1), response(2), response(3)]
        } else {
            [response(0), None, None, response(1)]
        };
        let spectrum = || vec![0.; parts * BINS];
        Self {
            fft,
            paths,
            parts,
            history: [spectrum(), spectrum(), spectrum(), spectrum()],
            loud: [vec![false; parts], vec![false; parts]],
            cursor: 0,
            frame: [vec![0.; 2 * BLOCK], vec![0.; 2 * BLOCK]],
            fill: 0,
            ready: [vec![0.; BLOCK], vec![0.; BLOCK]],
            quiet: usize::MAX / 2,
        }
    }
    fn block(&mut self) {
        let silent = self.frame.iter().all(|f| f[BLOCK..].iter().all(|v| *v == 0.));
        self.quiet = if silent { self.quiet.saturating_add(1) } else { 0 };
        if self.quiet > self.parts + 1 {
            // Nothing in the history can still ring.
            self.ready.iter_mut().for_each(|r| r.fill(0.));
            self.frame.iter_mut().for_each(|f| f.copy_within(BLOCK.., 0));
            return;
        }
        self.cursor = (self.cursor + self.parts - 1) % self.parts;
        let mut im = vec![0.; 2 * BLOCK];
        for input in 0..2 {
            self.loud[input][self.cursor] = self.frame[input].iter().any(|v| *v != 0.);
            if self.loud[input][self.cursor] {
                let mut re = self.frame[input].clone();
                im.fill(0.);
                self.fft.run(&mut re, &mut im, false);
                let at = self.cursor * BINS;
                self.history[2 * input][at..at + BINS].copy_from_slice(&re[..BINS]);
                self.history[2 * input + 1][at..at + BINS].copy_from_slice(&im[..BINS]);
            }
            self.frame[input].copy_within(BLOCK.., 0);
        }
        // Both outputs at once, so each spectrum comes from memory only once.
        let mut sums: [[Vec<f32>; 2]; 2] = std::array::from_fn(|_| std::array::from_fn(|_| vec![0f32; 2 * BLOCK]));
        for input in 0..2 {
            for p in 0..self.parts {
                let block = (self.cursor + p) % self.parts;
                if !self.loud[input][block] {
                    continue;
                }
                let at = block * BINS..(block + 1) * BINS;
                let x = [&self.history[2 * input][at.clone()], &self.history[2 * input + 1][at]];
                for (output, sum) in sums.iter_mut().enumerate() {
                    if let Some(h) = &self.paths[2 * input + output] {
                        let k = p * BINS..(p + 1) * BINS;
                        accumulate(sum, x, [&h.re[k.clone()], &h.im[k]]);
                    }
                }
            }
        }
        for (output, [mut re, mut im]) in sums.into_iter().enumerate() {
            // The upper half of a real signal's spectrum mirrors the lower.
            for b in 1..BLOCK {
                re[2 * BLOCK - b] = re[b];
                im[2 * BLOCK - b] = -im[b];
            }
            self.fft.run(&mut re, &mut im, true);
            self.ready[output].copy_from_slice(&re[BLOCK..]);
        }
    }
    /// Convolve in place: the buffers hold the send and receive the return.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for i in 0..left.len() {
            let at = BLOCK + self.fill;
            self.frame[0][at] = left[i];
            self.frame[1][at] = right[i];
            left[i] = self.ready[0][self.fill];
            right[i] = self.ready[1][self.fill];
            self.fill += 1;
            if self.fill == BLOCK {
                self.fill = 0;
                self.block();
            }
        }
    }
}
/// The gain a browser applies to a normalized convolver response.
pub fn normalization(impulse: &[f32], channels: usize, rate: f32) -> f32 {
    let frames = impulse.len() / channels;
    let power = (impulse.iter().map(|v| v * v).sum::<f32>() / (channels * frames.max(1)) as f32).sqrt();
    let power = if power.is_finite() && power >= 0.000125 { power } else { 0.000125 };
    let scale = 10f32.powf(-58. * 0.05) / power * 44100. / rate;
    if channels == 4 { scale * 0.5 } else { scale }
}

fn decibels(v: f32) -> f32 {
    20. * v.max(1e-9).log10()
}
fn linear(db: f32) -> f32 {
    10f32.powf(db / 20.)
}
/// The page's output compressor: a soft knee above the threshold, a fixed
/// ratio above the knee, and make-up gain derived from the curve itself.
/// Attack and release are plain one-pole followers in decibels, which is
/// close to but not the browser's adaptive release.
pub struct Limiter {
    threshold: f32,
    knee_end: f32,
    knee_end_db: f32,
    knee_end_out_db: f32,
    slope: f32,
    k: f32,
    makeup: f32,
    attack: f32,
    release: f32,
    /// Current gain reduction in decibels, zero or negative.
    pub reduction: f32,
    delay: Vec<[f32; 2]>,
    cursor: usize,
}
impl Limiter {
    pub fn new(rate: f32) -> Self {
        let (threshold_db, knee, ratio) = (-12f32, 11f32, 8f32);
        let threshold = linear(threshold_db);
        let knee_end_db = threshold_db + knee;
        let knee_end = linear(knee_end_db);
        let slope = 1. / ratio;
        let curve = |x: f32, k: f32| {
            if x < threshold { x } else { threshold + (1. - (-k * (x - threshold)).exp()) / k }
        };
        // Find the knee shape whose slope at its end equals the ratio's.
        let (mut lo, mut hi, mut k) = (0.1f32, 10000f32, 5f32);
        for _ in 0..15 {
            let (x, x2) = (knee_end, knee_end * 1.001);
            let m = (decibels(curve(x2, k)) - decibels(curve(x, k))) / (decibels(x2) - decibels(x));
            if m < slope {
                hi = k;
            } else {
                lo = k;
            }
            k = (lo * hi).sqrt();
        }
        let knee_end_out_db = decibels(curve(knee_end, k));
        let full = linear(knee_end_out_db + slope * (0. - knee_end_db));
        Self {
            threshold,
            knee_end,
            knee_end_db,
            knee_end_out_db,
            slope,
            k,
            makeup: (1. / full).powf(0.6),
            attack: 1. - (-1. / (0.004 * rate)).exp(),
            release: 1. - (-1. / (0.235 * rate)).exp(),
            reduction: 0.,
            delay: vec![[0.; 2]; (0.006 * rate) as usize + 1],
            cursor: 0,
        }
    }
    fn shaped(&self, x: f32) -> f32 {
        if x < self.threshold {
            x
        } else if x < self.knee_end {
            self.threshold + (1. - (-self.k * (x - self.threshold)).exp()) / self.k
        } else {
            linear(self.knee_end_out_db + self.slope * (decibels(x) - self.knee_end_db))
        }
    }
    #[inline]
    pub fn run(&mut self, l: f32, r: f32) -> (f32, f32) {
        let level = l.abs().max(r.abs());
        let wanted = if level > self.threshold { decibels(self.shaped(level) / level) } else { 0. };
        let rate = if wanted < self.reduction { self.attack } else { self.release };
        self.reduction += (wanted - self.reduction) * rate;
        // Look ahead by the same six milliseconds the page does.
        let [dl, dr] = std::mem::replace(&mut self.delay[self.cursor], [l, r]);
        self.cursor = (self.cursor + 1) % self.delay.len();
        let gain = linear(self.reduction) * self.makeup;
        // A short transient may have left the detector by the time it
        // reaches the output. Keep the stereo ratio when bounding that pair.
        let peak = dl.abs().max(dr.abs());
        let linked = if peak * gain > 1. { 1. / peak } else { gain };
        (dl * linked, dr * linked)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partitioned_convolution_matches_the_direct_sum() {
        // A sparse true-stereo response longer than two partitions.
        let frames = 1300;
        let mut impulse = vec![0f32; frames * 4];
        for (frame, channel, value) in [(0, 0, 0.5), (3, 1, -0.25), (700, 2, 0.75), (1299, 3, 1.), (600, 0, 0.125)] {
            impulse[frame * 4 + channel] = value;
        }
        let mut c = Convolver::new(&impulse, 4, 1.);
        let n = 4096;
        let (mut l, mut r) = (vec![0f32; n], vec![0f32; n]);
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / 2147483648. - 1.
        };
        for i in 0..2000 {
            l[i] = noise();
            r[i] = noise();
        }
        let (dry_l, dry_r) = (l.clone(), r.clone());
        for (a, b) in l.chunks_mut(100).zip(r.chunks_mut(100)) {
            c.process(a, b);
        }
        let x = |v: &[f32], i: isize| if i >= 0 { v[i as usize] } else { 0. };
        for i in BLOCK..n {
            let j = (i - BLOCK) as isize;
            let want_l = 0.5 * x(&dry_l, j) + 0.125 * x(&dry_l, j - 600) + 0.75 * x(&dry_r, j - 700);
            let want_r = -0.25 * x(&dry_l, j - 3) + x(&dry_r, j - 1299);
            assert!((l[i] - want_l).abs() < 2e-3 && (r[i] - want_r).abs() < 2e-3, "frame {i}");
        }
    }
    /// What the transform and the room did before they were made fast.
    fn slow_fft(re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = re.len();
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= n {
            for start in (0..n).step_by(size) {
                for k in 0..size / 2 {
                    let turn = 2. * PI * (k * (n / size)) as f32 / n as f32;
                    let c = libm::cosf(turn);
                    let s = libm::sinf(if inverse { turn } else { -turn });
                    let (a, b) = (start + k, start + k + size / 2);
                    let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            size *= 2;
        }
        if inverse {
            let k = 1. / n as f32;
            re.iter_mut().chain(im.iter_mut()).for_each(|v| *v *= k);
        }
    }
    #[test]
    fn a_fast_room_returns_every_bit_of_a_slow_one() {
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as f32 / 2147483648. - 1.
        };
        let frames = 5 * BLOCK + 100;
        for channels in [2, 4] {
            let impulse: Vec<f32> = (0..frames * channels).map(|_| noise() * 0.1).collect();
            // Sound, a pause shorter than the room, sound on one side, then silence.
            let input: Vec<[f32; 2]> = (0..24 * BLOCK)
                .map(|i| match i / BLOCK {
                    0..3 | 6..8 => [noise(), noise()],
                    10..13 => [0., noise()],
                    _ => [0.; 2],
                })
                .collect();
            let mut c = Convolver::new(&impulse, channels, 1.);
            let (mut l, mut r): (Vec<f32>, Vec<f32>) = input.iter().map(|x| (x[0], x[1])).unzip();
            for (a, b) in l.chunks_mut(100).zip(r.chunks_mut(100)) {
                c.process(a, b);
            }
            let spectrum = |samples: &dyn Fn(usize) -> f32, from: usize, count: usize| {
                let mut re = vec![0f32; 2 * BLOCK];
                (0..count).for_each(|i| re[from + i] = samples(i));
                let mut im = vec![0f32; 2 * BLOCK];
                slow_fft(&mut re, &mut im, false);
                (re, im)
            };
            let parts = frames.div_ceil(BLOCK);
            let response: Vec<Vec<_>> = (0..channels)
                .map(|c| (0..parts).map(|p| spectrum(&|i| impulse[(p * BLOCK + i) * channels + c], 0, BLOCK.min(frames - p * BLOCK))).collect())
                .collect();
            let history: Vec<Vec<_>> = (0..2)
                .map(|side| {
                    (0..24)
                        .map(|k| {
                            let first = if k == 0 { BLOCK } else { 0 };
                            spectrum(&|i| input[(k * BLOCK + first + i) - BLOCK][side], first, 2 * BLOCK - first)
                        })
                        .collect()
                })
                .collect();
            for k in 0..23 {
                for (output, heard) in [&l, &r].into_iter().enumerate() {
                    let (mut re, mut im) = (vec![0f32; 2 * BLOCK], vec![0f32; 2 * BLOCK]);
                    for side in 0..2 {
                        let path = match (channels, side == output) {
                            (4, _) => 2 * side + output,
                            (_, true) => side,
                            _ => continue,
                        };
                        for p in 0..parts.min(k + 1) {
                            let ((xr, xi), (hr, hi)) = (&history[side][k - p], &response[path][p]);
                            for b in 0..BINS {
                                re[b] += xr[b] * hr[b] - xi[b] * hi[b];
                                im[b] += xr[b] * hi[b] + xi[b] * hr[b];
                            }
                        }
                    }
                    for b in 1..BLOCK {
                        re[2 * BLOCK - b] = re[b];
                        im[2 * BLOCK - b] = -im[b];
                    }
                    slow_fft(&mut re, &mut im, true);
                    for i in 0..BLOCK {
                        // A room that has rung out returns zero instead of its last rounding errors.
                        let (got, want) = (heard[(k + 1) * BLOCK + i], re[BLOCK + i]);
                        assert!(got == want || k > 13 + parts && got == 0., "{channels} channels, block {k}, frame {i}: {got} for {want}");
                    }
                }
            }
        }
    }
    #[test]
    fn leading_silence_pays_for_the_block_delay() {
        let mut impulse = vec![0f32; 2 * 1000];
        impulse[2 * 600] = 1.;
        impulse[2 * 600 + 1] = 1.;
        let mut c = Convolver::new(&impulse, 2, 1.);
        let (mut l, mut r) = (vec![0f32; 2048], vec![0f32; 2048]);
        l[10] = 1.;
        r[20] = -1.;
        c.process(&mut l, &mut r);
        assert!((l[610] - 1.).abs() < 1e-3 && (r[620] + 1.).abs() < 1e-3);
        assert!(l.iter().enumerate().all(|(i, v)| i == 610 || v.abs() < 1e-3));
    }
    #[test]
    fn isolated_transients_preserve_the_stereo_image_at_the_ceiling() {
        for rate in [8000., 44100., 48000., 96000.] {
            let mut limiter = Limiter::new(rate);
            let mut audible = 0;
            for n in 0..2048 {
                let x = if n == 0 { 5. } else { 0. };
                let (l, r) = limiter.run(-0.25 * x, x);
                if r != 0. {
                    assert!(r > 0.999 && r <= 1.);
                    assert_eq!(l, -0.25 * r);
                    audible += 1;
                }
            }
            assert_eq!(audible, 1);
        }
    }

    #[test]
    fn the_limiter_tames_a_full_scale_signal_and_lifts_a_quiet_one() {
        let mut limiter = Limiter::new(48000.);
        let mut loud = 0f32;
        for _ in 0..48000 {
            loud = limiter.run(1.5, 1.5).0;
        }
        assert!(loud < 1.05 && loud > 0.5, "{loud}");
        let mut limiter = Limiter::new(48000.);
        let mut quiet = 0f32;
        for _ in 0..4800 {
            quiet = limiter.run(0.1, 0.1).0;
        }
        assert!(quiet > 0.1 && quiet < 0.25, "{quiet}");
    }
    #[test]
    fn a_parameter_follows_its_schedule() {
        let mut p = Param::new(0.);
        p.set(1., 10);
        p.approach(0., 20, 0.001);
        assert_eq!(p.tick(9, 48000.), 0.);
        assert_eq!(p.tick(10, 48000.), 1.);
        for f in 11..20 {
            assert_eq!(p.tick(f, 48000.), 1.);
        }
        for f in 20..2000 {
            p.tick(f, 48000.);
        }
        assert!(p.value < 1e-6);
        p.approach(0.5, 3000, 1.);
        p.cancel(2500);
        assert_eq!(p.goal(), 0.);
        p.line(0.5, 4000, 4100);
        for f in 2000..4100 {
            p.tick(f, 48000.);
            let expected = f.saturating_sub(3999) as f32 / 200.;
            assert!((p.value - expected).abs() < 1e-4, "{} at {f}", p.value);
        }
        assert_eq!(p.tick(4100, 48000.), 0.5);
        assert_eq!(p.tick(5000, 48000.), 0.5);
    }
}
