//! One audible route to the listener: a low-pass for air and obstruction,
//! then either the head model or the stereo fold. Every control ramps
//! linearly to its next lattice value.
use super::head::{Binaural, Ears, Shadow, TAPS};
use super::*;
use crate::audio::{dsp::Filter, graph::Mode};

const GAIN: usize = 0;
const CORNER: usize = 1;
const PAN: usize = 2;
const DELAY: usize = 3;
const ALPHA: usize = 5;
const PINNA: usize = 7;
const N: usize = PINNA + TAPS;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aim([f32; N]);
impl Aim {
    pub fn new(gain: f32, hz: f32, pan: f32, ears: Option<Ears>) -> Self {
        let mut v = [0.; N];
        v[GAIN] = gain;
        v[CORNER] = hz;
        v[PAN] = pan;
        if let Some(e) = ears {
            v[DELAY..ALPHA].copy_from_slice(&e.delay);
            v[ALPHA..PINNA].copy_from_slice(&e.alpha);
            v[PINNA..].copy_from_slice(&e.pinna);
        }
        Self(v)
    }
    /// Keep the direction and filter of `self` and fade its level out.
    pub fn muted(mut self) -> Self {
        self.0[GAIN] = 0.;
        self
    }
}

pub struct Path {
    now: [f32; N],
    step: [f32; N],
    to: [f32; N],
    left: u32,
    filter: Filter,
    ears: Binaural,
}
impl Path {
    pub fn new(start: Aim) -> Self {
        Self {
            now: start.0,
            step: [0.; N],
            to: start.0,
            left: 0,
            filter: Filter::new(Mode::Lowpass, std::f32::consts::FRAC_1_SQRT_2),
            ears: Binaural::new(),
        }
    }
    pub fn target(&self) -> Aim {
        Aim(self.to)
    }
    /// Reach `target` after `frames` samples. Zero frames moves at once.
    pub fn aim(&mut self, target: Aim, frames: u32) {
        self.to = target.0;
        self.left = frames;
        if frames == 0 {
            self.now = target.0;
            return;
        }
        let scale = 1. / frames as f32;
        for i in 0..N {
            self.step[i] = (target.0[i] - self.now[i]) * scale;
        }
    }
    /// Begin in silence and be at the level of the last `aim` when its ramp ends.
    pub fn fade_in(&mut self) {
        if self.left > 0 {
            self.now[GAIN] = 0.;
            self.step[GAIN] = self.to[GAIN] / self.left as f32
        }
    }
    /// Greatest gain until the next `aim`.
    pub fn loudest(&self) -> f32 {
        self.now[GAIN].max(self.to[GAIN])
    }
    /// `n` samples pass that nobody renders.
    pub fn pass(&mut self, n: u32) {
        if n >= self.left {
            self.now = self.to
        } else {
            for i in 0..N {
                self.now[i] += self.step[i] * n as f32
            }
        }
        self.left = self.left.saturating_sub(n);
    }
    /// Fill the filter and the ears after a rest with the samples before this one.
    #[inline(never)]
    pub fn warm(&mut self, past: &[Vec2], panning: Panning, k: &Shadow) {
        // The delays of the ears need all of them, the shadow of the head the last few.
        const SHADOW: usize = 96;
        self.filter.clear();
        self.ears.clear();
        for (i, x) in past.iter().enumerate() {
            let v = self.filter.process(*x, self.now[CORNER]);
            let mono = (v.x + v.y) * 0.5;
            match panning {
                Panning::Pan => (),
                Panning::Binaural if i + SHADOW < past.len() => self.ears.store(mono),
                Panning::Binaural => {
                    self.ears.process(mono, &Self::ears(&self.now), k);
                }
            }
        }
    }
    #[inline(always)]
    fn ears(p: &[f32; N]) -> Ears {
        Ears {
            delay: [p[DELAY], p[DELAY + 1]],
            alpha: [p[ALPHA], p[ALPHA + 1]],
            pinna: [p[PINNA], p[PINNA + 1], p[PINNA + 2], p[PINNA + 3], p[PINNA + 4]],
        }
    }
    pub fn frame(&mut self, x: Vec2, panning: Panning, k: &Shadow) -> Vec2 {
        let p = self.now;
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                self.now = self.to
            } else {
                for i in 0..N {
                    self.now[i] += self.step[i]
                }
            }
        }
        let v = self.filter.process(x, p[CORNER]);
        match panning {
            Panning::Binaural => self.ears.process((v.x + v.y) * 0.5, &Self::ears(&p), k) * p[GAIN],
            Panning::Pan => {
                let v = v * p[GAIN];
                let pan = p[PAN];
                if pan == 0. {
                    return v;
                }
                let turns = pan.abs() * 0.25;
                let rot = vec2(dsp::sin(0.25 - turns), dsp::sin(turns));
                if pan < 0. {
                    vec2(v.x + v.y * rot.y, v.y * rot.x)
                } else {
                    vec2(v.x * rot.x, v.y + v.x * rot.y)
                }
            }
        }
    }
}
