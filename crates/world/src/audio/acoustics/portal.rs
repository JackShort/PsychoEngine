//! Sound between rooms. A zone can declare how much its boundary transmits
//! and portals name the openings. A source in another room is then heard on
//! a second path that bends through the nearest chain of openings, and each
//! room's own reverb radiates from its opening toward a listener outside.
use super::path::{Aim, Path};
use super::*;
use crate::audio::dsp::ReverbEngine;
use std::sync::Arc;

const MAX_PORTALS: usize = usize::MAX / 2;
pub(super) const MAX_HOPS: usize = 4;
/// Metres over which a wall crossing next to an opening fades to the wall.
const SOFT: f32 = 0.5;
/// A room lane is released after this many silent input samples.
const IDLE: u32 = RATE * 4;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Portal {
    pub id: String,
    /// One or two zone IDs. A single zone opens to the outside.
    pub zones: Vec<String>,
    pub center: [f32; 3],
    pub half_extents: [f32; 3],
    /// How open it is, 0–1.
    #[serde(default = "one")]
    pub gain: f32,
}
impl Portal {
    pub(super) fn validate(portals: &[Self], zones: &[Zone]) -> Result<()> {
        if portals.len() > MAX_PORTALS {
            return Err(format!("at most {MAX_PORTALS} audio portals"));
        }
        let mut ids = BTreeSet::new();
        for p in portals {
            if !valid_id(&p.id)
                || !ids.insert(&p.id)
                || !(1..=2).contains(&p.zones.len())
                || p.zones.iter().any(|z| !zones.iter().any(|v| &v.id == z))
                || p.zones.first() == p.zones.get(1)
                || !p.center.iter().all(|x| x.abs() <= 100_000.)
                || !p.half_extents.iter().all(|x| (0.01..=1000.).contains(x))
                || !(0.0..=1.).contains(&p.gain)
            {
                return Err(format!(
                    "invalid audio portal {} (unique id, one or two distinct graphMix.zones, center, positive halfExtents, gain 0–1)",
                    p.id
                ));
            }
        }
        Ok(())
    }
}

