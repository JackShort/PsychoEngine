//! Paths in space as pieces that know their place and direction.
use super::plane;
use crate::kernel::{
    doc::{self, Point3},
    fault::{Fault, Result},
    profile::{TOLERANCE, circle_count, count, finite, not_negative, positive, show, show_most},
    solid::{MAX_COORDINATE, WELD},
};
use glam::DVec3;
use std::f64::consts::TAU;

pub enum Piece {
    Line([DVec3; 2]),
    /// Centre, spoke to the start, spoke a quarter turn on, angle.
    Arc(DVec3, DVec3, DVec3, f64),
    Cubic([DVec3; 4]),
    /// Centre, spokes as for an arc, angle, climb over the whole piece.
    Helix(DVec3, DVec3, DVec3, f64, DVec3),
}
impl Piece {
    pub fn at(&self, t: f64) -> DVec3 {
        match self {
            Self::Line([a, b]) => a.lerp(*b, t),
            Self::Arc(c, x, y, angle) => *c + *x * libm::cos(angle * t) + *y * libm::sin(angle * t),
            Self::Helix(c, x, y, angle, climb) => *c + *x * libm::cos(angle * t) + *y * libm::sin(angle * t) + *climb * t,
            Self::Cubic([a, b, c, d]) => {
                let s = 1. - t;
                *a * (s * s * s) + *b * (3. * s * s * t) + *c * (3. * s * t * t) + *d * (t * t * t)
            }
        }
    }
    pub fn direction(&self, t: f64) -> DVec3 {
        let v = match self {
            Self::Line([a, b]) => *b - *a,
            Self::Arc(_, x, y, angle) => (*y * libm::cos(angle * t) - *x * libm::sin(angle * t)) * *angle,
            Self::Helix(_, x, y, angle, climb) => (*y * libm::cos(angle * t) - *x * libm::sin(angle * t)) * *angle + *climb,
            Self::Cubic([a, b, c, d]) => {
                let s = 1. - t;
                (*b - *a) * (s * s) + (*c - *b) * (2. * s * t) + (*d - *c) * (t * t)
            }
        };
        v.normalize_or_zero()
    }
    /// Even in length and in turning, so tight bends get more steps.
    fn spread(&self) -> (f64, f64, Vec<[f64; 2]>) {
        const FINE: u32 = 64;
        let steps = if matches!(self, Self::Cubic(_)) { FINE } else { 1 };
        let (mut length, mut turn) = (0., 0.);
        let mut out = vec![[0.; 2]];
        for i in 0..steps {
            let (a, b) = (f64::from(i) / f64::from(steps), f64::from(i + 1) / f64::from(steps));
            let (p, q) = (self.direction(a), self.direction(b));
            length += self.at(a).distance(self.at(b));
            turn += libm::atan2(p.cross(q).length(), p.dot(q));
            out.push([length, turn]);
        }
        match self {
            Self::Arc(_, x, _, angle) => (x.length() * angle.abs(), angle.abs(), out),
            Self::Helix(_, x, _, angle, climb) => (climb.length().hypot(x.length() * angle), angle.abs(), out),
            _ => (length, turn, out),
        }
    }
}

pub struct Trace {
    pub pieces: Vec<Piece>,
    /// Steps each piece needs for itself, before scale and twist ask for more.
    steps: Vec<u32>,
    /// Length of each piece.
    pub lengths: Vec<f64>,
    pub closed: bool,
    /// The outline's `u` direction stays level with this axis on a helix.
    pub axis: Option<DVec3>,
}

/// A row of the skin. `into` and `out` differ at a sharp corner.
#[derive(Clone, Copy, Debug)]
pub struct Stop {
    pub at: DVec3,
    pub into: DVec3,
    pub out: DVec3,
    /// Share of the whole length walked so far.
    pub walked: f64,
}

/// Bends of a swept outline never turn more than this in one step.
fn bend_step(radius: f64, reach: f64) -> f64 {
    TAU / f64::from(circle_count((radius + reach).max(1e-6), TOLERANCE).max(12))
}

