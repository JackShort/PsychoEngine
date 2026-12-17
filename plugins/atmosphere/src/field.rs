//! Stateless continuous world-space evaluation. The renderer can add fine noise.
//! It must not change these authoritative values.
use super::*;
pub fn row(v: Vec3, w: f32) -> Row {
    [v[0], v[1], v[2], w]
}
pub fn xyz(v: Row) -> Vec3 {
    [v[0], v[1], v[2]]
}
pub fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub fn scale(a: Vec3, t: f32) -> Vec3 {
    [a[0] * t, a[1] * t, a[2] * t]
}
pub fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
pub fn shortest(a: Vec3) -> f32 {
    a[0].min(a[1]).min(a[2])
}
pub fn length(v: Vec3) -> f32 {
    let n = dot(v, v);
    if n < 1e-20 {
        return 0.;
    }
    let mut r = f32::from_bits((n.to_bits() >> 1) + 0x1fc00000);
    r = 0.5 * (r + n / r);
    r = 0.5 * (r + n / r);
    0.5 * (r + n / r)
}
pub fn sat(x: f32) -> f32 {
    x.clamp(0., 1.)
}
pub fn smooth(x: f32) -> f32 {
    let t = sat(x);
    t * t * (3. - 2. * t)
}
pub fn blend(a: f32, b: f32, t: f32) -> f32 {
    if t >= 1. { b } else { a + (b - a) * t }
}
fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    if t >= 1. {
        b
    } else {
        add(a, scale(sub(b, a), t))
    }
}
pub fn inward(d: f32, f: f32) -> f32 {
    if d < 0. {
        0.
    } else if f == 0. {
        1.
    } else {
        smooth(d / f)
    }
}
pub fn hash(mut a: u32) -> u32 {
    a = (a ^ (a >> 16)).wrapping_mul(0x7feb352d);
    a = (a ^ (a >> 15)).wrapping_mul(0x846ca68b);
    a ^ (a >> 16)
}
fn fract(x: f32) -> f32 {
    x - (x as i32) as f32 + ((x < 0. && x != (x as i32) as f32) as u32) as f32
}
fn wave(x: f32) -> f32 {
    let y = 2. * fract(x) - 1.;
    2. * smooth(y.abs()) - 1.
}
pub fn local(p: Vec3, q: Row) -> Vec3 {
    let v = xyz(q);
    let t = cross(v, p);
    add(p, scale(sub(cross(v, t), scale(t, q[3])), 2.))
}
pub fn box_distance(p: Vec3, r: Vec3) -> f32 {
    shortest(sub(r, p.map(f32::abs)))
}
pub fn weight(p: &Packet, b: usize, x: Vec3) -> f32 {
    if b == BEGIN[REGION] {
        return 1.;
    }
    let shape = p[b][1] as u32;
    let delta = sub(x, xyz(p[b + 1]));
    let r = xyz(p[b + 2]);
    let d = if shape == 2 {
        r[0] - length(delta)
    } else {
        let v = local(delta, p[b + 3]);
        if shape == 3 {
            (1. - length([v[0] / r[0], v[1] / r[1], v[2] / r[2]])) * shortest(r)
        } else {
            box_distance(v, r)
        }
    };
    inward(d, p[b + 1][3])
}
pub fn flow(p: &Packet, b: usize, x: Vec3) -> Vec3 {
    let [_, radial, swirl, radius] = p[b + 6];
    if radial == 0. && swirl == 0. {
        return [0.; 3];
    }
    let a = xyz(p[b + 7]);
    let d = sub(x, xyz(p[b + 1]));
    let planar = sub(d, scale(a, dot(d, a)));
    let r = length(planar);
    if r < 0.00001 || r >= radius {
        return [0.; 3];
    }
    let u = r / radius;
    // Finite core removes the discontinuity at the axis. Rational feather is
    // normalized at the core and smoothly vanishes at the outer boundary.
    let f = (1. - smooth(u)) / (1. + p[b + 7][3] * u) * smooth(u * 20.) / r;
    scale(
        add(scale(planar, radial), scale(cross(a, planar), swirl)),
        f,
    )
}
pub fn gust(v: Vec3, turb: f32, scale_m: f32, period: f32, x: Vec3, time: f32, seed: f32) -> Vec3 {
    let phase = time / period + (seed / 16777216.);
    let mut g = scale(v, wave(phase));
    if turb > 0. {
        let q = scale(x, 1. / scale_m);
        for i in 0..3 {
            let a = q[i];
            let b = q[(i + 1) % 3];
            let c = q[(i + 2) % 3];
            let k = phase * (1.5 + i as f32 * 0.31);
            g[i] +=
                turb * (0.65 * wave(a + 0.4 * b + k) + 0.35 * wave(1.7 * c - 0.8 * b - 1.3 * k));
        }
    }
    g
}
// Shape primitive shared by traversal and the projected field. Erosion depends
// on the feature seed, never its slot in the sorted cloud list.
pub fn bank(p: &Packet, b: usize, x: Vec3, time: f32) -> (f32, f32) {
    let c = p[b + 1];
    let e = p[b + 2];
    let d = sub(x, xyz(c));
    let h = d[1] / e[1];
    let u = d[0] / e[0];
    let v = d[2] / e[2];
    if u.abs() > 2.3 || v.abs() > 2.3 || h >= 1. || c[3] == 0. || e[3] == 0. {
        return (0., 0.);
    }
    let [anvil, erosion, softness, deform] = p[b + 3];
    let s = p[b][2] / 16777216.;
    let drift = deform * wave(s + time * 0.033);
    let shape = p[b][1] as u32;
    let edge = softness.max(0.006);
    let range = match shape {
        1 => 1. - u.abs().max(v.abs()),
        2 => 1. - u * u - v * v,
        3 => 1. - u * u - v * v + 0.15 * wave(1.35 * u + 1.8 * v + s),
        _ => 1. - (u * u + v * v) * 1.55,
    };
    let f = wave(s + u * 1.5 + 0.23 * v + drift * 0.24);
    let g = wave(2. * s - u * 0.42 + 1.7 * v);
    let cells = if p[b + 5][0] > 0. {
        smooth((c[3] - 0.5 + 0.32 * f + 0.24 * g) / edge + 0.5)
    } else {
        c[3]
    };
    let shape_noise = 0.09 * (f + g) * erosion;
    let shadow =
        smooth((range + shape_noise + anvil * 0.35) / edge) * cells * sat(e[3]) * p[b + 4][3];
    if h <= 0. {
        return (0., shadow);
    }
    let r = range + anvil * smooth((h - 0.58) / 0.32) * 1.45 + shape_noise;
    let profile = match shape {
        1 => 0.,
        2 => 0.5,
        3 => 1.,
        _ => 0.55,
    };
    let k = (h - 0.5) * 2.;
    let edge_xz = smooth((r - k * k * profile) / edge);
    if edge_xz == 0. {
        return (0., shadow);
    }
    let edge_y = smooth(h.min(1. - h) / edge);
    let detail = 0.5 + 0.26 * f + 0.14 * g + 0.10 * wave(4. * h - 2.15 * v + u + s + drift);
    let density = e[3] * cells * edge_xz * edge_y * sat(1. - erosion * detail);
    (density, shadow * smooth((1. - h) / edge))
}

