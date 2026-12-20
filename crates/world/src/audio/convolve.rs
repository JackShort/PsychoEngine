//! Deterministic zero-latency partitioned FFT overlap-add stereo convolution.
//! Uses portable scalar IEEE arithmetic and `glam::Vec2::from_angle` (libm) so
//! native and WebAssembly builds produce bit-identical float samples.
use super::*;
use std::sync::{Arc, OnceLock};

/// Maximum impulse response length in frames at 48 kHz (4.0 seconds).
pub const MAX_IR_FRAMES: usize = RATE as usize * 4;
/// Minimum impulse response duration in seconds.
pub const MIN_IR_SECONDS: f32 = 0.05;
/// Maximum impulse response duration in seconds.
pub const MAX_IR_SECONDS: f32 = 4.0;
/// Direct FIR tap count (samples `0..64`) for zero-latency onset.
const DIRECT_LEN: usize = 64;
/// Short FFT stage block size (`h[64..512]`, 7 uniform partitions of 64).
const SHORT_BLOCK: usize = 64;
const SHORT_FFT: usize = SHORT_BLOCK * 2; // 128
const SHORT_BINS: usize = SHORT_FFT / 2 + 1; // 65
const SHORT_PARTS: usize = 7; // covers samples 64..512
/// Long FFT stage block size (`h[512..L]`, up to 374 uniform partitions of 512).
const LONG_BLOCK: usize = 512;
const LONG_FFT: usize = LONG_BLOCK * 2; // 1024
const LONG_BINS: usize = LONG_FFT / 2 + 1; // 513
const LONG_OFFSET: usize = DIRECT_LEN + SHORT_BLOCK * SHORT_PARTS; // 512
/// Safety bound for raw (`normalize: "none"`) impulse peaks.
const MAX_RAW_PEAK: f32 = 16.0;
/// Cap RMS normalization peak so ultra-sparse IRs cannot blow up.
const MAX_RMS_NORM_PEAK: f32 = 4.0;
/// Delay-frame charge per convolution reverb node in continuous budgets.
pub(super) const CONVOLVER_DELAY_CHARGE: u32 = 8192;