impl Trace {
    pub fn length(&self) -> f64 {
        self.lengths.iter().sum()
    }
    /// `most` is the longest step allowed. `whole` divides the steps of a path
    /// made of one piece, so that they fall on the stations of `scale`.
    pub fn stops(&self, most: f64, whole: u32) -> Vec<Stop> {
        let total = self.length();
        let mut out = vec![];
        let mut before = 0.;
        let n = self.pieces.len();
        for (i, piece) in self.pieces.iter().enumerate() {
            let mut steps = f64::from(self.steps[i]).max((self.lengths[i] / most - 1e-6).ceil()).min(1e6) as u32;
            if n == 1 {
                steps = steps.div_ceil(whole) * whole;
            }
            let (_, turn, table) = piece.spread();
            let cost = |[l, a]: [f64; 2]| l / self.lengths[i].max(1e-12) + if turn > 1e-6 { 2. * a / turn } else { 0. };
            let end = cost(table[table.len() - 1]);
            for k in 0..steps {
                let goal = end * f64::from(k) / f64::from(steps);
                let j = table.partition_point(|&x| cost(x) <= goal).clamp(1, table.len() - 1);
                let (a, b) = (cost(table[j - 1]), cost(table[j]));
                let t = ((j - 1) as f64 + ((goal - a) / (b - a).max(1e-12)).clamp(0., 1.)) / (table.len() - 1) as f64;
                let out_dir = piece.direction(t);
                let into = if k > 0 {
                    out_dir
                } else if i > 0 || self.closed {
                    self.pieces[(i + n - 1) % n].direction(1.)
                } else {
                    out_dir
                };
                let share = table[j - 1][0] + (table[j][0] - table[j - 1][0]) * (t * (table.len() - 1) as f64 - (j - 1) as f64);
                let along = share / table[table.len() - 1][0].max(1e-12) * self.lengths[i];
                out.push(Stop { at: piece.at(t), into, out: out_dir, walked: (before + along) / total });
            }
            before += self.lengths[i];
        }
        if !self.closed {
            let last = &self.pieces[n - 1];
            let d = last.direction(1.);
            out.push(Stop { at: last.at(1.), into: d, out: d, walked: 1. });
        }
        out
    }
}

/// `reach` is how far the outline extends from the path.
pub fn trace(path: &doc::Path, reach: f64, segments: Option<u32>) -> Result<Trace> {
    count("segments", segments, 1, 1024)?;
    let mut axis = None;
    let (pieces, closed) = match path {
        doc::Path::Line { points, closed, round } => (lines(&read(points, *closed)?, *closed, *round)?, *closed),
        doc::Path::Spline { points, closed } => (spline(&read(points, *closed)?, *closed), *closed),
        doc::Path::Helix { radius, pitch, turns, axis: a } => {
            positive("radius", *radius)?;
            positive("pitch", *pitch)?;
            finite("turns", &[*turns])?;
            if turns.abs() < 0.01 || turns.abs() > 1000. {
                return Err(Fault::new("turns_range", format!("`turns` is {}. It must be from 0.01 to 1000, or negative for a left-handed helix.", show(*turns)))
                    .fix("`turns: 3`"));
            }
            let [x, _, w] = plane(*a);
            axis = Some(w);
            let climb = w * (pitch * turns.abs());
            (vec![Piece::Helix(climb * -0.5, x * *radius, w.cross(x) * *radius, turns * TAU, climb)], false)
        }
    };
    let mut steps = vec![];
    let mut lengths = vec![];
    for p in &pieces {
        let (length, turn, _) = p.spread();
        lengths.push(length);
        steps.push(match (p, segments) {
            (Piece::Line(_), _) => 1,
            (Piece::Helix(..), Some(n)) => (f64::from(n) * turn / TAU).ceil() as u32,
            (_, Some(n)) => n,
            // The average radius of the bend, or tighter where it varies.
            _ if turn < 1e-6 => 1,
            _ => (turn / bend_step(length / turn, reach) - 1e-6).ceil().max(2.) as u32,
        });
    }
    Ok(Trace { pieces, steps, lengths, closed, axis })
}

fn place(p: DVec3) -> String {
    format!("[{}, {}, {}]", show(p.x), show(p.y), show(p.z))
}

fn read(points: &[Point3], closed: bool) -> Result<Vec<DVec3>> {
    let least = if closed { 3 } else { 2 };
    if points.len() < least {
        return Err(Fault::new(
            "path_too_short",
            format!("The path has {} points. {} needs at least {least}.", points.len(), if closed { "A closed path" } else { "It" }),
        )
        .fix("`points: [[0, 0, 0], [0, 1, 0]]`"));
    }
    let mut out = vec![];
    for (i, p) in points.iter().enumerate() {
        finite(&format!("points[{i}]"), p)?;
        let p = DVec3::from_array(*p);
        if p.abs().max_element() > MAX_COORDINATE {
            return Err(Fault::new("coordinate_range", format!("`points[{i}]` is more than {MAX_COORDINATE} m from the origin."))
                .fix("Recipes use metres. For millimetres use `mm(12)`."));
        }
        out.push(p);
    }
    let n = out.len();
    for i in 0..if closed { n } else { n - 1 } {
        let j = (i + 1) % n;
        if out[i].distance(out[j]) < WELD * 10. {
            let hint = if j == 0 { "leave out the last point; a closed path returns to the first by itself" } else { "remove one of them" };
            return Err(Fault::new("path_points_repeat", format!("`points[{i}]` and `points[{j}]` are the same point, {}.", place(out[i])))
                .fix(hint));
        }
    }
    Ok(out)
}

