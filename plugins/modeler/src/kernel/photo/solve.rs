//! The search itself. Everything is counted from the middle of the given
//! places and in units of their size, so that no number is large.
use super::{Camera, Coords, LENS, Problem, Solution};
use crate::kernel::fault::{Fault, Result};
use glam::{DMat3, DVec2, DVec3};
use rayon::prelude::*;

/// Numbers of the camera: three turns, three shifts and the lens.
const POSE: usize = 6;
/// Beyond this many unknown numbers there is no hope of settling them.
const LATENT: usize = 24;
/// A length is trusted more than a point.
const FIRM: f64 = 3.;

pub fn unknowns(p: &Problem) -> usize {
    POSE + usize::from(p.fov.is_none()) + latents(p) - usize::from(symmetric(p).is_some())
}
fn latents(p: &Problem) -> usize {
    let of = |c: &Coords| c.iter().filter(|x| x.is_none()).count();
    p.spots.iter().map(|s| of(&s.at)).sum::<usize>() + p.rims.iter().map(|r| of(&r.center) + usize::from(r.radius.is_none())).sum::<usize>()
}
/// Circles about one axis and nothing beside it look the same from every side.
/// Returns that axis and a point on it.
fn symmetric(p: &Problem) -> Option<(DVec3, DVec3)> {
    let first = p.rims.first()?;
    let axis = first.axis.normalize();
    let on = |c: &Coords, from: DVec3| {
        let free = DVec3::from_array(c.map(|x| if x.is_none() { 1. } else { 0. }));
        let d = DVec3::from_array(c.map(|x| x.unwrap_or(0.))) - from * (DVec3::ONE - free);
        // What is not known may only lie along the axis.
        free.cross(axis).length() < 1e-9 && (d - axis * d.dot(axis)).length() < 1e-9
    };
    let from = DVec3::from_array(first.center.map(|x| x.unwrap_or(0.)));
    let all = p.rims.iter().all(|r| r.axis.normalize().cross(axis).length() < 1e-9 && on(&r.center, from)) && p.spots.iter().all(|s| on(&s.at, from));
    all.then_some((axis, from))
}

/// The camera while it is being looked for.
#[derive(Clone, Debug)]
struct State {
    /// Rows are right, up and forward.
    turn: DMat3,
    eye: DVec3,
    /// Natural logarithm of the focal length in picture heights.
    lens: f64,
    /// What is not known of the places, in the order of the problem.
    free: Vec<f64>,
}
impl State {
    fn axes(&self) -> [DVec3; 3] {
        [self.turn.x_axis, self.turn.y_axis, self.turn.z_axis]
    }
    fn focal(&self, height: f64) -> f64 {
        libm::exp(self.lens) * height
    }
}
fn lens(fov: f64) -> f64 {
    libm::log(0.5 / libm::tan(fov.to_radians() * 0.5))
}

/// One line of the least squares: how far off, and how that changes with each
/// unknown number.
struct Row {
    off: f64,
    slope: Vec<f64>,
}

/// The problem in units of its own size.
struct Task<'a> {
    p: &'a Problem,
    middle: DVec3,
    unit: f64,
    /// Points on a rim that take part.
    step: usize,
    front: Option<(DVec3, DVec3)>,
}
/// Known coordinates and which unknown number stands for each of the others.
struct At {
    base: DVec3,
    free: [Option<usize>; 3],
}
impl At {
    fn now(&self, s: &State) -> DVec3 {
        let mut out = self.base;
        for k in 0..3 {
            if let Some(i) = self.free[k] {
                out[k] = s.free[i];
            }
        }
        out
    }
}

