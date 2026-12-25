//! Cross sections between two trimmed borders, and how they end at a corner.
use super::{
    curve::{Bend, Curve},
    net::Spoke,
    plan::{Joint, Piece, Plan, Step},
    walk::Spot,
};
use glam::DVec3;
use std::f64::consts::PI;

impl Plan<'_> {
    pub fn curve(&self, run: usize, i: usize) -> Curve {
        let strip = self.strips[run].as_ref();
        let get = |side: usize| strip.map_or((0, None, DVec3::ZERO), |s| (s.sides[side].ids[i], s.sides[side].ways[i], s.sides[side].leans[i]));
        let ((l, u, from), (r, v, to)) = (get(0), get(1));
        let (start, end) = (self.at(l), self.at(r));
        let edge = strip.map_or(DVec3::ZERO, |s| s.stations[i].spot.at);
        let plane = |side: usize| self.net.patches[self.net.runs[run].sides[side]].flat;
        // Tangents of the two surfaces meet at the edge between flat faces.
        let hit = |p: DVec3, d: DVec3, o: DVec3, n: DVec3| Some(p + d * ((o - p).dot(n) / d.dot(n))).filter(|p| p.is_finite());
        let apex = match (u, v) {
            (None, None) => None,
            (Some(u), None) => plane(1).and_then(|n| hit(start, u, end, n)),
            (None, Some(v)) => plane(0).and_then(|n| hit(end, v, start, n)),
            (Some(u), Some(v)) => {
                let across = u.cross(v);
                let size = across.length_squared();
                (size > 1e-6).then(|| {
                    let s = (end - start).cross(v).dot(across) / size;
                    let t = (end - start).cross(u).dot(across) / size;
                    (start + u * s + end + v * t) / 2.
                })
            }
        };
        let near = |p: &DVec3| p.distance(edge) < 0.6 * edge.distance(start).max(edge.distance(end));
        Curve { start: start + from, apex: apex.filter(near).unwrap_or(edge), end: end + to, shape: self.settings.shape, along: self.along(run, i), bend: self.bend(run, i) }
    }
    /// Direction of a run at one of its stations.
    fn along(&self, run: usize, i: usize) -> DVec3 {
        let [before, after] = self.ways(run, i);
        (before + after).normalize_or_zero()
    }
    /// Directions of a run before and after a station, or zero past its ends.
    fn ways(&self, run: usize, i: usize) -> [DVec3; 2] {
        let Some(list) = self.strips[run].as_ref().map(|s| &s.stations) else { return [DVec3::ZERO; 2] };
        let n = list.len();
        let way = |a: usize, b: usize| (list[b % n].spot.at - list[a % n].spot.at).normalize_or_zero();
        let closed = self.net.runs[run].closed;
        let before = if i > 0 || closed { way(i + n - 1, i) } else { DVec3::ZERO };
        let after = if i + 1 < n || closed { way(i, i + 1) } else { DVec3::ZERO };
        [before, after]
    }
    pub fn bend(&self, run: usize, i: usize) -> Bend {
        match self.ways(run, i) {
            [DVec3::ZERO, d] | [d, DVec3::ZERO] => Bend { ways: [d; 2], mitre: DVec3::ZERO },
            [a, b] => Bend { ways: [a, b], mitre: (a + b).normalize_or_zero() },
        }
    }
    pub fn sections(&mut self) {
        let m = self.settings.segments;
        for run in 0..self.strips.len() {
            let Some(count) = self.strips[run].as_ref().map(|s| s.stations.len()) else { continue };
            let mut rows = vec![];
            for i in 0..count {
                let mut curve = self.curve(run, i);
                let end = [(i == 0, 0), (i == count - 1, 1)].into_iter().find(|x| x.0 && !self.net.runs[run].closed).map(|x| x.1);
                if let Some(end) = end {
                    curve.apex = self.tip_apex(run, end, &curve);
                    curve.bend.mitre = self.mitre(run, end);
                }
                let [l, r] = [0, 1].map(|s| self.strips[run].as_ref().map_or(0, |x| x.sides[s].ids[i]));
                let mut row = vec![l];
                for k in 1..m {
                    row.push(if l == r { l } else { self.free(curve.at(f64::from(k) / f64::from(m))) });
                }
                row.push(r);
                rows.push(row);
            }
            if let Some(s) = &mut self.strips[run] {
                s.rows = rows;
            }
        }
    }
    /// The tangents' meeting point for the section at a node.
    pub fn tip_apex(&self, run: usize, end: usize, curve: &Curve) -> DVec3 {
        let Some(node) = self.net.runs[run].nodes[end] else { return curve.apex };
        let vertex = self.net.at(self.net.nodes[node].vertex);
        if matches!(self.joints[node], Joint::Seam | Joint::None) {
            return vertex;
        }
        let Some(s) = self.net.nodes[node].spokes.iter().find(|s| s.run == run && s.end == end) else { return vertex };
        let d = self.heading(s);
        // Sections that fan out from a corner stay square to the round they
        // land on, so the end away from the fan's pole sets the place.
        let list = &self.net.nodes[node].spokes;
        let k = list.iter().position(|x| x == s).unwrap_or(0);
        let left = if s.end == 0 { (curve.start, curve.end) } else { (curve.end, curve.start) };
        let foot = match self.pole(node) {
            Some(p) if p == k => left.0,
            Some(p) if (p + 1) % 3 == k => left.1,
            _ => (curve.start + curve.end) / 2.,
        };
        vertex + d * (foot - vertex).dot(d)
    }
    /// Normal of the plane that a seam's section lies in: between two strips it
    /// halves the bend of the edge, and a lone strip ends in the face across.
    fn mitre(&self, run: usize, end: usize) -> DVec3 {
        let Some(n) = self.net.runs[run].nodes[end].filter(|&n| self.joints[n] == Joint::Seam) else { return DVec3::ZERO };
        let node = &self.net.nodes[n];
        let mut active = node.spokes.iter().filter(|s| self.active(s));
        match (active.next(), active.next()) {
            (Some(a), Some(b)) => (self.heading(a) - self.heading(b)).normalize_or_zero(),
            _ => {
                let k = self.pieces[n].iter().position(|p| *p == Piece::Keep);
                k.and_then(|k| self.net.patches[node.sectors[k].0].flat).unwrap_or(DVec3::ZERO)
            }
        }
    }
    /// The sharpest sector of a corner where three strips meet.
    pub fn pole(&self, n: usize) -> Option<usize> {
        let sectors = &self.net.nodes[n].sectors;
        let plain = self.joints[n] == Joint::Patch && sectors.len() == 3;
        plain.then(|| (0..3).min_by(|&a, &b| sectors[a].1.total_cmp(&sectors[b].1))).flatten()
    }
    /// The section at a node, read from left to right as seen leaving it.
    pub fn leaving_row(&self, s: &Spoke) -> Vec<u32> {
        let Some(rows) = self.strips[s.run].as_ref().map(|x| &x.rows) else { return vec![] };
        let mut row = rows[if s.end == 0 { 0 } else { rows.len() - 1 }].clone();
        if s.end == 1 {
            row.reverse();
        }
        row
    }
    fn set_leaving_row(&mut self, s: &Spoke, mut row: Vec<u32>) {
        if s.end == 1 {
            row.reverse();
        }
        if let Some(x) = &mut self.strips[s.run] {
            let at = if s.end == 0 { 0 } else { x.rows.len() - 1 };
            x.rows[at] = row;
        }
    }

    /// Whether the patch across from a lone strip gains ground at the corner.
    pub fn grows(&self, n: usize, sector: usize) -> bool {
        let node = &self.net.nodes[n];
        node.sectors[sector].1 > PI || node.spokes.iter().any(|s| self.trims.get(&(s.run, s.end)).is_some_and(|t| t.0 < 0.))
    }

    /// Whether a node joins edges that turn out with edges that turn in.
    pub fn mixed(&self, n: usize) -> bool {
        let list = &self.net.nodes[n].spokes;
        list.iter().any(|s| self.net.runs[s.run].convex != self.net.runs[list[0].run].convex)
    }
    /// Where edges of both turns meet, two strips side by side run almost
    /// together at first. Join them there, or they would weave through each
    /// other.
    pub fn sew(&mut self, n: usize) {
        let count = self.net.nodes[n].spokes.len();
        if self.joints[n] != Joint::Patch || count < 3 || !self.mixed(n) {
            return;
        }
        for k in 0..count {
            let [a, b] = [k, (k + 1) % count].map(|k| self.net.nodes[n].spokes[k]);
            if !self.active(&a) || !self.active(&b) {
                continue;
            }
            // Both start at the corner they share.
            let mut one: Vec<u32> = self.leaving_row(&a).into_iter().rev().collect();
            let mut two = self.leaving_row(&b);
            if one[0] != two[0] || one.len() != two.len() {
                continue;
            }
            for j in 1..one.len() - 1 {
                let (p, q) = (self.at(one[j]), self.at(two[j]));
                if p.distance(q) > 0.35 * p.distance(self.at(one[j - 1])) {
                    break;
                }
                self.points[one[j] as usize] = (p + q) / 2.;
                two[j] = one[j];
            }
            one.reverse();
            self.set_leaving_row(&a, one);
            self.set_leaving_row(&b, two);
        }
    }

    /// Finish a seam: average two sections, or lay one onto a surface.
    pub fn land(&mut self, n: usize) -> Step<()> {
        if self.joints[n] != Joint::Seam {
            return Ok(());
        }
        let node = &self.net.nodes[n];
        let active: Vec<Spoke> = node.spokes.iter().filter(|s| self.active(s)).copied().collect();
        let row = self.leaving_row(&active[0]);
        if let [_, b] = active[..] {
            let other: Vec<u32> = self.leaving_row(&b).into_iter().rev().collect();
            for (&i, &j) in row.iter().zip(&other).skip(1).take(row.len() - 2) {
                self.points[i as usize] = (self.at(i) + self.at(j)) / 2.;
            }
            self.set_leaving_row(&b, row.into_iter().rev().collect());
            return Ok(());
        }
        // The sector across from the strip runs from its right to its left.
        let Some(k) = self.pieces[n].iter().position(|p| *p == Piece::Keep) else { return Ok(()) };
        let patch = node.sectors[k].0;
        let mut path: Vec<u32> = row.iter().rev().copied().collect();
        if !self.is_plain(patch) {
            let d = self.heading(&active[0]);
            let walker = self.walker(patch);
            let grows = self.grows(n, k);
            let inner = &row[1..row.len() - 1];
            let hits: Option<Vec<Spot>> = inner.iter().map(|&i| walker.cast(self.at(i), d).map(|x| x.1)).collect();
            let limit = 4. * self.settings.width;
            let Some(hits) = hits.filter(|h| !grows && h.iter().zip(inner).all(|(h, &i)| h.at.distance(self.at(i)) < limit)) else {
                self.joints[n] = Joint::Cap;
                return Ok(());
            };
            let mut landed = vec![row[0]];
            for h in hits {
                landed.push(self.point(h));
            }
            landed.push(row[row.len() - 1]);
            let mut wide = vec![landed[0]];
            path = vec![landed[0]];
            for w in landed.windows(2) {
                let (full, bends) = self.connect(patch, w[0], w[1])?;
                path.extend(full.iter().chain([&w[1]]));
                wide.extend(bends.iter().chain([&w[1]]));
            }
            path.reverse();
            self.set_leaving_row(&active[0], wide);
        }
        self.pieces[n][k] = Piece::Points(path);
        Ok(())
    }
}
