//! Trimmed borders along the runs, on flat and on curved patches.
use super::{
    corner::MITRE,
    inset::{Line, inset},
    net::{Spoke, Visit},
    plan::{Piece, Plan, Side, Step, Strip, outgoing_side, trouble},
    plane::{axes, flatten},
    walk::{Place, SNAP, Spot, Walker},
};
use glam::DVec3;
use std::collections::{BTreeMap};

impl Plan<'_> {
    fn visit_stations(&self, v: Visit) -> Vec<(DVec3, f64)> {
        let run = &self.net.runs[v.run];
        let mut out: Vec<(DVec3, f64)> = match &self.strips[v.run] {
            Some(s) => s.stations.iter().map(|x| (x.spot.at, x.width)).collect(),
            None => {
                let mut list: Vec<u32> = run.edges.iter().map(|&e| self.net.from(e)).collect();
                if !run.closed {
                    list.push(self.net.to(run.edges[run.edges.len() - 1]));
                }
                list.iter().map(|&i| (self.net.at(i), 0.)).collect()
            }
        };
        if !v.forward {
            out.reverse();
        }
        out
    }
    pub fn inset_flat(&mut self) -> Step<()> {
        let mut base = 0;
        for patch in &self.net.patches {
            let Some(normal) = patch.flat else { continue };
            let flat = axes(normal);
            let height = self.net.solid.corners(patch.triangles[0] as usize)[0].dot(normal);
            for ring in &patch.loops {
                if !ring.iter().any(|v| self.net.runs[v.run].picked) {
                    continue;
                }
                let mut lines = vec![];
                let mut starts = vec![];
                for &v in ring {
                    starts.push(lines.len());
                    let list = self.visit_stations(v);
                    let count = if self.net.runs[v.run].closed { list.len() } else { list.len() - 1 };
                    for i in 0..count {
                        let (a, b) = (list[i], list[(i + 1) % list.len()]);
                        lines.push(Line { from: flatten(a.0, flat), to: flatten(b.0, flat), widths: [a.1, b.1] });
                    }
                }
                let Some(r) = inset(&lines) else {
                    return trouble(self.visit_stations(ring[0])[0].0, "a surface is narrower than the bevels around it");
                };
                let lift = |i: usize| (base + i, flat[0] * r.corners[i].x + flat[1] * r.corners[i].y + normal * height);
                for (k, &v) in ring.iter().enumerate() {
                    let closed = self.net.runs[v.run].closed;
                    let end = starts.get(k + 1).copied().unwrap_or(lines.len());
                    let mut list: Vec<(usize, DVec3)> = (starts[k]..end).map(|j| lift(r.image[j])).collect();
                    if !closed {
                        list.push(lift(r.image[end % lines.len()]));
                    }
                    if !v.forward {
                        list.reverse();
                    }
                    self.flat.insert((v.run, usize::from(!v.forward)), list);
                }
                base += r.corners.len();
            }
        }
        Ok(())
    }
    /// Where a flat patch wants the end of a run's border.
    pub fn flat_end(&self, s: &Spoke, left: bool) -> Option<DVec3> {
        let list = self.flat.get(&(s.run, outgoing_side(s, left)))?;
        Some(if s.end == 0 { list[0].1 } else { list[list.len() - 1].1 })
    }

    /// End points of a run's border on one side: at its start and its finish.
    fn tip(&self, run: usize, side: usize, end: usize, fades: bool) -> Option<u32> {
        let node = self.net.runs[run].nodes[end]?;
        let list = &self.net.nodes[node].spokes;
        let k = list.iter().position(|s| s.run == run && s.end == end)?;
        if fades {
            return Some(self.trims.get(&(run, end)).map_or(self.net.nodes[node].vertex, |t| t.1));
        }
        let n = list.len();
        match (outgoing_side(&list[k], true) == side, &self.pieces[node]) {
            (true, p) => match &p[(k + n - 1) % n] {
                Piece::Points(p) => p.last().copied(),
                _ => None,
            },
            (false, p) => match &p[k] {
                Piece::Points(p) => p.first().copied(),
                _ => None,
            },
        }
    }
    pub fn trim_sides(&mut self) -> Step<()> {
        for run in 0..self.net.runs.len() {
            let Some(mut strip) = self.strips[run].take() else { continue };
            for side in 0..2 {
                strip.sides[side] = self.trim_side(run, side, &strip)?;
            }
            // Stations swallowed by a corner on both sides add nothing.
            let n = strip.stations.len();
            if !self.net.runs[run].closed {
                let [l, r] = [0, 1].map(|s| strip.sides[s].ids.clone());
                let same = |i: usize, j: usize| l[i] == l[j] && r[i] == r[j];
                let keep: Vec<bool> = (0..n).map(|i| i == 0 || i == n - 1 || !(same(i, 0) || same(i, n - 1))).collect();
                let mut k = keep.iter();
                strip.stations.retain(|_| *k.next().unwrap_or(&true));
                for s in &mut strip.sides {
                    let mut k = keep.iter();
                    s.ids.retain(|_| *k.next().unwrap_or(&true));
                    let mut k = keep.iter();
                    s.ways.retain(|_| *k.next().unwrap_or(&true));
                    let mut k = keep.iter();
                    s.leans.retain(|_| *k.next().unwrap_or(&true));
                }
            }
            for side in 0..2 {
                let patch = self.net.runs[run].sides[side];
                let ids = strip.sides[side].ids.clone();
                let gaps = if self.net.runs[run].closed { ids.len() } else { ids.len() - 1 };
                for i in 0..gaps {
                    let (full, between) = self.connect(patch, ids[i], ids[(i + 1) % ids.len()])?;
                    strip.sides[side].full.push(full);
                    strip.sides[side].between.push(between);
                }
            }
            self.strips[run] = Some(strip);
        }
        Ok(())
    }
    fn trim_side(&mut self, run: usize, side: usize, strip: &Strip) -> Step<Side> {
        let stations = &strip.stations;
        let fades = strip.fades;
        let r = &self.net.runs[run];
        let (n, closed, patch) = (stations.len(), r.closed, r.sides[side]);
        let tips = [0, 1].map(|end| self.tip(run, side, end, fades[end]));
        let line: Vec<DVec3> = stations.iter().map(|s| s.spot.at).collect();
        let mut out = Side { ids: vec![0; n], ways: vec![None; n], leans: vec![DVec3::ZERO; n], ..Side::default() };
        // How far along the run each corner reaches.
        let mut length = vec![0.; n];
        for i in 1..n {
            length[i] = length[i - 1] + line[i].distance(line[i - 1]);
        }
        let reach = |id: u32| {
            let p = self.at(id);
            let mut best = (f64::MAX, 0.);
            for i in 1..n {
                let d = line[i] - line[i - 1];
                let t = ((p - line[i - 1]).dot(d) / d.length_squared()).clamp(0., 1.);
                let gap = p.distance(line[i - 1] + d * t);
                if gap < best.0 - 1e-12 {
                    best = (gap, length[i - 1] + d.length() * t);
                }
            }
            best.1
        };
        let bounds = [tips[0].map(reach).unwrap_or(-1.), tips[1].map(reach).unwrap_or(f64::MAX)];
        let flat = self.flat.get(&(run, side)).cloned();
        let mut known: BTreeMap<usize, u32> = BTreeMap::new();
        if let (Some(f), false) = (&flat, closed) {
            known.extend([(f[0].0, tips[0]), (f[n - 1].0, tips[1])].into_iter().filter_map(|(k, id)| Some((k, id?))));
        }
        for i in 0..n {
            let end = if closed { None } else { [(i == 0, 0), (i == n - 1, 1)].into_iter().find(|x| x.0).map(|x| x.1) };
            if let Some(end) = end {
                let Some(id) = tips[end] else { return trouble(line[i], "a bevel ends in an unknown corner") };
                out.ids[i] = id;
                continue;
            }
            if let Some(f) = &flat {
                let (key, at) = f[i];
                if let Some(&id) = known.get(&key) {
                    out.ids[i] = id;
                    continue;
                }
                // A rounded corner takes a little more than the mitre did.
                let swallowed = [0, 1].into_iter().find(|&end| {
                    tips[end].is_some_and(|t| {
                        let (d, sign) = if end == 0 { (line[1] - line[0], 1.) } else { (line[n - 1] - line[n - 2], -1.) };
                        !fades[end] && (at - self.at(t)).dot(d) * sign < 0. && (if end == 0 { length[i] } else { length[n - 1] - length[i] }) < 3. * self.settings.width
                    })
                });
                let id = match swallowed.and_then(|e| tips[e]) {
                    Some(t) => t,
                    None => self.border_point(patch, at)?,
                };
                known.insert(key, id);
                out.ids[i] = id;
                continue;
            }
            if !closed && length[i] <= bounds[0] + SNAP {
                out.ids[i] = out.ids[0];
                continue;
            }
            if !closed && length[i] >= bounds[1] - SNAP {
                out.ids[i] = tips[1].unwrap_or(0);
                continue;
            }
            let (a, b) = (line[(i + n - 1) % n], line[(i + 1) % n]);
            let (into, away) = ((line[i] - a).normalize_or_zero(), (b - line[i]).normalize_or_zero());
            let walker = self.walker(patch);
            let normal = self.normal(&walker, &stations[i].spot);
            let along = (into + away).normalize_or(away);
            let (turn, outer) = {
                let (u, v) = (into - normal * into.dot(normal), away - normal * away.dot(normal));
                (u.cross(v).length().atan2(u.dot(v)), (u.cross(v).dot(normal) > 0.) == (side == 1))
            };
            let way = if side == 0 { normal.cross(along) } else { along.cross(normal) }.normalize_or_zero();
            let mitre = 1. / libm::cos(turn / 2.);
            let size = stations[i].width * if outer { mitre.min(MITRE) } else { mitre };
            let from = stations[i].spot;
            let (spot, back) = if let Some(x) = walker.crease(&from, way, [into, away], stations[i].width, self.square) {
                x
            } else if let Ok(x) = walker.trace(from, way, size) {
                out.leans[i] = self.lean(run, side, &from, way * size, x.0.at);
                x
            } else {
                return trouble(line[i], "a curved surface is narrower than the bevels around it");
            };
            out.ids[i] = self.point(spot);
            out.ways[i] = Some(back);
        }
        // On a tight inner curve the border would run backwards.
        for i in 0..if closed { n } else { n - 1 } {
            let (a, b) = (out.ids[i], out.ids[(i + 1) % n]);
            if a != b && flat.is_none() && (self.at(b) - self.at(a)).dot(line[(i + 1) % n] - line[i]) <= 0. {
                return trouble(line[i], "the edge curves more tightly than the bevel is wide");
            }
        }
        Ok(out)
    }
    /// Where facets of a curved surface meet at a point of the edge, the border
    /// point lies on one of them, and a section through it would lean that
    /// way all along the edge. The mean of both facets has no such bias.
    fn lean(&self, run: usize, side: usize, from: &Spot, reach: DVec3, to: DVec3) -> DVec3 {
        let Place::Vertex(v) = from.place else { return DVec3::ZERO };
        let edges = &self.net.runs[run].edges;
        let facets: Vec<u32> = edges
            .iter()
            .filter(|&&e| self.net.from(e) == v || self.net.to(e) == v)
            .map(|&e| if side == 0 { e / 3 } else { self.net.twin[e as usize] / 3 })
            .collect();
        // A border beyond the next crease is no longer set by these facets.
        let on = |t: u32| (to - from.at).dot(self.net.solid.normal(t as usize)).abs() < SNAP;
        let [a, b] = facets[..] else { return DVec3::ZERO };
        if !on(a) && !on(b) {
            return DVec3::ZERO;
        }
        let ends = [a, b].map(|t| {
            let n = self.net.solid.normal(t as usize);
            (reach - n * reach.dot(n)).normalize_or_zero() * reach.length()
        });
        from.at + (ends[0] + ends[1]) / 2. - to
    }
    /// A smooth normal at a spot from the facets of one patch.
    pub fn normal(&self, walker: &Walker, spot: &Spot) -> DVec3 {
        walker
            .touching(spot)
            .iter()
            .map(|&t| {
                let n = self.net.solid.normal(t as usize);
                if let Place::Vertex(v) = spot.place { n * self.net.angle(t, v) } else { n }
            })
            .sum::<DVec3>()
            .normalize_or_zero()
    }
    /// Join two border points across a patch. Gives every point between them,
    /// then only those where the surface really bends.
    pub fn connect(&mut self, patch: usize, a: u32, b: u32) -> Step<(Vec<u32>, Vec<u32>)> {
        if a == b || self.is_plain(patch) {
            return Ok((vec![], vec![]));
        }
        let (Some(from), Some(to)) = (self.spot(a), self.spot(b)) else {
            return trouble(self.at(a), "a bevel runs off its surface");
        };
        let walker = self.walker(patch);
        let Some(path) = walker.path(from, to) else {
            return trouble(from.at, "a curved surface is narrower than the bevels around it");
        };
        let (mut full, mut bends) = (vec![], vec![]);
        for spot in path {
            let level = match spot.place {
                Place::Edge(h) => {
                    let [m, n] = [h, self.net.twin[h as usize]].map(|h| self.net.solid.normal(h as usize / 3));
                    let owner = |h: u32| self.net.solid.owner[h as usize / 3];
                    m.dot(n) > 1. - 1e-10 && owner(h) == owner(self.net.twin[h as usize])
                }
                _ => false,
            };
            let id = self.point(spot);
            full.push(id);
            if level {
                self.spare.insert(id);
            } else {
                bends.push(id);
            }
        }
        let line = [&[a], full.as_slice(), &[b]].concat();
        self.cuts.entry(patch).or_default().extend(line.windows(2).map(|w| [w[0], w[1]]));
        Ok((full, bends))
    }
}