impl Task<'_> {
    /// The places in units, spots first and then the rims' centres, and the
    /// number that stands for each rim's radius.
    fn places(&self) -> (Vec<At>, Vec<Option<usize>>) {
        let mut next = 0;
        let mut take = |unknown: bool| {
            next += usize::from(unknown);
            unknown.then(|| next - 1)
        };
        let mut places = vec![];
        let one = |c: &Coords, take: &mut dyn FnMut(bool) -> Option<usize>| {
            let base = DVec3::from_array(std::array::from_fn(|k| c[k].map_or(0., |x| (x - self.middle[k]) / self.unit)));
            At { base, free: c.map(|x| take(x.is_none())) }
        };
        for s in &self.p.spots {
            places.push(one(&s.at, &mut take));
        }
        let mut radii = vec![];
        for r in &self.p.rims {
            places.push(one(&r.center, &mut take));
            radii.push(take(r.radius.is_none()));
        }
        (places, radii)
    }
    fn width(&self) -> usize {
        POSE + 1 + latents(self.p)
    }
    fn radius(&self, i: usize, id: Option<usize>, s: &State) -> f64 {
        id.map_or_else(|| self.p.rims[i].radius.unwrap_or(0.) / self.unit, |k| s.free[k])
    }

    /// Where a place is in the picture, and the change of that with every
    /// unknown number. `moves` are the unknown numbers of the place itself.
    fn see(&self, s: &State, x: DVec3, moves: &[(usize, DVec3)]) -> Option<(DVec2, [Vec<f64>; 2])> {
        let [right, up, fore] = s.axes();
        let f = s.focal(self.p.size.y);
        let d = x - s.eye;
        let (a, b, z) = (d.dot(right), d.dot(up), d.dot(fore));
        if !(z > 1e-3) {
            return None;
        }
        let at = self.p.size * 0.5 + DVec2::new(a, -b) * (f / z);
        let mut slope = [vec![0.; self.width()], vec![0.; self.width()]];
        let mut put = |k: usize, da: f64, db: f64, dz: f64| {
            slope[0][k] += f / z * (da - a / z * dz);
            slope[1][k] -= f / z * (db - b / z * dz);
        };
        // The eye goes around the middle of the places when it turns.
        for (k, w) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
            let v = -w.cross(x);
            put(k, v.dot(right), v.dot(up), v.dot(fore));
        }
        put(3, -1., 0., 0.);
        put(4, 0., -1., 0.);
        put(5, 0., 0., -1.);
        for &(k, v) in moves {
            put(POSE + 1 + k, v.dot(right), v.dot(up), v.dot(fore));
        }
        slope[0][POSE] = f / z * a;
        slope[1][POSE] = -f / z * b;
        Some((at, slope))
    }
    /// The place on a rim that is seen nearest to a point of the picture: its
    /// angle and how it moves with the angle.
    fn nearest(&self, s: &State, center: DVec3, [u, v]: [DVec3; 2], q: DVec2) -> Option<(f64, DVec2, DVec2)> {
        const AROUND: usize = 24;
        let [right, up, fore] = s.axes();
        let f = s.focal(self.p.size.y);
        let see = |t: f64| {
            let (sin, cos) = libm::sincos(t);
            let (x, dx) = (center + u * cos + v * sin - s.eye, v * cos - u * sin);
            let z = x.dot(fore);
            if !(z > 1e-3) {
                return None;
            }
            let p = DVec2::new(x.dot(right), -x.dot(up)) / z;
            let dp = (DVec2::new(dx.dot(right), -dx.dot(up)) - p * dx.dot(fore)) / z;
            Some((self.p.size * 0.5 + p * f, dp * f))
        };
        let step = std::f64::consts::TAU / AROUND as f64;
        let list: [_; AROUND] = std::array::from_fn(|k| see(k as f64 * step));
        let far = |x: &Option<(DVec2, DVec2)>| x.map_or(f64::INFINITY, |x| x.0.distance_squared(q));
        let heart = {
            let x = center - s.eye;
            self.p.size * 0.5 + DVec2::new(x.dot(right), -x.dot(up)) * f / x.dot(fore).max(1e-3)
        };
        // A narrow ellipse comes near on both of its sides, so follow each.
        let mut best: Option<(f64, DVec2, DVec2)> = None;
        for k in 0..AROUND {
            let (here, before, after) = (far(&list[k]), far(&list[(k + AROUND - 1) % AROUND]), far(&list[(k + 1) % AROUND]));
            if !(here <= before && here <= after) {
                continue;
            }
            let Some(mut at) = list[k] else { continue };
            let mut t = k as f64 * step;
            // The foot of the perpendicular lies between these two.
            let (mut lo, mut hi) = (t - step, t + step);
            for _ in 0..24 {
                // An ellipse bends toward its middle.
                let (d, long) = (at.0 - q, at.1.length_squared().max(1e-12));
                let climb = d.dot(at.1);
                if climb > 0. { hi = t } else { lo = t }
                let bent = long - d.dot(at.0 - heart);
                let mut to = t - climb / if bent > 0.05 * long { bent } else { long };
                if !(lo < to && to < hi) {
                    to = (lo + hi) * 0.5;
                }
                if (to - t).abs() < 1e-11 {
                    break;
                }
                let Some(next) = see(to) else { break };
                (t, at) = (to, next);
            }
            if best.is_none_or(|b| at.0.distance_squared(q) < b.1.distance_squared(q)) {
                best = Some((t, at.0, at.1));
            }
        }
        best
    }
    /// All lines, or None when something lies behind the eye.
    fn rows(&self, s: &State) -> Option<Vec<Row>> {
        let (places, radii) = self.places();
        let mut out = vec![];
        let moves = |a: &At| a.free.iter().enumerate().filter_map(|(k, i)| Some(((*i)?, DVec3::AXES[k]))).collect::<Vec<_>>();
        for (spot, a) in self.p.spots.iter().zip(&places) {
            let (at, [x, y]) = self.see(s, a.now(s), &moves(a))?;
            let off = at - spot.pixel;
            out.push(Row { off: off.x, slope: x });
            out.push(Row { off: off.y, slope: y });
        }
        for (i, rim) in self.p.rims.iter().enumerate() {
            let a = &places[self.p.spots.len() + i];
            let r = self.radius(i, radii[i], s);
            if !(r > 1e-6) {
                return None;
            }
            let [u, v] = across(rim.axis);
            for q in rim.on.iter().step_by(self.step) {
                let (t, at, along) = self.nearest(s, a.now(s), [u * r, v * r], *q)?;
                let (sin, cos) = libm::sincos(t);
                let out_ = u * cos + v * sin;
                let mut m = moves(a);
                m.extend(radii[i].map(|k| (k, out_)));
                let (_, [x, y]) = self.see(s, a.now(s) + out_ * r, &m)?;
                // Straight to the nearest place. The tangent would say less at
                // the tip of a narrow ellipse, where it turns in no time.
                let d = at - *q;
                let across = if d.length() > 1e-6 { d.normalize() } else { along.perp().normalize_or(DVec2::X) };
                out.push(Row { off: d.dot(across), slope: x.iter().zip(&y).map(|(x, y)| x * across.x + y * across.y).collect() });
            }
        }
        for l in &self.p.lengths {
            let [a, b] = l.between.map(|i| &places[i]);
            let d = a.now(s) - b.now(s);
            let long = d.length().max(1e-9);
            // Metres at the distance of the thing, seen as pixels.
            let k = FIRM * s.focal(self.p.size.y) / s.eye.length().max(1e-3);
            let mut slope = vec![0.; self.width()];
            for (place, sign) in [(a, 1.), (b, -1.)] {
                for (i, v) in moves(place) {
                    slope[POSE + 1 + i] += sign * k * d.dot(v) / long;
                }
            }
            out.push(Row { off: k * (long - l.metres / self.unit), slope });
        }
        if let Some((_, side)) = self.front {
            // Stay in front of the axis.
            let mut slope = vec![0.; self.width()];
            let k = self.p.size.y;
            for (i, w) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
                slope[i] = k * w.cross(s.eye).dot(side);
            }
            for (i, a) in s.axes().into_iter().enumerate() {
                slope[3 + i] = k * a.dot(side);
            }
            out.push(Row { off: k * s.eye.dot(side), slope });
        }
        Some(out)
    }
    /// The numbers that may change. The lens may be given.
    fn open(&self) -> Vec<usize> {
        (0..self.width()).filter(|&k| k != POSE || self.p.fov.is_none()).collect()
    }
    fn moved(&self, s: &State, by: &[f64]) -> State {
        let w = DVec3::new(by[0], by[1], by[2]);
        let angle = w.length();
        let turned = |v: DVec3| {
            if angle < 1e-15 {
                return v;
            }
            let (k, (sin, cos)) = (w / angle, libm::sincos(angle));
            v * cos + k.cross(v) * sin + k * (k.dot(v) * (1. - cos))
        };
        let [right, up, fore] = s.axes();
        let fore = turned(fore).normalize();
        let right = turned(right);
        let right = (right - fore * right.dot(fore)).normalize();
        let up_ = right.cross(fore);
        debug_assert!(up_.dot(turned(up)) > 0.);
        State {
            turn: DMat3::from_cols(right, up_, fore),
            eye: turned(s.eye) + right * by[3] + up_ * by[4] + fore * by[5],
            lens: (s.lens + by[POSE]).clamp(lens(178.), lens(0.5)),
            free: s.free.iter().zip(&by[POSE + 1..]).map(|(a, b)| a + b).collect(),
        }
    }
    /// Marquardt's way down, `turns` times at most.
    fn down(&self, mut s: State, turns: usize) -> Option<(State, f64)> {
        let open = self.open();
        let mut rows = self.rows(&s)?;
        let mut cost = sum(&rows);
        let mut damp = 1e-3;
        for _ in 0..turns {
            let (a, g) = normal(&rows, &open);
            let mut better = false;
            for _ in 0..8 {
                let mut m = a.clone();
                for (k, line) in m.iter_mut().enumerate() {
                    line[k] += damp * line[k].max(1e-9);
                }
                let by = inverse_times(m, &g).map(|x| {
                    let mut all = vec![0.; self.width()];
                    open.iter().zip(x).for_each(|(&k, x)| all[k] = -x);
                    all
                });
                let tried = by.and_then(|by| {
                    let next = self.moved(&s, &by);
                    let rows = self.rows(&next)?;
                    Some((sum(&rows), next, rows))
                });
                match tried {
                    Some((c, next, r)) if c < cost => {
                        better = cost - c > cost * 1e-12;
                        (s, rows, cost) = (next, r, c);
                        damp = (damp * 0.2).max(1e-12);
                        break;
                    }
                    _ => damp *= 6.,
                }
            }
            if !better {
                break;
            }
        }
        cost.is_finite().then_some((s, cost))
    }

    /// A camera that looks along `turn` and has everything about where the
    /// picture has it. The size on the picture says how far away.
    fn start(&self, turn: DMat3, lens: f64) -> Option<State> {
        let mut s = State { turn, eye: DVec3::ZERO, lens, free: vec![0.; latents(self.p)] };
        let (places, radii) = self.places();
        for id in radii.iter().flatten() {
            s.free[*id] = 0.5;
        }
        let [right, up, fore] = s.axes();
        let (mut real, mut seen): (Vec<DVec3>, Vec<DVec2>) = (vec![], vec![]);
        for (spot, a) in self.p.spots.iter().zip(&places) {
            real.push(a.now(&s));
            seen.push(spot.pixel);
        }
        let (mut wide, mut broad) = (0., 0.);
        for (i, rim) in self.p.rims.iter().enumerate() {
            let c = places[self.p.spots.len() + i].now(&s);
            let r = self.radius(i, radii[i], &s);
            let lo = rim.on.iter().copied().reduce(DVec2::min)?;
            let hi = rim.on.iter().copied().reduce(DVec2::max)?;
            real.push(c);
            seen.push((lo + hi) * 0.5);
            wide += r * r;
            broad += ((hi - lo) * 0.5).length_squared().max(1.);
        }
        let n = real.len() as f64;
        let (m, q) = (real.iter().sum::<DVec3>() / n, seen.iter().sum::<DVec2>() / n);
        let flat = |x: DVec3| DVec2::new((x - m).dot(right), (x - m).dot(up));
        wide += real.iter().map(|&x| flat(x).length_squared()).sum::<f64>();
        broad += seen.iter().map(|x| x.distance_squared(q)).sum::<f64>();
        let f = s.focal(self.p.size.y);
        let reach = real.iter().map(|&x| (m - x).dot(fore)).fold(0., f64::max).max(0.) + 1.2;
        let far = (f * (wide / broad.max(1e-9)).sqrt()).clamp(reach, 1e4);
        let off = (q - self.p.size * 0.5) * (far / f);
        s.eye = m - fore * far - right * off.x + up * off.y;
        // An unknown number of a place goes to where the ray passes by.
        for (spot, a) in self.p.spots.iter().zip(&places) {
            let free: Vec<usize> = (0..3).filter(|&k| a.free[k].is_some()).collect();
            if let [k] = free[..] {
                self.toward(&mut s, a, k, spot.pixel);
            }
        }
        for (i, rim) in self.p.rims.iter().enumerate() {
            let a = &places[self.p.spots.len() + i];
            let free: Vec<usize> = (0..3).filter(|&k| a.free[k].is_some()).collect();
            if let [k] = free[..] {
                self.toward(&mut s, a, k, rim.on.iter().sum::<DVec2>() / rim.on.len() as f64);
            }
        }
        Some(s)
    }
    fn toward(&self, s: &mut State, a: &At, k: usize, q: DVec2) {
        let [right, up, fore] = s.axes();
        let d = (q - self.p.size * 0.5) / s.focal(self.p.size.y);
        let ray = (fore + right * d.x - up * d.y).normalize();
        let (e, w) = (DVec3::AXES[k], a.now(s) - s.eye);
        let b = e.dot(ray);
        let t = (b * w.dot(ray) - e.dot(w)) / (1. - b * b).max(1e-3);
        if let Some(i) = a.free[k] {
            s.free[i] = (s.free[i] + t).clamp(-20., 20.);
        }
    }
    fn starts(&self) -> Vec<State> {
        let lenses = self.p.fov.map_or(vec![18., 38., 70.], |f| vec![f]).into_iter().map(lens);
        let mut turns = vec![];
        // Directions spread evenly over a ball, and the picture any way up.
        const WAYS: usize = 64;
        for i in 0..WAYS {
            let y = 1. - (2 * i + 1) as f64 / WAYS as f64;
            let (sin, cos) = libm::sincos(i as f64 * 2.399_963_229_728_653);
            let r = (1. - y * y).sqrt();
            let back = match self.front {
                // Only the height above the front is open.
                Some((axis, side)) => {
                    let (s, c) = libm::sincos(((i * 2 + 1) as f64 / WAYS as f64 - 1.) * std::f64::consts::FRAC_PI_2);
                    side.cross(axis).normalize() * c + axis * s
                }
                None => DVec3::new(r * cos, y, r * sin),
            };
            let level = if back.y.abs() > 0.999 { DVec3::Z } else { DVec3::Y };
            let right = level.cross(back).normalize();
            let up = back.cross(right);
            for (c, s) in [(1., 0.), (0., 1.), (-1., 0.), (0., -1.)] {
                turns.push(DMat3::from_cols(right * c + up * s, up * c - right * s, -back));
            }
        }
        lenses.flat_map(|l| turns.iter().filter_map(|t| self.start(*t, l)).collect::<Vec<_>>()).collect()
    }
    fn camera(&self, s: &State) -> Camera {
        let [_, up, fore] = s.axes();
        // As far as the middle of what was given.
        let far = (-s.eye).dot(fore).max(1e-3);
        let turn = |v: DVec3| self.middle + v * self.unit;
        let mut out = Camera { eye: turn(s.eye), target: turn(s.eye + fore * far), fov: 2. * libm::atan(0.5 / libm::exp(s.lens)).to_degrees(), roll: 0. };
        let [side, over, _] = out.axes();
        out.roll = libm::atan2(-up.dot(side), up.dot(over)).to_degrees();
        out
    }
}
fn sum(rows: &[Row]) -> f64 {
    rows.iter().map(|r| r.off * r.off).sum()
}
/// Two directions across an axis, at right angles.
fn across(axis: DVec3) -> [DVec3; 2] {
    let a = axis.normalize();
    let u = a.cross(if a.y.abs() > 0.9 { DVec3::X } else { DVec3::Y }).normalize();
    [u, a.cross(u)]
}
fn normal(rows: &[Row], open: &[usize]) -> (Vec<Vec<f64>>, Vec<f64>) {
    let n = open.len();
    let (mut a, mut g) = (vec![vec![0.; n]; n], vec![0.; n]);
    for r in rows {
        for (i, &ki) in open.iter().enumerate() {
            g[i] += r.slope[ki] * r.off;
            for (j, &kj) in open.iter().enumerate().skip(i) {
                a[i][j] += r.slope[ki] * r.slope[kj];
            }
        }
    }
    for i in 0..n {
        for j in 0..i {
            a[i][j] = a[j][i];
        }
    }
    (a, g)
}
/// Solve by elimination with the largest pivot. None when nothing holds one of
/// the numbers.
fn inverse_times(mut a: Vec<Vec<f64>>, b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    let mut x = b.to_vec();
    for i in 0..n {
        let top = (i..n).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        if !(a[top][i].abs() > 1e-300) {
            return None;
        }
        a.swap(i, top);
        x.swap(i, top);
        for r in i + 1..n {
            let k = a[r][i] / a[i][i];
            let (head, tail) = a.split_at_mut(r);
            for (t, h) in tail[0][i..].iter_mut().zip(&head[i][i..]) {
                *t -= k * h;
            }
            x[r] -= k * x[i];
        }
    }
    for i in (0..n).rev() {
        let rest: f64 = (i + 1..n).map(|j| a[i][j] * x[j]).sum();
        x[i] = (x[i] - rest) / a[i][i];
    }
    x.iter().all(|x| x.is_finite()).then_some(x)
}

