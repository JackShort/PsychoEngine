//! Shorten the untouched runs that end at a bevel.
use super::{
    net::Spoke,
    plan::{Plan, Step, trouble},
    walk::{Place, SNAP, Spot},
};
use glam::DVec3;
use std::f64::consts::PI;

impl Plan<'_> {
    /// Points along an untouched run measured from one of its ends.
    fn spoke_line(&self, s: &Spoke) -> Vec<u32> {
        let run = &self.net.runs[s.run];
        let mut list: Vec<u32> = run.edges.iter().map(|&e| self.net.from(e)).collect();
        list.push(self.net.to(run.edges[run.edges.len() - 1]));
        if s.end == 1 {
            list.reverse();
        }
        list
    }
    pub fn trim_spokes(&mut self) -> Step<()> {
        for (n, node) in self.net.nodes.iter().enumerate() {
            let count = node.spokes.len();
            if !node.spokes.iter().any(|s| self.active(s)) {
                continue;
            }
            for k in 0..count {
                let s = node.spokes[k];
                if self.active(&s) {
                    continue;
                }
                let mut wishes = vec![];
                // The sector before this spoke, then the one after it.
                for (sector, other, left) in [(k + count - 1, k + count - 1, false), (k, k + 1, true)] {
                    let other = node.spokes[other % count];
                    if !self.active(&other) {
                        continue;
                    }
                    let (patch, angle) = node.sectors[sector % count];
                    wishes.push(if self.net.patches[patch].flat.is_some() {
                        // The border point of the beveled neighbour here.
                        self.measure(&s, self.flat_end(&other, left).unwrap_or(self.net.at(node.vertex)))
                    } else {
                        self.reach(&s, &other, angle)
                    });
                }
                let Some(&first) = wishes.first() else { continue };
                let sum: f64 = wishes.iter().sum();
                let want = if wishes.iter().all(|w| (w - first).abs() < 1e-9) {
                    first
                } else if wishes.iter().any(|&w| w < 0.) {
                    wishes.iter().copied().fold(f64::MIN, f64::max)
                } else {
                    sum / wishes.len() as f64
                };
                self.trim(n, &s, want)?;
            }
        }
        for run in 0..self.net.runs.len() {
            let ends = [0, 1].map(|end| self.trims.get(&(run, end)).map_or(0., |t| t.0));
            let length: f64 = self.net.runs[run].edges.iter().map(|&e| self.net.along(e).length()).sum();
            if ends[0] + ends[1] > length - 4. * SNAP {
                return trouble(self.net.at(self.net.from(self.net.runs[run].edges[0])), "two bevels meet along a short edge");
            }
        }
        Ok(())
    }
    /// Distance along a spoke of the point nearest to `p`, negative before it.
    fn measure(&self, s: &Spoke, p: DVec3) -> f64 {
        let line = self.spoke_line(s);
        let mut best = (f64::MAX, 0.);
        let mut length = 0.;
        for (i, w) in line.windows(2).enumerate() {
            let (a, b) = (self.net.at(w[0]), self.net.at(w[1]));
            let d = b - a;
            let size = d.length();
            let t = (p - a).dot(d) / size;
            let t = if i == 0 { t.min(size) } else { t.clamp(0., size) };
            let gap = p.distance(a + d * (t / size));
            if gap < best.0 - 1e-12 {
                best = (gap, length + t);
            }
            length += size;
        }
        best.1
    }
    /// How far along a spoke a curved patch is trimmed by a bevel beside it.
    fn reach(&self, s: &Spoke, other: &Spoke, angle: f64) -> f64 {
        let w = self.settings.width;
        if angle > PI / 4. {
            return w / libm::sin(angle);
        }
        // Walk out until the bevel's edge is a full width away.
        let (o, d) = (self.net.at(self.net.from(s.edge)), self.heading(other));
        let away = |p: DVec3| (p - o - d * (p - o).dot(d)).length();
        let mut length = 0.;
        for x in self.spoke_line(s).windows(2) {
            let (a, b) = (self.net.at(x[0]), self.net.at(x[1]));
            if away(b) >= w {
                let (p, q) = (away(a), away(b));
                return length + a.distance(b) * ((w - p) / (q - p)).clamp(0., 1.);
            }
            length += a.distance(b);
        }
        f64::MAX
    }
    fn trim(&mut self, node: usize, s: &Spoke, want: f64) -> Step<()> {
        let line = self.spoke_line(s);
        let start = self.net.at(line[0]);
        if want < 0. {
            // The neighbour's border runs on past the corner.
            let at = start + self.heading(s) * want;
            let id = self.free(at);
            let count = self.net.nodes[node].spokes.len();
            let k = self.net.nodes[node].spokes.iter().position(|x| x == s).unwrap_or(0);
            for sector in [(k + count - 1) % count, k] {
                let (patch, angle) = self.net.nodes[node].sectors[sector];
                if angle > PI && !self.is_plain(patch) {
                    let Ok((spot, _)) = self.walker(patch).trace(Spot { place: Place::Vertex(line[0]), at: start }, -self.heading(s), -want) else {
                        return trouble(start, "a bevel runs off its surface");
                    };
                    self.points[id as usize] = spot.at;
                    self.spots.insert(id, spot);
                    let (full, _) = self.connect(patch, line[0], id)?;
                    self.lead.insert((s.run, s.end), full);
                }
            }
            self.trims.insert((s.run, s.end), (want, id));
            return Ok(());
        }
        let run = &self.net.runs[s.run];
        let mut left = want;
        for i in 0..line.len() - 1 {
            let (a, b) = (self.net.at(line[i]), self.net.at(line[i + 1]));
            let size = a.distance(b);
            if left < size - SNAP {
                let e = if s.end == 0 { run.edges[i] } else { run.edges[run.edges.len() - 1 - i] };
                let id = if left < SNAP { line[i] } else { self.point(Spot { place: Place::Edge(e), at: a + (b - a) * (left / size) }) };
                self.trims.insert((s.run, s.end), (want, id));
                return Ok(());
            }
            left -= size;
        }
        trouble(start, "the bevel is wider than an edge it ends at is long")
    }
    /// The points of an untouched run in order. `kept` ends still reach their
    /// node, for a patch that keeps its corner there.
    pub fn rest(&self, run: usize, kept: [bool; 2]) -> Vec<u32> {
        let r = &self.net.runs[run];
        let mut line: Vec<u32> = r.edges.iter().map(|&e| self.net.from(e)).collect();
        if r.closed {
            return line;
        }
        line.push(self.net.to(r.edges[r.edges.len() - 1]));
        for end in [0, 1] {
            line.reverse();
            // The end in question now comes last.
            let Some(&(s, id)) = self.trims.get(&(run, end)) else { continue };
            if s < 0. {
                if !kept[end] {
                    line.extend(self.lead.get(&(run, end)).into_iter().flatten());
                    line.push(id);
                }
                continue;
            }
            let (mut back, mut length) = (vec![], 0.);
            while line.len() > 1 && line[line.len() - 1] != id && length < s {
                back.extend(line.pop());
                length += self.at(line[line.len() - 1]).distance(self.at(back[back.len() - 1]));
            }
            if line[line.len() - 1] != id {
                line.push(id);
            }
            if kept[end] {
                line.extend(back.into_iter().rev());
            }
        }
        // Two turns put the run back in its own order.
        line
    }
}
