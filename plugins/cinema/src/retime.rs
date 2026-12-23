//! Integrate the authored rate exactly, not once per frame or shutter sample.
//! A mixed curve is still cubic between adjacent keys. Cache the integral
//! there so random access and event inversion share one immutable clock.
use super::{Key, Mode, Track};

#[derive(Clone)]
struct Span {
    start: f64,
    length: f64,
    area: f64,
    end_area: f64,
    // speed at local u in [0,1] = a + b*u + c*u² + d*u³
    speed: [f64; 4],
}

fn coefficients(keys: &[Key], mode: Mode, start: f64, width: f64) -> [f64; 4] {
    let end = keys.partition_point(|k| k.frame as f64 <= start);
    if end == 0 {
        return [keys.first().map_or(0., |k| k.value.unpack().x), 0., 0., 0.];
    }
    let a = &keys[end - 1];
    let v = a.value.unpack().x;
    let mode = a.interpolation.unwrap_or(mode);
    if mode == Mode::Hold || end == keys.len() {
        return [v, 0., 0., 0.];
    }
    let b = &keys[end];
    let n = f64::from(b.frame - a.frame);
    let delta = b.value.unpack().x - v;
    let (r, s, t) = if mode == Mode::Linear {
        (delta, 0., 0.)
    } else {
        let first = a.out_tangent.map_or(0., |x| x.unpack().x) * n;
        let last = b.in_tangent.map_or(0., |x| x.unpack().x) * n;
        (
            first,
            3. * delta - 2. * first - last,
            -2. * delta + first + last,
        )
    };
    // Change basis to the current common interval of all layers.
    let x = (start - f64::from(a.frame)) / n;
    let y = width / n;
    [
        v + x * (r + x * (s + x * t)),
        y * (r + x * (2. * s + 3. * x * t)),
        y * y * (s + 3. * x * t),
        y * y * y * t,
    ]
}

impl Span {
    fn rate(&self, u: f64) -> f64 {
        let [a, b, c, d] = self.speed;
        a + u * (b + u * (c + u * d))
    }
    fn integrated(&self, u: f64) -> f64 {
        let [a, b, c, d] = self.speed;
        self.area + self.length * u * (a + u * (b / 2. + u * (c / 3. + u * d / 4.)))
    }
    fn roots(&self) -> Vec<f64> {
        // Split at roots of the derivative. The rate is monotone on every
        // part, so bisection finds any reversal including a subframe one.
        let [_, a, b, c] = self.speed;
        let d = b * b - 3. * c * a;
        let mut roots = vec![0., 1.];
        let mut add = |u: f64| {
            if 0. < u && u < 1. {
                roots.push(u)
            }
        };
        if c == 0. {
            if b != 0. {
                add(-a / (2. * b))
            }
        } else if d >= 0. {
            let v = -b - d.sqrt().copysign(b);
            add(v / (3. * c));
            if v != 0. {
                add(a / v)
            }
        }
        roots.sort_by(f64::total_cmp);
        roots.dedup();
        roots
    }
}
#[derive(Clone)]
pub(super) struct Map {
    spans: Vec<Span>,
    pub distance: [f64; 2],
    pub speed: [f64; 2],
}

fn include(range: &mut [f64; 2], v: f64) {
    range[0] = range[0].min(v);
    range[1] = range[1].max(v);
}