/// How much the eye and the lens may be off for a slip of `slip` pixels in
/// each point: the share of the distance, and degrees.
fn play(task: &Task, s: &State, rows: &[Row], slip: f64) -> [f64; 2] {
    let open = task.open();
    let (mut a, _) = normal(rows, &open);
    // Something that nothing holds gets a large number, not an infinite one.
    let scale: Vec<f64> = (0..open.len()).map(|k| 1. / a[k][k].max(1e-12).sqrt()).collect();
    for i in 0..open.len() {
        for j in 0..open.len() {
            a[i][j] *= scale[i] * scale[j];
        }
        a[i][i] += 1e-10;
    }
    let variance = |along: &[f64]| {
        let b: Vec<f64> = along.iter().zip(&scale).map(|(x, s)| x * s).collect();
        inverse_times(a.clone(), &b).map_or(f64::INFINITY, |x| x.iter().zip(&b).map(|(x, b)| x * b).sum::<f64>().max(0.))
    };
    let far = s.eye.length().max(1e-9);
    let eye: f64 = (0..3)
        .map(|k| {
            let mut along = vec![0.; task.width()];
            for (i, w) in DVec3::AXES.into_iter().enumerate() {
                along[i] = w.cross(s.eye)[k];
            }
            for (i, v) in s.axes().into_iter().enumerate() {
                along[3 + i] = v[k];
            }
            variance(&open.iter().map(|&i| along[i]).collect::<Vec<_>>())
        })
        .sum();
    let lens = if task.p.fov.is_some() { 0. } else { variance(&open.iter().map(|&i| if i == POSE { 1. } else { 0. }).collect::<Vec<_>>()) };
    let t = 0.5 / libm::exp(s.lens);
    [slip * eye.sqrt() / far, slip * lens.sqrt() * (2. * t / (1. + t * t)).to_degrees()]
}
/// Whether two answers are the same camera.
fn same(a: &State, b: &State) -> bool {
    let turned = (0..3).all(|k| a.axes()[k].dot(b.axes()[k]) > 0.9995);
    turned && a.eye.distance(b.eye) < 0.05 * a.eye.length().max(b.eye.length())
}

