//! What happens where runs meet: the new border of every sector, and how the
//! gap between the strips will close.
use super::{
    curve::{Bend, Curve},
    net::Spoke,
    plan::{Joint, Piece, Plan, Step, trouble},
    walk::{Place, Spot},
};
use glam::DVec3;
use std::f64::consts::PI;

/// How many widths a border may reach out past a tip on a curved surface.
pub const MITRE: f64 = 2.;

impl Plan<'_> {
    pub fn join(&mut self, n: usize) -> Step<()> {
        let node = &self.net.nodes[n];
        let count = node.spokes.len();
        let active: Vec<usize> = (0..count).filter(|&k| self.active(&node.spokes[k])).collect();
        if active.is_empty() {
            return Ok(());
        }
        let vertex = self.net.at(node.vertex);
        for k in 0..count {
            let (a, b) = (node.spokes[k], node.spokes[(k + 1) % count]);
            let (patch, angle) = node.sectors[k];
            let trim = |s: &Spoke| self.trims.get(&(s.run, s.end)).map(|t| t.1);
            self.pieces[n][k] = match (self.active(&a), self.active(&b)) {
                (true, true) => {
                    let id = if self.net.patches[patch].flat.is_some() {
                        let at = self.flat_end(&b, true).unwrap_or(vertex);
                        self.border_point(patch, at)?
                    } else {
                        let spot = self.bisect(&a, patch, angle)?;
                        self.point(spot)
                    };
                    Piece::Points(vec![id])
                }
                (true, false) => Piece::Points(trim(&b).into_iter().collect()),
                (false, true) => Piece::Points(trim(&a).into_iter().collect()),
                (false, false) => Piece::Keep,
            };
        }
        let (runs, spokes) = (&self.net.runs, &node.spokes);
        self.joints[n] = match (active.len(), count) {
            (2, _) if !self.pieces[n].contains(&Piece::Keep) => Joint::Seam,
            // A lone strip ends on the surface across from it.
            (1, 3) => Joint::Seam,
            (1, _) => Joint::Cap,
            (3, 3) if self.settings.segments > 1 => {
                let convex = |k: usize| runs[spokes[k % 3].run].convex;
                let odd = (0..3).find(|&k| convex(k + 1) == convex(k + 2) && convex(k) != convex(k + 1));
                match odd {
                    Some(k) if self.sweep(n, k)? => Joint::Sweep(k),
                    _ => Joint::Patch,
                }
            }
            _ => Joint::Patch,
        };
        if self.joints[n] == Joint::Patch {
            // Between two shortened spokes the old corner is in the way.
            for k in 0..count {
                let (a, b) = (node.spokes[k], node.spokes[(k + 1) % count]);
                let ends = [a, b].map(|s| self.trims.get(&(s.run, s.end)).copied());
                if let (Piece::Keep, [Some(p), Some(q)]) = (&self.pieces[n][k], ends)
                    && p.0 > 0.
                    && q.0 > 0.
                {
                    let full = self.connect(node.sectors[k].0, p.1, q.1)?.0;
                    self.pieces[n][k] = Piece::Points([vec![p.1], full, vec![q.1]].concat());
                }
            }
        }
        Ok(())
    }
    /// The corner of a curved patch between two beveled edges.
    fn bisect(&self, a: &Spoke, patch: usize, angle: f64) -> Step<Spot> {
        let v = self.net.from(a.edge);
        let start = Spot { place: Place::Vertex(v), at: self.net.at(v) };
        let half = angle / 2.;
        // Turn half the sector from the first spoke, one facet after another.
        let (_, fan) = self.net.follow(self.net.twin[a.edge as usize]);
        let (mut left, mut way) = (half, self.heading(a));
        for t in fan {
            let span = self.net.angle(t, v);
            let n = self.net.solid.normal(t as usize);
            let out = |h: u32| if self.net.from(h) == v { self.net.along(h) } else { -self.net.along(h) }.normalize();
            let first = (t * 3..t * 3 + 3).find(|&h| self.net.to(h) == v).map(out).unwrap_or(way);
            if left <= span {
                // Clockwise from the side that arrives at the corner.
                way = first * libm::cos(left) + first.cross(n) * libm::sin(left);
                break;
            }
            left -= span;
        }
        // Round a sharp tip the full mitre would run far out over whatever lies
        // beyond it.
        let mitre = 1. / libm::sin(half);
        let size = self.settings.width * if angle > PI { mitre.min(MITRE) } else { mitre };
        self.walker(patch).trace(start, way, size).map(|x| x.0).or_else(|_| trouble(start.at, "a curved surface is narrower than the bevels around it"))
    }
    /// Round the outer corner opposite a spoke that turns the other way, so
    /// that the ball rolling along that spoke's fillet carries the bevel round.
    fn sweep(&mut self, n: usize, odd: usize) -> Step<bool> {
        let node = &self.net.nodes[n];
        let at = (odd + 1) % 3;
        let (patch, angle) = node.sectors[at];
        let (Some(normal), true) = (self.net.patches[patch].flat, angle > PI * 1.03) else { return Ok(false) };
        let vertex = self.net.at(node.vertex);
        let (a, b) = (node.spokes[at], node.spokes[(at + 1) % 3]);
        let id = |k: usize| match &self.pieces[n][k % 3] {
            Piece::Points(p) => p[0],
            _ => 0,
        };
        let corner = self.at(id(at));
        // Level with where each strip's other side begins.
        let start = |s: &Spoke, other: u32, into: DVec3| {
            let d = self.heading(s);
            let far = (self.at(other) - vertex).dot(d);
            (vertex + d * far + into.normalize() * self.settings.width, far - (corner - vertex).dot(d))
        };
        // The patch lies to the right of the first spoke, left of the second.
        let (p, before) = start(&a, id(odd), self.heading(&a).cross(normal));
        let (q, after) = start(&b, id(at + 1), normal.cross(self.heading(&b)));
        if before < 0.05 * self.settings.width || after < 0.05 * self.settings.width {
            return Ok(false);
        }
        let curve = Curve { start: p, apex: corner, end: q, shape: self.settings.shape.abs(), along: DVec3::ZERO, bend: Bend::default() };
        let m = self.settings.segments;
        let mut arc: Vec<Vec<u32>> = vec![];
        let mut last = self.border_point(patch, p)?;
        let mut whole = vec![last];
        for i in 1..=m {
            let next = self.border_point(patch, curve.at(f64::from(i) / f64::from(m)))?;
            let (full, bends) = self.connect(patch, last, next)?;
            whole.extend(full.iter().chain([&next]));
            arc.push([&[last], bends.as_slice(), &[next]].concat());
            last = next;
        }
        self.arcs.insert(n, arc);
        self.pieces[n][at] = Piece::Points(whole);
        Ok(true)
    }
}
