//! Fit linearly transformed cosines (Heitz et al. 2016) to the engine's own
//! specular lobe, `specular()` in main.wgsl with its capped peak, and print
//! the table that area.wgsl reads for rectangle and tube highlights:
//!
//! ```text
//! cargo run --release -p player --example fit_area_lobe > crates/player/src/area_lobe_table.rs
//! ```
//!
//! Run it again whenever `specular()` changes. The fit follows Heitz's
//! reference fitter: for each roughness, from rough to smooth, and each view
//! angle, from normal to grazing, the lobe's reflectance, its Schlick part
//! and mean direction come from importance-sampled quadrature, then a
//! Nelder-Mead search finds the cosine's scales and skew about that
//! direction that minimize the cubed difference to the lobe. Each fit starts
//! from its neighbour's, so neighbouring cells interpolate. `specular()`
//! clamps lobe times Fresnel at 4, which only a metal's lobe reaches: the
//! fit leaves the clamp out and the table keeps the clamped reflectance at
//! a Fresnel factor of one beside it.
use glam::{DMat3, DVec3};

/// Cells per side. Matches `SIZE` in the table and `AREA_LOBE_SIZE` in area.wgsl.
const SIZE: usize = 24;
/// Samples per side of the stratified error and moment estimates.
const ERROR_SAMPLES: usize = 32;
const MOMENT_SAMPLES: usize = 128;
const PI: f64 = std::f64::consts::PI;

