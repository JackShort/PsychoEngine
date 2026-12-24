//! Candidate localization is separate from explicit, reviewed repairs.
//! Operate on individual channels so a single fault cannot disturb its peer.
use crate::{RATE, sound::Frame};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use world::Result;

const SIDE: usize = 32;
const ORDER: usize = 8;
pub const LIMIT: usize = 4096;
const FLOOR: f64 = 0.02;
const CONTRAST: f64 = 10.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Channel {
    Left,
    Right,
    Both,
}

impl Channel {
    fn mask(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Both => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    pub start: usize,
    pub end: usize,
    pub channel: Channel,
}

pub fn validate(regions: &[Region], n: usize) -> Result<usize> {
    if !(1..=LIMIT).contains(&regions.len()) {
        return Err(format!("repairClicks requires 1..{LIMIT} regions"));
    }
    let mut work = 0;
    for (i, r) in regions.iter().enumerate() {
        if !(1..=ORDER).contains(&r.end.saturating_sub(r.start))
            || r.start < SIDE
            || r.end > n.saturating_sub(SIDE)
        {
            return Err(format!(
                "region {i} needs 1..8 frames and 32 intact frames on both sides"
            ));
        }
        // Read every neighbourhood from the same immutable input, in any
        // order. Shared *clean* context is fine. Dirty context is not.
        for other in &regions[..i] {
            if r.channel.mask() & other.channel.mask() != 0
                && r.start < other.end + SIDE
                && other.start < r.end + SIDE
            {
                return Err(format!(
                    "region {i} overlaps a repair or its 32-frame same-channel context"
                ));
            }
        }
        work += r.channel.mask().count_ones() as usize * 16_384;
    }
    Ok(work)
}

// The fourth backward difference removes constant, linear, quadratic and
// cubic trends. An isolated corrupted sample affects five consecutive
// residuals, from its own index through four frames beyond it.
fn residual(x: &[Frame], i: usize, ch: usize) -> f64 {
    let y = |offset: usize| f64::from(x[i - offset][ch]);
    (y(0) + y(4)) - 4. * (y(1) + y(3)) + 6. * y(2)
}

pub fn scan(data: &[Frame]) -> Value {
    let mut hits = Vec::new();
    let (mut total, mut dense, mut edge, mut masked) = (0, 0, 0, 0);
    let mut span = [None, None];
    for i in 4..=data.len() {
        for ch in 0..2 {
            if i < data.len() && residual(data, i, ch).abs() >= FLOOR {
                let pair = span[ch].get_or_insert((i, i));
                pair.1 = i;
                continue;
            }
            let Some((a, last)) = span[ch] else { continue };
            // Bridge up to four quiet residuals inside a short flat burst.
            if i < data.len() && i - last <= 4 {
                continue;
            }
            span[ch] = None;
            if !(5..=ORDER + 4).contains(&(last + 1 - a)) {
                dense += 1;
                continue;
            }
            let b = last - 3;
            if a < SIDE || b + SIDE > data.len() {
                edge += 1;
                continue;
            }
            let mut power = 0.;
            for k in (a - SIDE + 4..a).chain(b + 4..b + SIDE) {
                let v = residual(data, k, ch);
                power += v * v;
            }
            let rms = f64::sqrt(power / (2 * (SIDE - 4)) as f64);
            let boundary = residual(data, a, ch)
                .abs()
                .min(residual(data, last, ch).abs());
            if boundary < CONTRAST * rms {
                masked += 1;
                continue;
            }
            total += 1;
            if hits.len() < LIMIT {
                let channel = if ch == 0 {
                    Channel::Left
                } else {
                    Channel::Right
                };
                hits.push(json!({"region": Region { start: a, end: b, channel },
                    "boundaryResidual": boundary, "contextRms": rms}));
            }
        }
    }
    json!({"sampleRate": RATE, "frames": data.len(), "contextFrames": SIDE,
        "maximumWidth": ORDER, "threshold": FLOOR, "minimumContrast": CONTRAST,
        "method": "fourthDifference", "candidates": hits, "total": total,
        "omitted": total - hits.len(), "excluded": {"width": dense, "edge": edge, "context": masked}})
}

type Row = [f64; ORDER];

#[derive(Default)]
struct Fit {
    normal: [Row; ORDER],
    target: Row,
}

impl Fit {
    fn observe(&mut self, a: Row, b: f64) {
        for (i, x) in a.iter().enumerate() {
            self.target[i] += x * b;
            for (j, y) in a.iter().enumerate() {
                self.normal[i][j] += x * y;
            }
        }
    }