/// The best cameras, best first, without repeats.
fn search(task: &Task) -> Vec<(State, f64)> {
    let order = |list: &mut Vec<(State, f64)>| list.sort_by(|a, b| a.1.total_cmp(&b.1));
    let quick = Task { p: task.p, step: task.p.rims.iter().map(|r| r.on.len()).max().unwrap_or(0).div_ceil(12).max(1), front: task.front, ..*task };
    let mut list: Vec<(State, f64)> = task.starts().into_par_iter().filter_map(|s| quick.down(s, 6)).collect::<Vec<_>>();
    for (keep, turns) in [(64, 12), (24, 200)] {
        order(&mut list);
        list.truncate(keep);
        list = list.into_par_iter().filter_map(|(s, _)| task.down(s, turns)).collect();
    }
    order(&mut list);
    let mut out: Vec<(State, f64)> = vec![];
    for one in list {
        if out.iter().all(|o| !same(&o.0, &one.0)) {
            out.push(one);
        }
    }
    out
}

pub fn solve(p: &Problem) -> Result<Solution> {
    if latents(p) > LATENT {
        return Err(Fault::new("too_much_unknown", format!("{} numbers of the places are unknown. The limit is {LATENT}.", latents(p))).fix("Give more of the coordinates."));
    }
    // The middle and the size of what is known.
    let known: Vec<&Coords> = p.spots.iter().map(|s| &s.at).chain(p.rims.iter().map(|r| &r.center)).collect();
    let mut middle = DVec3::ZERO;
    for k in 0..3 {
        let list: Vec<f64> = known.iter().filter_map(|c| c[k]).collect();
        if !list.is_empty() {
            middle[k] = list.iter().sum::<f64>() / list.len() as f64;
        }
    }
    let reach = |c: &&Coords| (0..3).filter_map(|k| c[k].map(|x| (x - middle[k]).powi(2))).sum::<f64>().sqrt();
    let unit = known.iter().map(reach).chain(p.rims.iter().filter_map(|r| r.radius)).chain(p.lengths.iter().map(|l| l.metres)).fold(0., f64::max);
    if !(unit > 1e-9) {
        return Err(Fault::new("bad_photo", "All the points are at the same place.").fix("Give points that are far from each other."));
    }
    let front = symmetric(p).map(|(axis, _)| {
        let ahead = if axis.z.abs() > 0.9 { DVec3::Y } else { DVec3::NEG_Z };
        // Seen from the front, this points sideways.
        (axis, axis.cross(ahead).normalize())
    });
    let mut task = Task { p, middle, unit, step: 1, front };
    if let Some((_, from)) = symmetric(p) {
        task.middle = from;
    }
    let mut found = search(&task);
    // Somebody who points at a pixel hits the one beside it.
    let pixel = p.size.max_element() / 1024.;
    if let Some(least) = found.first().map(|f| f.1) {
        // As good within what a slip explains.
        let count = p.spots.len() * 2 + p.rims.iter().map(|r| r.on.len()).sum::<usize>() + p.lengths.len();
        found.retain(|f| f.1 <= least * 2. + pixel * pixel * 0.5 * count as f64);
        // Few hold a camera upside down, and a thing that looks the same from
        // above and below would leave that open.
        let upright = |s: &State| task.camera(s).roll.abs() < 90.;
        // Circles on one axis fit from the back as well as from the front.
        let ahead = |s: &State| front.is_none_or(|(axis, side)| (task.camera(s).eye - task.middle).dot(side.cross(axis)) >= 0.);
        for good in [&upright as &dyn Fn(&State) -> bool, &ahead] {
            if found.iter().any(|f| good(&f.0)) {
                found.retain(|f| good(&f.0));
            }
        }
    }
    let Some((best, cost)) = found.first().cloned() else {
        return Err(Fault::new("no_camera", "No camera sees all the points in front of it.")
            .fix("Check that pixels count from the top left corner, x first, and that places are in metres with Y up and the front at -Z."));
    };
    let rows = task.rows(&best).unwrap_or_default();
    let dof = rows.len().saturating_sub(task.open().len());
    let slip = (cost / dof.max(1) as f64).sqrt().max(pixel);
    let slack = play(&task, &best, &rows, slip);
    let rival = found.get(1);

    let (places, radii) = task.places();
    let world = |v: DVec3| task.middle + v * unit;
    let camera = task.camera(&best);
    let n = p.spots.len();
    let seen: Vec<DVec2> = places[..n].iter().map(|a| task.see(&best, a.now(&best), &[]).map_or(DVec2::NAN, |x| x.0)).collect();
    let mut out = Solution {
        camera,
        spots: p.spots.iter().zip(&seen).map(|(s, q)| s.pixel.distance(*q)).collect(),
        seen,
        rims: vec![],
        ellipses: vec![],
        lengths: vec![],
        mean: 0.,
        places: places[..n].iter().map(|a| world(a.now(&best))).collect(),
        centers: vec![],
        play: slack,
        rival: rival.map(|r| task.camera(&r.0)),
        open: None,
        odd: None,
        turned: front.is_some(),
    };
    let mut all = out.spots.clone();
    for (i, rim) in p.rims.iter().enumerate() {
        let (c, r) = (places[n + i].now(&best), task.radius(i, radii[i], &best));
        let [u, v] = across(rim.axis).map(|x| x * r);
        let off: Vec<f64> = rim.on.iter().map(|q| task.nearest(&best, c, [u, v], *q).map_or(f64::NAN, |x| x.1.distance(*q))).collect();
        out.rims.push([off.iter().sum::<f64>() / off.len() as f64, off.iter().copied().fold(0., |a, b| if b <= a { a } else { b })]);
        all.extend(off);
        let round = (0..=96).filter_map(|k| {
            let (sin, cos) = libm::sincos(f64::from(k) / 96. * std::f64::consts::TAU);
            Some(task.see(&best, c + u * cos + v * sin, &[])?.0)
        });
        out.ellipses.push(round.collect());
        out.centers.push((world(c), r * unit));
    }
    out.lengths = p.lengths.iter().map(|l| (out.places[l.between[0]].distance(out.places[l.between[1]]) - l.metres).abs()).collect();
    out.mean = all.iter().sum::<f64>() / all.len().max(1) as f64;
    out.odd = odd(&task, &best, out.mean, pixel);
    out.open = open(&task, &out, pixel);
    Ok(out)
}

