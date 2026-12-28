//! Damage, falling, breaking up and coming to rest.
use super::*;
use glam::Vec3Swizzles;
use world::physics::{BodyAction, BodyKind, ContactEvent, ContactPhase, Physics, Remains, Shape, Solid, Solids};
use world::shared::Along;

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

fn crush_speed(t: &Table, i: usize) -> f32 {
    CRUSHES * (1.35 - 0.6 * t.part_matter(i).brittleness)
}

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
    terrain: &'a world::Terrain,
    tick: u32,
    log: &'a mut Log,
}
impl Scene<'_> {
    fn roll(&self, part: usize, lane: u32) -> f32 {
        random(self.def.seed, IVec3::new(part as i32, self.tick as i32, 7), lane)
    }
    #[allow(clippy::too_many_arguments)]
    fn tell_part(
        &mut self,
        kind: Kind,
        at: Vec3,
        size: f32,
        volume: f32,
        speed: f32,
        cause: u32,
        part: Option<usize>,
        dir: Vec3,
        water: bool,
        floor_override: Option<f32>,
    ) {
        let wp = self.base.at(at);
        let floor = floor_override.unwrap_or_else(|| {
            self.terrain.height(wp.x, wp.z).max(self.base.t[1] + self.def.table.floor)
        });
        let (material, color) = match part.and_then(|i| self.def.table.parts.get(i)) {
            Some(p) => (p.material, p.color),
            None => (0, self.def.table.matter.color),
        };
        let d = dir.normalize_or_zero();
        self.log.add(Break {
            sequence: 0,
            tick: self.tick,
            target: self.id.to_owned(),
            kind,
            point: wp.to_array(),
            size,
            volume,
            speed,
            cause,
            material,
            floor,
            color,
            dir: d.to_array(),
            water,
        });
    }
    fn tell(&mut self, kind: Kind, at: Vec3, size: f32, volume: f32, speed: f32, cause: u32) {
        self.tell_part(kind, at, size, volume, speed, cause, None, Vec3::Y, false, None);
    }
}