pub const IR_PRESETS: &[&str] = &[
    "room",
    "chamber",
    "hall",
    "cathedral",
    "plate",
    "vault",
    "cavern",
];

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum IrNormalize {
    #[default]
    Rms,
    Peak,
    None,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct IrConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decay: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damping: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub predelay: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_seconds: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub normalize: Option<IrNormalize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gain: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum IrSpec {
    Preset(String),
    Config(IrConfig),
}

struct PresetParams {
    decay: f32,
    damping: f32,
    predelay: f32,
    density: f32,
    width: f32,
    seed: u32,
}

fn preset_params(name: &str) -> Option<PresetParams> {
    Some(match name {
        "room" => PresetParams {
            decay: 0.55,
            damping: 0.55,
            predelay: 0.006,
            density: 0.75,
            width: 0.70,
            seed: 0x0101_0001,
        },
        "chamber" => PresetParams {
            decay: 0.95,
            damping: 0.45,
            predelay: 0.012,
            density: 0.85,
            width: 0.85,
            seed: 0x0202_0002,
        },
        "hall" => PresetParams {
            decay: 1.85,
            damping: 0.40,
            predelay: 0.022,
            density: 0.90,
            width: 0.95,
            seed: 0x0303_0003,
        },
        "cathedral" => PresetParams {
            decay: 3.40,
            damping: 0.30,
            predelay: 0.035,
            density: 0.95,
            width: 1.00,
            seed: 0x0404_0004,
        },
        "plate" => PresetParams {
            decay: 1.40,
            damping: 0.25,
            predelay: 0.002,
            density: 1.00,
            width: 0.90,
            seed: 0x0505_0005,
        },
        "vault" => PresetParams {
            decay: 2.20,
            damping: 0.65,
            predelay: 0.018,
            density: 0.80,
            width: 0.80,
            seed: 0x0606_0006,
        },
        "cavern" => PresetParams {
            decay: 3.00,
            damping: 0.50,
            predelay: 0.040,
            density: 0.70,
            width: 1.00,
            seed: 0x0707_0007,
        },
        _ => return None,
    })
}

impl IrSpec {
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Preset(_) => None,
            Self::Config(c) => c.file.as_deref(),
        }
    }
    pub fn validate(&self) -> Result<()> {
        match self {
            Self::Preset(name) => {
                if preset_params(name).is_none() {
                    return Err(format!(
                        "unknown convolution IR preset {name} (use room, chamber, hall, cathedral, plate, vault or cavern)"
                    ));
                }
                Ok(())
            }
            Self::Config(c) => {
                let has_proc = c.preset.is_some()
                    || c.decay.is_some()
                    || c.damping.is_some()
                    || c.predelay.is_some()
                    || c.density.is_some()
                    || c.width.is_some()
                    || c.seed.is_some();
                if let Some(file) = &c.file {
                    if !valid_id(file) {
                        return Err(format!("invalid convolution IR file ID {file}"));
                    }
                    if has_proc {
                        return Err(
                            "convolution IR cannot combine file with preset or procedural fields"
                                .into(),
                        );
                    }
                }
                if let Some(name) = &c.preset
                    && preset_params(name).is_none()
                {
                    return Err(format!(
                        "unknown convolution IR preset {name} (use room, chamber, hall, cathedral, plate, vault or cavern)"
                    ));
                }
                if c.decay
                    .is_some_and(|v| !(MIN_IR_SECONDS..=MAX_IR_SECONDS).contains(&v))
                    || c.damping.is_some_and(|v| !(0.0..=1.0).contains(&v))
                    || c.predelay.is_some_and(|v| !(0.0..=0.25).contains(&v))
                    || c.density.is_some_and(|v| !(0.1..=1.0).contains(&v))
                    || c.width.is_some_and(|v| !(0.0..=1.0).contains(&v))
                    || c.max_seconds
                        .is_some_and(|v| !(MIN_IR_SECONDS..=MAX_IR_SECONDS).contains(&v))
                    || c.gain.is_some_and(|v| !(0.0..=4.0).contains(&v))
                {
                    return Err(
                        "invalid convolution IR parameters (decay/maxSeconds 0.05–4.0 s, damping/width 0–1, predelay 0–0.25 s, density 0.1–1, gain 0–4)".into(),
                    );
                }
                Ok(())
            }
        }
    }
    /// Compile a procedural (preset or parametric) IR immediately.
    /// Returns `Ok(None)` when the spec refers to an imported WAV/stream `file`.
    pub(super) fn compile_procedural(&self) -> Result<Option<Arc<PartitionedIr>>> {
        self.validate()?;
        if self.file().is_some() {
            return Ok(None);
        }
        let cfg = match self {
            Self::Preset(name) => IrConfig {
                preset: Some(name.clone()),
                ..Default::default()
            },
            Self::Config(c) => c.clone(),
        };
        let base = cfg
            .preset
            .as_deref()
            .and_then(preset_params)
            .unwrap_or(PresetParams {
                decay: 1.20,
                damping: 0.45,
                predelay: 0.015,
                density: 0.85,
                width: 0.85,
                seed: 1,
            });
        let decay = cfg.decay.unwrap_or(base.decay);
        let damping = cfg.damping.unwrap_or(base.damping);
        let predelay = cfg.predelay.unwrap_or(base.predelay);
        let density = cfg.density.unwrap_or(base.density);
        let width = cfg.width.unwrap_or(base.width);
        let seed = cfg.seed.unwrap_or(base.seed);
        let max_seconds = cfg.max_seconds.unwrap_or(decay.min(MAX_IR_SECONDS));
        let norm = cfg.normalize.unwrap_or_default();
        let gain = cfg.gain.unwrap_or(1.0);
        let ir = synthesize_ir(
            decay,
            damping,
            predelay,
            density,
            width,
            seed,
            max_seconds,
            norm,
            gain,
        )?;
        Ok(Some(Arc::new(ir)))
    }
    /// Compile an imported WAV or streamed asset into a bounded, normalized IR.
    pub(super) fn compile_from_pcm(&self, pcm: &sample::Pcm) -> Result<Arc<PartitionedIr>> {
        self.validate()?;
        let cfg = match self {
            Self::Config(c) => c,
            Self::Preset(_) => return Err("preset IR does not bind a file".into()),
        };
        let max_seconds = cfg.max_seconds.unwrap_or(MAX_IR_SECONDS);
        let max_out_frames = ((max_seconds * HZ).round() as usize).clamp(1, MAX_IR_FRAMES);
        // Decode only enough source frames to cover `max_out_frames` at `RATE` (+4 for cubic lookahead).
        let src_needed = ((max_out_frames as f64 * f64::from(pcm.hz) / f64::from(RATE)).ceil()
            as usize
            + 4)
        .min(pcm.frames as usize);
        let raw = pcm.decode_all(src_needed)?;
        if raw.is_empty() {
            return Err("empty convolution impulse response".into());
        }
        let mut resampled = if pcm.hz == RATE {
            let take = raw.len().min(max_out_frames);
            raw[..take].to_vec()
        } else {
            let ratio = f64::from(pcm.hz) / f64::from(RATE);
            let out_len = (((raw.len() as f64) / ratio).floor() as usize)
                .clamp(1, max_out_frames);
            let mut out = Vec::with_capacity(out_len);
            let last = raw.len() - 1;
            let at = |idx: isize| raw[idx.clamp(0, last as isize) as usize];
            for i in 0..out_len {
                let pos = i as f64 * ratio;
                let k = pos.floor() as isize;
                let t = (pos - k as f64) as f32;
                let y0 = at(k - 1);
                let y1 = at(k);
                let y2 = at(k + 1);
                let y3 = at(k + 2);
                let c0 = y1;
                let c1 = 0.5 * (y2 - y0);
                let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
                out.push(((c3 * t + c2) * t + c1) * t + c0);
            }
            out
        };
        // Smooth 64-sample cosine fade if the source was truncated to `max_out_frames`.
        let truncated = (raw.len() as f64 / f64::from(pcm.hz)) > (resampled.len() as f64 / f64::from(RATE)) + 1e-4;
        if truncated && resampled.len() > 64 {
            let start = resampled.len() - 64;
            for k in 0..64 {
                let fade = 0.5 * (1.0 + Vec2::from_angle(std::f32::consts::PI * (k as f32 + 0.5) / 64.0).x);
                resampled[start + k] *= fade;
            }
        }
        let norm = cfg.normalize.unwrap_or_default();
        let gain = cfg.gain.unwrap_or(1.0);
        let mut ir = PartitionedIr::from_stereo(resampled, norm, gain)?;
        ir.source = Some(IrSourceMeta {
            frames: pcm.frames,
            channels: pcm.channels,
            hz: pcm.hz,
            encoded: pcm.encoded,
            pcm_bytes: pcm.pcm_bytes(),
            is_stream: pcm.is_stream(),
            codec: pcm.codec_name(),
        });
        Ok(Arc::new(ir))
    }
}

/// Deterministic xorshift32 noise returning values in `[-1, 1)`.
#[inline]
fn next_noise(state: &mut u32) -> f32 {
    let mut n = *state;
    n ^= n << 13;
    n ^= n >> 17;
    n ^= n << 5;
    *state = n;
    (n >> 8) as f32 * (1.0 / 8_388_608.0) - 1.0
}

