//! Damage, falling, breaking up and coming to rest.
use super::*;
use world::physics::{BodyAction, BodyKind, ContactPhase, Physics, Shape};

/// Ticks in which a loose lump passes through the building it came off, until it is clear of it.
/// One that a blow threw has longer, unless it is out of its hole before that.
const CLEAR: u32 = 14;
const THROWN: u32 = 50;
/// A lump that got no farther than this many metres, or turned by as many radians, in `CALM` ticks
/// is at rest.
const STILL: f32 = 0.12;
const CALM: u32 = 30;
/// A lump that still moves after this long is left where it is.
const LONGEST: u32 = 60 * 30;
/// Speeds in metres per second from which a lump comes apart and its lowest pieces are crushed.
const CRACKS: f32 = 3.;
const CRUSHES: f32 = 6.;
/// Most points of the boxes and shells that stand for a building.
const MOST_POINTS: usize = 50_000;

/// One blow. `to` is not `from` for a shot that goes through.
#[derive(Clone, Copy, Debug)]
pub struct Strike {
    pub from: Vec3,
    pub to: Vec3,
    pub radius: f32,
    pub damage: f32,
    /// Newton seconds, or what loose pieces need to clear the wall.
    pub impulse: Option<f32>,
    pub cause: u32,
}
impl Strike {
    /// Metres from the line of the blow to a box, and the closest place on the line.
    fn away(&self, center: Vec3, half: Vec3) -> (f32, Vec3) {
        let gap = |p: Vec3| ((p - center).abs() - half).max(Vec3::ZERO).length();
        let way = self.to - self.from;
        if way.length_squared() < 1e-8 {
            return (gap(self.from), self.from);
        }
        // The distance to a box has one valley along a line.
        let (mut a, mut b) = (0f32, 1f32);
        for _ in 0..40 {
            let (l, r) = (a + (b - a) / 3., b - (b - a) / 3.);
            if gap(self.from + way * l) <= gap(self.from + way * r) { b = r } else { a = l }
        }
        let p = self.from + way * ((a + b) * 0.5);
        (gap(p), p)
    }
    fn inside(&self, m: &Motion) -> Self {
        Self { from: m.back(self.from), to: m.back(self.to), ..*self }
    }
}

/// What the helpers below need to know, and where they report.
struct Scene<'a> {
    id: &'a str,
    def: &'a Def,
    /// The place of the entity.
    base: Motion,
    tick: u32,
    log: &'a mut Log,
}
impl Scene<'_> {
    fn roll(&self, part: usize, lane: u32) -> f32 {
        random(self.def.seed, IVec3::new(part as i32, self.tick as i32, 7), lane)
    }
    fn tell(&mut self, kind: Kind, at: Vec3, size: f32, volume: f32, speed: f32, cause: u32) {
        let point = self.base.at(at).to_array();
        self.log.add(Break { sequence: 0, tick: self.tick, target: self.id.to_owned(), kind, point, size, volume, speed, cause });
    }
}

impl Wreck {
    /// Turn a piece into rubble where it is.
    fn crumble(&mut self, s: &mut Scene<'_>, part: usize, at: Motion, speed: f32) {
        let t = s.def.table.clone();
        let p = &t.parts[part];
        self.lies.insert(part as u32, at);
        self.place[part] = Place::Crumbles(CRUMBLE);
        self.holes.push((at.at(p.center).to_array(), p.half.length()));
        self.broken = true;
        let middle = at.at(p.center);
        // The nearest heap takes it. What does not fit lies on the next one.
        let mut near: Vec<usize> = (0..t.mounds.len()).collect();
        let away = |i: usize| (t.mounds[i].at.x - middle.x).hypot(t.mounds[i].at.z - middle.z);
        near.sort_by(|&a, &b| away(a).total_cmp(&away(b)).then(a.cmp(&b)));
        let mut volume = p.volume * t.rubble * 1.35;
        for i in near {
            let h = &mut self.heaps[i];
            let fits = ((1. - h.holds) * t.mounds[i].volume).clamp(0., volume);
            h.holds = (h.holds + fits / t.mounds[i].volume).min(1.);
            volume -= fits;
            if volume <= 0. {
                break;
            }
        }
        self.reshape = true;
        s.tell(Kind::Crumble, middle, p.half.max_element(), p.volume, speed, self.cause);
    }
    /// Let pieces go as one lump. They have left their places or another lump already.
    fn release(&mut self, s: &mut Scene<'_>, parts: Vec<u32>, from: Motion, speed: Vec3, spin: Vec3, free: bool) {
        let t = s.def.table.clone();
        let (mut weight, mut sum) = (0f64, DVec3::ZERO);
        for &p in &parts {
            let m = f64::from(t.mass[p as usize]);
            weight += m;
            sum += t.parts[p as usize].center.as_dvec3() * m;
            let part = &t.parts[p as usize];
            self.holes.push((from.at(part.center).to_array(), part.half.length()));
            self.place[p as usize] = Place::Loose;
            self.lies.remove(&p);
        }
        let pivot = (sum / weight).as_vec3();
        let at = Motion { t: from.at(pivot).to_array(), q: from.q };
        let reach = parts.iter().map(|&p| (t.parts[p as usize].center - pivot).length() + t.parts[p as usize].half.length()).fold(0., f32::max);
        let volume = parts.iter().map(|&p| t.parts[p as usize].volume).sum();
        s.tell(Kind::Loose, Vec3::from_array(at.t), reach, volume, speed.length(), self.cause);
        self.groups.push(Group {
            id: self.next,
            parts,
            pivot: pivot.to_array(),
            at,
            was: at,
            mark: at,
            speed: speed.to_array(),
            spin: spin.to_array(),
            solid: false,
            free,
            thrown: false,
            age: 0,
            quiet: 0,
        });
        self.next += 1;
        self.broken = true;
        self.reshape = true;
    }

