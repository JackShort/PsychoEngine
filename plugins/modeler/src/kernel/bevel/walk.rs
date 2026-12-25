//! Straight lines across the facets of a curved patch.
use super::net::{Net, next, previous};
use glam::DVec3;

/// Points closer than this to a corner or a side of a triangle move onto it.
/// Larger than the weld distance, so that welding never joins two points.
pub const SNAP: f64 = 2.5e-7;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Vertex(u32),
    /// On a half edge, away from its ends.
    Edge(u32),
    Face(u32),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub place: Place,
    pub at: DVec3,
}

pub struct Walker<'a> {
    pub net: &'a Net,
    pub patch: usize,
}
impl Walker<'_> {
    fn inside(&self, triangle: u32) -> bool {
        self.net.patch[triangle as usize] as usize == self.patch
    }
    fn half_edge(&self, triangle: u32, vertex: u32) -> u32 {
        (0..3).map(|k| triangle * 3 + k).find(|&h| self.net.from(h) == vertex).unwrap_or(triangle * 3)
    }
    /// Triangles of this patch that touch a spot.
    pub fn touching(&self, spot: &Spot) -> Vec<u32> {
        let all = match spot.place {
            Place::Face(t) => vec![t],
            Place::Edge(h) => vec![h / 3, self.net.twin[h as usize] / 3],
            Place::Vertex(v) => self.around(v),
        };
        all.into_iter().filter(|&t| self.inside(t)).collect()
    }
    fn around(&self, v: u32) -> Vec<u32> {
        let start = self.net.leaving[v as usize];
        let (mut at, mut out) = (start, vec![]);
        loop {
            out.push(at / 3);
            at = next(self.net.twin[at as usize]);
            if at == start {
                return out;
            }
        }
    }
    /// Name a point of a triangle by the smallest feature it lies on.
    pub fn snap(&self, triangle: u32, p: DVec3) -> Spot {
        for h in triangle * 3..triangle * 3 + 3 {
            let v = self.net.from(h);
            if self.net.at(v).distance(p) < SNAP {
                return Spot { place: Place::Vertex(v), at: self.net.at(v) };
            }
        }
        for h in triangle * 3..triangle * 3 + 3 {
            let (a, d) = (self.net.at(self.net.from(h)), self.net.along(h));
            let q = a + d * ((p - a).dot(d) / d.length_squared());
            if q.distance(p) < SNAP {
                return Spot { place: Place::Edge(h), at: q };
            }
        }
        Spot { place: Place::Face(triangle), at: p }
    }
    /// The nearest point of the patch along `direction`, looking both ways.
    pub fn cast(&self, p: DVec3, direction: DVec3) -> Option<(f64, Spot)> {
        let mut best: Option<(f64, Spot)> = None;
        for &t in &self.net.patches[self.patch].triangles {
            let [a, b, c] = self.net.solid.corners(t as usize);
            let n = (b - a).cross(c - a);
            let slope = n.dot(direction);
            if slope.abs() < 1e-9 * n.length() {
                continue;
            }
            let s = (a - p).dot(n) / slope;
            if best.is_some_and(|(b, _)| b.abs() <= s.abs()) {
                continue;
            }
            let q = p + direction * s;
            let slack = SNAP * n.length();
            let hit = [(a, b), (b, c), (c, a)].iter().all(|&(u, v)| n.cross(v - u).dot(q - u) >= -slack * (v - u).length());
            if hit {
                best = Some((s, self.snap(t, q)));
            }
        }
        best
    }

    /// The point `width` away from two sides of the edge on the crease that
    /// leaves a vertex towards `direction`. It lies on the facets beside both,
    /// so the border turns there and nowhere else.
    pub fn crease(&self, from: &Spot, direction: DVec3, sides: [DVec3; 2], width: f64, square: f64) -> Option<(Spot, DVec3)> {
        let Place::Vertex(v) = from.place else { return None };
        let start = self.net.leaving[v as usize];
        let (mut at, mut best) = (start, None);
        let mut most = square;
        loop {
            let along = self.net.along(at);
            let size = along.length();
            let way = along / size;
            let share = way.dot(direction);
            let away = width * 2. / (way.cross(sides[0]).length() + way.cross(sides[1]).length());
            let bends = self.net.solid.normal(at as usize / 3).dot(self.net.solid.normal(self.net.twin[at as usize] as usize / 3)) < 1. - 1e-10;
            if share > most && !self.net.border[at as usize] && self.inside(at / 3) && bends && away < size - SNAP {
                most = share;
                best = Some((Spot { place: Place::Edge(at), at: from.at + way * away }, -way));
            }
            at = next(self.net.twin[at as usize]);
            if at == start {
                return best;
            }
        }
    }

    /// Leave a spot in a direction and go straight for a distance. The way
    /// back is returned with the end. Reaching the border first gives the
    /// distance covered.
    pub fn trace(&self, from: Spot, direction: DVec3, length: f64) -> Result<(Spot, DVec3), f64> {
        let (mut spot, mut way, mut left) = (from, direction, length);
        let mut last = None;
        for _ in 0..4096 {
            let done = length - left;
            let Some((t, d)) = self.enter(&spot, way, last) else { return Err(done) };
            let (exit, reach) = self.leave(t, &spot, d);
            if reach >= left - SNAP {
                let end = self.snap(t, spot.at + d * left);
                return Ok((end, -d));
            }
            left -= reach;
            // Turn the direction over the crossed side into the next facet.
            way = d;
            if let Place::Edge(h) = exit.place {
                let e = self.net.along(h).normalize();
                let twin = self.net.twin[h as usize];
                if !self.inside(twin / 3) {
                    return Err(length - left);
                }
                let into = self.net.solid.normal(twin as usize / 3).cross(-e);
                let along = d.dot(e);
                way = e * along + into * (1. - along * along).max(0.).sqrt();
            }
            last = Some(t);
            spot = exit;
        }
        Err(length - left)
    }

    /// The facet a direction leads into, and the direction within it.
    fn enter(&self, spot: &Spot, way: DVec3, last: Option<u32>) -> Option<(u32, DVec3)> {
        let mut best: Option<(f64, u32, DVec3)> = None;
        for t in self.touching(spot) {
            if last == Some(t) && matches!(spot.place, Place::Edge(_)) {
                continue;
            }
            let n = self.net.solid.normal(t as usize);
            let d = (way - n * way.dot(n)).normalize_or_zero();
            if d.dot(way) < 0.2 * way.length() {
                continue;
            }
            // How far inside the facet the direction points.
            let depth = match spot.place {
                Place::Face(_) => 1.,
                Place::Edge(h) => {
                    let h = if h / 3 == t { h } else { self.net.twin[h as usize] };
                    n.cross(self.net.along(h).normalize()).dot(d)
                }
                Place::Vertex(v) => {
                    let h = self.half_edge(t, v);
                    let (a, b) = (self.net.along(h).normalize(), -self.net.along(previous(h)).normalize());
                    n.cross(a).dot(d).min(-n.cross(b).dot(d))
                }
            };
            if best.is_none_or(|(b, ..)| depth > b + 1e-12) {
                best = Some((depth, t, d));
            }
        }
        // Facets that bulge leave a gap between their planes at a corner.
        best.filter(|b| b.0 > -0.05).map(|(depth, t, d)| {
            if depth >= 0. {
                return (t, d);
            }
            // Slide along the nearest side rather than leave the facet.
            let n = self.net.solid.normal(t as usize);
            let sides: Vec<DVec3> = match spot.place {
                Place::Vertex(v) => {
                    let h = self.half_edge(t, v);
                    vec![self.net.along(h).normalize(), -self.net.along(previous(h)).normalize()]
                }
                Place::Edge(h) => vec![self.net.along(h).normalize(), -self.net.along(h).normalize()],
                Place::Face(_) => vec![d],
            };
            let side = sides.into_iter().max_by(|a, b| a.dot(d).total_cmp(&b.dot(d))).unwrap_or(d);
            (t, (side - n * side.dot(n)).normalize())
        })
    }

    /// Where a line through a facet leaves it, and how far that is.
    fn leave(&self, t: u32, spot: &Spot, d: DVec3) -> (Spot, f64) {
        let n = self.net.solid.normal(t as usize);
        let mut best = (f64::MAX, t * 3);
        for h in t * 3..t * 3 + 3 {
            let on = match spot.place {
                Place::Vertex(v) => self.net.from(h) == v || self.net.to(h) == v,
                Place::Edge(e) => h == e || h == self.net.twin[e as usize],
                Place::Face(_) => false,
            };
            let into = n.cross(self.net.along(h).normalize());
            let speed = -into.dot(d);
            if on || speed <= 1e-12 {
                continue;
            }
            let reach = ((spot.at - self.net.at(self.net.from(h))).dot(into) / speed).max(0.);
            if reach < best.0 {
                best = (reach, h);
            }
        }
        // Running along a side ends at its far corner.
        if let (Place::Vertex(v), true) = (spot.place, best.0 == f64::MAX) {
            let h = self.half_edge(t, v);
            let far = [self.net.to(h), self.net.from(previous(h))]
                .into_iter()
                .max_by(|&a, &b| (self.net.at(a) - spot.at).dot(d).total_cmp(&(self.net.at(b) - spot.at).dot(d)))
                .unwrap_or(v);
            return (Spot { place: Place::Vertex(far), at: self.net.at(far) }, self.net.at(far).distance(spot.at));
        }
        let p = spot.at + d * best.0;
        let h = best.1;
        let out = [self.net.from(h), self.net.to(h)]
            .into_iter()
            .find(|&v| self.net.at(v).distance(p) < SNAP)
            .map_or(Spot { place: Place::Edge(h), at: p }, |v| Spot { place: Place::Vertex(v), at: self.net.at(v) });
        (out, best.0)
    }

    /// Spots between two others where a straight cut crosses facet sides.
    pub fn path(&self, from: Spot, to: Spot) -> Option<Vec<Spot>> {
        let goal = self.touching(&to);
        let normal = |s: &Spot| self.touching(s).iter().map(|&t| self.net.solid.normal(t as usize)).sum::<DVec3>().normalize_or_zero();
        let across = (to.at - from.at).cross(normal(&from) + normal(&to)).normalize_or_zero();
        let (mut spot, mut out, mut last) = (from, vec![], None);
        for _ in 0..4096 {
            if self.touching(&spot).iter().any(|t| goal.contains(t)) {
                return Some(out);
            }
            // The cut runs in one plane, so each facet gives its own direction.
            let mut best: Option<(f64, u32, DVec3)> = None;
            for t in self.touching(&spot) {
                if last == Some(t) && matches!(spot.place, Place::Edge(_)) {
                    continue;
                }
                let n = self.net.solid.normal(t as usize);
                let d = across.cross(n).normalize_or_zero();
                let d = if d.dot(to.at - spot.at) < 0. { -d } else { d };
                if let Some((_, d)) = self.enter(&spot, d, last).filter(|e| e.0 == t) {
                    let depth = d.dot((to.at - spot.at).normalize_or_zero());
                    if best.is_none_or(|b| depth > b.0) {
                        best = Some((depth, t, d));
                    }
                }
            }
            let (_, t, d) = best?;
            let (exit, _) = self.leave(t, &spot, d);
            if let Place::Edge(h) = exit.place
                && !self.inside(self.net.twin[h as usize] / 3)
            {
                return None;
            }
            out.push(exit);
            last = Some(t);
            spot = exit;
        }
        None
    }
}
