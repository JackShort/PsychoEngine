//! Polyphase, windowed-sinc interpolation for fractional pitch. Use a
//! narrower passband when advancing more than one source sample per frame.
use super::*;
use std::sync::OnceLock;

const PHASES: usize = 128;
const TAPS: usize = 12;
const RATES: [f32; 8] = [1., 1.125, 1.25, 1.5, 1.75, 2., 3., 4.];
type Weights = [f32; TAPS];
static TABLES: [OnceLock<Vec<Weights>>; 8] = [const { OnceLock::new() }; 8];

fn table(bucket: usize) -> &'static [Weights] {
    TABLES[bucket].get_or_init(|| {
        let cutoff = 0.98 / RATES[bucket];
        (0..PHASES)
            .map(|phase| {
                let shift = phase as f32 / PHASES as f32;
                let mut row = [0.; TAPS];
                let mut sum = 0.;
                for (i, c) in row.iter_mut().enumerate() {
                    let x = (i as f32 - 5. - shift) * std::f32::consts::PI;
                    let sinc = if x == 0. {
                        cutoff
                    } else {
                        Vec2::from_angle(x * cutoff).y / x
                    };
                    let window = 0.5 + 0.5 * Vec2::from_angle(x / 6.).x;
                    *c = sinc * window;
                    sum += *c;
                }
                row.map(|w| w / sum)
            })
            .collect()
    })
}

pub(in crate::audio) struct Reader {
    weights: Option<&'static [Weights]>,
    speed: f64,
    offset: f64,
    looping: bool,
}
impl Reader {
    pub fn interpolated(&self) -> bool {
        self.weights.is_some()
    }
    pub fn new(speed: f64, looping: bool, offset: f64) -> Self {
        let weights = (speed != 1. || offset.fract() != 0.).then(|| {
            table(
                RATES
                    .iter()
                    .position(|s| f64::from(*s) >= speed)
                    .unwrap_or(7),
            )
        });
        Self {
            weights,
            speed,
            offset,
            looping,
        }
    }
    /// Always interpolated, with the passband of the fastest rate a moving
    /// source will reach.
    pub fn moving(speed: f64, fastest: f64, looping: bool, offset: f64) -> Self {
        let bucket = RATES.iter().position(|s| f64::from(*s) >= fastest);
        Self {
            weights: Some(table(bucket.unwrap_or(7))),
            speed,
            offset,
            looping,
        }
    }
    pub fn looping(&self) -> bool {
        self.looping
    }
    pub fn offset(&self) -> f64 {
        self.offset
    }
    pub fn speed(&self) -> f64 {
        self.speed
    }
    pub fn sample(&self, clip: &Clip, frame: u64) -> Vec2 {
        let Some(_) = self.weights else {
            let data = &clip.samples;
            return data[((frame.wrapping_add(self.offset as u64)) % data.len() as u64) as usize];
        };
        let pos = if self.looping {
            (frame as f64 * self.speed).rem_euclid(clip.samples.len() as f64)
        } else {
            frame as f64 * self.speed
        };
        self.at(clip, pos)
    }
    /// Whether `read` can take this position: any when the reader
    /// interpolates, else only a whole frame.
    pub fn reads(&self, travelled: f64) -> bool {
        self.weights.is_some() || travelled.fract() == 0.
    }
    /// One frame of a voice that keeps its own source position.
    pub fn read(&self, clip: &Clip, travelled: f64) -> Vec2 {
        if self.weights.is_some() {
            self.at(clip, travelled)
        } else {
            clip.samples.get(travelled as usize).copied().unwrap_or(Vec2::ZERO)
        }
    }
    /// Read at an accumulated source position, in frames past the offset.
    pub fn at(&self, clip: &Clip, travelled: f64) -> Vec2 {
        let data = &clip.samples;
        let t = self.weights.expect("interpolated reader");
        let raw = travelled + self.offset;
        let x = if self.looping {
            raw.rem_euclid(data.len() as f64)
        } else {
            raw
        };
        let ix = x.floor() as i64;
        let phase = (((x - ix as f64) * (PHASES as f64)) as usize).min(PHASES - 1);
        let n = data.len() as i64;
        let mut sum = Vec2::ZERO;
        for (j, &w) in t[phase].iter().enumerate() {
            let index = ix + j as i64 - 5;
            if self.looping {
                sum += data[index.rem_euclid(n) as usize] * w
            } else if (0..n).contains(&index) {
                sum += data[index as usize] * w
            }
        }
        sum
    }
}