fn outside(center: Vec3, half: Vec3, p: Vec3) -> f32 {
    ((p - center).abs() - half).max(Vec3::ZERO).length()
}
/// Parameters at which the segment a→b enters and leaves an axis-aligned box.
fn clip(center: Vec3, half: Vec3, a: Vec3, b: Vec3) -> Option<(f32, f32)> {
    let d = b - a;
    let (mut t0, mut t1) = (0f32, 1f32);
    for axis in 0..3 {
        let (lo, hi) = (center[axis] - half[axis], center[axis] + half[axis]);
        if d[axis].abs() < 1e-9 {
            if a[axis] < lo || a[axis] > hi {
                return None;
            }
            continue;
        }
        let (u, v) = ((lo - a[axis]) / d[axis], (hi - a[axis]) / d[axis]);
        t0 = t0.max(u.min(v));
        t1 = t1.min(u.max(v));
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// A bent path through one or more openings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    /// The opening nearest the listener. The sound appears to come from here.
    pub point: Vec3,
    /// The opening nearest the source.
    pub first: Vec3,
    /// Metres travelled from the source, or from the first opening for a room.
    pub length: f32,
    pub gain: f32,
    pub hz: f32,
    /// Largest half extent of the last opening, its radiating size.
    pub radius: f32,
    /// Centres of the first and last openings. Obstruction is measured to
    /// these, clear of the jambs the bent path itself grazes.
    pub probe: [Vec3; 2],
    /// Centres of every opening along the chain (`0..hops`) so multi-hop
    /// intermediate legs between openings are measured against obstacles too.
    pub legs: [Vec3; MAX_HOPS],
    pub hops: usize,
}

impl Scene {
    pub(super) fn link(spatial: &Spatial, zones: &[Zone]) -> Vec<[usize; 2]> {
        let node = |id: Option<&String>| {
            id.and_then(|id| zones.iter().position(|z| &z.id == id))
                .unwrap_or(zones.len())
        };
        spatial
            .portals
            .iter()
            .map(|p| [node(p.zones.first()), node(p.zones.get(1))])
            .collect()
    }
    /// The enclosing zone, or the number of zones for the outside.
    pub fn zone_at(&self, p: Vec3) -> usize {
        self.zones
            .iter()
            .enumerate()
            .position(|(i, z)| {
                self.places.level(i) > 0.
                    && outside(z.center.into(), z.half_extents.into(), self.places.local(i, p)) == 0.
            })
            .unwrap_or(self.zones.len())
    }
    /// The zone whose entity a portal moves with, its first tied one.
    fn frame(&self, portal: usize) -> usize {
        let link = self.links[portal];
        link.into_iter().find(|z| self.places.tied(*z)).unwrap_or(self.zones.len())
    }
    /// A portal is as open as the rooms it joins are there.
    fn gain(&self, portal: usize) -> f32 {
        let [a, b] = self.links[portal].map(|z| self.places.level(z));
        self.spatial.portals[portal].gain * a * b
    }
    fn opening(&self, zone: usize, p: Vec3) -> f32 {
        let mut open = 0f32;
        for (j, (portal, link)) in self.spatial.portals.iter().zip(self.links.iter()).enumerate() {
            if link.contains(&zone) {
                let p = self.places.local(self.frame(j), p);
                let d = outside(portal.center.into(), portal.half_extents.into(), p);
                open = open.max(portal.gain * (1. - d / SOFT).clamp(0., 1.));
            }
        }
        open
    }
    /// Transmission and corner of the zone boundaries crossed between two
    /// points. A crossing inside an opening is free.
    pub fn walls(&self, a: Vec3, b: Vec3) -> (f32, f32) {
        let (mut pass, mut hz) = (1., OPEN);
        for (i, z) in self.zones.iter().enumerate() {
            let mut wall = z.wall.unwrap_or(1.);
            let level = self.places.level(i);
            if wall >= 1. || level == 0. {
                continue;
            }
            // The wall of a room on its way in or out is partly there.
            if level < 1. {
                wall = 1. - level * (1. - wall)
            }
            let (from, to) = (self.places.local(i, a), self.places.local(i, b));
            let Some((t0, t1)) = clip(z.center.into(), z.half_extents.into(), from, to) else {
                continue;
            };
            for t in [t0, t1] {
                if t > 0. && t < 1. {
                    let open = self.opening(i, a + (b - a) * t);
                    pass *= wall + (1. - wall) * open;
                    if open < 1. {
                        let mut corner = z.wall_lowpass.unwrap_or(zone::WALL_HZ);
                        if level < 1. {
                            corner = OPEN + (corner - OPEN) * level
                        }
                        hz = air::series(hz, corner + (OPEN - corner) * open);
                    }
                }
            }
        }
        (pass, hz)
    }
    /// Fewest openings from one zone to another, in portal order on ties.
    fn chain(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        if from == to || self.links.is_empty() {
            return None;
        }
        let nodes = self.zones.len() + 1;
        let mut via = vec![usize::MAX; nodes];
        let mut depth = vec![usize::MAX; nodes];
        let mut queue = vec![from];
        depth[from] = 0;
        let mut head = 0;
        while head < queue.len() && depth[to] == usize::MAX {
            let node = queue[head];
            head += 1;
            if depth[node] == MAX_HOPS {
                continue;
            }
            for (j, link) in self.links.iter().enumerate() {
                let next = match link {
                    [a, b] if *a == node => *b,
                    [a, b] if *b == node => *a,
                    _ => continue,
                };
                if depth[next] == usize::MAX && self.gain(j) > 0. {
                    depth[next] = depth[node] + 1;
                    via[next] = j;
                    queue.push(next);
                }
            }
        }
        if depth[to] == usize::MAX {
            return None;
        }
        let mut chain = vec![];
        let mut node = to;
        while node != from {
            let j = via[node];
            chain.push(j);
            let [a, b] = self.links[j];
            node = if a == node { b } else { a };
        }
        chain.reverse();
        Some(chain)
    }
    /// Thread a path through the chain. With no source the path starts at the
    /// point of the first opening that is nearest the listener.
    fn thread(&self, chain: &[usize], source: Option<Vec3>, listener: Vec3) -> Route {
        let mut points = Vec::with_capacity(chain.len() + 2);
        points.extend(source);
        let mut previous = source.unwrap_or(listener);
        let (mut gain, mut radius) = (1., 0.1);
        let middle = |j: usize| self.places.world(self.frame(j), self.spatial.portals[j].center.into());
        let probe = [chain[0], chain[chain.len() - 1]].map(middle);
        let mut legs = [Vec3::ZERO; MAX_HOPS];
        let hops = chain.len().min(MAX_HOPS);
        for (slot, &j) in legs.iter_mut().zip(chain.iter().take(hops)) {
            *slot = middle(j);
        }
        for &j in chain {
            let portal = &self.spatial.portals[j];
            let (center, half) = (Vec3::from(portal.center), Vec3::from(portal.half_extents));
            let frame = self.frame(j);
            // The point of the opening nearest the straight line onward.
            let line = listener - previous;
            let t = if line.length_squared() > 1e-9 {
                ((middle(j) - previous).dot(line) / line.length_squared()).clamp(0., 1.)
            } else {
                0.
            };
            let p = self.places.local(frame, previous + line * t).clamp(center - half, center + half);
            let p = self.places.world(frame, p);
            points.push(p);
            previous = p;
            gain *= self.gain(j);
            radius = half.max_element();
        }
        points.push(listener);
        let (mut length, mut hz) = (0., OPEN);
        for w in points.windows(2) {
            length += (w[1] - w[0]).length()
        }
        for w in points.windows(3) {
            let (a, b) = ((w[1] - w[0]).try_normalize(), (w[2] - w[1]).try_normalize());
            if let (Some(a), Some(b)) = (a, b) {
                // Diffraction around the edge of the opening dulls a bent path.
                let bend = (1. - a.dot(b)).clamp(0., 2.);
                gain *= 1. - 0.5 * bend.min(1.);
                hz = air::series(hz, OPEN / (1. + 24. * bend * bend));
            }
        }
        let inner = points.len() - 2;
        Route {
            point: points[inner],
            first: points[usize::from(source.is_some())],
            length,
            gain,
            hz,
            radius,
            probe,
            legs,
            hops,
        }
    }
    /// The bent path of a source in another zone.
    pub fn route(&self, source: Vec3, listener: Vec3) -> Option<Route> {
        let chain = self.chain(self.zone_at(source), self.zone_at(listener))?;
        Some(self.thread(&chain, Some(source), listener))
    }
    /// The path of a zone's reverb to a listener outside it.
    pub fn spill(&self, zone: usize, listener: Vec3) -> Option<Route> {
        let chain = self.chain(zone, self.zone_at(listener))?;
        Some(self.thread(&chain, None, listener))
    }
}

struct Lane {
    room: ReverbEngine,
    path: Path,
    input: Vec2,
    idle: u32,
    max_idle: u32,
}
struct Return {
    lanes: [Option<Box<Lane>>; 5],
    aim: Aim,
    inside: [f32; 3],
}

/// One reverb per zone and bus that a positional voice has excited. Kept per
/// bus so that stems still sum to the mix.
pub struct Rooms {
    scene: Arc<Scene>,
    zones: Vec<Return>,
    left: u32,
    fresh: bool,
}
impl Rooms {
    pub fn new(scene: &Arc<Scene>) -> Option<Self> {
        (!scene.zones.is_empty()).then(|| Self {
            scene: scene.clone(),
            zones: scene
                .zones
                .iter()
                .map(|_| Return {
                    lanes: Default::default(),
                    aim: Aim::new(0., OPEN, 0., None),
                    inside: [0.; 3],
                })
                .collect(),
            left: 0,
            fresh: true,
        })
    }
    pub fn feed(&mut self, zone: usize, bus: Bus, x: f32) {
        if x == 0. {
            return;
        }
        let scene = &self.scene;
        let entry = &mut self.zones[zone];
        let lane = entry.lanes[bus as usize].get_or_insert_with(|| {
            let z = &scene.zones[zone];
            let room = ReverbEngine::zone(z);
            let max_idle = IDLE.max(room.tail_frames());
            Box::new(Lane {
                room,
                path: Path::new(entry.aim),
                input: Vec2::ZERO,
                idle: 0,
                max_idle,
            })
        });
        lane.input += Vec2::splat(x);
    }
    pub fn enter(&mut self, scene: &Arc<Scene>) {
        self.scene = scene.clone()
    }
    /// Aim every return at the listener `frames` samples ahead.
    pub fn retarget(&mut self, head: &Head, frames: u32) {
        let scene = self.scene.clone();
        let frames = if self.fresh { 0 } else { frames };
        self.fresh = false;
        self.left = frames;
        for (i, (z, entry)) in scene.zones.iter().zip(&mut self.zones).enumerate() {
            // A room that left feeds its reverb no more. What still rings goes
            // on from where the listener last heard it.
            if scene.places.leaving(i) {
                entry.inside[1] = 0.;
                entry.inside[2] = entry.inside[0];
                for lane in entry.lanes.iter_mut().flatten() {
                    lane.path.aim(entry.aim, frames)
                }
                continue;
            }
            let within = if z.send > 0. {
                z.amount(scene.places.local(i, head.eye).into()) / z.send
            } else {
                0.
            };
            let aim = match scene.spill(i, head.eye) {
                Some(route) if within < 1. => {
                    let offset = route.point - head.eye;
                    let near = offset.length();
                    let dir = if near > 1e-4 { offset / near } else { head.forward };
                    let d = route.length + near;
                    let level = route.radius / (route.radius + (d - route.radius).max(0.));
                    let hz = air::series(air::cutoff(d, scene.spatial.air), route.hz);
                    scene.aim(scene.spatial.panning, head, dir, (1. - within) * route.gain * level, hz)
                }
                _ => entry.aim.muted(),
            };
            entry.aim = aim;
            entry.inside[2] = within;
            if frames == 0 {
                entry.inside[0] = within;
            } else {
                entry.inside[1] = (within - entry.inside[0]) / frames as f32;
            }
            for lane in entry.lanes.iter_mut().flatten() {
                lane.path.aim(aim, frames)
            }
        }
    }
    /// Add every active return to its bus.
    pub fn frame(&mut self, buses: &mut [Vec2; 5]) {
        let scene = &self.scene;
        let last = self.left == 1;
        self.left = self.left.saturating_sub(1);
        for entry in &mut self.zones {
            let within = entry.inside[0];
            if last {
                entry.inside[0] = entry.inside[2]
            } else if self.left > 0 {
                entry.inside[0] += entry.inside[1]
            }
            for (bus, slot) in entry.lanes.iter_mut().enumerate() {
                let Some(lane) = slot else { continue };
                let input = std::mem::take(&mut lane.input);
                lane.idle = if input == Vec2::ZERO { lane.idle + 1 } else { 0 };
                if lane.idle > lane.max_idle {
                    *slot = None;
                    continue;
                }
                let wet = lane.room.process(0, input);
                buses[bus] += wet * within
                    + lane.path.frame(wet, scene.spatial.panning, &scene.shadow);
            }
        }
    }
}
