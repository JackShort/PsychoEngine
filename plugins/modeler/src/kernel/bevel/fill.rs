//! Patches for the gaps where several strips meet.
use super::{
    build::step,
    curve::{Bend, Curve, between},
    darn::darn,
    net::Spoke,
    plan::{Joint, Piece, Plan, Step, trouble},
    plane::{axes, flatten, triangulate},
    verify::{behind, crossing, facing},
};
use crate::kernel::solid::Solid;
use glam::DVec3;
use std::{collections::BTreeMap, f64::consts::PI};

impl Plan<'_> {
    /// Triangles that close the gap around a node.
    pub fn fill(&mut self, n: usize) -> Step<Vec<[u32; 3]>> {
        let node = &self.net.nodes[n];
        let ring = self.gap(n);
        let m = self.settings.segments as usize;
        let centre = self.net.at(node.vertex);
        match self.joints[n].clone() {
            Joint::None | Joint::Seam => Ok(vec![]),
            Joint::Cap => self.level(&ring, None).map_or_else(|| trouble(centre, "a bevel ends in a corner it cannot close"), Ok),
            Joint::Patch if m == 1 => {
                self.level(&ring, None).map_or_else(|| trouble(centre, "bevels cross at a corner"), Ok)
            }
            joint => {
                // The best patch first. One that would cross its surroundings
                // or fold makes way for the next. Where edges of both turns
                // meet, every patch may fold a little: then the least fold.
                let mut least = None;
                for way in 0..5 {
                    let list = match &joint {
                        Joint::Sweep(odd) => self.swept(n, *odd, way),
                        _ => self.patched(n, &ring, way),
                    };
                    match list {
                        Some(list) => {
                            let folded = self.folded(n, &list);
                            let size = if self.clear(n, &list) { folded } else { f64::MAX };
                            if size == 0. {
                                return Ok(list);
                            }
                            if least.as_ref().is_none_or(|(x, _)| size < *x) {
                                least = Some((size, list));
                            }
                        }
                        None => {}
                    }
                }
                least.map(|x| x.1).map_or_else(|| trouble(centre, "bevels cross at a corner"), Ok)
            }
        }
    }
    fn swept(&mut self, n: usize, odd: usize, way: usize) -> Option<Vec<[u32; 3]>> {
        let steps = &self.arcs[&n];
        match way {
            0 => Some(self.sweep_patch(n, odd)),
            1 if steps.iter().all(|s| s.len() == 2) => {
                let spokes = &self.net.nodes[n].spokes;
                let row = |k: usize| self.leaving_row(&spokes[(odd + k) % 3]).into_iter().rev().collect::<Vec<_>>();
                let arc = steps.iter().map(|s| s[0]).chain(steps.last().map(|s| s[1])).rev().collect();
                let sides = [row(0), row(2), arc, row(1)];
                Some(self.web(&sides, |s, i| s.inward(n, i)))
            }
            4 => Some(self.darned(&self.gap(n))),
            _ => None,
        }
    }
    fn patched(&mut self, n: usize, ring: &[u32], way: usize) -> Option<Vec<[u32; 3]>> {
        let node = &self.net.nodes[n];
        let m = self.settings.segments as usize;
        let centre = self.net.at(node.vertex);
        let plain = self.pieces[n].iter().all(|p| matches!(p, Piece::Points(p) if p.len() == 1)) && node.spokes.iter().all(|s| self.active(s));
        let lead = |s: &Self, i: u32| s.inward(n, i).normalize_or((centre - s.at(i)).normalize_or_zero());
        let three = node.spokes.len() == 3 && plain;
        let rows = |s: &Self| [0, 1, 2].map(|k| s.leaving_row(&node.spokes[k]));
        let bends = self.mixed(n);
        let narrow = node.sectors.iter().any(|s| s.1 < PI / 3.);
        match way {
            0 if three => {
                let rows = rows(self);
                self.ball(n, &rows).or_else(|| (!bends && narrow).then(|| self.fan(n, &rows)))
            }
            1 if plain => {
                // Rows leave the corner left to right, clockwise from outside.
                let sides: Vec<Vec<u32>> = node.spokes.iter().rev().map(|s| self.leaving_row(s).into_iter().rev().collect()).collect();
                sides.iter().all(|s| s.len() == m + 1).then(|| self.web(&sides, lead))
            }
            2 => Some(self.dome(ring, lead)),
            3 if three && bends => {
                let rows = rows(self);
                Some(self.fan(n, &rows))
            }
            4 => Some(self.darned(ring)),
            _ => None,
        }
    }
    fn darned(&self, ring: &[u32]) -> Vec<[u32; 3]> {
        let points: Vec<DVec3> = ring.iter().map(|&i| self.at(i)).collect();
        darn(&points).into_iter().map(|t| t.map(|k| ring[k])).collect()
    }
    /// Area of the triangles in a patch that face into the solid. A patch that
    /// runs far along one edge must face as that edge does, not as another at
    /// the same corner.
    pub fn folded(&self, n: usize, list: &[[u32; 3]]) -> f64 {
        let (around, width) = (self.around(n), self.settings.width);
        let area = |t: &[u32; 3]| {
            let c = t.map(|i| self.at(i));
            let middle = c.iter().sum::<DVec3>() / 3.;
            let off = |[a, b]: [DVec3; 2]| middle.distance(a + (b - a) * ((middle - a).dot(b - a) / (b - a).length_squared()).clamp(0., 1.));
            let least = around.iter().map(|x| off(x.0)).fold(f64::MAX, f64::min);
            let ways: Vec<DVec3> = around.iter().filter(|x| off(x.0) <= least + 3. * width).map(|x| x.1).collect();
            let size = (c[1] - c[0]).cross(c[2] - c[0]).length() / 2.;
            // Edges at a sharp corner may excuse a triangle that faces against
            // all of them taken together, as long as it is small.
            let mean = around.iter().map(|x| x.1).sum::<DVec3>().normalize_or_zero();
            match facing(c, width) {
                Some(_) if behind(c, &ways, width).is_some() => size,
                Some(n) if n.dot(mean) < -0.5 => size / 4.,
                _ => 0.,
            }
        };
        list.iter().map(area).sum()
    }
    /// Whether a patch stays clear of itself and of the strips around it.
    fn clear(&self, n: usize, list: &[[u32; 3]]) -> bool {
        let mut all = list.to_vec();
        for s in self.net.nodes[n].spokes.iter().filter(|s| self.active(s)) {
            let last = self.strips[s.run].as_ref().map_or(0, |x| x.rows.len().saturating_sub(2));
            all.extend(step(self, s.run, if s.end == 0 { 0 } else { last }));
        }
        let mut solid = Solid::default();
        let mut ids: BTreeMap<u32, u32> = BTreeMap::new();
        for t in &all {
            let t = t.map(|i| *ids.entry(i).or_insert_with(|| solid.point(self.at(i))));
            solid.triangle(t, 0);
        }
        let fresh: Vec<bool> = (0..all.len()).map(|i| i < list.len()).collect();
        crossing(&solid, &fresh).is_none()
    }
    /// A cap that lies on the surface across from the strip belongs to it.
    pub fn cap_owner(&self, n: usize) -> Option<u32> {
        let node = &self.net.nodes[n];
        let k = self.pieces[n].iter().position(|p| *p == Piece::Keep)?;
        let (_, fan) = self.net.follow(self.net.twin[node.spokes[k].edge as usize]);
        (self.joints[n] == Joint::Cap && self.grows(n, k)).then(|| self.net.solid.owner[fan[0] as usize])
    }
    /// The gap's outline, counter-clockwise from outside.
    fn gap(&self, n: usize) -> Vec<u32> {
        let node = &self.net.nodes[n];
        let mut ring: Vec<u32> = vec![];
        for (k, s) in node.spokes.iter().enumerate() {
            if self.active(s) {
                ring.extend(self.leaving_row(s));
            }
            match &self.pieces[n][k] {
                Piece::Points(p) => ring.extend(p.iter().filter(|i| !self.spare.contains(i))),
                Piece::Keep => ring.push(node.vertex),
                Piece::Same => {}
            }
        }
        // Strips sewn together leave spikes that close on themselves.
        let mut out: Vec<u32> = vec![];
        for i in ring {
            if out.last() == Some(&i) {
                continue;
            }
            if out.len() > 1 && out[out.len() - 2] == i {
                out.pop();
                continue;
            }
            out.push(i);
        }
        while out.len() > 1 && (out.first() == out.last() || out.len() > 2 && out[1] == out[out.len() - 1]) {
            if out.first() == out.last() {
                out.pop();
            } else {
                out.remove(0);
            }
        }
        out.reverse();
        out
    }
    /// Fill a nearly flat outline without new points.
    pub fn level(&self, ring: &[u32], normal: Option<DVec3>) -> Option<Vec<[u32; 3]>> {
        let n = normal.unwrap_or_else(|| self.newell(ring)).try_normalize()?;
        if let &[a, b, c] = ring {
            return Some(vec![[a, b, c]]);
        }
        let flat = axes(n);
        triangulate(&[ring.iter().map(|&i| (i, flatten(self.at(i), flat))).collect()])
    }
    /// Twice the area vector of an outline.
    pub fn newell(&self, ring: &[u32]) -> DVec3 {
        let o = self.at(ring[0]);
        ring.windows(2).map(|w| (self.at(w[0]) - o).cross(self.at(w[1]) - o)).sum()
    }

    /// Triangles between rows of 1, 2, 3... points. The two outer sides and
    /// the last row are given, and `inner` makes the rest.
    fn lattice(&mut self, left: &[u32], right: &[u32], last: &[u32], inner: impl Fn(&Self, usize, usize) -> DVec3) -> Vec<[u32; 3]> {
        let m = last.len() - 1;
        let mut out = vec![];
        let mut above = vec![left[0]];
        for j in 1..=m {
            let row: Vec<u32> = (0..=j)
                .map(|i| match (i, j) {
                    (_, j) if j == m => last[i],
                    (0, _) => left[j],
                    (i, _) if i == j => right[j],
                    _ => {
                        let p = inner(self, i, j);
                        self.free(p)
                    }
                })
                .collect();
            for i in 0..j {
                out.push([above[i], row[i], row[i + 1]]);
                if i + 1 < j {
                    out.push([above[i], row[i + 1], above[i + 1]]);
                }
            }
            above = row;
        }
        out
    }

    /// Three equal rounds meet in part of a ball.
    fn ball(&mut self, n: usize, rows: &[Vec<u32>; 3]) -> Option<Vec<[u32; 3]>> {
        let tips = rows.each_ref().map(|r| self.at(r[0]));
        // The centre is as far from every border point as from the corners.
        let normals = [2, 0, 1].map(|k| self.net.patches[self.net.nodes[n].sectors[k].0].flat);
        let [Some(a), Some(b), Some(c)] = normals else { return None };
        let size = a.dot(b.cross(c));
        if size.abs() < 1e-6 || self.settings.shape != 1. {
            return None;
        }
        // Balls that touch all three corners: tips[k] = centre + r * normal.
        let edge = tips[1] - tips[0];
        let r = edge.dot(b - a) / (b - a).length_squared();
        let centre = tips[0] - a * r;
        let close = |p: DVec3| (p.distance(centre) - r.abs()).abs() < 1e-6 * r.abs();
        if !rows.iter().flatten().all(|&i| close(self.at(i))) {
            return None;
        }
        let m = rows[0].len() - 1;
        let way = |s: &Self, i: u32| (s.at(i) - centre) / r.abs();
        // Counter-clockwise from the corner where rows[0] starts.
        let left: Vec<u32> = rows[2].iter().rev().copied().collect();
        let right = &rows[0];
        let last: Vec<u32> = rows[1].iter().rev().copied().collect();
        Some(self.lattice(&left, right, &last, |s, i, j| {
            // Three great arcs pass through each point, one along each side.
            let arc = |a: u32, b: u32, k: usize, n: usize| between(way(s, a), way(s, b), k as f64 / n as f64);
            let k = j - i;
            let sum = arc(left[j], right[j], i, j) + arc(right[i], last[i], k, m - i) + arc(left[k], last[m - k], i, m - k);
            centre + sum.normalize() * r.abs()
        }))
    }

    /// Rounds at a tip: sections fan out from the sharpest corner to the round
    /// across from it, tangent at both ends.
    fn fan(&mut self, n: usize, rows: &[Vec<u32>; 3]) -> Vec<[u32; 3]> {
        let node = &self.net.nodes[n];
        // rows[k] runs from the corner in sector k - 1 to the one in sector k.
        let k = self.pole(n).unwrap_or(0);
        let (near, next, far) = (k, (k + 1) % 3, (k + 2) % 3);
        let left: Vec<u32> = rows[near].iter().rev().copied().collect();
        let last: Vec<u32> = rows[far].iter().rev().copied().collect();
        let right = &rows[next];
        let [one, base] = [near, far].map(|k| self.section(&node.spokes[k]));
        let (m, start) = (last.len() - 1, self.at(left[0]));
        let flat = self.net.patches[node.sectors[k].0].flat;
        let run = self.heading(&node.spokes[far]);
        self.lattice(&left, right, &last, |_, i, j| {
            let (t, u) = (i as f64 / j as f64, j as f64 / m as f64);
            let end = base.at(1. - t);
            let mut apex = end;
            // Two tangent planes hold the apex: the flat face at the pole and
            // the plane that touches the far round where this section lands.
            let roll = base.tangent(1. - t).cross(run).normalize_or_zero();
            if let Some(n) = flat.filter(|n| n.cross(roll).length_squared() > 1e-4) {
                let line = n.cross(roll);
                let size = line.length_squared();
                let (a, b) = ((start - apex).dot(n), (end - apex).dot(roll));
                apex += (roll.cross(line) * a + line.cross(n) * b) / size;
            }
            Curve { start, apex, end, shape: one.shape, along: DVec3::ZERO, bend: Bend::default() }.at(u)
        })
    }
    /// The section of a strip at a node, from left to right leaving it.
    fn section(&self, s: &Spoke) -> Curve {
        let row = self.leaving_row(s);
        let mut c = Curve { start: self.at(row[0]), apex: DVec3::ZERO, end: self.at(row[row.len() - 1]), shape: self.settings.shape, along: DVec3::ZERO, bend: Bend::default() };
        c.apex = self.tip_apex(s.run, s.end, &c);
        let last = self.strips[s.run].as_ref().map_or(0, |x| x.stations.len() - 1);
        c.bend = self.bend(s.run, if s.end == 0 { 0 } else { last });
        c
    }

    /// Carry the bevel around the fillet of the odd spoke.
    fn sweep_patch(&mut self, n: usize, odd: usize) -> Vec<[u32; 3]> {
        let node = &self.net.nodes[n];
        let (a, b, o) = (node.spokes[(odd + 1) % 3], node.spokes[(odd + 2) % 3], node.spokes[odd]);
        let (patch, _) = node.sectors[(odd + 1) % 3];
        let normal = self.net.patches[patch].flat.unwrap_or(DVec3::Y);
        let steps = self.arcs.get(&n).cloned().unwrap_or_default();
        let arc: Vec<u32> = steps.iter().map(|s| s[0]).chain(steps.last().map(|s| s[s.len() - 1])).collect();
        // The fillet's section from spoke a's side to spoke b's.
        let foot: Vec<u32> = self.leaving_row(&o).into_iter().rev().collect();
        let along = self.heading(&o);
        let first = self.leaving_row(&a);
        let last: Vec<u32> = self.leaving_row(&b).into_iter().rev().collect();
        let m = first.len() - 1;
        let mut rows = vec![first];
        for v in 1..m {
            let (p, q) = (self.at(foot[v]), self.at(arc[v]));
            let apex = p + along * ((q - p).dot(normal) / along.dot(normal));
            let curve = Curve { start: p, apex, end: q, shape: self.settings.shape, along: DVec3::ZERO, bend: Bend::default() };
            let mut row = vec![foot[v]];
            for u in 1..m {
                row.push(self.free(curve.at(u as f64 / m as f64)));
            }
            row.push(arc[v]);
            rows.push(row);
        }
        rows.push(last);
        let mut out = vec![];
        for v in 0..m {
            for u in 0..m {
                let four = [rows[v][u + 1], rows[v][u], rows[v + 1][u], rows[v + 1][u + 1]];
                // The border may bend between two steps of the arc.
                let bends = steps[v].len() > 2 && u + 1 == m;
                let ring = || [&four[..], &steps[v][1..steps[v].len() - 1].iter().rev().copied().collect::<Vec<_>>()].concat();
                match if bends { self.level(&ring(), None) } else { None } {
                    Some(list) => out.extend(list),
                    None => out.extend(self.quad(four)),
                }
            }
        }
        out
    }

    fn inward(&self, n: usize, id: u32) -> DVec3 {
        let node = &self.net.nodes[n];
        let mut sum = DVec3::ZERO;
        for s in node.spokes.iter().filter(|s| self.active(s)) {
            if self.leaving_row(s).contains(&id) {
                sum -= self.heading(s);
            }
        }
        sum
    }

    /// Two triangles over four points, along the diagonal that bends least.
    pub fn quad(&self, [a, b, c, d]: [u32; 4]) -> Vec<[u32; 3]> {
        let ways = [[[a, b, c], [a, c, d]], [[a, b, d], [b, c, d]]];
        let whole = |t: &[u32; 3]| t[0] != t[1] && t[1] != t[2] && t[0] != t[2];
        let cross = |t: &[u32; 3]| {
            let [p, q, r] = t.map(|i| self.at(i));
            (q - p).cross(r - p)
        };
        if [a, b, c, d].iter().enumerate().any(|(i, x)| [a, b, c, d][i + 1..].contains(x)) {
            return ways[0].iter().filter(|t| whole(t)).copied().take(1).collect();
        }
        let bend = |w: &[[u32; 3]; 2]| cross(&w[0]).normalize_or_zero().dot(cross(&w[1]).normalize_or_zero());
        let size = |i: u32, j: u32| self.at(i).distance(self.at(j));
        let (one, two) = (bend(&ways[0]), bend(&ways[1]));
        // Where both are as flat, the shorter one gives rounder triangles.
        let first = if (one - two).abs() < 0.02 { size(a, c) <= size(b, d) * (1. + 1e-9) } else { one > two };
        ways[usize::from(!first)].to_vec()
    }
}