impl Map {
    pub fn build(track: &Track, range: [u32; 2]) -> Self {
        let mut frames = range.to_vec();
        if let Track::Animated(c) = track {
            frames.extend(c.keys.iter().map(|k| k.frame));
            frames.extend(
                c.additive
                    .iter()
                    .flat_map(|l| l.keys.iter().map(|k| k.frame)),
            );
        }
        frames.sort_unstable();
        frames.dedup();
        let mut speed = [f64::INFINITY, f64::NEG_INFINITY];
        let mut distance = [0., 0.];
        let mut area = 0.;
        let mut spans = Vec::with_capacity(frames.len());
        for pair in frames.windows(2) {
            let start = f64::from(pair[0]);
            let length = f64::from(pair[1] - pair[0]);
            let factors = match track {
                Track::Constant(n) => [n.unpack().x, 0., 0., 0.],
                Track::Animated(c) => {
                    let mut sum = coefficients(&c.keys, c.interpolation, start, length);
                    for layer in &c.additive {
                        let weight = layer.weight;
                        let add = coefficients(&layer.keys, layer.interpolation, start, length);
                        for i in 0..4 {
                            sum[i] += weight * add[i];
                        }
                    }
                    sum
                }
            };
            let mut span = Span {
                start,
                length,
                area,
                end_area: area,
                speed: factors,
            };
            let roots = span.roots();
            for &u in &roots {
                include(&mut speed, span.rate(u))
            }
            for pair in roots.windows(2) {
                let (mut l, mut h) = (pair[0], pair[1]);
                let (a, b) = (span.rate(l), span.rate(h));
                if a == 0. {
                    include(&mut distance, span.integrated(l))
                }
                if b == 0. {
                    include(&mut distance, span.integrated(h))
                }
                if (a < 0. && b > 0.) || (a > 0. && b < 0.) {
                    for _ in 0..55 {
                        let mid = (l + h) * 0.5;
                        if (span.rate(mid) < 0.) == (a < 0.) {
                            l = mid
                        } else {
                            h = mid
                        }
                    }
                    include(&mut distance, span.integrated((l + h) * 0.5));
                }
            }
            area = span.integrated(1.);
            span.end_area = area;
            include(&mut distance, area);
            spans.push(span);
        }
        // An endpoint key may explicitly switch the rate at the end. It
        // contributes no duration but remains subject to the same limits.
        include(&mut speed, track.value(f64::from(range[1])).x);
        Self {
            spans,
            distance,
            speed,
        }
    }
    pub fn at(&self, frame: f64) -> f64 {
        let idx = self.spans.partition_point(|s| s.start <= frame);
        let Some(s) = self.spans.get(idx.saturating_sub(1)) else {
            return 0.;
        };
        s.integrated(((frame - s.start) / s.length).clamp(0., 1.))
    }
    pub fn invert(&self, area: f64) -> f64 {
        // Only positive-rate shots can carry event audio. Within a span this
        // inverts a monotone quartic, even for a very slow camera shot.
        let index = self.spans.partition_point(|s| s.end_area < area);
        let Some(s) = self
            .spans
            .get(index.min(self.spans.len().saturating_sub(1)))
        else {
            return 0.;
        };
        let mut low = 0.;
        let mut high = 1.;
        for _ in 0..56 {
            let mid = (low + high) * 0.5;
            if s.integrated(mid) < area {
                low = mid
            } else {
                high = mid
            }
        }
        s.start + s.length * ((low + high) * 0.5)
    }

    /// Split the integral at rate sign changes for deterministic inverse
    /// camera lookup even on reversal, hold and discontinuous speed keys.
    pub fn monotone_keys(&self) -> Vec<f64> {
        let mut keys=Vec::new();
        for s in &self.spans {
            keys.push(s.start);
            for pair in s.roots().windows(2) {
                let (mut lo,mut hi)=(pair[0],pair[1]);
                let (a,b)=(s.rate(lo),s.rate(hi));
                if a*b<0. {
                    for _ in 0..56 {
                        let mid=(lo+hi)*0.5;
                        if (s.rate(mid)<0.)==(a<0.) {lo=mid} else {hi=mid}
                    }
                    keys.push(s.start+s.length*(lo+hi)*0.5);
                } else if b==0. && hi<1. {
                    keys.push(s.start+s.length*hi);
                }
            }
        }
        if let Some(last)=self.spans.last(){keys.push(last.start+last.length);}
        keys
    }
}
