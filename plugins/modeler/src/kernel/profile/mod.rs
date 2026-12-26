//! Outlines in two dimensions. Owner: shapes.
//!
//! Curves become straight segments here, once. Every point remembers whether it
//! lies on a curve, so later steps can tell the corner of a bolt head from one
//! of the points of a coarse circle.
mod basic;
mod check;
mod combine;
mod fill;
mod round;
#[cfg(test)]
mod fill_tests;
#[cfg(test)]
mod tests;

pub(in crate::kernel) use basic::{spread as spread_out, unseen};
pub use basic::{circle_count, unit};
pub(in crate::kernel) use check::flat_polygon;
pub use fill::triangulate;

use crate::kernel::{
    doc::Profile,
    fault::{Fault, Result},
    solid::{MAX_COORDINATE, WELD},
};
use glam::{DMat2, DVec2};
use std::{cell::Cell, sync::Arc};

/// A turn sharper than this is always a corner that ends a surface. A gentler
/// one is a corner too unless it is part of a curve, see `Ring::ends_surface`.
pub const CORNER: f64 = std::f64::consts::PI / 6.;
/// Turns below this never show as a ridge.
const FAINT: f64 = std::f64::consts::PI / 45.;
/// Default gap between a curve and its segments, in metres.
pub const TOLERANCE: f64 = 5e-4;

/// Disjoint filled areas. Outer rings turn counter-clockwise, holes clockwise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    pub areas: Vec<Area>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Area {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}
/// Points in order without repeating the first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ring {
    pub points: Vec<DVec2>,
    /// True where the point lies on a curve, so its turn is an artefact of the
    /// segments and never a corner.
    pub smooth: Vec<bool>,
    /// What the recipe calls the edge from each point to the next. It names the
    /// surface that the edge makes.
    pub names: Vec<Name>,
}
/// None for an edge without a name.
pub type Name = Option<Arc<str>>;