/// Portable exp(x) using `glam::Vec2::exp` (backed by libm).
#[inline]
fn exp_f32(x: f32) -> f32 {
    Vec2::splat(x).exp().x
}

#[allow(clippy::too_many_arguments)]
fn synthesize_ir(
    decay: f32,
    damping: f32,
    predelay: f32,
    density: f32,
    width: f32,
    seed: u32,
    max_seconds: f32,
    norm: IrNormalize,
    gain: f32,
) -> Result<PartitionedIr> {
    let pre = ((predelay * HZ).round() as usize).min(RATE as usize / 4);
    let total = (((predelay + decay).min(max_seconds) * HZ).round() as usize)
        .clamp(64, MAX_IR_FRAMES);
    let mut ir = vec![Vec2::ZERO; total];
    let mut rng_l = crate::mix(seed ^ 0xA5A5_1337).max(1);
    let mut rng_r = crate::mix(seed.wrapping_mul(0x9E37_79B9) ^ 0x5A5A_7331).max(1);

    // Sparse early reflections in the first 80 ms after predelay.
    let early_count = (8.0 + 16.0 * density).round() as usize;
    let early_span = ((0.080 * HZ) as usize).min(total.saturating_sub(pre));
    if early_span > 1 {
        for r in 0..early_count {
            let frac = (r as f32 + 0.5) / early_count as f32;
            let jitter = 0.5 * (next_noise(&mut rng_l) + 1.0);
            let tap_l = pre + (((frac * frac * 0.75 + 0.25 * frac) * early_span as f32 + jitter * 17.0) as usize).min(early_span - 1);
            let jitter_r = 0.5 * (next_noise(&mut rng_r) + 1.0);
            let tap_r = pre + (((frac * frac * 0.75 + 0.25 * frac) * early_span as f32 + jitter_r * 19.0) as usize).min(early_span - 1);
            let env = exp_f32(-4.5 * frac) * (0.45 + 0.25 * (1.0 - frac));
            let sign_l = if next_noise(&mut rng_l) >= 0.0 { 1.0 } else { -1.0 };
            let sign_r = if next_noise(&mut rng_r) >= 0.0 { 1.0 } else { -1.0 };
            if tap_l < total {
                ir[tap_l].x += env * sign_l;
            }
            if tap_r < total {
                ir[tap_r].y += env * sign_r;
            }
        }
    }

    // Diffuse exponentially decaying stereo tail with time-progressive HF damping.
    // RT60 = -60 dB = exp(-6.9077553) at t = decay.
    let tau = decay.max(0.05) * HZ / 6.907_755_4;
    let attack = ((0.015 * HZ) as usize).max(1);
    let mut lp_l = 0.0f32;
    let mut lp_r = 0.0f32;
    let base_damp = 0.06 + 0.86 * damping;
    let tail_len = total.saturating_sub(pre);
    for k in 0..tail_len {
        let i = pre + k;
        let t_norm = k as f32 / tail_len.max(1) as f32;
        let fade_in = if k < attack {
            k as f32 / attack as f32
        } else {
            1.0
        };
        let env = fade_in * exp_f32(-(k as f32) / tau);
        let nl = next_noise(&mut rng_l);
        let nr = next_noise(&mut rng_r);
        // Density gates sparse samples slightly in lower-density caverns.
        let gate_l = if density < 0.99 && next_noise(&mut rng_l).abs() > density {
            0.35
        } else {
            1.0
        };
        let gate_r = if density < 0.99 && next_noise(&mut rng_r).abs() > density {
            0.35
        } else {
            1.0
        };
        let d = (base_damp * (0.35 + 0.65 * t_norm)).clamp(0.02, 0.985);
        lp_l += (nl * gate_l - lp_l) * (1.0 - d);
        lp_r += (nr * gate_r - lp_r) * (1.0 - d);
        let mid = 0.5 * (lp_l + lp_r);
        let side = 0.5 * (lp_l - lp_r) * width;
        ir[i] += vec2(mid + side, mid - side) * env;
    }

    // Smooth 64-sample cosine fade-out at the end so truncation never clicks.
    let fade_len = 64.min(total);
    let start = total - fade_len;
    for k in 0..fade_len {
        let w = 0.5 * (1.0 + Vec2::from_angle(std::f32::consts::PI * (k as f32 + 0.5) / fade_len as f32).x);
        ir[start + k] *= w;
    }
    PartitionedIr::from_stereo(ir, norm, gain)
}