    /// Give a blow to a building. Returns how many pieces it broke off at once.
    fn strike(&mut self, s: &mut Scene<'_>, blow: &Strike, named: bool) -> usize {
        let t = s.def.table.clone();
        let blow = blow.inside(&s.base);
        let away: Vec<(f32, Vec3)> = t
            .parts
            .iter()
            .enumerate()
            .map(|(i, p)| match (self.place[i], self.lies.get(&(i as u32))) {
                (Place::Stands, _) if !p.low => blow.away(p.center, p.half),
                (Place::Rests, Some(m)) => blow.away(m.at(p.center), Vec3::splat(p.half.min_element())),
                _ => (f32::INFINITY, Vec3::ZERO),
            })
            .collect();
        // A shot at a hole still counts against what is left around it.
        let nearest = (0..away.len()).filter(|&i| self.stands(i) && !t.parts[i].low).map(|i| away[i].0).fold(f32::INFINITY, f32::min);
        let mut reach = blow.radius.max(0.05);
        if nearest >= reach {
            if !named || nearest == f32::INFINITY {
                return 0;
            }
            reach = nearest + t.pitch * 0.25;
        }
        self.cause = blow.cause;
        let mut left = blow.damage / s.def.traits.health;
        let mut took = vec![0f32; t.parts.len()];
        let mut knocked = vec![];
        for _ in 0..12 {
            let weights: Vec<f32> = away
                .iter()
                .enumerate()
                .map(|(i, (d, _))| if self.worn[i] < 1. && *d < reach { (1. - d / reach).powi(2).max(1e-3) } else { 0. })
                .collect();
            // What lies there wears out too, but takes nothing off what the building gets.
            let all: f32 = weights.iter().enumerate().filter(|(i, _)| self.stands(*i)).map(|(_, w)| w).sum();
            if left <= 1e-7 {
                break;
            }
            if all > 0. {
                let mut spent = 0.;
                for (i, w) in weights.iter().enumerate().filter(|(_, w)| **w > 0.) {
                    let gets = (left * w / all / t.share[i]).min(1. - self.worn[i]);
                    self.worn[i] += gets;
                    took[i] += gets;
                    if self.stands(i) {
                        spent += gets * t.share[i];
                    }
                    if self.worn[i] >= 0.9999 {
                        self.worn[i] = 1.;
                        knocked.push(i);
                    }
                }
                left -= spent;
            } else if !(0..away.len()).any(|i| self.stands(i) && !t.parts[i].low && self.worn[i] < 1.) {
                break;
            }
            reach += t.pitch * 0.5;
        }
        self.unsure = true;
        let beam = (blow.to - blow.from).normalize_or_zero();
        for &i in &knocked {
            self.cut.extend(&t.touch[i]);
        }
        for &i in &knocked {
            let p = &t.parts[i];
            if self.place[i] == Place::Rests {
                let at = self.lies[&(i as u32)];
                self.crumble(s, i, at, 0.);
                continue;
            }
            let close = 1. - (away[i].0 / blow.radius.max(0.05)).min(1.);
            if s.roll(i, 1) < 0.2 + 0.45 * t.matter.brittleness * close {
                self.crumble(s, i, Motion::STILL, 0.);
                continue;
            }
            // It bursts out of the wall, whichever side the blow came from.
            let out = (p.center - away[i].1).normalize_or(Vec3::Y);
            let wall = ((p.center - t.center) * Vec3::new(1., 0., 1.)).normalize_or_zero();
            let way = (wall + out * 0.35 + beam * 0.3 + Vec3::Y * (0.1 + 0.4 * s.roll(i, 2))).normalize_or(Vec3::Y);
            let speed = match blow.impulse {
                Some(n) => (n * took[i].min(1.) / knocked.len() as f32 / t.mass[i]).min(40.),
                None => 4. + 4. * s.roll(i, 3),
            };
            let turn = (Vec3::new(s.roll(i, 4), s.roll(i, 5), s.roll(i, 6)) - 0.5) * (speed / p.half.max_element().max(0.3)).min(3.);
            let speed = s.base.turn() * (way * speed).as_dvec3();
            self.release(s, vec![i as u32], Motion::STILL, speed.as_vec3(), turn, false);
            self.groups.last_mut().unwrap().thrown = true;
        }
        if knocked.is_empty() {
            let spot = (blow.from + blow.to) * 0.5;
            s.tell(Kind::Hit, spot, blow.radius, 0., 0., blow.cause);
        } else {
            self.change();
        }
        knocked.len()
    }

