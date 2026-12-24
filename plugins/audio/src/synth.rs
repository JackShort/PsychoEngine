//! Bounded offline sources. Authored notes and noise share the edit clock
//! with WAVs. A voice's curves are local to that voice, measured in frames.
//! Real-time nodes remain in the embedded versioned DSP library (`dsp.json`).
use crate::{
    RATE,
    sound::{Clip, Marks},
};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;
use world::Result;

pub const MAX_VOICES: usize = 256;
pub const MAX_CONTROL_POINTS: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Wave {
    Sine,
    Sawtooth,
    Square,
    Triangle,
    White,
    Pink,
    Brown,
}

impl Wave {
    fn noise(self) -> bool {
        matches!(self, Self::White | Self::Pink | Self::Brown)
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Param {
    Fixed(f32),
    Linear { keys: Vec<(usize, f32)> },
}

impl Param {
    fn bounds(&self, n: usize, lo: f32, hi: f32) -> Result<(f32, f32)> {
        let mut min = hi;
        let mut max = lo;
        let mut add = |v: f32| -> Result<()> {
            if !(lo..=hi).contains(&v) {
                return Err(format!("control outside {lo}..{hi}"));
            }
            min = min.min(v);
            max = max.max(v);
            Ok(())
        };
        match self {
            Self::Fixed(v) => add(*v)?,
            Self::Linear { keys } => {
                if !(1..=MAX_CONTROL_POINTS).contains(&keys.len())
                    || keys[0].0 != 0
                    || keys.last().unwrap().0 >= n
                    || keys.windows(2).any(|ab| ab[1].0 <= ab[0].0)
                {
                    return Err(format!(
                        "need 1–{MAX_CONTROL_POINTS} increasing key frames from 0 inside voice"
                    ));
                }
                for &(_, v) in keys {
                    add(v)?;
                }
            }
        }
        Ok((min, max))
    }

    fn cursor(&self) -> Control<'_> {
        match self {
            Self::Fixed(v) => Control {
                base: *v,
                from: 0,
                slope: 0.,
                next: &[],
            },
            Self::Linear { keys } => {
                let mut c = Control {
                    base: keys[0].1,
                    from: 0,
                    slope: 0.,
                    next: &keys[1..],
                };
                c.update();
                c
            }
        }
    }
}

struct Control<'a> {
    base: f32,
    from: usize,
    slope: f32,
    next: &'a [(usize, f32)],
}

impl Control<'_> {
    fn update(&mut self) {
        self.slope = self
            .next
            .first()
            .map_or(0., |&(i, v)| (v - self.base) / (i - self.from) as f32);
    }

    #[inline]
    fn at(&mut self, i: usize) -> f32 {
        if let Some((&(frame, value), next)) = self.next.split_first() {
            if frame == i {
                self.base = value;
                self.from = i;
                self.next = next;
                self.update();
            }
        }
        self.base + self.slope * (i - self.from) as f32
    }
}

