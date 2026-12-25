//! Smooth values through given stations, without overshoot.
use crate::kernel::profile::finite;
use crate::kernel::fault::{Fault, Result};

/// Slopes of a cubic through `values` at `knots`. Each is the slope of the
/// parabola through three neighbours, limited so that the curve never leaves
/// the range between two stations (Fritsch and Carlson 1980).
pub fn slopes(knots: &[f64], values: &[f64]) -> Vec<f64> {
    let n = values.len();
    if n < 2 {
        return vec![0.; n];
    }
    let h: Vec<f64> = knots.windows(2).map(|w| (w[1] - w[0]).max(1e-12)).collect();
    let d: Vec<f64> = values.windows(2).zip(&h).map(|(w, h)| (w[1] - w[0]) / h).collect();
    if n == 2 {
        return vec![d[0]; 2];
    }
    let end = |h0: f64, h1: f64, d0: f64, d1: f64| {
        let m = ((2. * h0 + h1) * d0 - h0 * d1) / (h0 + h1);
        if m * d0 <= 0. { 0. } else { m.signum() * m.abs().min(3. * d0.abs()) }
    };
    let mut out = vec![end(h[0], h[1], d[0], d[1])];
    for i in 1..n - 1 {
        out.push(if d[i - 1] * d[i] <= 0. {
            0.
        } else {
            let m = (d[i - 1] * h[i] + d[i] * h[i - 1]) / (h[i - 1] + h[i]);
            m.signum() * m.abs().min(3. * d[i - 1].abs().min(d[i].abs()))
        });
    }
    out.push(end(h[n - 2], h[n - 3], d[n - 2], d[n - 3]));
    out
}

/// Cubic between two values with slopes, `t` from 0 to 1 over a span `h`.
pub fn hermite(a: f64, b: f64, ma: f64, mb: f64, h: f64, t: f64) -> f64 {
    let (t2, t3) = (t * t, t * t * t);
    a * (2. * t3 - 3. * t2 + 1.) + b * (3. * t2 - 2. * t3) + h * (ma * (t3 - 2. * t2 + t) + mb * (t3 - t2))
}

/// Scale factors at evenly spaced stations along a path.
pub struct Scale {
    values: Vec<f64>,
    slopes: Vec<f64>,
}
impl Scale {
    pub fn new(list: &[f64], closed: bool) -> Result<Self> {
        finite("scale", list)?;
        let values = match list {
            [] => vec![1., 1.],
            [x] => vec![*x, *x],
            _ => list.to_vec(),
        };
        let last = values.len() - 1;
        for (i, &x) in values.iter().enumerate() {
            let tip = !closed && (i == 0 || i == last);
            if x < 0. || (x == 0. && !tip) {
                return Err(Fault::new(
                    "scale_range",
                    format!("`scale[{i}]` is {x}. It must be greater than 0. Only the two ends of an open path may shrink to 0."),
                )
                .fix("`scale: [1, 0.5, 0]` tapers to a point"));
            }
        }
        if values.iter().all(|&x| x == 0.) {
            return Err(Fault::new("scale_range", "`scale` is 0 at both ends, which leaves nothing.").fix("`scale: [0, 1, 0]`"));
        }
        if closed && (values[0] - values[last]).abs() > 1e-9 {
            return Err(Fault::new(
                "seam_mismatch",
                format!("The path is closed, but `scale` starts at {} and ends at {}.", values[0], values[last]),
            )
            .fix("end `scale` with the value it starts with"));
        }
        let knots: Vec<f64> = (0..values.len()).map(|i| i as f64).collect();
        let slopes = slopes(&knots, &values);
        Ok(Self { values, slopes })
    }
    pub fn spans(&self) -> usize {
        self.values.len() - 1
    }
    /// Steps per span that keep an outline of this reach within `gap`.
    pub fn steps(&self, reach: f64, gap: f64) -> f64 {
        let bend = (0..self.spans())
            .map(|i| {
                let (d, m, n) = (self.values[i + 1] - self.values[i], self.slopes[i], self.slopes[i + 1]);
                (m - d).abs().max((n - d).abs())
            })
            .fold(0., f64::max);
        (bend * reach / gap * 0.5).sqrt().ceil().clamp(1., 16.)
    }
    pub fn is_even(&self) -> bool {
        self.values.iter().all(|&x| x == self.values[0])
    }
    pub fn max(&self) -> f64 {
        self.values.iter().copied().fold(0., f64::max)
    }
    /// `t` from 0 to 1 along the whole path.
    pub fn at(&self, t: f64) -> f64 {
        let x = t.clamp(0., 1.) * self.spans() as f64;
        let i = (x.floor() as usize).min(self.spans() - 1);
        hermite(self.values[i], self.values[i + 1], self.slopes[i], self.slopes[i + 1], 1., x - i as f64).max(0.)
    }
}