    /// Break the joins that bear too much and let go of what nothing holds any more.
    fn settle(&mut self, s: &mut Scene<'_>) {
        let t = s.def.table.clone();
        self.unsure = false;
        let count = t.parts.len();
        if !self.falling && self.broken && self.left(&t) <= s.def.traits.collapse {
            self.falling = true;
            let top = (0..count).filter(|&i| self.stands(i)).map(|i| t.parts[i].center.y + t.parts[i].half.y).fold(t.floor, f32::max);
            let volume = (0..count).filter(|&i| self.stands(i)).map(|i| t.parts[i].volume).sum();
            s.tell(Kind::Collapse, Vec3::Y * (t.floor + top) * 0.5, t.radius, volume, 0., self.cause);
        }
        if self.falling {
            // The lowest pieces give way one after the other, and all above comes down on them.
            for i in 0..count {
                if self.stands(i) && t.parts[i].foot && !t.parts[i].low {
                    if s.roll(i, 8) < 0.22 {
                        self.cut.extend(&t.touch[i]);
                        self.crumble(s, i, Motion::STILL, 0.);
                    }
                    self.unsure = true;
                }
            }
        }
        let carried = support::carry(&t, |i| self.stands(i), |j| !self.cut.contains(&(j as u32)));
        // Only the worst go at a time. The next look sees what that did to the others.
        let over: Vec<(f32, usize)> = (0..t.joins.len())
            .filter(|&j| carried.force[j] > 0.)
            .map(|j| (carried.force[j] / support::strength(&t, j, s.def.traits.reserve, self.firm(&t, j)), j))
            .filter(|o| o.0 > 1.)
            .collect();
        let worst = over.iter().map(|o| o.0).fold(0., f32::max);
        // Without a missing piece the model stands as it was built, however slender.
        if worst > 0. && self.broken {
            self.cut.extend(over.iter().filter(|o| o.0 >= worst * 0.8).map(|o| o.1 as u32));
            self.unsure = true;
        }
        let loose: Vec<u32> = (0..count).filter(|&i| self.stands(i) && !carried.held[i]).map(|i| i as u32).collect();
        for lump in self.lumps(&t, &loose) {
            // It leans to the side that lost its hold first.
            let k = lump[0] as usize;
            let lean = Vec3::new(s.roll(k, 10) - 0.5, 0., s.roll(k, 11) - 0.5) * 0.12;
            self.release(s, lump, Motion::STILL, Vec3::ZERO, lean, false);
        }
        self.change();
    }
    /// Sort pieces into those that still hold on to each other.
    fn lumps(&self, t: &Table, parts: &[u32]) -> Vec<Vec<u32>> {
        let mut open: BTreeSet<u32> = parts.iter().copied().collect();
        let mut out = vec![];
        while let Some(first) = open.pop_first() {
            let (mut lump, mut at) = (vec![first], 0);
            while at < lump.len() {
                for &j in &t.touch[lump[at] as usize] {
                    let other = t.joins[j as usize].other(lump[at] as usize) as u32;
                    if !self.cut.contains(&j) && open.remove(&other) {
                        lump.push(other);
                    }
                }
                at += 1;
            }
            lump.sort_unstable();
            out.push(lump);
        }
        out
    }