#[derive(Clone, Copy, Default, Debug)]
struct Complex {
    re: f32,
    im: f32,
}
impl Complex {
    #[inline]
    fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }
    #[inline]
    fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }
    #[inline]
    fn add(self, o: Self) -> Self {
        Self {
            re: self.re + o.re,
            im: self.im + o.im,
        }
    }
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self {
            re: self.re - o.re,
            im: self.im - o.im,
        }
    }
    #[inline]
    fn mul(self, o: Self) -> Self {
        Self {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
}

struct FftPlan {
    n: usize,
    bitrev: Vec<usize>,
    /// Stage twiddles: `twiddles[half + j] = exp(-i * pi * j / half)` for `half = 1, 2, 4, ..., n/2`.
    twiddles: Vec<Complex>,
    inv_n: f32,
}
impl FftPlan {
    fn new(n: usize) -> Self {
        debug_assert!(n.is_power_of_two() && n >= 2);
        let bits = n.trailing_zeros();
        let bitrev = (0..n)
            .map(|i| (i.reverse_bits()) >> (usize::BITS - bits))
            .collect();
        let mut twiddles = vec![Complex::default(); n];
        let mut half = 1usize;
        while half < n {
            let step = -std::f32::consts::PI / half as f32;
            for j in 0..half {
                let rot = Vec2::from_angle(step * j as f32);
                twiddles[half + j] = Complex::new(rot.x, rot.y);
            }
            half <<= 1;
        }
        Self {
            n,
            bitrev,
            twiddles,
            inv_n: 1.0 / n as f32,
        }
    }
    /// In-place radix-2 Cooley-Tukey forward DFT.
    fn forward(&self, buf: &mut [Complex]) {
        let n = self.n;
        for i in 0..n {
            let j = self.bitrev[i];
            if i < j {
                buf.swap(i, j);
            }
        }
        let mut half = 1usize;
        while half < n {
            let step = half << 1;
            let tw = &self.twiddles[half..step];
            let mut base = 0usize;
            while base < n {
                for j in 0..half {
                    let u = buf[base + j];
                    let v = buf[base + j + half].mul(tw[j]);
                    buf[base + j] = u.add(v);
                    buf[base + j + half] = u.sub(v);
                }
                base += step;
            }
            half = step;
        }
    }
    /// In-place inverse DFT of a Hermitian-symmetric spectrum stored in `0..=n/2`.
    fn inverse_real(&self, buf: &mut [Complex]) {
        let n = self.n;
        let half = n / 2;
        buf[0].im = 0.0;
        buf[half].im = 0.0;
        for k in 1..half {
            buf[n - k] = buf[k].conj();
        }
        for c in buf.iter_mut() {
            *c = c.conj();
        }
        self.forward(buf);
        let scale = self.inv_n;
        for c in buf.iter_mut() {
            c.re *= scale;
            c.im = -c.im * scale;
        }
    }
}

fn fft_short() -> &'static FftPlan {
    static PLAN: OnceLock<FftPlan> = OnceLock::new();
    PLAN.get_or_init(|| FftPlan::new(SHORT_FFT))
}
fn fft_long() -> &'static FftPlan {
    static PLAN: OnceLock<FftPlan> = OnceLock::new();
    PLAN.get_or_init(|| FftPlan::new(LONG_FFT))
}

/// Metadata retained when a `PartitionedIr` was compiled from a bound WAV/stream asset.
#[derive(Clone, Copy, Debug)]
pub(super) struct IrSourceMeta {
    pub frames: u32,
    pub channels: u16,
    pub hz: u32,
    pub encoded: usize,
    pub pcm_bytes: usize,
    pub is_stream: bool,
    pub codec: &'static str,
}

/// Immutable, pre-transformed stereo impulse response shared across voices and zones.
#[derive(Debug)]
pub(super) struct PartitionedIr {
    len_frames: u32,
    direct_len: usize,
    direct: [Vec2; DIRECT_LEN],
    /// Short partitions `h[64..512]`: `[part][bin]` for L and R (`<= 7` partitions).
    short_l: Vec<[Complex; SHORT_BINS]>,
    short_r: Vec<[Complex; SHORT_BINS]>,
    /// Long partitions `h[512..L]`: `[part][bin]` for L and R.
    long_l: Vec<[Complex; LONG_BINS]>,
    long_r: Vec<[Complex; LONG_BINS]>,
    pub(super) source: Option<IrSourceMeta>,
}

impl PartitionedIr {
    pub(super) fn len_frames(&self) -> u32 {
        self.len_frames
    }
    pub(super) fn from_stereo(
        mut ir: Vec<Vec2>,
        norm: IrNormalize,
        gain: f32,
    ) -> Result<Self> {
        if ir.is_empty() || ir.len() > MAX_IR_FRAMES {
            return Err("convolution impulse response length must be 1..=192000 frames".into());
        }
        let mut peak = 0.0f32;
        let mut energy = 0.0f64;
        for &s in &ir {
            if !s.is_finite() {
                return Err("non-finite sample in convolution impulse response".into());
            }
            peak = peak.max(s.x.abs()).max(s.y.abs());
            energy += 0.5 * (f64::from(s.x) * f64::from(s.x) + f64::from(s.y) * f64::from(s.y));
        }
        if peak <= 1e-12 {
            return Err("convolution impulse response is silent".into());
        }
        let scale = match norm {
            IrNormalize::Rms => {
                let rms_scale = (1.0 / energy.sqrt().max(1e-12)) as f32;
                let capped = if peak * rms_scale > MAX_RMS_NORM_PEAK {
                    MAX_RMS_NORM_PEAK / peak
                } else {
                    rms_scale
                };
                capped * gain
            }
            IrNormalize::Peak => (1.0 / peak) * gain,
            IrNormalize::None => {
                if peak > MAX_RAW_PEAK {
                    return Err(format!(
                        "unnormalized convolution impulse response peak {peak:.2} exceeds {MAX_RAW_PEAK}"
                    ));
                }
                gain
            }
        };
        if scale != 1.0 {
            for s in &mut ir {
                *s *= scale;
            }
        }

        let len = ir.len();
        let direct_len = len.min(DIRECT_LEN);
        let mut direct = [Vec2::ZERO; DIRECT_LEN];
        direct[..direct_len].copy_from_slice(&ir[..direct_len]);

        // Short FFT partitions for h[64..512]
        let short_end = len.min(LONG_OFFSET);
        let short_count = short_end.saturating_sub(DIRECT_LEN).div_ceil(SHORT_BLOCK);
        let mut short_l = Vec::with_capacity(short_count);
        let mut short_r = Vec::with_capacity(short_count);
        if short_count > 0 {
            let plan = fft_short();
            let mut buf_l = [Complex::default(); SHORT_FFT];
            let mut buf_r = [Complex::default(); SHORT_FFT];
            for p in 0..short_count {
                buf_l.fill(Complex::default());
                buf_r.fill(Complex::default());
                let base = DIRECT_LEN + p * SHORT_BLOCK;
                let count = (short_end - base).min(SHORT_BLOCK);
                for i in 0..count {
                    buf_l[i].re = ir[base + i].x;
                    buf_r[i].re = ir[base + i].y;
                }
                plan.forward(&mut buf_l);
                plan.forward(&mut buf_r);
                let mut spec_l = [Complex::default(); SHORT_BINS];
                let mut spec_r = [Complex::default(); SHORT_BINS];
                spec_l.copy_from_slice(&buf_l[..SHORT_BINS]);
                spec_r.copy_from_slice(&buf_r[..SHORT_BINS]);
                short_l.push(spec_l);
                short_r.push(spec_r);
            }
        }

        // Long FFT partitions for h[512..len]
        let long_count = len.saturating_sub(LONG_OFFSET).div_ceil(LONG_BLOCK);
        let mut long_l = Vec::with_capacity(long_count);
        let mut long_r = Vec::with_capacity(long_count);
        if long_count > 0 {
            let plan = fft_long();
            let mut buf_l = vec![Complex::default(); LONG_FFT];
            let mut buf_r = vec![Complex::default(); LONG_FFT];
            for p in 0..long_count {
                buf_l.fill(Complex::default());
                buf_r.fill(Complex::default());
                let base = LONG_OFFSET + p * LONG_BLOCK;
                let count = (len - base).min(LONG_BLOCK);
                for i in 0..count {
                    buf_l[i].re = ir[base + i].x;
                    buf_r[i].re = ir[base + i].y;
                }
                plan.forward(&mut buf_l);
                plan.forward(&mut buf_r);
                let mut spec_l = [Complex::default(); LONG_BINS];
                let mut spec_r = [Complex::default(); LONG_BINS];
                spec_l.copy_from_slice(&buf_l[..LONG_BINS]);
                spec_r.copy_from_slice(&buf_r[..LONG_BINS]);
                long_l.push(spec_l);
                long_r.push(spec_r);
            }
        }

        Ok(Self {
            len_frames: len as u32,
            direct_len,
            direct,
            short_l,
            short_r,
            long_l,
            long_r,
            source: None,
        })
    }
}