    fn solve(mut self, n: usize) -> Result<Row> {
        // Ridge regularization keeps zero, DC and periodic signals well
        // conditioned. Eliminate a positive-definite system of size <= 8.
        let trace = (0..n).map(|i| self.normal[i][i]).sum::<f64>();
        let ridge = 1e-12 + 1e-8 * trace / (n as f64);
        for i in 0..n {
            self.normal[i][i] += ridge;
        }
        let mut x = [0.; ORDER];
        for i in 0..n {
            let pivot = self.normal[i][i];
            if !pivot.is_finite() || pivot <= 0. {
                return Err("unstable repair model".into());
            }
            for j in i + 1..n {
                let k = self.normal[j][i] / pivot;
                for t in i + 1..n {
                    self.normal[j][t] -= k * self.normal[i][t];
                }
                self.target[j] -= k * self.target[i];
            }
        }
        for i in (0..n).rev() {
            let mut y = self.target[i];
            for (j, value) in x.iter().enumerate().take(n).skip(i + 1) {
                y -= self.normal[i][j] * value;
            }
            x[i] = y / self.normal[i][i];
        }
        Ok(x)
    }
}

fn interpolate(data: &[Frame], r: &Region, ch: usize) -> Result<Row> {
    let mut model = Fit::default();
    let mut peak = 0f64;
    for side in [&data[r.start - SIDE..r.start], &data[r.end..r.end + SIDE]] {
        for window in side.windows(ORDER + 1) {
            for reverse in [false, true] {
                let at = |i: usize| f64::from(window[if reverse { i } else { ORDER - i }][ch]);
                model.observe(std::array::from_fn(|i| at(i + 1)), at(0));
            }
        }
        for frame in side {
            peak = peak.max(f64::from(frame[ch]).abs());
        }
    }
    let coeff = model.solve(ORDER)?;
    // Find the missing samples jointly, minimizing prediction error in
    // both directions. Never feed one predicted sample into the next.
    let width = r.end - r.start;
    let mut gap = Fit::default();
    for i in 0..width + ORDER {
        for reverse in [false, true] {
            let mut row = [0.; ORDER];
            let mut known = 0.;
            for k in 0..=ORDER {
                let at = if reverse {
                    r.end - 1 + k - i
                } else {
                    r.start + i - k
                };
                let w = if k == 0 { 1. } else { -coeff[k - 1] };
                if (r.start..r.end).contains(&at) {
                    row[at - r.start] = w;
                } else {
                    known += w * f64::from(data[at][ch]);
                }
            }
            gap.observe(row, -known);
        }
    }
    let mut out = gap.solve(width)?;
    // Limit extrapolation on noise and attacks. A silent context stays
    // silent. Existing levels above full scale remain valid for later edits.
    let limit = if peak <= 1. {
        (1.12 * peak).min(32767. / 32768.)
    } else {
        peak
    };
    for x in out.iter_mut().take(width) {
        if !x.is_finite() {
            return Err("nonfinite click interpolation".into());
        }
        *x = x.clamp(-limit, limit);
    }
    Ok(out)
}

pub fn repair(source: &[Frame], output: &mut [Frame], regions: &[Region]) -> Result<()> {
    for r in regions {
        for ch in 0..2 {
            if r.channel.mask() & (1 << ch) != 0 {
                let fit = interpolate(source, r, ch)?;
                for (frame, value) in output[r.start..r.end].iter_mut().zip(fit) {
                    frame[ch] = value as f32;
                }
            }
        }
    }
    Ok(())
}