    /// A lump hit something. Its lowest pieces are crushed, joins snap, and the rest goes on.
    fn land(&mut self, s: &mut Scene<'_>, mut g: Group, normal: Vec3, point: Vec3, hit: f32, before: Vec3) {
        let t = s.def.table.clone();
        let m = g.motion(&g.at);
        let down = (m.turn().conjugate() * (s.base.turn().conjugate() * -normal.as_dvec3())).as_vec3();
        let reach = |p: u32| t.parts[p as usize].reach(down);
        let front = g.parts.iter().map(|&p| reach(p)).fold(f32::MIN, f32::max);
        let volume = g.parts.iter().map(|&p| t.parts[p as usize].volume).sum::<f32>();
        s.tell(Kind::Land, s.base.back(point), t.pitch, volume, hit, self.cause);
        let crushes = CRUSHES * (1.35 - 0.6 * t.matter.brittleness);
        let chance = if hit < crushes { 0. } else { (0.45 + (hit - crushes) / 9.).min(0.95) };
        let parts = std::mem::take(&mut g.parts);
        let (mut gone, mut rest) = (0., vec![]);
        for p in parts {
            let i = p as usize;
            if chance > 0. && reach(p) >= front - t.pitch * 0.45 && s.roll(i, 20) < chance {
                self.cut.extend(&t.touch[i]);
                self.crumble(s, i, m, hit);
                gone += t.mass[i];
            } else {
                rest.push(p);
            }
        }
        if rest.is_empty() {
            return;
        }
        let snap = ((hit - CRACKS) / 16.).clamp(0., 0.75);
        let inside: BTreeSet<u32> = rest.iter().copied().collect();
        for &p in &rest {
            for &j in &t.touch[p as usize] {
                let join = &t.joins[j as usize];
                if join.a == p as usize && inside.contains(&(join.b as u32)) && s.roll(j as usize, 21) < snap {
                    self.cut.insert(j);
                }
            }
        }
        // What was crushed gave way, so the rest keeps most of its fall.
        let kept: f32 = rest.iter().map(|&p| t.mass[p as usize]).sum();
        let after = Vec3::from_array(g.speed);
        let speed = if gone > 0. { before * (0.55 + 0.35 * kept / (kept + gone)) } else { after };
        let lumps = self.lumps(&t, &rest);
        if lumps.len() == 1 && gone == 0. {
            g.parts = rest;
            self.groups.push(g);
            return;
        }
        let middle = Vec3::from_array(g.at.t);
        for lump in lumps {
            let k = lump[0] as usize;
            let out = m.at(t.parts[k].center) - middle;
            let out = Vec3::new(out.x, 0., out.z).normalize_or_zero() * (0.4 + 0.12 * hit * s.roll(k, 22));
            let out = (s.base.turn() * out.as_dvec3()).as_vec3();
            let turn = Vec3::from_array(g.spin) + (Vec3::new(s.roll(k, 23), s.roll(k, 24), s.roll(k, 25)) - 0.5) * 0.6;
            self.release(s, lump, m, speed + out, turn, true);
        }
    }