impl Ring {
    pub fn new(points: Vec<DVec2>) -> Self {
        Self { smooth: vec![false; points.len()], names: vec![None; points.len()], points }
    }
    pub fn curve(points: Vec<DVec2>) -> Self {
        Self { smooth: vec![true; points.len()], names: vec![None; points.len()], points }
    }
    pub fn len(&self) -> usize {
        self.points.len()
    }
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
    pub fn at(&self, i: usize) -> DVec2 {
        self.points[i % self.points.len()]
    }
    /// Positive when counter-clockwise.
    pub fn area(&self) -> f64 {
        let o = self.points.first().copied().unwrap_or_default();
        (0..self.len()).map(|i| (self.at(i) - o).perp_dot(self.at(i + 1) - o)).sum::<f64>() * 0.5
    }
    pub fn perimeter(&self) -> f64 {
        (0..self.len()).map(|i| self.at(i).distance(self.at(i + 1))).sum()
    }
    /// Unit directions of the edges before and after a point.
    pub(in crate::kernel) fn directions(&self, i: usize) -> [DVec2; 2] {
        let p = self.at(i);
        [(p - self.at(i + self.len() - 1)).normalize_or_zero(), (self.at(i + 1) - p).normalize_or_zero()]
    }
    /// Signed turn at a point in radians. Left is positive.
    pub fn turn(&self, i: usize) -> f64 {
        let [a, b] = self.directions(i);
        libm::atan2(a.perp_dot(b), a.dot(b))
    }
    pub fn is_corner(&self, i: usize, limit: f64) -> bool {
        !self.smooth[i] && self.turn(i).abs() > limit + 1e-9
    }
    /// Whether a new surface starts here. A curve written as points turns a
    /// little at each of several neighbours in a row. The ridge of a sword
    /// blade turns as little but stands alone, and must stay a crisp line.
    pub fn ends_surface(&self, i: usize) -> bool {
        if self.smooth[i] || self.is_corner(i, CORNER) {
            return !self.smooth[i];
        }
        let turn = self.turn(i);
        if turn.abs() < FAINT {
            return false;
        }
        let n = self.len();
        let like = |j: usize| {
            let t = self.turn(j) / turn;
            (self.smooth[j] || t.abs() < CORNER / turn.abs()) && (1. / 3. ..=3.).contains(&t)
        };
        let before = (1..n).take_while(|k| like((i + n - k) % n)).take(2).count();
        let after = (1..n).take_while(|k| like((i + k) % n)).take(2).count();
        before + after < 2
    }
    /// Reverse the direction but keep the first point first.
    pub fn reverse(&mut self) {
        self.points.reverse();
        self.points.rotate_right(1);
        self.smooth.reverse();
        self.smooth.rotate_right(1);
        // The edge that left the first point now arrives there last.
        self.names.reverse();
    }
    fn push(&mut self, p: DVec2, smooth: bool) {
        self.push_named(p, smooth, None);
    }
    /// `name` is for the edge that leaves the point.
    fn push_named(&mut self, p: DVec2, smooth: bool, name: Name) {
        self.points.push(p);
        self.smooth.push(smooth);
        self.names.push(name);
    }
    fn rotate_left(&mut self, n: usize) {
        self.points.rotate_left(n);
        self.smooth.rotate_left(n);
        self.names.rotate_left(n);
    }
    /// Whether an edge with another name starts here.
    pub fn renamed(&self, i: usize) -> bool {
        self.names[i] != self.names[(i + self.len() - 1) % self.len()]
    }
    /// Drop repeated points and points in the middle of a straight edge.
    fn simplify(&mut self, tolerance: f64) {
        loop {
            let n = self.len();
            if n < 3 {
                return;
            }
            let drop = (0..n).find(|&i| {
                let (a, p, b) = (self.at(i + n - 1), self.at(i), self.at(i + 1));
                let ab = b - a;
                p.distance(b) <= WELD * 2.
                    || (!self.renamed(i)
                        && ab.length() > WELD
                        && (p - a).dot(ab) > 0.
                        && (b - p).dot(ab) > 0.
                        && (p - a).perp_dot(ab).abs() <= tolerance * ab.length())
            });
            // One at a time from the start would be quadratic, so sweep.
            let Some(first) = drop else { return };
            let mut out = Self::default();
            for i in 0..n {
                let (p, b) = (self.at(i), self.at(i + 1));
                let a = out.points.last().copied().unwrap_or(self.at(i + n - 1));
                let ab = b - a;
                let repeat = p.distance(b) <= WELD * 2.;
                let middle = !self.renamed(i)
                    && ab.length() > WELD
                    && (p - a).dot(ab) > 0.
                    && (b - p).dot(ab) > 0.
                    && (p - a).perp_dot(ab).abs() <= tolerance * ab.length();
                if i >= first && (repeat || middle) {
                    continue;
                }
                out.push_named(p, self.smooth[i], self.names[i].clone());
            }
            *self = out;
        }
    }
}

impl Area {
    pub fn rings(&self) -> impl Iterator<Item = &Ring> {
        std::iter::once(&self.outer).chain(&self.holes)
    }
    pub fn area(&self) -> f64 {
        self.rings().map(Ring::area).sum()
    }
}
impl Region {
    pub fn one(outer: Ring) -> Self {
        Self { areas: vec![Area { outer, holes: vec![] }] }
    }
    pub fn rings(&self) -> impl Iterator<Item = &Ring> {
        self.areas.iter().flat_map(Area::rings)
    }
    fn rings_mut(&mut self) -> impl Iterator<Item = &mut Ring> {
        self.areas.iter_mut().flat_map(|a| std::iter::once(&mut a.outer).chain(&mut a.holes))
    }
    pub fn area(&self) -> f64 {
        self.areas.iter().map(Area::area).sum()
    }
    pub fn points(&self) -> impl Iterator<Item = DVec2> + '_ {
        self.rings().flat_map(|r| r.points.iter().copied())
    }
    pub fn bounds(&self) -> [DVec2; 2] {
        let start = [DVec2::INFINITY, DVec2::NEG_INFINITY];
        self.points().fold(start, |[lo, hi], p| [lo.min(p), hi.max(p)])
    }
    /// Split straight edges into pieces no longer than `most`.
    pub(in crate::kernel) fn split(&mut self, most: f64) {
        for r in self.rings_mut() {
            let mut out = Ring::default();
            for i in 0..r.len() {
                let (a, b) = (r.at(i), r.at(i + 1));
                out.push_named(a, r.smooth[i], r.names[i].clone());
                let n = (a.distance(b) / most - 1e-6).ceil().clamp(1., 64.) as u32;
                for k in 1..n {
                    out.push_named(a.lerp(b, f64::from(k) / f64::from(n)), true, r.names[i].clone());
                }
            }
            *r = out;
        }
    }
    /// Half the width of a long shape, less for a thin or ragged one.
    pub(in crate::kernel) fn thickness(&self) -> f64 {
        self.area() / self.rings().map(Ring::perimeter).sum::<f64>().max(1e-12)
    }
    /// Farthest point from the outline's own origin.
    pub fn reach(&self) -> f64 {
        self.points().map(DVec2::length).fold(0., f64::max)
    }
}