fn sat(x: f64) -> f64 {
    x.clamp(0., 1.)
}
/// `specular()` with a Fresnel factor of one and without its clamp: the
/// lobe times the cosine, and the Schlick weight (1 - v.h)^5 at the same
/// half vector.
fn lobe(v: DVec3, l: DVec3, rough: f64) -> (f64, f64) {
    if l.z <= 0. {
        return (0., 0.);
    }
    let h = (v + l) / (v + l).length_squared().max(1e-6).sqrt();
    let (nh, nv, nl) = (sat(h.z), sat(v.z), sat(l.z));
    let a = (rough * rough).max(0.034);
    let distribution = a * a / (PI * (nh * nh * (a * a - 1.) + 1.).powi(2)).max(1e-4);
    let k = (rough + 1.).powi(2) * 0.125;
    let geom = 0.25 / ((nv * (1. - k) + k) * (nl * (1. - k) + k)).max(0.001);
    (distribution * geom * nl, (1. - sat(v.dot(h))).powi(5))
}
/// GGX normals of roughness `alpha`, reflected: the proposal that samples
/// the lobe. Wider than the engine's own where its peak is capped.
fn propose(v: DVec3, alpha: f64, u1: f64, u2: f64) -> DVec3 {
    let phi = 2. * PI * u1;
    let tan2 = alpha * alpha * u2 / (1. - u2);
    let cos = 1. / (1. + tan2).sqrt();
    let sin = (1. - cos * cos).max(0.).sqrt();
    let h = DVec3::new(sin * phi.cos(), sin * phi.sin(), cos);
    2. * v.dot(h) * h - v
}
fn proposal_pdf(v: DVec3, l: DVec3, alpha: f64) -> f64 {
    let h = (v + l).normalize_or_zero();
    let vh = v.dot(h).abs();
    if h.z <= 0. || vh <= 0. {
        return 0.;
    }
    let a2 = alpha * alpha;
    let d = a2 / (PI * (h.z * h.z * (a2 - 1.) + 1.).powi(2));
    d * h.z / (4. * vh)
}
#[derive(Clone, Copy)]
struct Ltc {
    m11: f64,
    m22: f64,
    m13: f64,
    x: DVec3,
    y: DVec3,
    z: DVec3,
    m: DMat3,
    inv: DMat3,
    det: f64,
}
impl Ltc {
    fn new() -> Self {
        let mut l = Ltc { m11: 1., m22: 1., m13: 0., x: DVec3::X, y: DVec3::Y, z: DVec3::Z, m: DMat3::IDENTITY, inv: DMat3::IDENTITY, det: 1. };
        l.update();
        l
    }
    fn update(&mut self) {
        let s = DMat3::from_cols(DVec3::new(self.m11, 0., 0.), DVec3::new(0., self.m22, 0.), DVec3::new(self.m13, 0., 1.));
        self.m = DMat3::from_cols(self.x, self.y, self.z) * s;
        self.inv = self.m.inverse();
        self.det = self.inv.determinant().abs();
    }
    /// Density of the transformed cosine along unit `l`.
    fn eval(&self, l: DVec3) -> f64 {
        let o = self.inv * l;
        let len = o.length();
        (o.z / len).max(0.) / PI * self.det / (len * len * len)
    }
    fn sample(&self, u1: f64, u2: f64) -> DVec3 {
        let (sin, cos) = (u1.sqrt(), (1. - u1).sqrt());
        let phi = 2. * PI * u2;
        (self.m * DVec3::new(sin * phi.cos(), sin * phi.sin(), cos)).normalize()
    }
}
struct Moments {
    reflectance: f64,
    schlick: f64,
    clamped: f64,
    direction: DVec3,
}
fn moments(v: DVec3, rough: f64, alpha: f64) -> Moments {
    let (mut reflectance, mut schlick, mut clamped, mut direction) = (0., 0., 0., DVec3::ZERO);
    for j in 0..MOMENT_SAMPLES {
        for i in 0..MOMENT_SAMPLES {
            let (u1, u2) = ((i as f64 + 0.5) / MOMENT_SAMPLES as f64, (j as f64 + 0.5) / MOMENT_SAMPLES as f64);
            let l = propose(v, alpha, u1, u2);
            let pdf = proposal_pdf(v, l, alpha);
            let (value, weight) = lobe(v, l, rough);
            if pdf > 0. && value > 0. {
                reflectance += value / pdf;
                schlick += value * weight / pdf;
                clamped += value.min(4.) / pdf;
                direction += value / pdf * l;
            }
        }
    }
    let n = (MOMENT_SAMPLES * MOMENT_SAMPLES) as f64;
    direction.y = 0.;
    Moments { reflectance: reflectance / n, schlick: schlick / n, clamped: clamped / n, direction: direction.normalize() }
}
/// Cubed difference between the lobe and the scaled cosine, estimated with
/// samples of both and the balance heuristic.
fn error(ltc: &Ltc, v: DVec3, rough: f64, alpha: f64, reflectance: f64) -> f64 {
    let mut sum = 0.;
    for j in 0..ERROR_SAMPLES {
        for i in 0..ERROR_SAMPLES {
            let (u1, u2) = ((i as f64 + 0.5) / ERROR_SAMPLES as f64, (j as f64 + 0.5) / ERROR_SAMPLES as f64);
            for l in [ltc.sample(u1, u2), propose(v, alpha, u1, u2)] {
                let density = ltc.eval(l);
                let pdf = density + proposal_pdf(v, l, alpha);
                let diff = (lobe(v, l, rough).0 - reflectance * density).abs();
                if pdf > 0. {
                    sum += diff * diff * diff / pdf;
                }
            }
        }
    }
    sum / (ERROR_SAMPLES * ERROR_SAMPLES) as f64
}
fn nelder_mead(start: [f64; 3], delta: f64, iterations: usize, f: impl Fn([f64; 3]) -> f64) -> [f64; 3] {
    let mut points = [start; 4];
    for (k, p) in points.iter_mut().enumerate().skip(1) {
        p[k - 1] += delta;
    }
    let mut values = points.map(&f);
    for _ in 0..iterations {
        let mut order = [0, 1, 2, 3];
        order.sort_by(|&a, &b| values[a].total_cmp(&values[b]));
        points = order.map(|i| points[i]);
        values = order.map(|i| values[i]);
        if (values[3] - values[0]).abs() <= 1e-9 * values[0].abs().max(1e-20) {
            break;
        }
        let centre = std::array::from_fn::<f64, 3, _>(|k| (points[0][k] + points[1][k] + points[2][k]) / 3.);
        let along = |t: f64| std::array::from_fn::<f64, 3, _>(|k| centre[k] + t * (points[3][k] - centre[k]));
        let reflected = along(-1.);
        let fr = f(reflected);
        if fr < values[0] {
            let expanded = along(-2.);
            let fe = f(expanded);
            (points[3], values[3]) = if fe < fr { (expanded, fe) } else { (reflected, fr) };
        } else if fr < values[2] {
            (points[3], values[3]) = (reflected, fr);
        } else {
            let contracted = if fr < values[3] { along(-0.5) } else { along(0.5) };
            let fc = f(contracted);
            if fc < values[3].min(fr) {
                (points[3], values[3]) = (contracted, fc);
            } else {
                for k in 1..4 {
                    points[k] = std::array::from_fn(|c| points[0][c] + 0.5 * (points[k][c] - points[0][c]));
                    values[k] = f(points[k]);
                }
            }
        }
    }
    let best = (0..4).min_by(|&a, &b| values[a].total_cmp(&values[b])).unwrap();
    points[best]
}
fn main() {
    let mut cells = vec![[0f64; 7]; SIZE * SIZE];
    let mut fitted = vec![Ltc::new(); SIZE * SIZE];
    let mut worst = 0f64;
    for a in (0..SIZE).rev() {
        let rough = a as f64 / (SIZE - 1) as f64;
        let alpha = (rough * rough).max(0.034);
        // The proposal covers the capped peak, which is wider than GGX's.
        let wide = alpha.max(0.08);
        let mut ltc = Ltc::new();
        for t in 0..SIZE {
            let x = t as f64 / (SIZE - 1) as f64;
            let theta = (1. - x * x).acos().min(1.5608);
            let v = DVec3::new(theta.sin(), 0., theta.cos());
            let m = moments(v, rough, wide);
            let isotropic = t == 0;
            if isotropic {
                ltc.x = DVec3::X;
                ltc.y = DVec3::Y;
                ltc.z = DVec3::Z;
                if a + 1 < SIZE {
                    let previous = fitted[t * SIZE + a + 1];
                    (ltc.m11, ltc.m22) = (previous.m11, previous.m22);
                } else {
                    (ltc.m11, ltc.m22) = (1., 1.);
                }
                ltc.m13 = 0.;
            } else {
                let l = m.direction;
                ltc.x = DVec3::new(l.z, 0., -l.x);
                ltc.y = DVec3::Y;
                ltc.z = l;
            }
            ltc.update();
            let base = ltc;
            let apply = |p: [f64; 3]| {
                let mut l = base;
                l.m11 = p[0].max(1e-7);
                l.m22 = if isotropic { l.m11 } else { p[1].max(1e-7) };
                l.m13 = if isotropic { 0. } else { p[2] };
                l.update();
                l
            };
            let best = nelder_mead([ltc.m11, ltc.m22, ltc.m13], 0.05, 400, |p| error(&apply(p), v, rough, wide, m.reflectance));
            ltc = apply(best);
            let e = error(&ltc, v, rough, wide, m.reflectance) / m.reflectance.powi(3).max(1e-30);
            worst = worst.max(e);
            fitted[t * SIZE + a] = ltc;
            let inv = ltc.inv / ltc.inv.y_axis.y;
            cells[t * SIZE + a] = [inv.x_axis.x, inv.x_axis.z, inv.z_axis.x, inv.z_axis.z, m.reflectance, m.schlick, m.clamped];
        }
        eprintln!("roughness {rough:.3} fitted");
    }
    eprintln!("largest relative cubed error {worst:.3e}");
    println!("// Linearly transformed cosines fitted to the engine's specular lobe.");
    println!("// Generated by `cargo run --release -p player --example fit_area_lobe`;");
    println!("// do not edit. Run it again whenever `specular()` in main.wgsl changes.");
    println!();
    println!("/// Cells per side: roughness i / (SIZE - 1) across, sqrt(1 - n.v) = j / (SIZE - 1) down.");
    println!("pub const SIZE: usize = {SIZE};");
    println!("/// Per cell, row by row: m00, m20, m02 and m22 of the inverse matrix in a frame of");
    println!("/// the normal and the view's tangent part, scaled so that m11 = 1, then the lobe's");
    println!("/// reflectance, the part of it that Schlick's (1 - v.h)^5 weights, and the");
    println!("/// reflectance with specular()'s clamp at a Fresnel factor of one.");
    println!("pub const CELLS: [[f32; 7]; SIZE * SIZE] = [");
    for c in &cells {
        let row = c.iter().map(|v| format!("{:.6e}", v)).collect::<Vec<_>>().join(", ");
        println!("    [{row}],");
    }
    println!("];");
}