    /// Leave a lump where it is. One that is still several storeys high in a building that comes
    /// down gives way at its foot instead, again and again, until only its pieces lie there.
    fn rest(&mut self, s: &mut Scene<'_>, g: Group) {
        let t = s.def.table.clone();
        let m = g.motion(&g.at);
        let up = (m.turn().conjugate() * (s.base.turn().conjugate() * DVec3::Y)).as_vec3();
        let foot = |p: u32| -t.parts[p as usize].reach(-up);
        let low = g.parts.iter().map(|&p| foot(p)).fold(f32::MAX, f32::min);
        let high = g.parts.iter().map(|&p| t.parts[p as usize].reach(up)).fold(f32::MIN, f32::max);
        if self.falling && g.parts.len() > 1 && high - low > t.pitch * 1.5 {
            let (under, rest): (Vec<u32>, Vec<u32>) = g.parts.iter().partition(|&&p| foot(p) < low + t.pitch * 0.4);
            for p in under {
                self.cut.extend(&t.touch[p as usize]);
                self.crumble(s, p as usize, m, 0.);
            }
            for lump in self.lumps(&t, &rest) {
                self.release(s, lump, m, Vec3::ZERO, Vec3::ZERO, true);
            }
            return;
        }
        for p in g.parts {
            self.place[p as usize] = Place::Rests;
            self.lies.insert(p, m);
        }
        self.reshape = true;
    }
    /// A lump of so many kilograms came down on what stands or lies there.
    fn bear(&mut self, s: &mut Scene<'_>, point: Vec3, mass: f32, hit: f32) {
        let t = s.def.table.clone();
        let near = (0..t.parts.len()).filter_map(|i| {
            let p = &t.parts[i];
            let at = match self.place[i] {
                Place::Stands => point,
                Place::Rests => self.lies[&(i as u32)].back(point),
                _ => return None,
            };
            let gap = ((at - p.center).abs() - p.half).max(Vec3::ZERO).length();
            (gap < t.pitch * 0.25).then_some((gap, i))
        });
        let Some((_, i)) = near.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))) else { return };
        if t.parts[i].low {
            return;
        }
        let force = (mass / t.mass[i]).min(3.) * ((hit - CRACKS * 0.5).max(0.) / 9.).powi(2) * (0.6 + 0.6 * t.matter.brittleness);
        self.worn[i] = (self.worn[i] + force).min(1.);
        self.unsure = true;
        if self.worn[i] >= 1. || self.place[i] == Place::Rests && s.roll(i, 26) < force {
            let at = self.lies.get(&(i as u32)).copied().unwrap_or(Motion::STILL);
            self.worn[i] = 1.;
            self.cut.extend(&t.touch[i]);
            self.crumble(s, i, at, hit);
        }
    }
    /// Let go of what lay on something that is not there any more, `room` lumps at most.
    fn wake(&mut self, s: &mut Scene<'_>, room: usize) {
        if self.holes.is_empty() || room == 0 {
            return;
        }
        let t = s.def.table.clone();
        let mut woken = BTreeSet::new();
        for (at, reach) in std::mem::take(&mut self.holes) {
            for (&i, m) in &self.lies {
                let p = &t.parts[i as usize];
                let way = m.at(p.center) - Vec3::from_array(at);
                if self.place[i as usize] == Place::Rests && way.y > -0.2 * reach && way.length() < reach + p.half.length() * 0.8 {
                    woken.insert(i);
                }
            }
        }
        // What still hangs together comes along.
        let mut open: Vec<u32> = woken.iter().copied().collect();
        while let Some(i) = open.pop() {
            for &j in &t.touch[i as usize] {
                let other = t.joins[j as usize].other(i as usize) as u32;
                if !self.cut.contains(&j) && self.place[other as usize] == Place::Rests && self.lies[&other] == self.lies[&i] && woken.insert(other) {
                    open.push(other);
                }
            }
        }
        let woken: Vec<u32> = woken.into_iter().collect();
        for (k, lump) in self.lumps(&t, &woken).into_iter().enumerate() {
            let at = self.lies[&lump[0]];
            if k < room {
                self.release(s, lump, at, Vec3::ZERO, Vec3::ZERO, true);
            } else {
                let p = &t.parts[lump[0] as usize];
                self.holes.push(((at.at(p.center) - Vec3::Y * 0.1).to_array(), 0.));
            }
        }
        self.change();
    }

    /// The body of what stands and lies still, or `None` when only air is left.
    fn solid(&self, def: &Def) -> Option<Body> {
        let t = &def.table;
        let (mut vertices, mut triangles, mut sections) = (vec![], vec![], vec![]);
        let boxes = t.parts.iter().map(|p| p.points.len()).sum::<usize>() > MOST_POINTS;
        for (i, p) in t.parts.iter().enumerate() {
            let at = match self.place[i] {
                Place::Stands => Motion::STILL,
                Place::Rests => self.lies[&(i as u32)],
                _ => continue,
            };
            let first = vertices.len();
            if first + p.points.len().max(8) > usize::from(u16::MAX) {
                break;
            }
            if boxes {
                vertices.extend((0..8).map(|k| at.at(p.center + p.half * Vec3::new([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2])).to_array()));
                for q in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
                    let q = q.map(|v| (first + v) as u16);
                    triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
                }
            } else {
                vertices.extend(p.points.iter().map(|&v| at.at(v).to_array()));
                triangles.extend(p.triangles.iter().map(|c| c.map(|v| v + first as u16)));
            }
            sections.resize(triangles.len(), i as u16);
        }
        for (i, (h, m)) in self.heaps.iter().zip(&t.mounds).enumerate() {
            let first = vertices.len();
            if h.holds < 0.1 || first + 9 > usize::from(u16::MAX) {
                continue;
            }
            // Flatter than the heap looks, since its rim is only a scatter of bits.
            let wide = m.radius * (0.4 + 0.6 * h.holds.sqrt()) * 0.8;
            vertices.push((m.at + Vec3::Y * m.radius * 0.34 * h.holds).to_array());
            for (x, z) in [(1., 0.), (0.7071, 0.7071), (0., 1.), (-0.7071, 0.7071), (-1., 0.), (-0.7071, -0.7071), (0., -1.), (0.7071, -0.7071)] {
                vertices.push((m.at + Vec3::new(x * wide, -0.05, z * wide)).to_array());
            }
            triangles.extend((0..8).map(|k| [first, first + 1 + (k + 1) % 8, first + 1 + k].map(|v| v as u16)));
            sections.resize(triangles.len(), (t.parts.len() + i) as u16);
        }
        // A flat sliver is no triangle for the solver.
        let v = |i: u16| Vec3::from_array(vertices[usize::from(i)]).as_dvec3();
        let keep: Vec<bool> = triangles.iter().map(|c| (v(c[1]) - v(c[0])).cross(v(c[2]) - v(c[0])).length_squared() > 1e-10).collect();
        let mut kept = keep.iter();
        triangles.retain(|_| *kept.next().unwrap());
        let mut kept = keep.iter();
        sections.retain(|_| *kept.next().unwrap());
        if triangles.is_empty() {
            return None;
        }
        let own = def.body.as_ref().map(|b| Body { layer: b.layer, mask: b.mask, surface: b.surface.clone(), ..Default::default() }).unwrap_or_default();
        Some(Body {
            kind: BodyKind::Static,
            shape: Shape::Mesh { vertices, triangles },
            triangle_sections: sections,
            group: def.seed | 1,
            friction: t.matter.friction,
            restitution: t.matter.restitution * 0.5,
            ..own
        })
    }
    /// A convex body around a lump.
    fn lump(&self, def: &Def, g: &Group, base: &Motion) -> Body {
        let t = &def.table;
        let pivot = Vec3::from_array(g.pivot);
        let points: Vec<Vec3> = g.parts.iter().flat_map(|&p| t.parts[p as usize].points.iter().map(|&v| v - pivot)).collect();
        let shell = hull::around(&points);
        let own = def.body.as_ref().map(|b| Body { layer: b.layer, mask: b.mask, surface: b.surface.clone(), ..Default::default() }).unwrap_or_default();
        let _ = base;
        Body {
            kind: BodyKind::Dynamic,
            shape: Shape::Convex {
                vertices: shell.points.chunks_exact(3).map(|p| [p[0], p[1], p[2]].map(|v| v as f32 * 0.001)).collect(),
                triangles: shell.triangles.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            },
            mass: g.parts.iter().map(|&p| t.mass[p as usize]).sum::<f32>().min(1e6),
            friction: t.matter.friction,
            restitution: t.matter.restitution * 0.5,
            linear_damping: 0.03,
            angular_damping: 0.25,
            velocity: g.speed,
            angular_velocity: g.spin,
            group: if g.free { 0 } else { def.seed | 1 },
            ..own
        }
    }
}