/// How finely curves are cut. One value is shared by a whole outline.
pub(in crate::kernel) struct Detail {
    tolerance: f64,
    /// Use this angle between the points of every arc.
    step: Option<f64>,
    /// The finest angle chosen so far.
    finest: Cell<f64>,
}
impl Detail {
    pub fn new(tolerance: f64) -> Self {
        Self { tolerance, step: None, finest: Cell::new(std::f64::consts::TAU) }
    }
    /// The angle between points on an arc.
    fn step(&self, radius: f64) -> f64 {
        let step = self.step.unwrap_or_else(|| std::f64::consts::TAU / f64::from(circle_count(radius, self.tolerance)));
        self.finest.set(self.finest.get().min(step));
        step
    }
    fn pieces(&self, radius: f64, angle: f64) -> u32 {
        ((angle.abs() / self.step(radius) - 1e-6).ceil() as u32).max(1)
    }
}

/// `tolerance` is the largest gap in metres between an arc and its segments.
/// Arcs wider than about 0.2 m may leave 0.25% of their radius instead, so a
/// circle never takes more than 48 segments unless asked.
pub fn region(profile: &Profile, tolerance: f64) -> Result<Region> {
    detailed(profile, &Detail::new(tolerance))
}

/// Outlines cut with one common angle, so that similar ones get equal points.
pub(in crate::kernel) fn matched(profiles: &[&Profile], tolerance: f64) -> Result<Vec<Region>> {
    let mut detail = Detail::new(tolerance);
    let first = profiles.iter().map(|p| detailed(p, &detail)).collect::<Result<Vec<_>>>()?;
    let same = |r: &[Region]| r.windows(2).all(|w| w[0].rings().map(Ring::len).eq(w[1].rings().map(Ring::len)));
    if same(&first) {
        return Ok(first);
    }
    detail.step = Some(detail.finest.get());
    profiles.iter().map(|p| detailed(p, &detail)).collect()
}

fn detailed(profile: &Profile, detail: &Detail) -> Result<Region> {
    let out = match profile {
        Profile::Rect { size, round } => basic::rect(*size, *round, detail)?,
        Profile::Circle { radius, segments } => basic::ellipse([*radius; 2], *segments, "radius", detail)?,
        Profile::Ellipse { radii, segments } => basic::ellipse(*radii, *segments, "radii", detail)?,
        Profile::Ngon { sides, radius, round } => basic::ngon(*sides, *radius, *round, detail)?,
        Profile::Star { points, outer, inner } => basic::star(*points, *outer, *inner)?,
        Profile::Slot { length, width } => basic::slot(*length, *width, detail)?,
        Profile::Gear { teeth, radius, depth, bore } => basic::gear(*teeth, *radius, *depth, *bore, detail)?,
        Profile::Polygon { points, holes } => check::polygon(points, holes)?,
        Profile::Outline { start, segments } => basic::outline(*start, segments, detail)?,
        Profile::Offset { of, by, round } => combine::offset(&detailed(of, detail)?, *by, *round, detail)?,
        Profile::Rounded { of, radius } => {
            let radius = slight("radius", *radius)?;
            let r = detailed(of, detail)?;
            if radius > 0. { round::region(&r, radius, detail) } else { r }
        }
        Profile::Moved { of, by, rotate, scale, stretch } => {
            positive("scale", *scale)?;
            stretch.iter().try_for_each(|s| positive("scale", *s))?;
            finite("by", by)?;
            finite("rotate", &[*rotate])?;
            // A curve that will grow needs finer steps now.
            let inner = Detail { tolerance: detail.tolerance / (scale * stretch[0].max(stretch[1])), step: detail.step, finest: detail.finest.clone() };
            let mut r = detailed(of, &inner)?;
            detail.finest.set(inner.finest.get());
            let m = DMat2::from_cols(degrees(*rotate), degrees(*rotate).perp()) * DMat2::from_diagonal(DVec2::from_array(*stretch) * *scale);
            for ring in r.rings_mut() {
                for p in &mut ring.points {
                    *p = m * *p + DVec2::from_array(*by);
                }
            }
            r
        }
        Profile::Union { items } => {
            let all = items.iter().map(|p| detailed(p, detail)).collect::<Result<Vec<_>>>()?;
            combine::union(&all)?
        }
        Profile::Cut { from, tools } => {
            let from = detailed(from, detail)?;
            let tools = tools.iter().map(|p| detailed(p, detail)).collect::<Result<Vec<_>>>()?;
            combine::cut(&from, &tools)?
        }
        Profile::Intersect { items } => {
            let all = items.iter().map(|p| detailed(p, detail)).collect::<Result<Vec<_>>>()?;
            combine::intersect(&all)?
        }
    };
    if out.points().any(|p| !p.is_finite() || p.abs().max_element() > MAX_COORDINATE) {
        return Err(Fault::new(
            "coordinate_range",
            format!("An outline point is not finite or is more than {MAX_COORDINATE} m from the origin."),
        )
        .fix("Recipes use metres. For millimetres use `mm(12)`."));
    }
    Ok(out)
}

