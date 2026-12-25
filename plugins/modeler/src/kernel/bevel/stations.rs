//! Where cross sections are placed along each run, and how wide each one is.
use super::{
    plan::{Plan, Station, Strip},
    walk::{Place, Spot},
};
use std::collections::HashSet;
use std::f64::consts::PI;

/// How a bevel tapers off at one end of a run.
#[derive(Clone, Copy)]
struct Fade {
    on: bool,
    /// Distance from the end at which the bevel starts, and how much further
    /// it takes to reach full width.
    wait: f64,
    ramp: f64,
}

impl Plan<'_> {
    pub fn place_stations(&mut self) {
        let all = self.fades();
        for (i, run) in self.net.runs.iter().enumerate() {
            if !run.picked {
                self.strips.push(None);
                continue;
            }
            let full = self.settings.width;
            let mut list: Vec<Station> = vec![];
            let mut vertices: Vec<u32> = run.edges.iter().map(|&e| self.net.from(e)).collect();
            if !run.closed {
                vertices.push(self.net.to(run.edges[run.edges.len() - 1]));
            }
            let length: f64 = run.edges.iter().map(|&e| self.net.along(e).length()).sum();
            let fades = all[i].map(|e| e.on);
            let share = if fades == [true; 2] { 0.5 } else { 0.8 };
            let wait = all[i].map(|e| e.wait);
            let room = (length - wait[0] - wait[1]).max(0.01 * length) * share;
            let ramp = all[i].map(|e| e.ramp.min(room));
            // A short edge has no room to reach full width gently.
            let steep = (0..2).filter(|&k| fades[k]).map(|k| ramp[k]).fold(f64::MAX, f64::min);
            let full = full.min(0.8 * steep);
            // A chamfer fades along straight lines, a round one eases out.
            let ease = |t: f64| {
                let t = t.clamp(0., 1.);
                if self.settings.segments == 1 { t } else { libm::sin(t * PI / 2.) }
            };
            let width = |s: f64| {
                let a = if fades[0] { ease((s - wait[0]) / ramp[0]) } else { 1. };
                let b = if fades[1] { ease((length - s - wait[1]) / ramp[1]) } else { 1. };
                full * a.min(b)
            };
            let steps: &[f64] = if self.settings.segments == 1 { &[1.] } else { &[0.25, 0.5, 0.75, 1.] };
            let mut stops = vec![];
            for (end, base, sign) in [(0, 0., 1.), (1, length, -1.)] {
                if fades[end] {
                    stops.extend(steps.iter().map(|k| base + sign * (wait[end] + ramp[end] * k)));
                }
            }
            stops.sort_by(f64::total_cmp);
            let mut s = 0.;
            for (k, &v) in vertices.iter().enumerate() {
                let at = self.net.at(v);
                let end = !run.closed && (k == 0 || k == vertices.len() - 1);
                list.push(Station { spot: Spot { place: Place::Vertex(v), at }, width: width(s), fixed: end });
                let Some(&e) = run.edges.get(k) else { break };
                let d = self.net.along(e);
                let step = d.length();
                for &x in stops.iter().filter(|&&x| x > s + 0.02 * full && x < s + step - 0.02 * full) {
                    let at = at + d * ((x - s) / step);
                    list.push(Station { spot: Spot { place: Place::Edge(e), at }, width: width(x), fixed: true });
                }
                s += step;
            }
            self.thin_out(&mut list, run.closed);
            self.strips.push(Some(Strip { stations: list, fades, ..Strip::default() }));
        }
    }
    /// A bevel fades out where its edge simply stops, or runs on in a straight
    /// line that is not being beveled. It also gives way to a stronger bevel
    /// at a corner that has no room for both. Then the fade starts a little
    /// later. A scoop fades where it would leave a thin wall at its end.
    fn fades(&self) -> Vec<[Fade; 2]> {
        let width = self.settings.width;
        let mut out = vec![[Fade { on: false, wait: 0., ramp: 3. * width }; 2]; self.net.runs.len()];
        for (at, node) in self.net.nodes.iter().enumerate() {
            let n = node.spokes.len();
            let picked = |k: usize| self.net.runs[node.spokes[k % n].run].picked;
            let angle = |k: usize| node.sectors[k % n].1;
            let fade = |k: usize| {
                let straight = |other: usize, sector: usize| !picked(other) && (PI * 0.83..PI * 1.17).contains(&angle(sector));
                n <= 2 || self.walled(at, k) || straight(k + 1, k) || straight(k + n - 1, k + n - 1) || self.net.beaten(at, k)
            };
            let fading: Vec<bool> = (0..n).map(|k| picked(k) && fade(k)).collect();
            for k in (0..n).filter(|&k| fading[k]) {
                let s = node.spokes[k];
                let end = &mut out[s.run][s.end];
                end.on = true;
                for (other, sector) in [(k + 1, k), (k + n - 1, k + n - 1)] {
                    // In a narrow sector the border must not outrun the far side.
                    if angle(sector) < PI / 4. {
                        end.ramp = end.ramp.max(1.1 * PI / 2. * width / libm::tan(angle(sector)).max(0.02));
                    }
                    if picked(other) && !fading[other % n] {
                        end.wait = end.wait.max(1.1 * width / libm::sin(angle(sector)).max(0.02));
                    }
                }
            }
        }
        out
    }
    /// Whether a lone scoop would run up against the back of a face that lies
    /// across its end. All that would be left of the corner is a thin wall.
    fn walled(&self, node: usize, k: usize) -> bool {
        let list = &self.net.nodes[node].spokes;
        let n = list.len();
        let s = &list[k];
        let run = &self.net.runs[s.run];
        if self.settings.shape >= 0. || n < 4 || !run.convex || list.iter().filter(|s| self.net.runs[s.run].picked).count() != 1 {
            return false;
        }
        let out = -self.heading(s);
        // The sectors that do not touch this edge.
        (1..n - 1).any(|j| {
            let (_, fan) = self.net.follow(self.net.twin[list[(k + j) % n].edge as usize]);
            fan.iter().any(|&t| self.net.solid.normal(t as usize).dot(out) > 0.6)
        })
    }
    /// Cuts leave clusters of points along an edge. Sections much closer than
    /// the bevel is wide would only add slivers.
    fn thin_out(&self, list: &mut Vec<Station>, closed: bool) {
        let limit = 0.3 * self.settings.width;
        let mut settled = HashSet::new();
        loop {
            let n = list.len();
            if n < if closed { 9 } else { 3 } {
                return;
            }
            let at = |i: usize| list[i % n].spot.at;
            let key = |i: usize| (list[i % n].spot.at.to_array().map(f64::to_bits), list[(i + 1) % n].spot.at.to_array().map(f64::to_bits));
            let gaps = if closed { n } else { n - 1 };
            let Some((i, gap)) = (0..gaps)
                .map(|i| (i, at(i).distance(at(i + 1))))
                .filter(|&(i, _)| !settled.contains(&key(i)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
            else {
                return;
            };
            if gap > limit {
                return;
            }
            let off = |j: usize| {
                let j = j % n;
                if list[j].fixed || (!closed && (j == 0 || j == n - 1)) {
                    return f64::MAX;
                }
                let (a, b, p) = (at(j + n - 1), at(j + 1), at(j));
                let d = b - a;
                p.distance(a + d * ((p - a).dot(d) / d.length_squared()).clamp(0., 1.))
            };
            let j = if off(i) <= off(i + 1) { i } else { i + 1 };
            if off(j) < 0.03 * self.settings.width {
                list.remove(j % n);
            } else {
                settled.insert(key(i));
            }
        }
    }
}