/// A body hit something: how fast, the way back from there, where, and what it was.
#[derive(Clone)]
struct Hit {
    speed: f32,
    normal: Vec3,
    point: Vec3,
    on: Option<String>,
}
/// The hardest hit on each body in this tick.
fn hits(physics: &Physics) -> BTreeMap<String, Hit> {
    let mut out: BTreeMap<String, Hit> = BTreeMap::new();
    for e in physics.events().iter().filter(|e| !e.sensor && e.phase != ContactPhase::End) {
        for (id, on, side) in [(&e.a, &e.b, 1.), (&e.b, &e.a, -1.)] {
            if physics.piece_owner(id).is_some() && out.get(id).is_none_or(|h| h.speed < e.closing_speed) {
                let hit = Hit { speed: e.closing_speed, normal: Vec3::from_array(e.normal) * side, point: e.point.into(), on: Some(on.clone()) };
                out.insert(id.clone(), hit);
            }
        }
    }
    out
}

impl Wrecks {
    /// Strike one entity, or all within reach. Returns the entities that took something.
    pub fn strike(&mut self, ctx: &TickCtx<'_>, target: Option<&str>, blow: &Strike) -> Vec<String> {
        let defs = self.defs.clone();
        let mut out = vec![];
        let one = target.and_then(|id| defs.get_key_value(id));
        let all = target.is_none().then(|| defs.iter()).into_iter().flatten();
        for (id, def) in one.into_iter().chain(all) {
            let Some(base) = stand(ctx, id) else { continue };
            if target.is_none() && blow.away(Vec3::from_array(base.t), Vec3::ZERO).0 > def.table.radius + blow.radius {
                continue;
            }
            // It stays whole until something reaches it.
            let mut fresh = None;
            let w = match self.live.get_mut(id) {
                Some(w) => w,
                None => fresh.insert(Wreck::new(&def.table)),
            };
            let left = w.worn.iter().sum::<f32>();
            w.strike(&mut Scene { id, def, base, tick: ctx.tick, log: &mut self.log }, blow, target.is_some());
            if w.worn.iter().sum::<f32>() > left {
                out.push(id.clone());
                if let Some(w) = fresh {
                    self.live.insert(id.clone(), w);
                }
            }
        }
        out
    }
    /// Bring a building down, whatever is left of it.
    pub fn collapse(&mut self, ctx: &TickCtx<'_>, id: &str, cause: u32) -> bool {
        let (Some(def), Some(_)) = (self.defs.get(id), stand(ctx, id)) else { return false };
        let w = self.live.entry(id.to_owned()).or_insert_with(|| Wreck::new(&def.table));
        if w.falling {
            return false;
        }
        w.worn.iter_mut().for_each(|v| *v = v.max(1. - def.traits.collapse * 0.999));
        (w.cause, w.unsure, w.broken) = (cause, true, true);
        w.change();
        true
    }
    /// Make a building whole again.
    pub fn repair(&mut self, ctx: &mut TickCtx<'_>, id: &str) -> Result<bool> {
        let (Some(def), Some(base)) = (self.defs.get(id), stand(ctx, id)) else { return Ok(false) };
        let Some(w) = self.live.remove(id) else { return Ok(false) };
        let gone = w.groups.iter().map(|g| g.body(id)).filter(|b| ctx.physics.piece_owner(b).is_some()).collect();
        ctx.physics.remove_pieces(&gone)?;
        if w.broken && def.traits.collision {
            ctx.physics.return_own(id, def.body.as_ref(), base.t, base.q)?;
        }
        Ok(true)
    }