/// Exact at every multiple of 90 degrees.
pub(in crate::kernel) fn degrees(angle: f64) -> DVec2 {
    let turns = (angle / 90.).round();
    let rest = (angle - turns * 90.).to_radians();
    let v = DVec2::new(libm::cos(rest), libm::sin(rest));
    match turns.rem_euclid(4.) as i32 {
        0 => v,
        1 => v.perp(),
        2 => -v,
        _ => -v.perp(),
    }
}

/// A number for a message, without floating point noise.
pub(in crate::kernel) fn show(x: f64) -> String {
    let digits = if x.abs() < 1e-3 { 1e9 } else { 1e6 };
    let y = (x * digits).round() / digits;
    format!("{}", if y == 0. { 0. } else { y })
}
/// The same, rounded down so that the suggested limit really fits.
pub(in crate::kernel) fn show_most(x: f64) -> String {
    show((x * 1e5 + 1e-6).floor() / 1e5)
}
/// Sizes below this vanish when equal points are joined.
pub(in crate::kernel) const SMALLEST: f64 = 1e-5;

pub(in crate::kernel) fn finite(name: &str, values: &[f64]) -> Result<()> {
    match values.iter().find(|x| !x.is_finite()) {
        Some(x) => Err(Fault::new("not_a_number", format!("`{name}` contains {x}. It must be an ordinary number."))
            .fix(format!("check the arithmetic that makes `{name}`; dividing by zero does this"))),
        None => Ok(()),
    }
}
pub(in crate::kernel) fn positive(name: &str, x: f64) -> Result<()> {
    finite(name, &[x])?;
    if x <= 0. {
        let hint = if x < 0. { show(-x) } else { "0.1".into() };
        return Err(Fault::new("size_not_positive", format!("`{name}` is {}. It must be greater than 0.", show(x)))
            .fix(format!("`{name}: {hint}`")));
    }
    if x < SMALLEST {
        return Err(Fault::new(
            "size_too_small",
            format!("`{name}` is {x:e} m. The smallest usable size is {SMALLEST} m, a hundredth of a millimetre."),
        )
        .fix(format!("`{name}: 0.001`")));
    }
    if x > MAX_COORDINATE {
        return Err(Fault::new("coordinate_range", format!("`{name}` is {} m. The limit is {MAX_COORDINATE} m.", show(x)))
            .fix("Recipes use metres. For millimetres use `mm(12)`."));
    }
    Ok(())
}
pub(in crate::kernel) fn not_negative(name: &str, x: f64) -> Result<()> {
    if x == 0. { Ok(()) } else { positive(name, x) }
}
/// A radius for rounding. One too small to see counts as none.
pub(in crate::kernel) fn slight(name: &str, x: f64) -> Result<f64> {
    if (0. ..SMALLEST).contains(&x) { Ok(0.) } else { positive(name, x).map(|()| x) }
}
pub(in crate::kernel) fn count(name: &str, given: Option<u32>, least: u32, most: u32) -> Result<()> {
    match given {
        Some(n) if n < least || n > most => {
            Err(Fault::new("count_range", format!("`{name}` is {n}. It must be from {least} to {most}."))
                .fix(format!("`{name}: {}`", n.clamp(least, most))))
        }
        _ => Ok(()),
    }
}