fn default_gain() -> Param {
    Param::Fixed(0.25)
}
fn center() -> Param {
    Param::Fixed(0.)
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fm {
    pub hz: Param,
    pub depth: Param,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Voice {
    pub wave: Wave,
    #[serde(default)]
    pub at: usize,
    #[serde(default)]
    pub frames: Option<usize>,
    #[serde(default)]
    pub hz: Option<Param>,
    #[serde(default)]
    pub phase: f64,
    #[serde(default)]
    pub fm: Option<Fm>,
    #[serde(default = "default_gain")]
    pub gain: Param,
    #[serde(default = "center")]
    pub pan: Param,
    #[serde(default)]
    pub fade_in: usize,
    #[serde(default)]
    pub fade_out: usize,
    #[serde(default)]
    pub seed: Option<u32>,
}

pub fn validate(frames: usize, voices: &[Voice]) -> Result<usize> {
    if !(1..=MAX_VOICES).contains(&voices.len()) {
        return Err(format!("synth needs 1 to {MAX_VOICES} voices"));
    }
    let mut active = 0;
    for voice in voices {
        let max = frames.saturating_sub(voice.at);
        let n = voice.frames.unwrap_or(max);
        if n == 0 || n > max || voice.fade_in > n || voice.fade_out > n - voice.fade_in {
            return Err("voice or fade outside synth duration".into());
        }
        voice.gain.bounds(n, 0., 8.)?;
        voice.pan.bounds(n, -1., 1.)?;
        if !(0.0..1.0).contains(&voice.phase) {
            return Err("phase must be in [0,1) turns".into());
        }
        if voice.wave.noise() {
            if voice.hz.is_some() || voice.fm.is_some() || voice.phase != 0. {
                return Err("noise has no pitch, phase or FM".into());
            }
        } else {
            let (min, max) = voice
                .hz
                .as_ref()
                .ok_or("oscillator requires hz")?
                .bounds(n, 0.01, 21_600.)?;
            if let Some(fm) = &voice.fm {
                fm.hz.bounds(n, 0., 21_600.)?;
                let (_, depth) = fm.depth.bounds(n, 0., 21_600.)?;
                if min <= depth || max + depth > 21_600. {
                    return Err("FM excursion must stay above 0 and at most 21600 Hz".into());
                }
            }
            if voice.seed.is_some() {
                return Err("seed belongs on a noise voice".into());
            }
        }
        active += n;
    }
    Ok(active)
}

const TABLE: usize = 8192;

fn sine(lut: &[f32], phase: f64) -> f32 {
    let pos = phase * TABLE as f64;
    let i = (pos as usize).min(TABLE - 1);
    lut[i] + (pos - i as f64) as f32 * (lut[i + 1] - lut[i])
}

fn step(phase: f64, delta: f64) -> f64 {
    let p = phase + delta;
    if p >= 1. { p - 1. } else { p }
}

// Two-sided polynomial residual about a wrap discontinuity.
#[inline]
fn blep(t: f64, d: f64) -> f64 {
    if t < d {
        let r = 1. - t / d;
        -r * r
    } else if t > 1. - d {
        let r = 1. - (1. - t) / d;
        r * r
    } else {
        0.
    }
}

#[inline]
fn blamp(t: f64, d: f64) -> f64 {
    let x = t.min(1. - t);
    if x >= d {
        return 0.;
    }
    let r = 1. - x / d;
    (4. / 3.) * d * r * r * r
}

struct Noise {
    state: u32,
    bands: [f32; 11],
    brown: f32,
}

impl Noise {
    fn new(seed: u32) -> Self {
        let mut p = Self {
            state: seed,
            bands: [0.; 11],
            brown: 0.,
        };
        for i in 0..p.bands.len() {
            p.bands[i] = p.white();
        }
        p
    }

    fn white(&mut self) -> f32 {
        // Weyl sequence with an integer avalanche, including seed 0.
        self.state = self.state.wrapping_add(0x9e3779b9);
        let mut x = self.state;
        x = (x ^ (x >> 16)).wrapping_mul(0x7feb352d);
        x = (x ^ (x >> 15)).wrapping_mul(0x846ca68b);
        x ^= x >> 16;
        (x >> 8) as f32 * (1. / 8_388_608.) - 1.
    }

    fn pink(&mut self, i: usize) -> f32 {
        let slot = ((i + 1).trailing_zeros() as usize).min(self.bands.len() - 1);
        self.bands[slot] = self.white();
        (self.white() + self.bands.iter().sum::<f32>()) * 0.18
    }
}

pub fn render(frames: usize, seed: u32, voices: &[Voice]) -> Clip {
    let lut: Vec<_> = (0..=TABLE)
        .map(|i| libm::sin(TAU * i as f64 / TABLE as f64) as f32)
        .collect();
    let mut out = vec![[0.; 2]; frames];
    for (index, v) in voices.iter().enumerate() {
        let n = v.frames.unwrap_or(frames - v.at);
        let mut level = v.gain.cursor();
        let mut pan = v.pan.cursor();
        let mut freq = v.hz.as_ref().map(Param::cursor);
        let mut fm = v.fm.as_ref().map(|v| (v.hz.cursor(), v.depth.cursor(), 0.));
        let mut phase = v.phase;
        let mut noise = Noise::new(
            v.seed
                .unwrap_or_else(|| seed ^ (index as u32).wrapping_mul(0x193a6754)),
        );
        for (i, s) in out[v.at..v.at + n].iter_mut().enumerate() {
            let sample = if let Some(hz) = freq.as_mut() {
                let mut f = f64::from(hz.at(i));
                if let Some((rate, depth, t)) = &mut fm {
                    f += f64::from(depth.at(i) * sine(&lut, *t));
                    *t = step(*t, f64::from(rate.at(i)) / RATE as f64);
                }
                let d = f.clamp(0.0001, 21600.) / RATE as f64;
                let h = step(phase, 0.5);
                let x = match v.wave {
                    Wave::Sawtooth => (2. * phase - 1. - blep(phase, d)) as f32,
                    Wave::Square => {
                        ((if phase < 0.5 { 1. } else { -1. }) + blep(phase, d) - blep(h, d)) as f32
                    }
                    Wave::Triangle => {
                        (1. - 4. * (phase - 0.5).abs() + blamp(phase, d) - blamp(h, d)) as f32
                    }
                    _ => sine(&lut, phase),
                };
                phase = step(phase, d);
                x
            } else {
                match v.wave {
                    Wave::Pink => noise.pink(i),
                    Wave::Brown => {
                        noise.brown = 0.995 * noise.brown + 0.065 * noise.white();
                        noise.brown
                    }
                    _ => noise.white(),
                }
            };
            let amp = level.at(i);
            let at = pan.at(i).clamp(-1., 1.);
            let fade = |x: usize, len: usize| -> f32 {
                if x >= len {
                    return 1.;
                }
                let u = x as f32 / (len - 1).max(1) as f32;
                u * u * (3. - 2. * u)
            };
            let y = sample * amp * fade(i, v.fade_in) * fade(n - 1 - i, v.fade_out);
            s[0] += y * (1. - at).sqrt();
            s[1] += y * (1. + at).sqrt();
        }
    }
    Clip::new(out, Marks::default())
}