    /// Before the solver runs: see what still holds and give new lumps their bodies.
    pub fn before(&mut self, ctx: &mut TickCtx<'_>, most: usize) -> Result<()> {
        let defs = self.defs.clone();
        let mut solid: usize = self.live.values().flat_map(|w| &w.groups).filter(|g| g.solid).count();
        for (id, w) in &mut self.live {
            let (Some(def), Some(base)) = (defs.get(id), stand(ctx, id)) else { continue };
            if w.unsure && (ctx.tick ^ def.seed) % PACE == 0 {
                w.settle(&mut Scene { id, def, base, tick: ctx.tick, log: &mut self.log });
            }
            w.wake(&mut Scene { id, def, base, tick: ctx.tick, log: &mut self.log }, most.saturating_sub(solid));
            let mut groups = std::mem::take(&mut w.groups);
            for g in &mut groups {
                let name = g.body(id);
                let there = ctx.physics.piece_owner(&name).is_some();
                if g.solid && !there {
                    // Another physics world took over.
                    g.solid = false;
                    solid -= 1;
                }
                if !g.solid && !there && solid < most {
                    let at = base.after(&g.at);
                    ctx.physics.insert_piece(id, &name, &w.lump(def, g, &base), at.t, at.q)?;
                    g.solid = true;
                    solid += 1;
                }
                let out = || (Vec3::from_array(g.at.t) - Vec3::from_array(g.pivot)).length() >= def.table.pitch * 0.8;
                if !g.free && g.age >= CLEAR && (!g.thrown || g.age >= THROWN || out()) {
                    g.free = true;
                    if g.solid {
                        ctx.physics.apply(&name, BodyAction::CollisionFilter { layer: None, mask: None, group: Some(0) })?;
                    }
                }
            }
            w.groups = groups;
            if w.broken && def.traits.collision {
                let own = ctx.physics.piece_owner(id).is_some();
                let stale = !own && ctx.physics.body(id).is_some();
                if w.reshape || stale {
                    ctx.physics.replace_own(id, w.solid(def).as_ref(), base.t, base.q)?;
                }
            }
            w.reshape = false;
        }
        Ok(())
    }