struct Stage<const B: usize, const F: usize, const K: usize> {
    in_buf: [Vec2; B],
    out_buf: [Vec2; B],
    overlap: [Vec2; B],
    pos: usize,
    fdl_l: Vec<[Complex; K]>,
    fdl_r: Vec<[Complex; K]>,
    head: usize,
    scratch: Box<[Complex; F]>,
}
impl<const B: usize, const F: usize, const K: usize> Stage<B, F, K> {
    fn new(parts: usize) -> Self {
        Self {
            in_buf: [Vec2::ZERO; B],
            out_buf: [Vec2::ZERO; B],
            overlap: [Vec2::ZERO; B],
            pos: 0,
            fdl_l: vec![[Complex::default(); K]; parts],
            fdl_r: vec![[Complex::default(); K]; parts],
            head: 0,
            scratch: Box::new([Complex::default(); F]),
        }
    }
    #[inline]
    fn step(
        &mut self,
        input: Vec2,
        ir_l: &[[Complex; K]],
        ir_r: &[[Complex; K]],
        plan: &FftPlan,
    ) -> Vec2 {
        let out = self.out_buf[self.pos];
        self.in_buf[self.pos] = input;
        self.pos += 1;
        if self.pos == B {
            self.pos = 0;
            self.convolve_block(ir_l, ir_r, plan);
        }
        out
    }
    fn convolve_block(
        &mut self,
        ir_l: &[[Complex; K]],
        ir_r: &[[Complex; K]],
        plan: &FftPlan,
    ) {
        let parts = ir_l.len();
        // Forward FFT of left input block -> store in FDL[head].
        for i in 0..B {
            self.scratch[i] = Complex::new(self.in_buf[i].x, 0.0);
        }
        for i in B..F {
            self.scratch[i] = Complex::default();
        }
        plan.forward(&mut self.scratch[..]);
        self.fdl_l[self.head].copy_from_slice(&self.scratch[..K]);

        // Forward FFT of right input block -> store in FDL[head].
        for i in 0..B {
            self.scratch[i] = Complex::new(self.in_buf[i].y, 0.0);
        }
        for i in B..F {
            self.scratch[i] = Complex::default();
        }
        plan.forward(&mut self.scratch[..]);
        self.fdl_r[self.head].copy_from_slice(&self.scratch[..K]);

        // Complex MAC for left channel across all partitions.
        for bin in 0..K {
            self.scratch[bin] = Complex::default();
        }
        for p in 0..parts {
            let slot = (self.head + parts - p) % parts;
            let x = &self.fdl_l[slot];
            let h = &ir_l[p];
            for bin in 0..K {
                let prod = x[bin].mul(h[bin]);
                self.scratch[bin].re += prod.re;
                self.scratch[bin].im += prod.im;
            }
        }
        plan.inverse_real(&mut self.scratch[..]);
        for i in 0..B {
            self.out_buf[i].x = self.overlap[i].x + self.scratch[i].re;
            self.overlap[i].x = self.scratch[B + i].re;
        }

        // Complex MAC for right channel across all partitions.
        for bin in 0..K {
            self.scratch[bin] = Complex::default();
        }
        for p in 0..parts {
            let slot = (self.head + parts - p) % parts;
            let x = &self.fdl_r[slot];
            let h = &ir_r[p];
            for bin in 0..K {
                let prod = x[bin].mul(h[bin]);
                self.scratch[bin].re += prod.re;
                self.scratch[bin].im += prod.im;
            }
        }
        plan.inverse_real(&mut self.scratch[..]);
        for i in 0..B {
            self.out_buf[i].y = self.overlap[i].y + self.scratch[i].re;
            self.overlap[i].y = self.scratch[B + i].re;
        }

        self.head += 1;
        if self.head == parts {
            self.head = 0;
        }
    }
}

