//! Named counter-based random streams. Save the small public state or resume
//! directly at a word offset. Spatial noise is keyed and consumes no words.
use super::*;
use std::f64::consts::{FRAC_1_SQRT_2, TAU};

fn main_stream() -> String {
    "main".into()
}
fn one() -> f64 {
    1.
}
fn step() -> f64 {
    2.
}
fn octave() -> u8 {
    1
}
fn falloff() -> f64 {
    0.5
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RandomState {
    pub seed: u32,
    #[serde(default = "main_stream")]
    pub stream: String,
    #[serde(default)]
    pub cursor: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    deny_unknown_fields,
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Distribution {
    Uniform {
        #[serde(default)]
        min: f64,
        #[serde(default = "one")]
        max: f64,
    },
    Integer {
        min: i32,
        max: i32,
    },
    Normal {
        #[serde(default)]
        mean: f64,
        #[serde(default = "one")]
        deviation: f64,
    },
    Weighted {
        weights: Vec<f64>,
    },
    Noise {
        points: Vec<[f64; 2]>,
        #[serde(default = "one")]
        wavelength: f64,
        #[serde(default = "octave")]
        octaves: u8,
        #[serde(default = "step")]
        lacunarity: f64,
        #[serde(default = "falloff")]
        persistence: f64,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RandomRequest {
    pub state: RandomState,
    #[serde(default)]
    pub count: Option<usize>,
    pub distribution: Distribution,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draws {
    pub values: Vec<f64>,
    pub next: RandomState,
    pub words: u32,
}

#[derive(Clone, Debug)]
pub struct RandomStream {
    state: RandomState,
    key: u64,
}

// SplitMix64's invertible output permutation, independent of host endianness.
fn scramble(mut v: u64) -> u64 {
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d049bb133111eb);
    v ^ (v >> 31)
}
const STEP: u64 = 0x9e3779b97f4a7c15;
impl RandomStream {
    pub fn new(state: RandomState) -> Result<Self> {
        if !crate::valid_id(&state.stream) {
            return Err("Expected a stable random stream ID".into());
        }
        let mut hash = blake3::Hasher::new();
        hash.update(b"world.random.v1");
        hash.update(&state.seed.to_le_bytes());
        hash.update(state.stream.as_bytes());
        let key = u64::from_le_bytes(
            hash.finalize().as_bytes()[..8]
                .try_into()
                .expect("fixed digest"),
        );
        Ok(Self { state, key })
    }
    pub fn state(&self) -> &RandomState {
        &self.state
    }
    fn word(&mut self) -> Result<u64> {
        let i = self
            .state
            .cursor
            .checked_add(1)
            .ok_or("Random stream exhausted")?;
        self.state.cursor = i;
        Ok(scramble(
            self.key.wrapping_add(u64::from(i).wrapping_mul(STEP)),
        ))
    }
    pub fn unit(&mut self) -> Result<f64> {
        Ok((self.word()? >> 11) as f64 * (1. / 9_007_199_254_740_992.))
    }
    pub fn integer(&mut self, min: i32, max: i32) -> Result<i32> {
        if min > max {
            return Err("Expected min ≤ max".into());
        }
        let n = (i64::from(max) - i64::from(min) + 1) as u64;
        // Rejection keeps each bucket equally probable for non-power-of-two
        // widths, including the two extremes of the signed 32-bit range.
        let threshold = n.wrapping_neg() % n;
        loop {
            let product = u128::from(self.word()?) * u128::from(n);
            if product as u64 >= threshold {
                return Ok((i64::from(min) + (product >> 64) as i64) as i32);
            }
        }
    }
    pub fn fork(&self, index: u32) -> Self {
        // Keep a copy's draw count independent of rejected neighbours. A
        // returned state can always reconstruct the child without its parent.
        let key = scramble(self.key ^ u64::from(index));
        Self::new(RandomState {
            seed: self.state.seed,
            stream: format!("branch.{key:016x}"),
            cursor: 0,
        })
        .expect("generated branch ID")
    }
    fn gradient(&self, p: DVec2, octave: u8) -> f64 {
        let base = p.floor();
        let d = p - base;
        let mut corners = [0.; 4];
        for (i, v) in corners.iter_mut().enumerate() {
            let dx = (i & 1) as i64;
            let dz = (i >> 1) as i64;
            let a = (base.x as i64 + dx) as u64;
            let b = (base.y as i64 + dz) as u64;
            let key = self.key
                ^ scramble(a)
                ^ scramble(b.wrapping_add(STEP)).rotate_left(23)
                ^ u64::from(octave).wrapping_mul(STEP);
            let x = d.x - dx as f64;
            let z = d.y - dz as f64;
            *v = match scramble(key) & 7 {
                0 => x,
                1 => -x,
                2 => z,
                3 => -z,
                4 => (x + z) * FRAC_1_SQRT_2,
                5 => (-x + z) * FRAC_1_SQRT_2,
                6 => (x - z) * FRAC_1_SQRT_2,
                _ => (-x - z) * FRAC_1_SQRT_2,
            };
        }
        let fade = |t: f64| t * t * t * (t * (t * 6. - 15.) + 10.);
        let (u, v) = (fade(d.x), fade(d.y));
        let [a, b, c, d] = corners;
        let lo = a + u * (b - a);
        let hi = c + u * (d - c);
        lo + v * (hi - lo)
    }
}

impl RandomRequest {
    pub fn draw(&self) -> Result<Draws> {
        let mut stream = RandomStream::new(self.state.clone())?;
        let default = match &self.distribution {
            Distribution::Noise { points, .. } => points.len(),
            _ => 1,
        };
        let n = self.count.unwrap_or(default);
        if !(1..=8192).contains(&n) {
            return Err("Expected 1–8192 draws".into());
        }
        let mut values = Vec::with_capacity(n);
        match &self.distribution {
            Distribution::Uniform { min, max } => {
                if !(min < max && (max - min).is_finite()) {
                    return Err("Expected finite min < max".into());
                }
                for _ in 0..n {
                    values.push(min + stream.unit()? * (max - min))
                }
            }
            Distribution::Integer { min, max } => {
                for _ in 0..n {
                    values.push(f64::from(stream.integer(*min, *max)?))
                }
            }
            Distribution::Normal { mean, deviation } => {
                if !(deviation.is_finite() && *deviation > 0. && mean.is_finite()) {
                    return Err("Expected finite mean and positive deviation".into());
                }
                for _ in 0..n {
                    let u = 1. - stream.unit()?;
                    let radius = (-2. * DVec2::splat(u).ln().x).sqrt();
                    values.push(
                        mean + deviation * radius * DVec2::from_angle(TAU * stream.unit()?).x,
                    );
                }
            }
            Distribution::Weighted { weights } => {
                if !(1..=4096).contains(&weights.len())
                    || weights.iter().any(|v| *v < 0. || !v.is_finite())
                {
                    return Err("Expected 1–4096 nonnegative weights".into());
                }
                let mut total = 0.;
                let prefix = weights
                    .iter()
                    .map(|x| {
                        total += *x;
                        total
                    })
                    .collect::<Vec<_>>();
                if !total.is_finite() || total <= 0. {
                    return Err("Weights require a positive finite sum".into());
                }
                for _ in 0..n {
                    let value = (stream.unit()? * total).min(total.next_down());
                    values.push(prefix.partition_point(|&v| v <= value) as f64);
                }
            }
            Distribution::Noise {
                points,
                wavelength,
                octaves,
                lacunarity,
                persistence,
            } => {
                if points.len() != n
                    || points
                        .iter()
                        .flatten()
                        .any(|v| !v.is_finite() || v.abs() > 100_000.)
                    || !(0.001..=1e6).contains(wavelength)
                    || !(1..=10).contains(octaves)
                    || !(1.0..=4.).contains(lacunarity)
                    || !(0.0..=1.).contains(persistence)
                {
                    return Err("Expected XZ noise points within ±100 km, wavelength 0.001–1e6 m, 1–10 octaves, lacunarity 1–4 and persistence 0–1".into());
                }
                for &p in points {
                    let mut p = DVec2::from_array(p) / *wavelength;
                    let (mut sum, mut weight, mut amplitude) = (0., 0., 1.);
                    for octave in 0..*octaves {
                        sum += amplitude * stream.gradient(p, octave);
                        weight += amplitude;
                        amplitude *= persistence;
                        p *= *lacunarity;
                    }
                    values.push(sum / weight);
                }
            }
        }
        if values.iter().any(|v| !v.is_finite()) {
            return Err("Distribution produced nonfinite output".into());
        }
        let words = stream.state.cursor - self.state.cursor;
        Ok(Draws {
            next: stream.state,
            values,
            words,
        })
    }
}