impl Wreck {
    /// Turn a piece into rubble where it is.
    fn crumble(&mut self, s: &mut Scene<'_>, part: usize, at: Motion, speed: f32) {
        let t = s.def.table.clone();
        let p = &t.parts[part];
        self.lies.insert(part as u32, at);
        self.place[part] = Place::Crumbles(CRUMBLE);
        let middle = at.at(p.center);
        self.holes.push((middle.to_array(), p.half.length()));
        self.broken = true;
        // The nearest heap takes it. What does not fit lies on the next one.
        let mut near: Vec<_> = t.mounds.iter().enumerate()
            .filter(|(i, _)| self.heaps[*i].holds != 1.)
            .map(|(i, mound)| ((mound.at - middle).xz().length(), i))
            .collect();
        near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut volume = p.volume * t.rubble * 1.35;
        for (_, i) in near {
            let h = &mut self.heaps[i];
            let fits = ((1. - h.holds) * t.mounds[i].volume).clamp(0., volume);
            let holds = (h.holds + fits / t.mounds[i].volume).min(1.);
            if h.holds != holds {
                h.holds = holds;
                h.solid.take();
            }
            volume -= fits;
            if volume <= 0. {
                break;
            }
        }
        self.reshape = true;
        s.tell_part(Kind::Crumble, middle, p.half.max_element(), p.volume, speed, self.cause, Some(part), Vec3::Y, false, None);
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
            if self.lies.contains_key(&p) {
                self.lies.remove(&p);
            }
            if self.rest_age.contains_key(&p) {
                self.rest_age.remove(&p);
            }
        }
        let pivot = (sum / weight).as_vec3();
        let at = Motion { t: from.at(pivot).to_array(), q: from.q };
        let reach = parts.iter().map(|&p| (t.parts[p as usize].center - pivot).length() + t.parts[p as usize].half.length()).fold(0., f32::max);
        let volume = parts.iter().map(|&p| t.parts[p as usize].volume).sum();
        let rep = parts.first().map(|&p| p as usize);
        s.tell_part(Kind::Loose, Vec3::from_array(at.t), reach, volume, speed.length(), self.cause, rep, speed, false, None);
        self.groups.push(Group {
            id: self.next,
            parts: parts.into(),
            pivot: pivot.to_array(),
            at,
            was: at,
            mark: at,
            speed: speed.to_array(),
            spin: spin.to_array(),
            solid: false,
            free,
            thrown: false,
            submerged: false,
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
            .map(|(i, p)| match self.place[i] {
                Place::Stands if !p.low => blow.away(p.center, p.half),
                Place::Rests => self.lies.get(&(i as u32)).map_or((f32::INFINITY, Vec3::ZERO), |m| {
                    blow.away(m.at(p.center), Vec3::splat(p.half.min_element()))
                }),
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
        let mut weights = Vec::new();
        for _ in 0..12 {
            if left <= 1e-7 {
                break;
            }
            // What lies there wears out too, but takes nothing off what the building gets.
            weights.clear();
            let mut all = 0.;
            for (i, &(d, _)) in away.iter().enumerate() {
                if self.worn[i] < 1. && d < reach {
                    let weight = (1. - d / reach).powi(2).max(1e-3);
                    if self.stands(i) {
                        all += weight;
                    }
                    weights.push((i, weight));
                }
            }
            if all > 0. {
                let mut spent = 0.;
                for &(i, w) in &weights {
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
        // Optional strain propagation across adjacent standing joins.
        let prop = s.def.traits.propagation;
        if prop > 0.0 {
            let mut extra = vec![0f32; t.parts.len()];
            for i in 0..t.parts.len() {
                if took[i] <= 1e-6 {
                    continue;
                }
                for &j in &t.touch[i] {
                    if self.cut.contains(&j) {
                        continue;
                    }
                    let other = t.joins[j as usize].other(i);
                    if self.stands(other) && !t.parts[other].low && self.worn[other] < 1. {
                        let mult = support::cluster_multiplier(&t, j as usize, s.def.traits.cluster_strength);
                        extra[other] += (took[i] * prop * 0.45) / mult;
                    }
                }
            }
            for (i, add) in extra.into_iter().enumerate() {
                if add > 1e-6 && self.worn[i] < 1. {
                    self.worn[i] = (self.worn[i] + add).min(1.);
                    took[i] += add;
                    if self.worn[i] >= 0.9999 {
                        self.worn[i] = 1.;
                        knocked.push(i);
                    }
                }
            }
        }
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
            let brittle = t.part_matter(i).brittleness;
            if s.roll(i, 1) < 0.2 + 0.45 * brittle * close {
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
    fn settle(&mut self, s: &mut Scene<'_>, gravity: Vec3) {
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
            let mut needs_support = false;
            for i in 0..count {
                if !self.stands(i) {
                    continue;
                }
                if !self.is_anchored(&t, i) {
                    needs_support = true;
                } else if !t.parts[i].low {
                    if s.roll(i, 8) < 0.22 {
                        self.cut.extend(&t.touch[i]);
                        self.crumble(s, i, Motion::STILL, 0.);
                    }
                    self.unsure = true;
                }
            }
            // Every remaining piece has a direct path to ground. No weight
            // passes through a join and no unsupported lump can detach.
            if !needs_support {
                self.change();
                return;
            }
        }
        // Each support pass visits the same joins repeatedly. Expand the sorted
        // cuts once for that pass, preserving the order of every accumulation.
        let mut open = vec![true; t.joins.len()];
        for j in self.cut.iter() {
            open[j as usize] = false;
        }
        let carried = support::carry_anchored(
            &t,
            |i| self.stands(i),
            |j| open[j],
            |i| self.is_anchored(&t, i),
        );
        // Only the worst go at a time. The next look sees what that did to the others.
        let over: Vec<(f32, usize)> = (0..t.joins.len())
            .filter(|&j| carried.force[j] > 0.)
            .map(|j| {
                (
                    carried.force[j] / support::strength(&t, j, s.def.traits.reserve, self.firm(&t, j), s.def.traits.cluster_strength),
                    j,
                )
            })
            .filter(|o| o.0 > 1.)
            .collect();
        let worst = over.iter().map(|o| o.0).fold(0., f32::max);
        // Without a missing piece the model stands as it was built, however slender.
        if worst > 0. && self.broken {
            self.cut.extend(over.iter().filter(|o| o.0 >= worst * 0.8).map(|o| o.1 as u32));
            self.unsure = true;
        }
        let loose: Vec<u32> = (0..count).filter(|&i| self.stands(i) && !carried.held[i]).map(|i| i as u32).collect();
        self.detach(s, &loose, gravity);
        self.change();
    }
    /// At most one additional body per support pass. Small fragments retain
    /// the ordinary tumble even when a large failure is being examined.
    fn detach(&mut self, s: &mut Scene<'_>, loose: &[u32], gravity: Vec3) {
        let lumps = self.lumps(&s.def.table, loose);
        let candidate = if s.def.traits.fracture_on_release {
            lumps.iter().enumerate().filter(|(_, g)| g.len() >= 24).max_by_key(|(_, g)| g.len()).map(|(i, _)| i)
        } else {
            None
        };
        for (i, lump) in lumps.into_iter().enumerate() {
            if candidate == Some(i) {
                // Table coordinates are local. Rigid body velocities are world-space.
                let turn = s.base.turn();
                let pull = (turn.conjugate() * gravity.as_dvec3()).as_vec3();
                if let Some(groups) = self.fracture(s.def, loose, &lump, pull) {
                    for (parts, spin) in groups {
                        self.release(s, parts, Motion::STILL, Vec3::ZERO, (turn * spin.as_dvec3()).as_vec3(), false);
                    }
                } else {
                    self.release(s, lump, Motion::STILL, Vec3::ZERO, Vec3::ZERO, false);
                }
            } else {
                let k = lump[0] as usize;
                let lean = Vec3::new(s.roll(k, 10) - 0.5, 0., s.roll(k, 11) - 0.5) * 0.12;
                self.release(s, lump, Motion::STILL, Vec3::ZERO, lean, false);
            }
        }
    }
    /// Sort pieces into those that still hold on to each other.
    pub(super) fn lumps(&self, t: &Table, parts: &[u32]) -> Vec<Vec<u32>> {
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
    fn land(&mut self, s: &mut Scene<'_>, g: Group, normal: Vec3, point: Vec3, hit: f32, before: Vec3) {
        let t = s.def.table.clone();
        let m = g.motion(&g.at);
        let down = (m.turn().conjugate() * (s.base.turn().conjugate() * -normal.as_dvec3())).as_vec3();
        let reach = |p: u32| t.parts[p as usize].reach(down);
        let front = g.parts.iter().map(|&p| reach(p)).fold(f32::MIN, f32::max);
        let volume = g.parts.iter().map(|&p| t.parts[p as usize].volume).sum::<f32>();
        let rep = g.parts.first().map(|&p| p as usize);
        s.tell_part(Kind::Land, s.base.back(point), t.pitch, volume, hit, self.cause, rep, normal, false, None);
        let (mut gone, mut rest) = (0., vec![]);
        for &p in g.parts.iter() {
            let i = p as usize;
            let crushes = crush_speed(&t, i);
            let chance = if hit < crushes { 0. } else { (0.45 + (hit - crushes) / 9.).min(0.95) };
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
        if rest.len() == 1 && gone == 0. {
            self.groups.push(g);
            return;
        }
        let snap = ((hit - CRACKS) / 16.).clamp(0., 0.75);
        let inside: BTreeSet<u32> = rest.iter().copied().collect();
        for &p in &rest {
            for &j in &t.touch[p as usize] {
                let join = &t.joins[j as usize];
                let mult = support::cluster_multiplier(&t, j as usize, s.def.traits.cluster_strength);
                let chance = (snap / mult).clamp(0., 0.95);
                if join.a == p as usize && inside.contains(&(join.b as u32)) && s.roll(j as usize, 21) < chance {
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
        for &p in g.parts.iter() {
            self.place[p as usize] = Place::Rests;
            self.lies.insert(p, m);
            self.rest_age.insert(p, 0);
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
        let force = (mass / t.mass[i]).min(3.) * ((hit - CRACKS * 0.5).max(0.) / 9.).powi(2) * (0.6 + 0.6 * t.part_matter(i).brittleness);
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
        for (&i, m) in self.lies.iter() {
            if self.place[i as usize] != Place::Rests {
                continue;
            }
            let p = &t.parts[i as usize];
            let center = m.at(p.center);
            let radius = p.half.length() * 0.8;
            if self.holes.iter().any(|&(at, reach)| {
                let way = center - Vec3::from_array(at);
                way.y > -0.2 * reach && way.length() < reach + radius
            }) {
                woken.insert(i);
            }
        }
        // The previous tick may still own a long queue. Release our reference
        // instead of copying all the entries just to clear them.
        self.holes = Lent::default();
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

    /// The body of what stands and lies still and the solids it consists of, or `None` when only
    /// air is left. `known` finds a solid of the body so far.
    fn solid<'a>(&self, def: &Def, known: impl Fn(u16) -> Option<&'a Arc<Solid>>) -> Option<(Body, Solids)> {
        let t = &def.table;
        let (mut solids, mut corners) = (Solids::with_capacity(t.parts.len()), 0);
        for (i, p) in t.parts.iter().enumerate() {
            let Some(own) = &p.solid else { continue };
            let solid = match self.place[i] {
                Place::Stands => own.clone(),
                Place::Rests => {
                    let m = self.lies[&(i as u32)];
                    let Ok(solid) = own.moved(|v| m.at(v.into()).to_array(), known(i as u16)) else { continue };
                    solid
                }
                _ => continue,
            };
            corners += solid.corners();
            if corners > usize::from(u16::MAX) {
                corners -= solid.corners();
                break;
            }
            solids.push((i as u16, solid));
        }
        for (i, (h, m)) in self.heaps.iter().zip(&t.mounds).enumerate() {
            if h.holds < 0.1 || corners + 9 > usize::from(u16::MAX) {
                continue;
            }
            // Flatter than the heap looks, since its rim is only a scatter of bits.
            let heap = h.solid.get_or_init(|| {
                let wide = m.radius * (0.4 + 0.6 * h.holds.sqrt()) * 0.8;
                let mut vertices = [[0.; 3]; 9];
                vertices[0] = (m.at + Vec3::Y * m.radius * 0.34 * h.holds).to_array();
                let ring = [(1., 0.), (0.7071, 0.7071), (0., 1.), (-0.7071, 0.7071), (-1., 0.), (-0.7071, -0.7071), (0., -1.), (0.7071, -0.7071)];
                for (v, (x, z)) in vertices[1..].iter_mut().zip(ring) {
                    *v = (m.at + Vec3::new(x * wide, -0.05, z * wide)).to_array();
                }
                let faces = [0, 1, 2, 3, 4, 5, 6, 7].map(|k| [0, 1 + (k + 1) % 8, 1 + k]);
                Solid::new(&vertices, &faces).ok().map(Arc::new)
            });
            if let Some(heap) = heap {
                corners += 9;
                solids.push(((t.parts.len() + i) as u16, heap.clone()));
            }
        }
        if solids.is_empty() {
            return None;
        }
        let own = def.body.as_ref().map(|b| Body { layer: b.layer, mask: b.mask, surface: b.surface.clone(), ..Default::default() }).unwrap_or_default();
        let body = Body { kind: BodyKind::Static, group: def.seed | 1, friction: t.matter.friction, restitution: t.matter.restitution * 0.5, ..own };
        Some((body, solids))
    }
    /// A compound convex body (or single convex hull fallback) around a lump.
    fn lump(&self, def: &Def, g: &Group, base: &Motion) -> Body {
        let t = &def.table;
        let shape = lump_shape(def, g);
        let own = def.body.as_ref().map(|b| Body { layer: b.layer, mask: b.mask, surface: b.surface.clone(), ..Default::default() }).unwrap_or_default();
        let _ = base;
        let (mut f_sum, mut r_sum, mut m_sum) = (0f32, 0f32, 0f32);
        for &p in g.parts.iter() {
            let m = t.mass[p as usize];
            let mat = t.part_matter(p as usize);
            f_sum += mat.friction * m;
            r_sum += mat.restitution * m;
            m_sum += m;
        }
        let inv = if m_sum > 0. { 1. / m_sum } else { 0. };
        Body {
            kind: BodyKind::Dynamic,
            shape,
            mass: m_sum.clamp(0.1, 1e6),
            friction: if inv > 0. { f_sum * inv } else { t.matter.friction },
            restitution: (if inv > 0. { r_sum * inv } else { t.matter.restitution }) * 0.5,
            linear_damping: 0.03,
            angular_damping: 0.25,
            velocity: g.speed,
            angular_velocity: g.spin,
            group: if g.free { 0 } else { def.seed | 1 },
            ..own
        }
    }
}

/// Build an accurate multi-convex `Shape::Compound` for a multi-part lump (falling back
/// deterministically to a single convex hull if shells overlap past inset tolerance or exceed
/// compound budgets). Each convex hull keeps a small clearance inset (`0.04`) relative to the
/// static building mesh so departing chunks clear their openings cleanly without false snagging.
fn lump_shape(def: &Def, g: &Group) -> Shape {
    let t = &def.table;
    let pivot = Vec3::from_array(g.pivot);
    if g.parts.len() > 1 && g.parts.len() <= 128 {
        for shrink in [0.05f32, 0.08] {
            let mut parts = Vec::with_capacity(g.parts.len());
            let (mut nv, mut nt) = (0usize, 0usize);
            let mut fits = true;
            for &id in g.parts.iter() {
                let p = &t.parts[id as usize];
                nv += p.points.len();
                nt += p.triangles.len();
                if nv > 16_384 || nt > 32_768 {
                    fits = false;
                    break;
                }
                let c = p.center - pivot;
                let vertices: Vec<[f32; 3]> = p
                    .points
                    .iter()
                    .map(|&v| {
                        let local = v - pivot;
                        (c + (local - c) * (1. - shrink)).to_array()
                    })
                    .collect();
                parts.push(Shape::Convex { vertices, triangles: p.triangles.clone() });
            }
            if fits {
                let compound = Shape::Compound { parts };
                if compound.validate().is_ok() {
                    return compound;
                }
            }
        }
    }
    let points: Vec<Vec3> = g
        .parts
        .iter()
        .flat_map(|&p| t.parts[p as usize].points.iter().map(|&v| v - pivot))
        .collect();
    let shell = hull::around(&points);
    Shape::Convex {
        vertices: shell.points.chunks_exact(3).map(|p| [p[0], p[1], p[2]].map(|v| v as f32 * 0.001)).collect(),
        triangles: shell.triangles.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
    }
}

/// A body hit something: how fast, the way back from there, where, and what it was.
#[derive(Clone, Copy)]
struct Hit<'a> {
    speed: f32,
    normal: Vec3,
    point: Vec3,
    on: Option<&'a str>,
}
#[derive(Default)]
struct Impacts<'a> {
    hard: BTreeMap<&'a str, Hit<'a>>,
    trapped: BTreeMap<&'a str, &'a ContactEvent>,
}

/// The hardest hit and deepest new contact with a falling compound from the same model.
/// When collision resumes after clearance a thrown piece may already be inside it. A
/// solver impulse can then be large even at a low relative closing speed.
fn hits(physics: &Physics) -> Impacts<'_> {
    let mut out = Impacts::default();
    for e in physics.events().iter().filter(|e| !e.sensor && e.phase != ContactPhase::End) {
        if e.phase == ContactPhase::Begin && e.penetration > 0. && e.impulse > 0. {
            let pair = match (e.part_a, e.part_b) {
                (None, Some(_)) => Some((e.a.as_str(), e.b.as_str())),
                (Some(_), None) => Some((e.b.as_str(), e.a.as_str())),
                _ => None,
            };
            if let Some((single, compound)) = pair
                && let Some(owner) = physics.piece_owner(single)
                && owner != compound && physics.piece_owner(compound) == Some(owner)
                && out.trapped.get(single).is_none_or(|old| old.penetration < e.penetration)
            {
                out.trapped.insert(single, e);
            }
        }
        if e.closing_speed < CRACKS {
            continue;
        }
        for (id, on, side) in [(&e.a, &e.b, 1.), (&e.b, &e.a, -1.)] {
            if physics.piece_owner(id).is_some() && out.hard.get(id.as_str()).is_none_or(|h| h.speed < e.closing_speed) {
                let hit = Hit { speed: e.closing_speed, normal: Vec3::from_array(e.normal) * side, point: e.point.into(), on: Some(on) };
                out.hard.insert(id, hit);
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
        let mut poses = Along::from(ctx.poses, target.unwrap_or_default());
        for (id, def) in one.into_iter().chain(all) {
            let Some(base) = poses.get(id).map(placement_of) else { continue };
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
            w.strike(&mut Scene { id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log }, blow, target.is_some());
            if w.worn.iter().sum::<f32>() > left {
                out.push(id.clone());
                if let Some(w) = fresh {
                    self.live.ensure(id, || w.into());
                }
            }
        }
        out
    }
    /// Bring a building down, whatever is left of it.
    pub fn collapse(&mut self, ctx: &TickCtx<'_>, id: &str, cause: u32) -> bool {
        let (Some(def), Some(_)) = (self.defs.get(id), stand(ctx, id)) else { return false };
        let w = self.live.ensure(id, || Wreck::new(&def.table).into());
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
        let had_playback = self.playbacks.remove(id).is_some();
        let Some(w) = self.live.remove(id) else {
            if had_playback && def.traits.collision && ctx.physics.piece_owner(id).is_some() {
                ctx.physics.return_own(id, def.body.as_ref(), base.t, base.q)?;
            }
            return Ok(had_playback);
        };
        let gone = w.groups.iter().map(|g| g.body(id)).filter(|b| ctx.physics.piece_owner(b).is_some()).collect();
        ctx.physics.remove_pieces(&gone)?;
        if w.broken && def.traits.collision {
            ctx.physics.return_own(id, def.body.as_ref(), base.t, base.q)?;
        }
        Ok(true)
    }

    /// Solve structural load transfer and connectivity across all entities welded in active
    /// Cluster Unions (`clusterGroup` / `union`). Returns the entity IDs settled by union passes.
    fn settle_unions(&mut self, ctx: &TickCtx<'_>) -> BTreeSet<String> {
        let mut handled = BTreeSet::new();
        if self.unions.is_empty() {
            return handled;
        }
        let defs = self.defs.clone();
        let unions: Vec<(String, Vec<String>)> = self
            .unions
            .iter()
            .filter(|(_, members)| members.len() >= 2)
            .map(|(g, m)| (g.clone(), m.iter().cloned().collect()))
            .collect();
        for (_group, members) in unions {
            // Skip dormant unions where no member is unsure.
            let active = members.iter().any(|id| {
                self.live.get(id).is_some_and(|w| {
                    w.unsure && defs.get(id).is_some_and(|d| (ctx.tick ^ d.seed) % PACE == 0)
                })
            });
            if !active {
                continue;
            }
            let present: Vec<(String, Motion)> = members
                .iter()
                .filter_map(|id| defs.contains_key(id).then(|| stand(ctx, id).map(|m| (id.clone(), m))).flatten())
                .collect();
            if present.len() < 2 {
                continue;
            }
            // Build unified node table over all standing pieces of every entity in this union.
            let mut nodes: Vec<support::UnionNode> = Vec::new();
            let mut node_owner: Vec<(usize, usize)> = Vec::new(); // (entity_slot, part_idx)
            let mut world_boxes: Vec<(Vec3, Vec3)> = Vec::new();
            let mut part_to_node: Vec<Vec<Option<usize>>> = Vec::with_capacity(present.len());
            let mut edges: Vec<support::UnionEdge> = Vec::new();
            // Track intra-entity edges `(edge_idx, entity_slot, join_idx)` for overload checking.
            let mut intra_edges: Vec<(usize, usize, usize)> = Vec::new();

            for (ei, (id, base)) in present.iter().enumerate() {
                let def = &defs[id];
                let t = &def.table;
                let w = self.live.get(id);
                let mut map = vec![None; t.parts.len()];
                for (pi, p) in t.parts.iter().enumerate() {
                    let stands = w.is_none_or(|w| w.stands(pi));
                    if !stands {
                        continue;
                    }
                    let ni = nodes.len();
                    let anchored = w.map_or(p.foot, |w| w.is_anchored(t, pi));
                    let center = base.at(p.center);
                    // Conservative rotated world AABB for cross-entity seam discovery.
                    let q = base.turn();
                    let mut lo = Vec3::MAX;
                    let mut hi = Vec3::MIN;
                    for k in 0..8 {
                        let corner = p.center + p.half * Vec3::new([-1., 1.][k & 1], [-1., 1.][(k >> 1) & 1], [-1., 1.][k >> 2]);
                        let wp = (base.move_() + q * corner.as_dvec3()).as_vec3();
                        lo = lo.min(wp);
                        hi = hi.max(wp);
                    }
                    nodes.push(support::UnionNode { center, mass: t.mass[pi], anchored });
                    node_owner.push((ei, pi));
                    world_boxes.push((lo, hi));
                    map[pi] = Some(ni);
                }
                for (ji, j) in t.joins.iter().enumerate() {
                    if w.is_some_and(|w| w.cut.contains(&(ji as u32))) {
                        continue;
                    }
                    if let (Some(a), Some(b)) = (map[j.a], map[j.b]) {
                        let edge_idx = edges.len();
                        edges.push(support::UnionEdge { a, b, area: j.area });
                        intra_edges.push((edge_idx, ei, ji));
                    }
                }
                part_to_node.push(map);
            }
            // Discover cross-entity touching seams between distinct entities in the union.
            for ea in 0..present.len() {
                let pitch_a = defs[&present[ea].0].table.pitch;
                for eb in (ea + 1)..present.len() {
                    let pitch_b = defs[&present[eb].0].table.pitch;
                    let tol = (0.18 * pitch_a.min(pitch_b)).max(0.12);
                    for &na in part_to_node[ea].iter().flatten() {
                        let (alo, ahi) = world_boxes[na];
                        for &nb in part_to_node[eb].iter().flatten() {
                            let (blo, bhi) = world_boxes[nb];
                            let gap = alo.max(blo) - ahi.min(bhi);
                            if gap.x <= tol && gap.y <= tol && gap.z <= tol {
                                let mut dims = [
                                    (ahi.x.min(bhi.x) - alo.x.max(blo.x)).max(0.1),
                                    (ahi.y.min(bhi.y) - alo.y.max(blo.y)).max(0.1),
                                    (ahi.z.min(bhi.z) - alo.z.max(blo.z)).max(0.1),
                                ];
                                dims.sort_by(f32::total_cmp);
                                let area = (dims[1] * dims[2]).max(0.05);
                                edges.push(support::UnionEdge { a: na, b: nb, area });
                            }
                        }
                    }
                }
            }

            let carried = support::carry_union(&nodes, &edges);
            let any_broken = present.iter().any(|(id, _)| self.live.get(id).is_some_and(|w| w.broken));

            // Apply overload cuts and unsupported detachments back to each member entity.
            let mut per_entity_over: Vec<Vec<(f32, usize)>> = vec![vec![]; present.len()];
            for (edge_idx, ei, ji) in intra_edges {
                let f = carried.force[edge_idx];
                if f <= 0. { continue; }
                let def = &defs[&present[ei].0];
                let firm = self.live.get(&present[ei].0).map_or(1.0, |w| w.firm(&def.table, ji));
                let ratio = f / support::strength(&def.table, ji, def.traits.reserve, firm, def.traits.cluster_strength);
                if ratio > 1. {
                    per_entity_over[ei].push((ratio, ji));
                }
            }
            for (ei, (id, base)) in present.iter().enumerate() {
                let def = &defs[id];
                let t = &def.table;
                let loose: Vec<u32> = part_to_node[ei]
                    .iter()
                    .enumerate()
                    .filter_map(|(pi, opt)| opt.filter(|&ni| !carried.held[ni]).map(|_| pi as u32))
                    .collect();
                let worst = per_entity_over[ei].iter().map(|o| o.0).fold(0., f32::max);
                let has_over = worst > 0. && any_broken;
                if loose.is_empty() && !has_over {
                    if let Some(w) = self.live.get_mut(id) {
                        w.unsure = false;
                        // Still check collapse threshold for broken members.
                        if !w.falling && w.broken && w.left(t) <= def.traits.collapse {
                            w.unsure = true;
                        }
                        if w.falling {
                            w.unsure = true;
                        }
                    }
                    handled.insert(id.clone());
                    continue;
                }
                let w = self.live.ensure(id, || Wreck::new(t).into());
                w.unsure = false;
                let mut s = Scene { id, def, base: *base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                if !w.falling && w.broken && w.left(t) <= def.traits.collapse {
                    w.falling = true;
                    let top = (0..t.parts.len()).filter(|&i| w.stands(i)).map(|i| t.parts[i].center.y + t.parts[i].half.y).fold(t.floor, f32::max);
                    let volume = (0..t.parts.len()).filter(|&i| w.stands(i)).map(|i| t.parts[i].volume).sum();
                    s.tell(Kind::Collapse, Vec3::Y * (t.floor + top) * 0.5, t.radius, volume, 0., w.cause);
                }
                if w.falling {
                    for i in 0..t.parts.len() {
                        if w.stands(i) && w.is_anchored(t, i) && !t.parts[i].low {
                            if s.roll(i, 8) < 0.22 {
                                w.cut.extend(&t.touch[i]);
                                w.crumble(&mut s, i, Motion::STILL, 0.);
                            }
                            w.unsure = true;
                        }
                    }
                }
                if has_over {
                    w.cut.extend(per_entity_over[ei].iter().filter(|o| o.0 >= worst * 0.8).map(|o| o.1 as u32));
                    w.unsure = true;
                }
                w.detach(&mut s, &loose, Vec3::from_array(ctx.physics.config().gravity));
                if !loose.is_empty() {
                    w.unsure = true;
                }
                w.change();
                handled.insert(id.clone());
            }
            // Any union member that broke wakes all partners for the next paced pass.
            let still_unsure = present.iter().any(|(id, _)| self.live.get(id).is_some_and(|w| w.unsure));
            if still_unsure {
                for (id, _) in &present {
                    if let Some(w) = self.live.get_mut(id) {
                        w.unsure = true;
                    }
                }
            }
        }
        handled
    }

    /// Before the solver runs: tick scheduled fields, solve Cluster Unions & local structural
    /// support, and give new lumps their physics bodies.
    pub fn before(&mut self, ctx: &mut TickCtx<'_>, most: usize) -> Result<()> {
        if self.clock.since.is_some() {
            return Ok(());
        }
        let ctx = &mut self.clock.local(ctx);
        // Tick active scheduled spatial fields in deterministic ID order.
        if !self.fields.is_empty() {
            let due: Vec<ScheduledField> = self
                .fields
                .iter()
                .filter(|sf| ctx.tick >= sf.start && ctx.tick <= sf.end)
                .cloned()
                .collect();
            for sf in due {
                let _ = self.apply_field_now(ctx, sf.target.as_deref(), &sf.field)?;
            }
            self.fields.retain(|sf| ctx.tick < sf.end);
        }
        if self.live.is_empty() {
            return Ok(());
        }
        let union_handled = self.settle_unions(ctx);
        let defs = self.defs.clone();
        // Every model looks after itself which of its pieces still hold.
        let (terrain, tick) = (&ctx.stage.terrain, ctx.tick);
        let mut due = vec![];
        for (id, w) in self.live.iter_mut() {
            if !w.unsure || union_handled.contains(id) || self.playbacks.contains_key(id) {
                continue;
            }
            if let Some(def) = defs.get(id)
                && (tick ^ def.seed) % PACE == 0
                && let Some(base) = stand(ctx, id)
            {
                due.push((id, w, def, base, Log::default()));
            }
        }
        let gravity = Vec3::from_array(ctx.physics.config().gravity);
        world::parallel::par_for_each_mut_dynamic(&mut due, 2, |_, (id, w, def, base, log)| {
            w.settle(&mut Scene { id, def, base: *base, terrain, tick, log }, gravity);
        });
        due.into_iter().for_each(|(.., log)| self.log.append(log));
        // Copy moving models in parallel where possible. With one worker the
        // loop below can detach each model on demand, without an extra pass.
        if world::parallel::worker_count(self.live.len(), 2) > 1 {
            let mut moving: Vec<_> = self.live.iter_mut()
                .filter(|(id, w)| !self.playbacks.contains_key(*id) && (w.reshape || !w.groups.is_empty()))
                .map(|(_, w)| w)
                .collect();
            world::parallel::par_for_each_mut_dynamic(&mut moving, 2, |_, w| {
                let _: &mut Wreck = w;
            });
        }
        let mut solid: usize = self.live.iter().flat_map(|(_, w)| &w.groups).filter(|g| g.solid).count();
        let mut changed = vec![];
        let mut known = Along::new(&defs);
        let mut poses = Along::new(ctx.poses);
        for (id, shared) in self.live.iter_mut() {
            if self.playbacks.contains_key(id) {
                continue;
            }
            // A hole can wake a piece only when there is room for its body.
            // Keep the queue shared even if a whole level runs with zero slots.
            // Earlier models can consume or free slots, so test the live count.
            let room = most.saturating_sub(solid);
            let active = shared.reshape || !shared.groups.is_empty() || (room > 0 && !shared.holes.is_empty());
            let stale = shared.broken && (shared.reshape || ctx.physics.piece_owner(id).is_none() && ctx.physics.body(id).is_some());
            if !active && !stale {
                continue;
            }
            let Some(def) = known.get(id) else { continue };
            let Some(base) = poses.get(id).map(placement_of) else { continue };
            if !active {
                // The physics world was replaced, but the model did not change.
                if def.traits.collision {
                    changed.push((id, def, base, &**shared));
                }
                continue;
            }
            let w = &mut **shared;
            w.wake(&mut Scene { id, def, base, terrain, tick, log: &mut self.log }, room);
            let mut groups = std::mem::take(&mut w.groups);
            for g in &mut groups {
                let out = || (Vec3::from_array(g.at.t) - Vec3::from_array(g.pivot)).length() >= def.table.pitch * 0.8;
                let clear = !g.free && g.age >= CLEAR && (!g.thrown || g.age >= THROWN || out());
                if g.solid || solid < most {
                    let name = g.body(id);
                    if ctx.physics.piece_owner(&name).is_none() {
                        if g.solid {
                            // Another physics world took over.
                            g.solid = false;
                            solid -= 1;
                        }
                        if solid < most {
                            let at = base.after(&g.at);
                            ctx.physics.insert_piece(id, &name, &w.lump(def, g, &base), at.t, at.q)?;
                            g.solid = true;
                            solid += 1;
                        }
                    }
                    if clear && g.solid {
                        ctx.physics.apply(&name, BodyAction::CollisionFilter { layer: None, mask: None, group: Some(0) })?;
                    }
                }
                g.free |= clear;
            }
            w.groups = groups;
            // A piece that woke leaves a hole.
            let reshape = std::mem::take(&mut w.reshape);
            if (stale || reshape && w.broken) && def.traits.collision {
                changed.push((id, def, base, &*w));
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        let physics = &*ctx.physics;
        let bodies = world::parallel::par_map_indexed(&changed, 2, |_, (id, def, _, w)| {
            w.solid(def, |section| physics.own_solid(id, section))
        });
        let remains = changed.into_iter().zip(bodies);
        ctx.physics.replace_own_solids(remains.map(|((entity, _, at, _), body)| Remains { entity, body, translation: at.t, rotation: at.q }).collect())
    }

    /// Convert strong external physics collisions into localized structural damage on both intact
    /// and broken breakable models.
    fn external_impacts(&mut self, ctx: &TickCtx<'_>, min_impact_floor: f32) {
        let events = ctx.physics.events();
        if self.defs.is_empty() || events.is_empty() {
            return;
        }
        // Keep the strongest contact per (breakable_entity, hitter) in deterministic order.
        let mut strongest: BTreeMap<(String, String), (f32, f32, Vec3, Vec3)> = BTreeMap::new();
        for e in events.iter().filter(|e| !e.sensor && e.phase != ContactPhase::End) {
            for (id, on, side) in [(&e.a, &e.b, 1.0f32), (&e.b, &e.a, -1.0f32)] {
                if on == world::physics::GROUND_ID {
                    continue;
                }
                let Some(def) = self.defs.get(id) else {
                    continue;
                };
                if !def.traits.impact_damage {
                    continue;
                }
                // Own falling lumps already transfer crush damage via `bear()`.
                if ctx.physics.piece_owner(on) == Some(id.as_str()) {
                    continue;
                }
                let imp = e.impulse;
                if imp <= min_impact_floor {
                    continue;
                }
                let into = -(Vec3::from_array(e.normal) * side).normalize_or_zero();
                let key = (id.clone(), on.clone());
                let replace = strongest.get(&key).is_none_or(|prev| prev.0 < imp);
                if replace {
                    strongest.insert(key, (imp, e.closing_speed, Vec3::from_array(e.point), into));
                }
            }
        }
        if strongest.is_empty() {
            return;
        }
        let defs = self.defs.clone();
        for ((id, _hitter), (impulse, closing_speed, point, into)) in strongest {
            let Some(def) = defs.get(&id) else { continue };
            let res = def.table.matter.resistance.max(0.05);
            let explicit = def.traits.impact_threshold.is_some() || def.traits.impact_scale.is_some();
            if !explicit {
                let min_speed = 2.0 * (0.4 + 0.6 * res);
                if closing_speed < min_speed {
                    continue;
                }
            }
            let threshold = def
                .traits
                .impact_threshold
                .unwrap_or_else(|| (def.table.typical_mass.sqrt() * 20.0 * res).clamp(5.0, 2000.0))
                .max(min_impact_floor);
            if impulse <= threshold {
                continue;
            }
            let scale = def
                .traits
                .impact_scale
                .unwrap_or_else(|| (0.0045 / res) * (closing_speed / 10.0).clamp(0.5, 4.0));
            if scale <= 0.0 {
                continue;
            }
            let cap = if def.traits.impact_scale.is_some() {
                def.traits.health
            } else {
                (def.traits.health * 0.5).max(1.0)
            };
            let damage = ((impulse - threshold) * scale).min(cap);
            if damage <= 1e-4 {
                continue;
            }
            let radius = def
                .traits
                .impact_radius
                .unwrap_or_else(|| (def.table.pitch * 1.25).clamp(0.35, 12.0));
            let blow = Strike {
                from: point,
                to: point + into * (radius * 0.25),
                radius,
                damage,
                impulse: Some(impulse),
                cause: crate::events::HIT,
            };
            self.strike(ctx, Some(&id), &blow);
        }
    }

    /// After the solver ran: apply external impact damage, follow loose lumps, break up what
    /// landed, emit water splashes, and leave what lies still.
    pub fn after(&mut self, ctx: &mut TickCtx<'_>) -> Result<()> {
        self.after_with_config(ctx, 0.0, false)
    }

    pub fn after_with_config(&mut self, ctx: &mut TickCtx<'_>, min_impact_floor: f32, couple_ocean: bool) -> Result<()> {
        if self.clock.since.is_some() {
            return Ok(());
        }
        let ctx = &mut self.clock.local(ctx);
        self.external_impacts(ctx, min_impact_floor);
        let active = self.live.iter().any(|(id, w)| {
            w.moves() || self.removes_sleepers && !w.rest_age.is_empty() && self.defs.get(id).is_some_and(|d| d.traits.remove_after_ticks > 0)
        });
        if !active {
            self.tick_caches(ctx);
            return Ok(());
        }
        let defs = self.defs.clone();
        let struck = hits(ctx.physics);
        let pull = Vec3::from_array(ctx.physics.config().gravity);
        let water_field = couple_ocean.then(|| ctx.water()).flatten();
        let sim_time = ctx.tick as f32 / world::HZ as f32;
        let mut gone = BTreeSet::new();
        let mut known = Along::new(&defs);
        let mut poses = Along::new(ctx.poses);
        for (id, w) in self.live.iter_mut() {
            let moving = w.moves();
            if !moving && (!self.removes_sleepers || w.rest_age.is_empty()) {
                continue;
            }
            let Some(def) = known.get(id) else { continue };
            let removal_ticks = def.traits.remove_after_ticks;
            let has_removal = removal_ticks > 0 && !w.rest_age.is_empty();
            if !moving && !has_removal {
                continue;
            }
            let Some(base) = poses.get(id).map(placement_of) else { continue };
            let w = &mut **w;
            let home = base.undo();
            // Advance optional removal-on-sleep timers for resting chunks.
            if has_removal {
                let mut expired = Vec::new();
                for (&p, age) in w.rest_age.iter_mut() {
                    if w.place[p as usize] == Place::Rests {
                        *age = age.saturating_add(1);
                        if *age >= removal_ticks {
                            expired.push(p);
                        }
                    }
                }
                if !expired.is_empty() {
                    let mut s = Scene { id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                    for p in expired {
                        w.rest_age.remove(&p);
                        if let Some(at) = w.lies.get(&p).copied() {
                            w.crumble(&mut s, p as usize, at, 0.);
                        }
                    }
                    w.change();
                }
            }
            for (h, _) in w.heaps.iter_mut().zip(&def.table.mounds) {
                h.showed = h.shows;
                h.shows += (h.holds - h.shows).clamp(0., 0.025);
            }
            for i in 0..w.place.len() {
                match w.place[i] {
                    Place::Crumbles(0) => {
                        w.place[i] = Place::Gone;
                        if w.rest_age.contains_key(&(i as u32)) {
                            w.rest_age.remove(&(i as u32));
                        }
                        w.lies.remove(&(i as u32));
                    }
                    Place::Crumbles(n) => w.place[i] = Place::Crumbles(n - 1),
                    _ => {}
                }
            }
            let mut s = Scene { id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
            let ground = |p: Vec3| ctx.stage.terrain.height(p.x, p.z);
            let next = Vec::with_capacity(w.groups.len());
            for mut g in std::mem::replace(&mut w.groups, next) {
                g.was = g.at;
                g.age += 1;
                let before = Vec3::from_array(g.speed);
                let name = g.solid.then(|| g.body(id));
                let mut hit = None;
                let mut asleep = false;
                if let Some(body) = name.as_deref()
                    && let Some(pose) = ctx.physics.pose(body)
                {
                    g.at = home.after(&Motion { t: pose.translation, q: pose.rotation });
                    (g.speed, g.spin) = (pose.velocity, pose.angular_velocity);
                    asleep = pose.sleeping;
                    if g.thrown && g.age <= THROWN + 1 && g.parts.len() == 1
                        && let Some(e) = struck.trapped.get(body)
                    {
                        let i = g.parts[0] as usize;
                        let mass = def.table.mass[i].clamp(0.1, 1e6);
                        if e.penetration >= def.table.parts[i].half.min_element()
                            && e.impulse >= mass * crush_speed(&def.table, i)
                        {
                            w.crumble(&mut s, i, g.motion(&g.at), e.closing_speed);
                            gone.insert(body.to_owned());
                            continue;
                        }
                    }
                    hit = struck.hard.get(body).copied();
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
                // Water-entry splash detection for loose chunks plunging into ocean/water.
                if let Some(water) = water_field {
                    let wp = base.at(Vec3::from_array(g.at.t));
                    if let Some(sample) = water.sample(wp, sim_time) {
                        if wp.y <= sample.height && !g.submerged {
                            g.submerged = true;
                            let vol: f32 = g.parts.iter().map(|&p| def.table.parts[p as usize].volume).sum();
                            let spd = Vec3::from_array(g.speed).length();
                            let rep = g.parts.first().map(|&p| p as usize);
                            let at_water = base.back(Vec3::new(wp.x, sample.height, wp.z));
                            s.tell_part(Kind::Land, at_water, def.table.pitch, vol, spd, w.cause, rep, Vec3::Y, true, Some(sample.height));
                        } else if wp.y > sample.height + 0.25 {
                            g.submerged = false;
                        }
                    }
                }
                // A blow that has cooled down is no new one: the solver still pushes a deep contact.
                let hard = hit.filter(|h| h.speed >= CRACKS && (g.parts.len() > 1 || h.speed >= CRUSHES * 0.75) && before.length() > CRACKS * 0.7);
                if let Some(Hit { speed, normal, point, on }) = hard {
                    if on == Some(id) {
                        let mass = g.parts.iter().map(|&p| def.table.mass[p as usize]).sum();
                        w.bear(&mut s, base.back(point), mass, speed);
                    }
                    // It keeps its name only when it stays one lump, and then gets its body back.
                    let first = w.groups.len();
                    let previous = g.id;
                    g.solid = false;
                    w.land(&mut s, g, normal, point, speed, before);
                    if let Some(kept) = w.groups[first..].iter_mut().find(|g| g.id == previous) {
                        kept.solid = true;
                    } else if let Some(name) = name {
                        gone.insert(name);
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
                    if let Some(name) = name {
                        gone.insert(name);
                    }
                    w.rest(&mut s, g);
                    continue;
                }
                w.groups.push(g);
            }
            w.change();
        }
        ctx.physics.remove_pieces(&gone)?;
        self.tick_caches(ctx);
        Ok(())
    }

    /// Submit an immediate or scheduled spatial field against one or all breakable
    /// entities. Returns `(affected_or_field_id, effective_tick)`.
    pub fn submit_field(
        &mut self,
        ctx: &mut TickCtx<'_>,
        target: Option<&str>,
        field: Field,
    ) -> Result<(u32, u32)> {
        let duration = field.duration.max(1);
        if field.delay == 0 && duration == 1 {
            let affected = self.apply_field_now(ctx, target, &field)?;
            return Ok((affected, ctx.tick));
        }
        if self.fields.len() >= MAX_WRECK_FIELDS {
            return Err("too many concurrent scheduled breakable fields".into());
        }
        self.next_field = self.next_field.saturating_add(1).max(1);
        let id = self.next_field;
        let start = ctx.tick.saturating_add(field.delay);
        let end = start.saturating_add(duration - 1);
        let mut stored = field;
        stored.duration = duration;
        self.fields.push(ScheduledField {
            id,
            target: target.map(str::to_owned),
            start,
            end,
            field: stored,
        });
        Ok((id, start))
    }

    pub fn cancel_field(&mut self, id: u32) -> bool {
        let before = self.fields.len();
        self.fields.retain(|f| f.id != id);
        self.fields.len() != before
    }

    pub fn scheduled_fields(&self) -> &[ScheduledField] {
        &self.fields
    }

    /// Apply one tick of a spatial field immediately.
    fn apply_field_now(
        &mut self,
        ctx: &mut TickCtx<'_>,
        target: Option<&str>,
        field: &Field,
    ) -> Result<u32> {
        let defs = self.defs.clone();
        let targets: Vec<String> = match target {
            Some(id) => defs.contains_key(id).then(|| vec![id.to_owned()]).unwrap_or_default(),
            None => defs.keys().cloned().collect(),
        };
        let mut total_affected = 0u32;
        for id in targets {
            let (Some(def), Some(base)) = (defs.get(&id), stand(ctx, &id)) else { continue };
            let t = &def.table;
            // Quick coarse AABB/radius rejection when querying all buildings.
            if target.is_none() && field.shape != FieldShape::Uniform {
                let reach = field.extent[0].max(field.extent[1]).max(field.extent[2]);
                let fp = Vec3::from_array(field.point);
                let dist = match field.to {
                    Some(to) if field.shape == FieldShape::Ray => {
                        segment_point_distance(fp, Vec3::from_array(to), Vec3::from_array(base.t))
                    }
                    _ => fp.distance(Vec3::from_array(base.t)),
                };
                if dist > t.radius + reach + t.pitch {
                    continue;
                }
            }

            match field.mode {
                FieldMode::Strain => {
                    let per_tick = field.amount / field.duration.max(1) as f32;
                    if per_tick <= 0. {
                        continue;
                    }
                    let mut fresh = None;
                    let w = match self.live.get_mut(&id) {
                        Some(w) => w,
                        None => fresh.insert(Wreck::new(t)),
                    };
                    let mut weights = vec![0f32; t.parts.len()];
                    let mut sum_stand = 0f32;
                    let mut any = false;
                    for (i, p) in t.parts.iter().enumerate() {
                        let wp = match w.place[i] {
                            Place::Stands if !p.low => base.at(p.center),
                            Place::Rests => w.lies.get(&(i as u32)).map_or(base.at(p.center), |m| base.at(m.at(p.center))),
                            _ => continue,
                        };
                        let wt = field_weight(field, wp);
                        if wt > 0. && w.worn[i] < 1. {
                            weights[i] = wt;
                            any = true;
                            if w.stands(i) {
                                sum_stand += wt;
                            }
                        }
                    }
                    if !any {
                        continue;
                    }
                    w.cause = field.cause;
                    let left = per_tick / def.traits.health;
                    let mut knocked = Vec::new();
                    let mut took = vec![0f32; t.parts.len()];
                    let denom = if sum_stand > 0. { sum_stand } else { weights.iter().sum::<f32>().max(1e-6) };
                    for (i, &wt) in weights.iter().enumerate().filter(|(_, wt)| **wt > 0.) {
                        let share = t.share[i].max(1e-4);
                        let gets = (left * wt / denom / share).min(1. - w.worn[i]);
                        w.worn[i] += gets;
                        took[i] = gets;
                        if w.worn[i] >= 0.9999 {
                            w.worn[i] = 1.;
                            knocked.push(i);
                        }
                    }
                    // Propagate strain if configured on entity.
                    if def.traits.propagation > 0. {
                        let mut extra = vec![0f32; t.parts.len()];
                        for i in 0..t.parts.len() {
                            if took[i] <= 1e-6 { continue; }
                            for &j in &t.touch[i] {
                                if w.cut.contains(&j) { continue; }
                                let other = t.joins[j as usize].other(i);
                                if w.stands(other) && !t.parts[other].low && w.worn[other] < 1. {
                                    let mult = support::cluster_multiplier(t, j as usize, def.traits.cluster_strength);
                                    extra[other] += (took[i] * def.traits.propagation * 0.45) / mult;
                                }
                            }
                        }
                        for (i, add) in extra.into_iter().enumerate() {
                            if add > 1e-6 && w.worn[i] < 1. {
                                w.worn[i] = (w.worn[i] + add).min(1.);
                                if w.worn[i] >= 0.9999 {
                                    w.worn[i] = 1.;
                                    knocked.push(i);
                                }
                            }
                        }
                    }
                    w.unsure = true;
                    let mut s = Scene { id: &id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                    for &i in &knocked {
                        w.cut.extend(&t.touch[i]);
                    }
                    for &i in &knocked {
                        let p = &t.parts[i];
                        if w.place[i] == Place::Rests {
                            let at = w.lies[&(i as u32)];
                            w.crumble(&mut s, i, at, 0.);
                            continue;
                        }
                        let brittle = t.part_matter(i).brittleness;
                        if s.roll(i, 1) < 0.2 + 0.4 * brittle * weights[i] {
                            w.crumble(&mut s, i, Motion::STILL, 0.);
                            continue;
                        }
                        let wp = base.at(p.center);
                        let dir = field
                            .direction
                            .map(Vec3::from_array)
                            .unwrap_or_else(|| (wp - Vec3::from_array(field.point)).normalize_or(Vec3::Y))
                            .normalize_or(Vec3::Y);
                        let speed = match field.impulse {
                            Some(n) => (n * weights[i] / knocked.len().max(1) as f32 / t.mass[i]).min(40.),
                            None => 4. + 4. * s.roll(i, 3),
                        };
                        let turn = (Vec3::new(s.roll(i, 4), s.roll(i, 5), s.roll(i, 6)) - 0.5) * (speed / p.half.max_element().max(0.3)).min(3.);
                        w.release(&mut s, vec![i as u32], Motion::STILL, dir * speed, turn, false);
                        w.groups.last_mut().unwrap().thrown = true;
                    }
                    if knocked.is_empty() {
                        s.tell(Kind::Hit, base.back(Vec3::from_array(field.point)), field.extent[0], 0., 0., field.cause);
                    } else {
                        w.change();
                    }
                    total_affected += knocked.len().max(1) as u32;
                    if let Some(w) = fresh {
                        self.live.ensure(&id, || w.into());
                    }
                }
                FieldMode::Impulse | FieldMode::RadialVelocity => {
                    let Some(w) = self.live.get_mut(&id) else { continue };
                    let per_tick = field.amount / field.duration.max(1) as f32;
                    let origin = Vec3::from_array(field.point);
                    for g in &mut w.groups {
                        let wp = base.at(Vec3::from_array(g.at.t));
                        let wt = field_weight(field, wp);
                        if wt <= 0. {
                            continue;
                        }
                        let dir = if field.mode == FieldMode::RadialVelocity {
                            (wp - origin).normalize_or(Vec3::Y)
                        } else {
                            field
                                .direction
                                .map(Vec3::from_array)
                                .unwrap_or_else(|| (wp - origin).normalize_or(Vec3::Y))
                                .normalize_or(Vec3::Y)
                        };
                        let mass: f32 = g.parts.iter().map(|&p| t.mass[p as usize]).sum::<f32>().max(0.1);
                        let delta_v = if field.mode == FieldMode::RadialVelocity {
                            dir * (per_tick * wt).clamp(-80., 80.)
                        } else {
                            dir * ((per_tick * wt) / mass).clamp(-80., 80.)
                        };
                        let v = (Vec3::from_array(g.speed) + delta_v).clamp_length_max(80.);
                        g.speed = v.to_array();
                        g.quiet = 0;
                        if g.solid {
                            let name = g.body(&id);
                            let imp = (delta_v * mass).to_array();
                            let _ = ctx.physics.apply(&name, BodyAction::Impulse(imp));
                        }
                        total_affected += 1;
                    }
                }
                FieldMode::Crumble => {
                    let mut fresh = None;
                    let w = match self.live.get_mut(&id) {
                        Some(w) => w,
                        None => fresh.insert(Wreck::new(t)),
                    };
                    let mut hit_any = 0u32;
                    let mut s = Scene { id: &id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                    for i in 0..t.parts.len() {
                        if t.parts[i].low { continue; }
                        let at = match w.place[i] {
                            Place::Stands => Motion::STILL,
                            Place::Rests => w.lies.get(&(i as u32)).copied().unwrap_or(Motion::STILL),
                            _ => continue,
                        };
                        let wp = base.at(at.at(t.parts[i].center));
                        if field_weight(field, wp) > 0. {
                            w.cause = field.cause;
                            w.worn[i] = 1.;
                            w.cut.extend(&t.touch[i]);
                            w.rest_age.remove(&(i as u32));
                            w.crumble(&mut s, i, at, 0.);
                            hit_any += 1;
                        }
                    }
                    if hit_any > 0 {
                        w.unsure = true;
                        w.change();
                        total_affected += hit_any;
                        if let Some(w) = fresh {
                            self.live.ensure(&id, || w.into());
                        }
                    }
                }
                FieldMode::Anchor | FieldMode::ReleaseAnchor => {
                    let pin = field.mode == FieldMode::Anchor;
                    let mut fresh = None;
                    let w = match self.live.get_mut(&id) {
                        Some(w) => w,
                        None => fresh.insert(Wreck::new(t)),
                    };
                    let mut changed = 0u32;
                    for (i, p) in t.parts.iter().enumerate() {
                        if !w.stands(i) || p.low { continue; }
                        let wp = base.at(p.center);
                        if field_weight(field, wp) > 0. && w.is_anchored(t, i) != pin {
                            w.anchors.insert(i as u32, pin);
                            changed += 1;
                        }
                    }
                    if changed > 0 {
                        w.unsure = true;
                        if !pin {
                            w.broken = true;
                        }
                        w.change();
                        total_affected += changed;
                        if let Some(w) = fresh {
                            self.live.ensure(&id, || w.into());
                        }
                    }
                }
                FieldMode::Wake => {
                    let Some(w) = self.live.get_mut(&id) else { continue };
                    let mut to_wake = Vec::new();
                    for (&p, &m) in w.lies.iter() {
                        if w.place[p as usize] == Place::Rests && field_weight(field, base.at(m.at(t.parts[p as usize].center))) > 0. {
                            to_wake.push(p);
                        }
                    }
                    if !to_wake.is_empty() {
                        let mut s = Scene { id: &id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                        for lump in w.lumps(t, &to_wake) {
                            let at = w.lies[&lump[0]];
                            w.release(&mut s, lump, at, Vec3::ZERO, Vec3::ZERO, true);
                            total_affected += 1;
                        }
                        w.change();
                    }
                }
                FieldMode::Sleep => {
                    let Some(w) = self.live.get_mut(&id) else { continue };
                    let mut gone = BTreeSet::new();
                    let mut kept = Vec::new();
                    let mut s = Scene { id: &id, def, base, terrain: &ctx.stage.terrain, tick: ctx.tick, log: &mut self.log };
                    for g in std::mem::take(&mut w.groups) {
                        if field_weight(field, base.at(Vec3::from_array(g.at.t))) > 0. {
                            if g.solid {
                                gone.insert(g.body(&id));
                            }
                            w.rest(&mut s, g);
                            total_affected += 1;
                        } else {
                            kept.push(g);
                        }
                    }
                    w.groups = kept;
                    if !gone.is_empty() {
                        ctx.physics.remove_pieces(&gone)?;
                    }
                    if total_affected > 0 {
                        w.change();
                    }
                }
                FieldMode::Repair => {
                    // Partial spatial repair with physics overlap clearance checking so a restored
                    // wall never traps players, vehicles, or external bodies.
                    let Some(w) = self.live.get_mut(&id) else { continue };
                    let mut candidates = Vec::new();
                    for (i, p) in t.parts.iter().enumerate() {
                        if w.place[i] == Place::Stands && w.worn[i] <= 0. {
                            continue;
                        }
                        if matches!(w.place[i], Place::Loose) {
                            continue;
                        }
                        let wp = base.at(p.center);
                        if field_weight(field, wp) > 0. {
                            candidates.push(i);
                        }
                    }
                    if candidates.is_empty() {
                        continue;
                    }
                    let own_layer = def.body.as_ref().map_or(1, |b| b.layer);
                    let own_mask = def.body.as_ref().map_or(u32::MAX, |b| b.mask);
                    let mut restored = 0u32;
                    for i in candidates {
                        let p = &t.parts[i];
                        if w.place[i] != Place::Stands {
                            let query = world::physics::PhysicsQuery::Overlap {
                                shape: Shape::Box { half_extents: (p.half - Vec3::splat(0.01)).max(Vec3::splat(0.02)).to_array() },
                                translation: base.at(p.center).to_array(),
                                rotation: base.q,
                                filter: world::physics::QueryFilter {
                                    layer: own_layer,
                                    mask: own_mask,
                                    ignore: Some(id.clone()),
                                    sensors: false,
                                    terrain: false,
                                    limit: 16,
                                    hit_regions: false,
                                    subtick: None,
                                },
                            };
                            let blocked = ctx
                                .physics
                                .query(&ctx.stage.terrain, &query)
                                .map(|hits| {
                                    hits.iter().any(|h| {
                                        h.penetration > 0.01
                                            && h.id != id
                                            && ctx.physics.piece_owner(&h.id) != Some(id.as_str())
                                    })
                                })
                                .unwrap_or(false);
                            if blocked {
                                continue;
                            }
                            w.place[i] = Place::Stands;
                            w.lies.remove(&(i as u32));
                            w.rest_age.remove(&(i as u32));
                        }
                        w.worn[i] = 0.;
                        restored += 1;
                    }
                    if restored > 0 {
                        // Reconnect joins whose endpoints now both stand.
                        let w = &mut **w;
                        let place = &w.place;
                        w.cut.retain(|&j| {
                            let join = &t.joins[j as usize];
                            !(place[join.a] == Place::Stands && place[join.b] == Place::Stands)
                        });
                        w.falling = false;
                        w.unsure = true;
                        w.reshape = true;
                        w.change();
                        total_affected += restored;
                    }
                }
            }
        }
        Ok(total_affected)
    }
    /// Live structural, strain, cluster, and collision hull inspection for `debug-draw` overlays.
    /// Works on intact and broken models without mutating state.
    pub(super) fn inspect(&self, id: &str, args: &serde_json::Value, ctx: &world::plugin::QueryCtx<'_>) -> serde_json::Value {
        use serde_json::json;
        let Some(def) = self.defs.get(id) else {
            return json!({"available": false});
        };
        let t = &def.table;
        let base = ctx
            .poses
            .get(id)
            .map(|p| Motion { t: p.translation, q: p.rotation })
            .unwrap_or(Motion::STILL);
        let w = self.live.get(id);
        let stands = |i: usize| w.map_or(true, |w| w.stands(i));
        let joined = |j: usize| w.map_or(true, |w| !w.cut.contains(&(j as u32)));
        let anchored = |i: usize| w.map_or(t.parts[i].foot, |w| w.is_anchored(t, i));
        let carried = support::carry_anchored(t, stands, joined, anchored);

        let want_lines = args.get("lines").and_then(|v| v.as_bool()).unwrap_or(true);
        let want_hulls = args.get("hulls").and_then(|v| v.as_bool()).unwrap_or(true);
        let want_clusters = args.get("clusters").and_then(|v| v.as_bool()).unwrap_or(false);

        let mut debug_lines: Vec<serde_json::Value> = Vec::new();
        let mut parts_json = Vec::with_capacity(t.parts.len());
        let mut world_centers = Vec::with_capacity(t.parts.len());

        // Map loose part -> group motion so world centers track moving lumps.
        let mut loose_motion: BTreeMap<usize, Motion> = BTreeMap::new();
        if let Some(w) = w {
            for g in &w.groups {
                let m = g.motion(&g.at);
                for &p in g.parts.iter() {
                    loose_motion.insert(p as usize, m);
                }
            }
        }

        for (i, p) in t.parts.iter().enumerate() {
            let place = w.map_or(Place::Stands, |w| w.place[i]);
            let state_name = match place {
                Place::Stands => "stands",
                Place::Loose => "loose",
                Place::Rests => "rests",
                Place::Crumbles(_) => "crumbles",
                Place::Gone => "gone",
            };
            let local_m = match place {
                Place::Loose => loose_motion.get(&i).copied().unwrap_or(Motion::STILL),
                Place::Rests | Place::Crumbles(_) => w.and_then(|w| w.lies.get(&(i as u32)).copied()).unwrap_or(Motion::STILL),
                _ => Motion::STILL,
            };
            let wc = base.at(local_m.at(p.center));
            world_centers.push(wc);
            let is_anc = anchored(i);
            let worn = w.map_or(0.0, |w| w.worn[i]);
            let mat = t.part_matter(i).name.as_str();
            parts_json.push(json!({
                "index": i,
                "state": state_name,
                "worn": worn,
                "material": mat,
                "anchored": is_anc,
                "low": p.low,
                "held": carried.held[i],
                "cluster": p.cluster,
                "center": wc.to_array(),
            }));
            if want_lines && is_anc && stands(i) {
                debug_lines.push(json!({
                    "from": (wc - Vec3::Y * 0.15).to_array(),
                    "to": (wc + Vec3::Y * 0.15).to_array(),
                    "color": [0.2, 0.75, 0.98],
                    "kind": "anchor",
                }));
            }
        }

        let mut joins_json = Vec::with_capacity(t.joins.len());
        let mut max_ratio = 0.0f32;
        for (ji, j) in t.joins.iter().enumerate() {
            let is_cut = !joined(ji) || !stands(j.a) || !stands(j.b);
            let firm = w.map_or(1.0, |w| w.firm(t, ji));
            let cap = support::strength(t, ji, def.traits.reserve, firm, def.traits.cluster_strength);
            let force = if is_cut { 0.0 } else { carried.force[ji] };
            let ratio = if is_cut { 0.0 } else { (force / cap.max(1e-4)).min(10.0) };
            if ratio > max_ratio {
                max_ratio = ratio;
            }
            joins_json.push(json!({
                "index": ji,
                "a": j.a,
                "b": j.b,
                "cut": is_cut,
                "level": j.level,
                "area": j.area,
                "strength": cap,
                "force": force,
                "ratio": ratio,
            }));
            if want_lines && !is_cut {
                let color = if want_clusters && t.levels > 0 {
                    if j.level == t.levels {
                        [0.95, 0.45, 0.15] // inter-cluster boundary seam
                    } else {
                        [0.25, 0.85, 0.75] // stronger intra-cluster bond
                    }
                } else if ratio >= 0.85 {
                    [0.95, 0.15, 0.12]
                } else if ratio >= 0.40 {
                    [0.95, 0.72, 0.10]
                } else {
                    [0.15, 0.85, 0.25]
                };
                debug_lines.push(json!({
                    "from": world_centers[j.a].to_array(),
                    "to": world_centers[j.b].to_array(),
                    "color": color,
                    "kind": if want_clusters && t.levels > 0 { "cluster" } else { "join" },
                    "ratio": ratio,
                }));
            }
        }

        let mut lumps_json = Vec::new();
        if let Some(w) = w {
            for g in &w.groups {
                let center = base.at(Vec3::from_array(g.at.t));
                let collider = if g.parts.len() > 1 && g.parts.len() <= 128 { "compound" } else { "convex" };
                lumps_json.push(json!({
                    "id": g.id,
                    "parts": g.parts,
                    "solid": g.solid,
                    "collider": collider,
                    "center": center.to_array(),
                    "speed": g.speed,
                    "age": g.age,
                    "quiet": g.quiet,
                }));
                if want_lines && want_hulls {
                    let r = g.parts.iter().map(|&p| t.parts[p as usize].half.max_element()).fold(0.25f32, f32::max);
                    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
                        debug_lines.push(json!({
                            "from": (center - axis * r).to_array(),
                            "to": (center + axis * r).to_array(),
                            "color": [0.92, 0.32, 0.92],
                            "kind": "hull",
                        }));
                    }
                }
            }
        }

        let union_group = self
            .unions
            .iter()
            .find_map(|(name, members)| members.contains(id).then_some(name.as_str()));

        json!({
            "available": true,
            "target": id,
            "broken": w.is_some_and(|w| w.broken),
            "falling": w.is_some_and(|w| w.falling),
            "levels": t.levels,
            "maxStressRatio": max_ratio,
            "union": union_group,
            "playback": self.playbacks.get(id).map(|p| json!({
                "name": p.name, "tick": p.tick_f, "rate": p.rate, "paused": p.paused, "loop": p.looping
            })),
            "parts": parts_json,
            "joins": joins_json,
            "lumps": lumps_json,
            "debugLines": debug_lines,
        })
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

fn segment_point_distance(a: Vec3, b: Vec3, p: Vec3) -> f32 {
    let ab = b - a;
    let l2 = ab.length_squared();
    if l2 < 1e-10 {
        return a.distance(p);
    }
    let t = ((p - a).dot(ab) / l2).clamp(0., 1.);
    (a + ab * t).distance(p)
}

/// Evaluate normalized spatial field weight in `0..=1` at a world point `p`.
fn field_weight(field: &Field, p: Vec3) -> f32 {
    let o = Vec3::from_array(field.point);
    let d = p - o;
    let e = Vec3::from_array(field.extent);
    let r = match field.shape {
        FieldShape::Uniform => 0.0,
        FieldShape::Sphere => {
            if e.x <= 1e-5 { return 0.; }
            d.length() / e.x
        }
        FieldShape::Box => {
            if e.x <= 1e-5 || e.y <= 1e-5 || e.z <= 1e-5 { return 0.; }
            (d.x / e.x).abs().max((d.y / e.y).abs()).max((d.z / e.z).abs())
        }
        FieldShape::Slab => {
            let l2 = e.length_squared();
            if l2 <= 1e-10 { return 0.; }
            d.dot(e).abs() / l2
        }
        FieldShape::Cylinder => {
            if e.x <= 1e-5 || e.y <= 1e-5 { return 0.; }
            (d.xz().length() / e.x).max((d.y / e.y).abs())
        }
        FieldShape::Ray => {
            if e.x <= 1e-5 { return 0.; }
            let to = field.to.map(Vec3::from_array).unwrap_or(o);
            segment_point_distance(o, to, p) / e.x
        }
    };
    if r > 1.0 {
        return 0.0;
    }
    match field.falloff {
        FieldFalloff::None => 1.0,
        FieldFalloff::Linear => (1.0 - r).max(1e-3),
        FieldFalloff::Quadratic => (1.0 - r).powi(2).max(1e-3),
    }
}