#[derive(Clone, Copy, Default)]
pub struct Reading {
    pub mean: Vec3,
    pub gust: Vec3,
    pub flow: Vec3,
    pub wind: Vec3,
    pub vector: u32,
    pub rain: f32,
    pub snow: f32,
    pub hail: f32,
    pub coverage: f32,
    pub density: f32,
    pub extinction: f32,
    pub direct: f32,
    pub ambient: f32,
    pub cloud: f32,
    pub shadow: f32,
    pub wet: f32,
    pub standing: f32,
    pub cover: f32,
    pub surface: u32,
    pub sheltered: u32,
    pub clipped: u32,
}
impl State {
    pub fn evaluate(&self, x: Vec3, grid: bool) -> Reading {
        let w = self.baseline();
        let mut a = Reading {
            rain: w[1],
            snow: w[2],
            coverage: w[3],
            density: 1.,
            direct: 1.,
            ambient: 1.,
            ..Reading::default()
        };
        if self.active == 0 {
            return a;
        }
        let p = &self.p;
        let mut amplitude = [0.; 3];
        let mut turb = 0.;
        let mut scale_m = 50.;
        let mut period = 6.;
        let mut feature = self.seed() as f32;
        let vectors = !grid || self.mask & 4 != 0;
        let time = p[3][2];
        for j in 0..self.n[REGION] as usize {
            let b = at(REGION, j);
            let t = weight(p, b, x);
            if t <= 0. {
                continue;
            }
            let m = p[b][2] as u32;
            macro_rules! patch {
                ($bit:expr,$dst:expr,$r:expr,$c:expr) => {
                    if m & $bit != 0 {
                        $dst = blend($dst, p[b + $r][$c], t)
                    }
                };
            }
            patch!(1, a.density, 9, 0);
            patch!(2, a.extinction, 9, 1);
            patch!(8, a.coverage, 8, 3);
            patch!(16, a.rain, 8, 0);
            patch!(32, a.snow, 8, 1);
            patch!(64, a.direct, 9, 2);
            patch!(128, a.ambient, 9, 3);
            patch!(256, a.hail, 8, 2);
            if vectors {
                if m & 4 != 0 {
                    a.mean = mix(a.mean, xyz(p[b + 4]), t);
                    if t >= 1. {
                        a.vector = 1;
                    }
                }
                if m & 512 != 0 {
                    amplitude = mix(amplitude, xyz(p[b + 5]), t)
                }
                patch!(1024, turb, 5, 3);
                patch!(2048, scale_m, 6, 0);
                patch!(4096, period, 4, 3);
                if m & (512 | 1024) != 0 {
                    feature = blend(feature, p[b + 2][3], t);
                }
                a.flow = add(a.flow, scale(flow(p, b, x), t));
            }
        }
        if vectors {
            a.gust = gust(amplitude, turb, scale_m, period, x, time, feature);
            a.wind = add(add(a.mean, a.gust), a.flow);
        }
        for j in 0..self.n[CLOUD] as usize {
            let b = at(CLOUD, j);
            if p[b][3] > p[3][3] {
                continue;
            }
            let (cloud, shadow) = bank(p, b, x, time);
            a.cloud += cloud;
            a.shadow = blend(a.shadow, 1., shadow);
        }
        if a.cloud > 0. {
            if a.density + a.cloud > 4. {
                a.clipped |= 1;
            }
            if a.extinction + a.cloud * 0.035 > 1. {
                a.clipped |= 2;
            }
            a.density = (a.density + a.cloud).min(4.);
            a.extinction = sat(a.extinction + a.cloud * 0.035);
            a.coverage = blend(a.coverage, 1., sat(a.cloud));
        }
        a.direct *= 1. - a.shadow;
        if !grid {
            for j in 0..self.n[SURFACE] as usize {
                let b = at(SURFACE, j);
                let d = local(sub(x, xyz(p[b])), p[b + 2]);
                if box_distance(d, xyz(p[b + 1])) >= 0. {
                    a.surface = 1;
                    a.sheltered |= p[b + 1][3] as u32;
                    [a.wet, a.standing, a.cover, _] = p[b + 3];
                }
            }
            if a.sheltered != 0 {
                a.rain = 0.;
                a.snow = 0.;
                a.hail = 0.
            }
        }
        if self.mask & 4 != 0 && a.vector != 0 && dot(a.wind, self.axis).abs() > 10. {
            a.clipped |= 4
        }
        a
    }
}