    /// After the solver ran: follow the lumps, break up what landed and leave what lies still.
    pub fn after(&mut self, ctx: &mut TickCtx<'_>) -> Result<()> {
        if self.live.values().all(|w| !w.moves()) {
            return Ok(());
        }
        let defs = self.defs.clone();
        let struck = hits(ctx.physics);
        let pull = Vec3::from_array(ctx.physics.config().gravity);
        let mut gone = BTreeSet::new();
        for (id, w) in &mut self.live {
            if !w.moves() {
                continue;
            }
            let (Some(def), Some(base)) = (defs.get(id), stand(ctx, id)) else { continue };
            let home = base.undo();
            for (h, _) in w.heaps.iter_mut().zip(&def.table.mounds) {
                h.showed = h.shows;
                h.shows += (h.holds - h.shows).clamp(0., 0.025);
            }
            for i in 0..w.place.len() {
                match w.place[i] {
                    Place::Crumbles(0) => {
                        w.place[i] = Place::Gone;
                        w.lies.remove(&(i as u32));
                    }
                    Place::Crumbles(n) => w.place[i] = Place::Crumbles(n - 1),
                    _ => {}
                }
            }
            let mut s = Scene { id, def, base, tick: ctx.tick, log: &mut self.log };
            let ground = |p: Vec3| ctx.stage.terrain.height(p.x, p.z);
            for mut g in std::mem::take(&mut w.groups) {
                g.was = g.at;
                g.age += 1;
                let before = Vec3::from_array(g.speed);
                let name = g.body(id);
                let mut hit = None;
                let mut asleep = false;
                if let Some(pose) = g.solid.then(|| ctx.physics.pose(&name)).flatten() {
                    g.at = home.after(&Motion { t: pose.translation, q: pose.rotation });
                    (g.speed, g.spin) = (pose.velocity, pose.angular_velocity);
                    asleep = pose.sleeping;
                    hit = struck.get(&name).cloned();
                } else {
                    // No room among the bodies: it falls by itself onto the ground.
                    let dt = ctx.dt;
                    let speed = before + pull * dt;
                    let world = base.after(&g.at);
                    let spin = Vec3::from_array(g.spin) * dt * 0.5;
                    let q = world.turn();
                    let q = q + DQuat::from_xyzw(spin.x.into(), spin.y.into(), spin.z.into(), 0.) * q;
                    let mut p = Vec3::from_array(world.t) + speed * dt;
                    let m = g.motion(&g.at);
                    let low = g.parts.iter().map(|&i| base.at(m.at(def.table.parts[i as usize].center)).y - def.table.parts[i as usize].half.min_element()).fold(f32::MAX, f32::min);
                    let floor = ground(p).max(base.t[1] + def.table.floor);
                    g.speed = speed.to_array();
                    if low <= floor && speed.y < 0. {
                        p.y += (floor - low).min(1.);
                        hit = Some(Hit { speed: -speed.y, normal: Vec3::Y, point: Vec3::new(p.x, floor, p.z), on: None });
                        g.speed = [0.; 3];
                        g.spin = [0.; 3];
                        asleep = true;
                    }
                    g.at = home.after(&Motion::new(p.as_dvec3(), q));
                }
                // A blow that has cooled down is no new one: the solver still pushes a deep contact.
                let hard = hit.filter(|h| h.speed >= CRACKS && (g.parts.len() > 1 || h.speed >= CRUSHES * 0.75) && before.length() > CRACKS * 0.7);
                if let Some(Hit { speed, normal, point, on }) = hard {
                    if on.as_ref() == Some(id) {
                        let mass = g.parts.iter().map(|&p| def.table.mass[p as usize]).sum();
                        w.bear(&mut s, base.back(point), mass, speed);
                    }
                    if g.solid {
                        gone.insert(name.clone());
                        g.solid = false;
                    }
                    // It keeps its name only when it stays one lump, and then gets its body back.
                    let first = w.groups.len();
                    w.land(&mut s, g, normal, point, speed, before);
                    for g in &mut w.groups[first..] {
                        if g.body(id) == name {
                            g.solid = true;
                            gone.remove(&name);
                        }
                    }
                    continue;
                }
                // What counts is how far it got, since a wedged lump trembles, and one that has
                // been creeping for long locks where it is.
                let reach = STILL * (1. + g.age as f32 / 300.);
                let went = Vec3::from_array(g.at.t).distance(Vec3::from_array(g.mark.t));
                if went > reach || g.at.turn().angle_between(g.mark.turn()) as f32 > reach {
                    (g.mark, g.quiet) = (g.at, 0);
                }
                g.quiet += 1;
                if asleep || g.quiet >= CALM || g.age > LONGEST || g.at.t.iter().any(|v| v.abs() > 5_000.) {
                    if g.solid {
                        gone.insert(name);
                    }
                    w.rest(&mut s, g);
                    continue;
                }
                w.groups.push(g);
            }
            w.change();
        }
        ctx.physics.remove_pieces(&gone)
    }
    /// What an entity can still take and whether it stands.
    pub(super) fn condition(&self, id: &str) -> Option<Condition> {
        let def = self.defs.get(id)?;
        let t = &def.table;
        let count = t.parts.iter().filter(|p| !p.low).count();
        let Some(w) = self.live.get(id) else {
            let top = t.parts.iter().map(|p| p.center.y + p.half.y).fold(t.floor, f32::max);
            return Some(Condition { health: def.traits.health, most: def.traits.health, standing: count, pieces: count, top, ..Default::default() });
        };
        let left = |i: &usize| w.stands(*i) && !t.parts[*i].low;
        Some(Condition {
            health: w.left(t) * def.traits.health,
            most: def.traits.health,
            standing: (0..t.parts.len()).filter(left).count(),
            pieces: count,
            moving: w.groups.iter().map(|g| g.parts.len()).sum(),
            top: (0..t.parts.len()).filter(left).map(|i| t.parts[i].center.y + t.parts[i].half.y).fold(t.floor, f32::max),
            broken: w.broken,
            falling: w.falling,
        })
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Condition {
    pub health: f32,
    pub most: f32,
    pub standing: usize,
    pub pieces: usize,
    pub moving: usize,
    /// Metres above the entity.
    pub top: f32,
    pub broken: bool,
    pub falling: bool,
}