/// The spot without which the rest fits far better.
fn odd(task: &Task, s: &State, mean: f64, pixel: f64) -> Option<(usize, f64)> {
    let p = task.p;
    let have = p.spots.len() * 2 + p.rims.iter().map(|r| r.on.len()).sum::<usize>() + p.lengths.len();
    if mean < 3. * pixel || have < unknowns(p) + 4 || !p.lengths.is_empty() {
        return None;
    }
    let without = |i: usize| {
        if p.spots[i].at.iter().any(Option::is_none) {
            return None;
        }
        let mut less = p.clone();
        less.spots.remove(i);
        let task = Task { p: &less, ..*task };
        let (_, cost) = task.down(s.clone(), 100)?;
        let rows = less.spots.len() * 2 + less.rims.iter().map(|r| r.on.len()).sum::<usize>();
        Some((i, (cost / rows as f64).sqrt()))
    };
    let best = (0..p.spots.len()).into_par_iter().filter_map(without).collect::<Vec<_>>().into_iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    (best.1 < mean * 0.35).then_some(best)
}

/// Why the answer is not settled, if it is not.
fn open(task: &Task, s: &Solution, pixel: f64) -> Option<String> {
    let p = task.p;
    let narrow = !(LENS[0]..=LENS[1]).contains(&s.camera.fov);
    let flat = {
        let mut all: Vec<DVec3> = s.places.clone();
        for (rim, (c, r)) in p.rims.iter().zip(&s.centers) {
            let [u, v] = across(rim.axis);
            all.extend([*c, *c + u * *r, *c + v * *r]);
        }
        // The thinnest way through all of them.
        let ways = all.iter().enumerate().flat_map(|(i, a)| all[i + 1..].iter().map(move |b| *b - *a)).collect::<Vec<_>>();
        let long = ways.iter().copied().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap_or(DVec3::X);
        let normal = ways.iter().map(|w| w.cross(long)).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap_or(DVec3::Y).normalize_or(DVec3::Y);
        ways.iter().all(|w| w.dot(normal).abs() < 1e-4 * long.length())
    };
    let [eye, fov] = s.play;
    if narrow || !(fov < 3.) {
        let why = if flat { "All points lie in one plane, and seen almost straight on they fit a wide lens nearby as well as a long one far away." } else { "The points fit a wide lens nearby as well as a long one far away." };
        return Some(format!("{why} Give `fov`, or add points that are nearer or further away than these."));
    }
    if !(eye < 0.08) {
        let why = if flat { "All points lie in one plane, and a slip of a pixel moves the camera far." } else { "A slip of a pixel in a point moves the camera far." };
        return Some(format!("{why} Add points far from the others, best at another depth."));
    }
    if s.rival.is_some() {
        return Some(format!("Two cameras fit within a pixel or so, this one and `rival`. {}", if flat { "Points in one plane look alike from two sides. Add one that lies outside of it." } else { "Add a point where the two differ." }));
    }
    (s.mean > 12. * pixel).then(|| format!("Points and places do not go together: they are {:.0} pixels off on average. Check the ones with the largest error, and that x is to the model's right, which is the picture's left when it is seen from the front.", s.mean))
}