fn lines(points: &[DVec3], closed: bool, round: f64) -> Result<Vec<Piece>> {
    not_negative("round", round)?;
    let n = points.len();
    let turn = |i: usize| {
        let a = (points[i] - points[(i + n - 1) % n]).normalize();
        let b = (points[(i + 1) % n] - points[i]).normalize();
        libm::atan2(a.cross(b).length(), a.dot(b))
    };
    let turns: Vec<f64> = (0..n).map(|i| if !closed && (i == 0 || i == n - 1) { 0. } else { turn(i) }).collect();
    let limit = if round > 0. { 175f64 } else { 150. };
    if let Some(i) = turns.iter().position(|t| t.to_degrees() > limit) {
        return Err(Fault::new(
            "path_doubles_back",
            format!("The path turns {} degrees at `points[{i}]`. A corner can turn at most {limit}.", show(turns[i].to_degrees().round())),
        )
        .fix("add a point to widen the turn, or set `round`"));
    }
    let half: Vec<f64> = turns.iter().map(|t| if *t < 1e-6 { 0. } else { libm::tan(t * 0.5) }).collect();
    let mut most = f64::INFINITY;
    let mut tight = 0;
    for i in 0..if closed { n } else { n - 1 } {
        let j = (i + 1) % n;
        let fits = points[i].distance(points[j]) / (half[i] + half[j]).max(1e-12);
        if fits < most {
            (most, tight) = (fits, i);
        }
    }
    if round > most * (1. + 1e-9) {
        let (a, b) = (tight, (tight + 1) % n);
        return Err(Fault::new(
            "bend_too_big",
            format!(
                "`round` is {}, but the bends at both ends of the run from `points[{a}]` to `points[{b}]` ({} m) need more room. The largest that fits is {}.",
                show(round),
                show(points[a].distance(points[b])),
                show_most(most)
            ),
        )
        .fix(format!("`round: {}`", show_most(most))));
    }
    let round = round.min(most);
    let mut out = vec![];
    for i in 0..if closed { n } else { n - 1 } {
        let j = (i + 1) % n;
        let d = (points[j] - points[i]).normalize();
        let (a, b) = (points[i] + d * half[i] * round, points[j] - d * half[j] * round);
        if a.distance(b) > WELD * 10. {
            // Straight on from the last piece.
            match out.last_mut() {
                Some(Piece::Line([_, end])) if turns[i] < 1e-6 => *end = b,
                _ => out.push(Piece::Line([a, b])),
            }
        }
        if round > 0. && half[j] > 0. {
            let e = (points[(j + 1) % n] - points[j]).normalize();
            let inward = (e - d * e.dot(d)).normalize();
            out.push(Piece::Arc(b + inward * round, inward * -round, d * round, turns[j]));
        }
    }
    Ok(out)
}

/// Centripetal Catmull-Rom, which has no loops or cusps between its points
/// (Yuksel, Schaefer and Keyser 2011).
fn spline(p: &[DVec3], closed: bool) -> Vec<Piece> {
    let n = p.len();
    if n == 2 {
        return vec![Piece::Line([p[0], p[1]])];
    }
    // Past an end, mirror the next point but one, as if on a circle.
    let past = |a: DVec3, b: DVec3, c: DVec3| {
        let d = (b - a).normalize();
        c - d * 2. * (c - (a + b) * 0.5).dot(d)
    };
    (0..if closed { n } else { n - 1 })
        .map(|i| {
            let get = |k: usize| p[k % n];
            let (b, c) = (get(i), get(i + 1));
            let a = if closed || i > 0 { get(i + n - 1) } else { past(b, c, get(2)) };
            let d = if closed || i + 2 < n { get(i + 2) } else { past(c, b, get(i - 1)) };
            let (r, s, t) = (a.distance(b).sqrt(), b.distance(c).sqrt(), c.distance(d).sqrt());
            let inner = |a: DVec3, b: DVec3, c: DVec3, r: f64, s: f64| {
                (c * (r * r) - a * (s * s) + b * (2. * r * r + 3. * r * s + s * s)) / (3. * r * (r + s))
            };
            Piece::Cubic([b, inner(a, b, c, r, s), inner(d, c, b, t, s), c])
        })
        .collect()
}