/// Zero-latency partitioned overlap-add stereo convolver instance.
pub(super) struct Convolver {
    ir: Arc<PartitionedIr>,
    ring: [Vec2; DIRECT_LEN],
    cursor: usize,
    short: Option<Box<Stage<SHORT_BLOCK, SHORT_FFT, SHORT_BINS>>>,
    long: Option<Box<Stage<LONG_BLOCK, LONG_FFT, LONG_BINS>>>,
}

impl Convolver {
    pub(super) fn new(ir: Arc<PartitionedIr>) -> Self {
        let short = (!ir.short_l.is_empty()).then(|| Box::new(Stage::new(ir.short_l.len())));
        let long = (!ir.long_l.is_empty()).then(|| Box::new(Stage::new(ir.long_l.len())));
        Self {
            ir,
            ring: [Vec2::ZERO; DIRECT_LEN],
            cursor: 0,
            short,
            long,
        }
    }
    pub(super) fn tail_frames(&self) -> u32 {
        self.ir.len_frames()
    }
    #[inline]
    pub(super) fn process_sample(&mut self, input: Vec2) -> Vec2 {
        // Stage 0: Direct FIR for samples 0..64 (zero latency).
        self.ring[self.cursor] = input;
        let mut acc = Vec2::ZERO;
        let len = self.ir.direct_len;
        let mut idx = self.cursor;
        for k in 0..len {
            acc += self.ring[idx] * self.ir.direct[k];
            idx = if idx == 0 { DIRECT_LEN - 1 } else { idx - 1 };
        }
        self.cursor = (self.cursor + 1) & (DIRECT_LEN - 1);

        // Stage 1: Short FFT partitions (h[64..512]).
        if let Some(stage) = &mut self.short {
            acc += stage.step(input, &self.ir.short_l, &self.ir.short_r, fft_short());
        }
        // Stage 2: Long FFT partitions (h[512..L]).
        if let Some(stage) = &mut self.long {
            acc += stage.step(input, &self.ir.long_l, &self.ir.long_r, fft_long());
        }
        acc
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitioned_convolver_matches_direct_fir_at_every_offset() {
        // Build a deterministic stereo IR spanning all 3 stages: direct (0..64),
        // short FFT (64..512), and long FFT (512..1800).
        let len = 1800usize;
        let mut rng = 0x1234_5678u32;
        let ir_samples: Vec<Vec2> = (0..len)
            .map(|i| {
                let env = exp_f32(-(i as f32) / 500.0);
                vec2(next_noise(&mut rng) * env, next_noise(&mut rng) * env)
            })
            .collect();
        let ir = Arc::new(
            PartitionedIr::from_stereo(ir_samples.clone(), IrNormalize::None, 1.0).unwrap(),
        );
        // Impulse at offsets spanning stage boundaries (0, 1, 37, 63, 64, 511, 512, 777).
        for offset in [0usize, 1, 37, 63, 64, 511, 512, 777] {
            let mut conv = Convolver::new(ir.clone());
            let total = offset + len + 64;
            for t in 0..total {
                let inp = if t == offset { Vec2::ONE } else { Vec2::ZERO };
                let out = conv.process_sample(inp);
                let expected = if t >= offset && t < offset + len {
                    ir_samples[t - offset]
                } else {
                    Vec2::ZERO
                };
                assert!(
                    (out.x - expected.x).abs() < 1e-5 && (out.y - expected.y).abs() < 1e-5,
                    "offset {offset} sample {t}: got {out:?}, expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn all_procedural_presets_compile_deterministically_with_bounded_energy() {
        for &name in IR_PRESETS {
            let spec = IrSpec::Preset(name.into());
            let a = spec.compile_procedural().unwrap().unwrap();
            let b = spec.compile_procedural().unwrap().unwrap();
            assert_eq!(a.len_frames(), b.len_frames());
            let mut ca = Convolver::new(a);
            let mut cb = Convolver::new(b);
            let mut energy_l = 0.0f64;
            let mut energy_r = 0.0f64;
            let mut diff = 0.0f64;
            for i in 0..48000 {
                let inp = if i == 0 { Vec2::ONE } else { Vec2::ZERO };
                let xa = ca.process_sample(inp);
                let xb = cb.process_sample(inp);
                assert_eq!(
                    (xa.x.to_bits(), xa.y.to_bits()),
                    (xb.x.to_bits(), xb.y.to_bits()),
                    "preset {name} must be bit-deterministic"
                );
                energy_l += f64::from(xa.x) * f64::from(xa.x);
                energy_r += f64::from(xa.y) * f64::from(xa.y);
                diff += f64::from(xa.x - xa.y).abs();
            }
            assert!(energy_l > 0.1 && energy_r > 0.1, "preset {name} too quiet");
            assert!(diff > 1.0, "preset {name} should have stereo decorrelation");
        }
        assert!(IrSpec::Preset("bogus".into()).validate().is_err());
    }

    fn wav_stereo(rate: u32, frames: &[(i16, i16)]) -> Vec<u8> {
        let data_bytes = (frames.len() * 4) as u32;
        let mut out = b"RIFF".to_vec();
        out.extend((36 + data_bytes).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * 4).to_le_bytes());
        out.extend(4u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(data_bytes.to_le_bytes());
        for &(l, r) in frames {
            out.extend(l.to_le_bytes());
            out.extend(r.to_le_bytes());
        }
        out
    }

    #[test]
    fn graph_reverb_node_supports_procedural_and_imported_wav_ir() {
        // Build a two-tap stereo WAV IR at 48 kHz: L tap at sample 0 (+1.0), R tap at sample 600 (+0.5)
        // (spans both direct stage [0..64] and long FFT stage [512..]).
        let mut taps = vec![(0i16, 0i16); 900];
        taps[0] = (16384, 0);
        taps[600] = (0, 8192);
        let ir_wav = wav_stereo(RATE, &taps);
        // Impulse input WAV (1 sample at +0.5 in both L and R).
        let mut imp = vec![(0i16, 0i16); 1024];
        imp[0] = (16384, 16384);
        let imp_wav = wav_stereo(RATE, &imp);

        let mut bank = Bank::compile(&json!({
            "graphs":{
                "conv_file":{
                    "duration":0.05,"gain":1,"fade":0,
                    "nodes":[
                        {"id":"src","type":"sample","file":"imp"},
                        {"id":"rev","type":"reverb","input":"src","mix":1.0,
                         "ir":{"file":"room_ir","normalize":"none"}}
                    ]
                },
                "conv_preset":{
                    "duration":0.15,"gain":1,"fade":0,
                    "nodes":[
                        {"id":"src","type":"sample","file":"imp"},
                        {"id":"rev","type":"reverb","input":"src","mix":1.0,"ir":"cathedral"}
                    ]
                }
            }
        }))
        .unwrap();
        assert_eq!(bank.sample_ids(), vec!["imp", "room_ir"]);
        // Missing IR binding must fail cleanly.
        assert!(bank.clip("conv_file").is_err());
        bank.bind_sample("imp", &imp_wav).unwrap();
        assert!(bank.clip("conv_file").is_err());
        // Procedural preset graph already works once `imp` is bound.
        let preset_clip = bank.clip("conv_preset").unwrap();
        assert!(preset_clip.levels.peak > 0.001, "cathedral impulse peak: {}", preset_clip.levels.peak);
        // Bind imported IR WAV and verify exact tap positions across direct + long FFT stages.
        bank.bind_sample("room_ir", &ir_wav).unwrap();
        let clip = bank.clip("conv_file").unwrap();
        // L = 0.5 * 0.5 = 0.25 at sample 0, 0 at sample 600.
        assert!((clip.samples[0].x - 0.25).abs() < 1e-5, "{:?}", clip.samples[0]);
        assert!(clip.samples[0].y.abs() < 1e-5);
        // R = 0.5 * 0.25 = 0.125 at sample 600, 0 at sample 0.
        assert!(clip.samples[600].x.abs() < 1e-5);
        assert!((clip.samples[600].y - 0.125).abs() < 1e-5, "{:?}", clip.samples[600]);
        // Inspect reports the bound IR metadata.
        let info = bank.inspect();
        assert_eq!(info["samples"]["ready"], true);
        assert_eq!(info["samples"]["files"]["room_ir"]["irFrames"], 900);

        // Resampling a 24 kHz IR to 48 kHz doubles its frame count and preserves energy.
        let low_ir = wav_stereo(24000, &[(16384, 16384), (8192, -8192), (0, 0), (0, 0)]);
        let mut bank2 = Bank::compile(&json!({
            "graphs":{"g":{"duration":0.02,"gain":1,"fade":0,"nodes":[
                {"id":"n","type":"noise","seed":1},
                {"id":"r","type":"reverb","input":"n","mix":1.0,"ir":{"file":"ir24","normalize":"rms"}}
            ]}}
        }))
        .unwrap();
        bank2.bind_sample("ir24", &low_ir).unwrap();
        assert_eq!(bank2.inspect()["samples"]["files"]["ir24"]["irFrames"], 8);
        assert!(bank2.clip("g").unwrap().levels.peak > 0.05);
    }

    #[test]
    fn zone_crossfading_is_smooth_and_preserves_outgoing_convolution_tails() {
        // Two adjacent zones:
        // - `left_room`: x in [-5, 0], fade 1 m, imported distinct impulse tap at sample 1000 on LEFT channel only.
        // - `right_room`: x in [0, 5], fade 1 m, imported distinct impulse tap at sample 1500 on RIGHT channel only.
        let mut ir_left_taps = vec![(0i16, 0i16); 1600];
        ir_left_taps[1000] = (24000, 0);
        let mut ir_right_taps = vec![(0i16, 0i16); 2000];
        ir_right_taps[1500] = (0, 24000);

        let mut bank = Bank::compile(&json!({
            "graphs":{
                "tone":{"continuous":true,"gain":0.5,"fade":0,"nodes":[
                    {"id":"o","type":"oscillator","hz":330}
                ]}
            },
            "graphMix":{
                "spatial":{"panning":"pan","air":0,"doppler":0,
                    "distance":{"model":"linear","min":1,"max":100,"rolloff":0}},
                "zones":[
                    {"id":"left_room","center":[-2.5,1.5,0],"halfExtents":[2.5,2,4],"fade":1.0,"send":0.8,
                     "ir":{"file":"ir_l","normalize":"none"}},
                    {"id":"right_room","center":[2.5,1.5,0],"halfExtents":[2.5,2,4],"fade":1.0,"send":0.8,
                     "ir":{"file":"ir_r","normalize":"none"}}
                ]
            }
        }))
        .unwrap();
        bank.bind_sample("ir_l", &wav_stereo(RATE, &ir_left_taps)).unwrap();
        bank.bind_sample("ir_r", &wav_stereo(RATE, &ir_right_taps)).unwrap();

        // Source moves smoothly from x = -2 (pure left_room) across boundary x = 0 to x = +2 (pure right_room)
        // over 0.25 s (velocity +16 m/s). Listener stands at x = 0.0 (inside both fades, hearing both returns).
        let req: Request = serde_json::from_value(json!({
            "samples": 24000,
            "listeners": [{"sample": 0, "eye": [0, 1.5, 0.01], "target": [0, 1.5, -1]}],
            "events": [
                {"sample": 0, "cue": "tone", "instance": "m", "at": [-2, 1.5, 0], "velocity": [16, 0, 0]},
                {"sample": 12000, "stop": "m"}
            ]
        }))
        .unwrap();
        let mix = render(&mut bank, &req).unwrap();
        // Verify smooth envelope without abrupt jump at the x = 0 boundary (around sample 6000).
        let boundary_mono: Vec<f32> = mix.frames[4000..10000]
            .iter()
            .map(|f| (f.x + f.y) * 0.5)
            .collect();
        let max_step = boundary_mono
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0f32, f32::max);
        assert!(max_step < 0.08, "unexpected discontinuity crossing zone boundary: {max_step}");

        // Now verify tail continuity specifically:
        // Fire a short 5 ms burst in `left_room`, then immediately teleport source into `right_room` (hard crossing!).
        // Even with a hard jump, `left_room`'s convolution tail MUST still ring out at sample ~1000!
        let mut bank2 = Bank::compile(&json!({
            "graphs":{
                "burst":{"duration":0.01,"gain":0.8,"fade":0,"nodes":[
                    {"id":"n","type":"oscillator","hz":440}
                ]},
                "hum":{"continuous":true,"gain":0.8,"fade":0,"nodes":[
                    {"id":"n","type":"oscillator","hz":440}
                ]}
            },
            "graphMix":{
                "spatial":{"panning":"pan","air":0,"doppler":0,
                    "distance":{"model":"linear","min":1,"max":100,"rolloff":0}},
                "zones":[
                    {"id":"left_room","center":[-2.5,1.5,0],"halfExtents":[2.5,2,4],"fade":0.5,"send":0.9,
                     "ir":{"file":"ir_l","normalize":"none"}},
                    {"id":"right_room","center":[2.5,1.5,0],"halfExtents":[2.5,2,4],"fade":0.5,"send":0.9,
                     "ir":{"file":"ir_r","normalize":"none"}}
                ]
            }
        }))
        .unwrap();
        bank2.bind_sample("ir_l", &wav_stereo(RATE, &ir_left_taps)).unwrap();
        bank2.bind_sample("ir_r", &wav_stereo(RATE, &ir_right_taps)).unwrap();
        let hard_req: Request = serde_json::from_value(json!({
            "samples": 4000,
            "listeners": [{"sample": 0, "eye": [0, 1.5, 0.01], "target": [0, 1.5, -1]}],
            "events": [
                {"sample": 0, "cue": "hum", "instance": "v", "at": [-2, 1.5, 0]},
                {"sample": 256, "move": "v", "at": [2, 1.5, 0]},
                {"sample": 512, "stop": "v"}
            ]
        }))
        .unwrap();
        let hard_mix = render(&mut bank2, &hard_req).unwrap();
        // Left channel must carry `left_room`'s 1000-sample convolution echo from the initial burst (samples 1000..1256)!
        let left_tail_peak = hard_mix.frames[1000..1350]
            .iter()
            .map(|f| f.x.abs())
            .fold(0f32, f32::max);
        // Right channel must carry `right_room`'s 1500-sample convolution echo from after the move (samples 1756..2100)!
        let right_tail_peak = hard_mix.frames[1756..2200]
            .iter()
            .map(|f| f.y.abs())
            .fold(0f32, f32::max);
        assert!(left_tail_peak > 0.1, "outgoing zone convolution tail lost: {left_tail_peak}");
        assert!(right_tail_peak > 0.1, "incoming zone convolution tail missing: {right_tail_peak}");

        // Non-spatial listener convolution zone return also works and preserves stems.
        let mut bank3 = Bank::compile(&json!({
            "graphs":{
                "ping":{"duration":0.01,"gain":0.8,"fade":0,"nodes":[
                    {"id":"o","type":"oscillator","hz":500}
                ]}
            },
            "graphMix":{
                "zones":[
                    {"id":"z1","center":[0,0,0],"halfExtents":[2,2,2],"fade":1.0,"send":0.7,"ir":"hall"},
                    {"id":"z2","center":[3,0,0],"halfExtents":[2,2,2],"fade":1.0,"send":0.7,"ir":"vault"}
                ]
            }
        }))
        .unwrap();
        let non_spatial: Request = serde_json::from_value(json!({
            "samples": 12000,
            "listeners": [
                {"sample": 0, "eye": [0, 0, 0], "target": [0, 0, -1]},
                {"sample": 6000, "eye": [3, 0, 0], "target": [3, 0, -1]}
            ],
            "events": [{"sample": 0, "cue": "ping"}]
        }))
        .unwrap();
        let full = render(&mut bank3, &non_spatial).unwrap();
        let tail_rms: f32 = full.frames[4000..10000]
            .iter()
            .map(|f| f.x * f.x + f.y * f.y)
            .sum::<f32>()
            .sqrt();
        assert!(tail_rms > 0.05, "listener convolution zone tail too quiet: {tail_rms}");
        // Offset crop matches master identically.
        let mut cropped = non_spatial.clone();
        cropped.offset = 3000;
        cropped.samples = 9000;
        assert_eq!(render(&mut bank3, &cropped).unwrap().frames, full.frames[3000..]);
    }
}
