//! What a texel keeps about the detailed surface that its rays met.
use super::{Ask, Baked, Corners, High, Report, Spot, cage::Cage, frame, sheet::{Place, Sheet, Tile}, vertex};
use crate::kernel::{fault::Result, finish::{image, noise}, mesh::Mesh};
use glam::Vec3;
use rayon::prelude::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Map {
    /// In the frame of the cheap surface, red along +U and green up the image.
    Normal,
    /// In the space of the model.
    ObjectNormal,
    /// How much of the sky a place sees.
    Ao,
    /// The mean way to the open sky, in the frame of the normal map.
    BentNormal,
    /// Bulges are bright and hollows dark, half gray is flat.
    Curvature,
    /// Like `Ao`, of what is very near.
    Cavity,
    /// How far it is through the model.
    Thickness,
    /// How far out the detailed surface lies.
    Height,
    Position,
    Albedo,
    Roughness,
    Metallic,
    Emission,
    /// The open sky that the detailed mesh brings in its own maps.
    Occlusion,
}
impl Map {
    pub const ALL: [(&'static str, Self); 14] = [
        ("normal", Self::Normal),
        ("objectNormal", Self::ObjectNormal),
        ("ao", Self::Ao),
        ("bentNormal", Self::BentNormal),
        ("curvature", Self::Curvature),
        ("cavity", Self::Cavity),
        ("thickness", Self::Thickness),
        ("height", Self::Height),
        ("position", Self::Position),
        ("albedo", Self::Albedo),
        ("roughness", Self::Roughness),
        ("metallic", Self::Metallic),
        ("emission", Self::Emission),
        ("occlusion", Self::Occlusion),
    ];
    pub fn name(self) -> &'static str {
        Self::ALL.iter().find(|m| m.1 == self).map_or("", |m| m.0)
    }
    pub fn channels(self) -> usize {
        match self {
            Self::Normal | Self::ObjectNormal | Self::BentNormal | Self::Position | Self::Emission => 3,
            Self::Albedo => 4,
            _ => 1,
        }
    }
    /// Whether the numbers are metres or their like and need a range.
    fn ranged(self) -> bool {
        matches!(self, Self::Curvature | Self::Thickness | Self::Height | Self::Position)
    }
}
/// What a detailed mesh shows at one place. Colours are linear.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub color: Vec3,
    pub alpha: f32,
    pub rough: f32,
    pub metal: f32,
    pub glow: Vec3,
    pub open: f32,
    /// What its own normal map says.
    pub tilt: [f32; 2],
}
impl Default for Look {
    fn default() -> Self {
        Self { color: Vec3::ONE, alpha: 1., rough: 1., metal: 0., glow: Vec3::ZERO, open: 1., tilt: [0.; 2] }
    }
}
#[derive(Clone, Debug, PartialEq)]
enum Texels {
    Bytes(Vec<u8>),
    /// Metres and the like, until the range is known.
    Numbers(Vec<f32>),
    Deep(Vec<u16>),
}
/// One finished map.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub size: usize,
    pub channels: usize,
    /// What black and white stand for, where the numbers have a unit.
    pub range: Option<[f32; 2]>,
    texels: Texels,
}
impl Picture {
    /// From 0 to 1.
    pub fn at(&self, x: usize, y: usize) -> [f32; 4] {
        let i = (y * self.size + x) * self.channels;
        std::array::from_fn(|k| if k >= self.channels { 0. } else {
            match &self.texels {
                Texels::Bytes(l) => f32::from(l[i + k]) / 255.,
                Texels::Deep(l) => f32::from(l[i + k]) / 65535.,
                Texels::Numbers(l) => l[i + k],
            }
        })
    }
    /// Texel by texel, eight bits for each channel.
    pub fn bytes(&self) -> Vec<u8> {
        match &self.texels {
            Texels::Bytes(l) => l.clone(),
            Texels::Deep(l) => l.iter().map(|x| ((u32::from(*x) + 128) / 257) as u8).collect(),
            Texels::Numbers(l) => l.iter().map(|x| (x.clamp(0., 1.) * 255.).round() as u8).collect(),
        }
    }
    /// Maps with a range have sixteen bits.
    pub fn png(&self) -> Vec<u8> {
        match &self.texels {
            Texels::Deep(l) => image::deep(self.size, self.channels, l),
            _ => image::plain(self.size, self.channels, &self.bytes()),
        }
    }
}

/// Where one ray ended.
struct Found {
    triangle: u32,
    at: [f32; 2],
    place: Vec3,
    /// How far outside the cheap surface.
    height: f32,
    /// How far the place is that stands in for a ray that met nothing.
    away: f32,
    /// It met the outer side of a surface.
    front: bool,
    met: bool,
}
struct Bench<'a> {
    low: &'a Mesh,
    high: &'a High<'a>,
    cage: &'a Cage,
    ask: &'a Ask,
    maps: Vec<Map>,
    /// Metres between two samples, for each cheap triangle.
    step: Vec<f32>,
    /// For each detailed mesh, how strongly it bends at each vertex, in one
    /// over metres.
    bends: Vec<Vec<f32>>,
    far: f32,
    near: f32,
    lift: f32,
}
/// The normal of the player's shader never leans further than this.
const LEAN: f32 = 0.965;
/// Cosines to the cheap face: of ways that slant more than on a coarse round
/// shape, of faces that lie along it and of sides of parts.
const SLANT: f32 = 0.95;
const FACING: f32 = 0.97;
const SIDE: f32 = 0.5;
/// The cosine between two places of one flat part.
const SAME: f32 = 0.9999;

impl<'a> Bench<'a> {
    fn new(low: &'a Mesh, high: &'a High<'a>, cage: &'a Cage, ask: &'a Ask, step: Vec<f32>) -> Self {
        let mut maps = ask.maps.clone();
        maps.sort_unstable();
        maps.dedup();
        Self {
            step,
            bends: if maps.contains(&Map::Curvature) { high.list.par_iter().map(|s| bends(s.mesh)).collect() } else { vec![] },
            far: ask.far.unwrap_or(cage.size * 0.2).max(1e-6),
            near: ask.near.unwrap_or(cage.size * 0.01).max(1e-6),
            lift: cage.size * 1e-5,
            maps,
            low,
            high,
            cage,
            ask,
        }
    }
    /// Channels of all maps together.
    fn wide(&self) -> usize {
        self.maps.iter().map(|m| m.channels()).sum()
    }
    fn cast(&self, (t, w): Place) -> (Found, Vec3) {
        let tri = self.low.triangles[t as usize];
        let [a, b, c] = tri.map(|i| self.low.positions[i as usize]);
        let p = a + (b - a) * w[0] + (c - a) * w[1];
        let (way, out, inside) = self.cage.at(tri, w);
        // A surface that lies in the rim of the cage counts, so start a little
        // further out.
        let from = out + self.lift;
        let scene = &self.high.scene;
        let kind = self.low.material(t as usize);
        let ray = |back: bool| scene.first(p + way * from, -way, from + inside, |t, front| (front || back) && self.high.kin(kind, t));
        let hit = ray(false).or_else(|| ray(true));
        let up = (b - a).cross(c - a).normalize_or(way);
        let mut found = hit.map(|h| (h.triangle, h.at, p + way * (from - h.distance), h.front));
        // Near a hard edge the way slants, for rounded edges to show. Of a flat
        // part it would show places too far along, or its side, or nothing.
        if way.dot(up) < SLANT {
            let facing = |t: u32| self.normal(t).dot(up) > FACING;
            let side = found.is_none_or(|(t, _, _, front)| !front || self.normal(t).dot(up) < SIDE);
            let same = |s: u32| found.is_some_and(|(t, ..)| self.normal(t).dot(self.normal(s)) > SAME);
            let straight = scene.first(p + up * from, -up, from + inside, |t, front| front && self.high.kin(kind, t));
            let better = match straight {
                Some(s) if facing(s.triangle) => (side || same(s.triangle)).then(|| (s.triangle, s.at, p + up * (from - s.distance), true)),
                // Right at the edge a straight ray may just miss it.
                _ if side => scene.closest(p, from + inside, |t| facing(t) && self.high.kin(kind, t)).map(|(_, t, q)| (t, self.shares(t, q), q, true)),
                _ => None,
            };
            found = better.or(found);
        }
        if let Some((mut triangle, mut shares, mut place, front)) = found {
            // What lies right over it is looked for straight, as slanted rays
            // from far away would meet the neighbours of a small plate.
            if self.ask.layers > 0. && front {
                let over = scene.first(place + up * self.ask.layers, -up, self.ask.layers * 0.999, |t, front| front && t != triangle && self.high.kin(kind, t));
                if let Some(o) = over {
                    (triangle, shares, place) = (o.triangle, o.at, place + up * (self.ask.layers - o.distance));
                }
            }
            return (Found { triangle, at: shares, place, height: (place - p).dot(way), away: 0., front, met: true }, way);
        }
        let near = scene.closest(p, self.cage.size, |t| self.normal(t).dot(way) > 0.2 && self.high.kin(kind, t)).or_else(|| scene.closest(p, f32::INFINITY, |t| self.high.kin(kind, t)));
        // There is at least one triangle.
        let (_, t, q) = near.unwrap_or((0., 0, p));
        (Found { triangle: t, at: self.shares(t, q), place: q, height: (q - p).dot(way), away: q.distance(p), front: true, met: false }, way)
    }
    fn corners(&self, t: u32) -> [Vec3; 3] {
        let (s, t) = self.high.own(t);
        s.mesh.triangles[t].map(|i| s.mesh.positions[i as usize])
    }
    fn normal(&self, t: u32) -> Vec3 {
        let [a, b, c] = self.corners(t);
        (b - a).cross(c - a).normalize_or_zero()
    }
    fn shares(&self, t: u32, q: Vec3) -> [f32; 2] {
        let [a, b, c] = self.corners(t);
        let (e1, e2, q) = (b - a, c - a, q - a);
        let n = e1.cross(e2);
        let size = n.length_squared().max(1e-30);
        [q.cross(e2).dot(n) / size, e1.cross(q).dot(n) / size]
    }
    fn wants(&self, list: &[Map]) -> bool {
        list.iter().any(|m| self.maps.contains(m))
    }

    /// One texel: its numbers for each map in turn, and how its rays fared.
    fn texel(&self, places: &[Place], seed: u32, put: &mut [f32], tally: &mut Tally) {
        let n = places.len();
        let share = 1. / n as f32;
        let sky = self.wants(&[Map::Ao, Map::BentNormal, Map::Cavity]);
        let paints = self.wants(&[Map::Normal, Map::ObjectNormal, Map::Albedo, Map::Roughness, Map::Metallic, Map::Emission, Map::Occlusion]);
        let turn = noise::random(seed, 23) * std::f32::consts::TAU;
        let rays = (self.ask.rays.max(1) as usize).div_ceil(n);
        let (mut tilt, mut lean, mut bent) = (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO);
        let (mut open, mut cavity, mut thick, mut bend, mut height, mut place) = (0., 0., 0., 0., 0., Vec3::ZERO);
        let mut look = Look { color: Vec3::ZERO, alpha: 0., rough: 0., metal: 0., glow: Vec3::ZERO, open: 0., tilt: [0.; 2] };
        for (k, &p) in places.iter().enumerate() {
            let (found, _) = self.cast(p);
            tally.add(p.0, &found);
            let (source, t) = self.high.own(found.triangle);
            let mut axes = frame(source.mesh, t, found.at);
            let mut own = Look::default();
            if let Some(paint) = source.paint.filter(|_| paints) {
                own = paint(t, found.at, self.step[p.0 as usize]);
            }
            let [x, y] = own.tilt;
            let smooth = axes[0];
            axes[0] = (axes[0] * (1. - x * x - y * y).max(1. - LEAN).sqrt() + axes[1] * x + axes[2] * y).normalize_or(axes[0]);
            let side = if found.front { 1. } else { -1. };
            let (n, face) = (axes[0] * side, self.normal(found.triangle) * side);
            let [up, along, across] = frame(self.low, p.0 as usize, p.1);
            let d = Vec3::new(n.dot(along), n.dot(across), n.dot(up));
            tally.steep += usize::from(d.z < (1. - LEAN).sqrt());
            tilt += d;
            lean += n;
            height += found.height * share;
            place += found.place * share;
            look.color += own.color * own.alpha;
            look.alpha += own.alpha;
            look.rough += own.rough * share;
            look.metal += own.metal * share;
            look.glow += own.glow * share;
            look.open += own.open * share;
            let smooth = smooth * side;
            let from = found.place + face * self.lift;
            let (u, v) = smooth.any_orthonormal_pair();
            let ways = |z: f32| {
                (0..rays).map(move |i| {
                    // Evenly spread over the disc, then raised to the
                    // hemisphere. The samples of a texel share one pattern.
                    let i = (i * n_of(places) + k) as f32;
                    let r = ((i + 0.5) / (rays * n_of(places)) as f32).sqrt();
                    let a = i * 2.399_963_2 + turn;
                    u * (r * libm::cosf(a)) + v * (r * libm::sinf(a)) + smooth * ((1. - r * r).max(0.).sqrt().max(0.02) * z)
                })
            };
            if sky {
                let (mut o, mut c, mut b) = (0., 0., Vec3::ZERO);
                for way in ways(1.) {
                    // Behind the triangle that stands for a bulge there is
                    // nothing to meet.
                    let way = if way.dot(face) < 1e-3 { way - face * (way.dot(face) - 1e-3) } else { way };
                    let far = self.high.scene.reach(from, way, self.far);
                    let shut = |most: f32| (1. - far / most).max(0.).sqrt();
                    (o, c) = (o + 1. - shut(self.far), c + 1. - shut(self.near));
                    b += way * (1. - shut(self.far));
                }
                open += o / rays as f32 * share;
                cavity += c / rays as f32 * share;
                let b = b.normalize_or(n);
                bent += Vec3::new(b.dot(along), b.dot(across), b.dot(up));
            }
            if self.wants(&[Map::Thickness]) {
                let from = found.place - face * self.lift;
                let far = self.cage.size;
                thick += ways(-1.).map(|way| self.high.scene.reach(from, way, far)).sum::<f32>() / rays as f32 * share;
            }
            if self.wants(&[Map::Curvature]) {
                let k = self.high.first.partition_point(|&f| f <= found.triangle) - 1;
                let w = [1. - found.at[0] - found.at[1], found.at[0], found.at[1]];
                bend += (0..3).map(|c| self.bends[k][source.mesh.triangles[t][c] as usize] * w[c]).sum::<f32>() * share;
            }
        }
        let mut at = 0;
        for m in &self.maps {
            let to = &mut put[at..at + m.channels()];
            at += m.channels();
            let axis = |v: Vec3| ((v.normalize_or(Vec3::Z) * 127. + 128.) / 255.).to_array();
            match m {
                Map::Normal => to.copy_from_slice(&axis(held(tilt.normalize_or(Vec3::Z)))),
                Map::ObjectNormal => to.copy_from_slice(&axis(lean)),
                Map::BentNormal => to.copy_from_slice(&axis(held(bent.normalize_or(Vec3::Z)))),
                Map::Ao => to[0] = open,
                Map::Cavity => to[0] = cavity,
                Map::Thickness => to[0] = thick,
                Map::Curvature => to[0] = bend,
                Map::Height => to[0] = height,
                Map::Position => to.copy_from_slice(&place.to_array()),
                Map::Albedo => {
                    // The player squares a colour when it reads one.
                    let c = look.color / look.alpha.max(1e-6);
                    to[..3].copy_from_slice(&c.to_array().map(|x| x.max(0.).sqrt()));
                    to[3] = look.alpha * share;
                }
                Map::Roughness => to[0] = look.rough,
                Map::Metallic => to[0] = look.metal,
                Map::Occlusion => to[0] = look.open,
                Map::Emission => to.copy_from_slice(&look.glow.to_array().map(|x| x.max(0.).sqrt())),
            }
        }
    }
}
fn n_of(places: &[Place]) -> usize {
    places.len()
}
/// No further over than the player can show.
fn held(v: Vec3) -> Vec3 {
    if v.z * v.z >= 1. - LEAN && v.z > 0. {
        return v;
    }
    let flat = v.with_z(0.).normalize_or(Vec3::X) * LEAN.sqrt();
    flat.with_z((1. - LEAN).sqrt())
}

/// How the rays of one tile fared.
#[derive(Default)]
struct Tally {
    rays: usize,
    missed: usize,
    away: f32,
    back: usize,
    steep: usize,
    /// For each cheap triangle that had trouble: such rays, and all.
    bad: BTreeMap<u32, [usize; 2]>,
}
impl Tally {
    fn join(&mut self, o: Self) {
        self.rays += o.rays;
        self.missed += o.missed;
        self.away = self.away.max(o.away);
        self.back += o.back;
        self.steep += o.steep;
        for (t, [bad, all]) in o.bad {
            let b = self.bad.entry(t).or_default();
            *b = [b[0] + bad, b[1] + all];
        }
    }
    fn report(&self, low: &Mesh, cage: &Cage) -> Report {
        let rays = self.rays.max(1) as f32;
        let [extrude, reach] = cage.most();
        Report {
            missed: self.missed as f32 / rays,
            away: self.away,
            back: self.back as f32 / rays,
            steep: self.steep as f32 / rays,
            beyond: cage.beyond,
            extrude,
            reach,
            worst: worst(low, self, cage.size),
            ..Report::default()
        }
    }
    fn add(&mut self, t: u32, f: &Found) {
        self.rays += 1;
        self.missed += usize::from(!f.met);
        self.away = self.away.max(f.away);
        self.back += usize::from(!f.front);
        let b = self.bad.entry(t).or_default();
        *b = [b[0] + usize::from(!f.met || !f.front), b[1] + 1];
    }
}

/// How strongly a mesh bends at each vertex: the mean over its edges of how
/// much the normal turns outward for each metre. A ball of radius r has 1/r.
fn bends(mesh: &Mesh) -> Vec<f32> {
    let top = mesh.topology();
    let mut normals = vec![Vec3::ZERO; top.points.len()];
    for (t, tri) in mesh.triangles.iter().enumerate() {
        let n = mesh.cross(t).as_vec3();
        tri.iter().for_each(|&i| normals[top.point[i as usize] as usize] += n);
    }
    normals.iter_mut().for_each(|n| *n = n.normalize_or_zero());
    let mut sums = vec![[0f32; 2]; top.points.len()];
    for e in top.edges.iter().filter(|e| !e.open) {
        let [a, b] = e.ends.map(|p| p as usize);
        let side = top.points[b] - top.points[a];
        let long = side.length();
        let k = (normals[b] - normals[a]).dot(side) / long.max(1e-12).powi(2);
        // Longer edges speak for more of the surface.
        for p in [a, b] {
            sums[p] = [sums[p][0] + k * long, sums[p][1] + long];
        }
    }
    top.point.iter().map(|&p| sums[p as usize][0] / sums[p as usize][1].max(1e-12)).collect()
}

/// Tiles worked on before their texels move into the images.
const BATCH: usize = 256;

pub(super) fn make(low: &Mesh, high: &High, cage: &Cage, sheet: &Sheet, ask: &Ask) -> Result<Baked> {
    let space: Vec<f32> = (0..low.triangles.len()).map(|t| low.cross(t).length() as f32 / 2.).collect();
    let step = space.iter().enumerate().map(|(t, a)| (a / sheet.area(t).max(1e-9)).sqrt() / sheet.fine as f32).collect();
    let bench = Bench::new(low, high, cage, ask, step);
    let (size, wide) = (sheet.size, bench.wide());
    let mut out: Vec<Texels> = bench
        .maps
        .iter()
        .map(|m| if m.ranged() { Texels::Numbers(vec![0.; size * size * m.channels()]) } else { Texels::Bytes(vec![0; size * size * m.channels()]) })
        .collect();
    let mut full = vec![false; size * size];
    let mut tally = Tally::default();
    let (mut on, mut shared) = (0, 0);
    let all: Vec<usize> = (0..sheet.tiles()).collect();
    for batch in all.chunks(BATCH) {
        let done: Vec<(Tile, Vec<f32>, Tally)> = batch
            .par_iter()
            .map(|&k| {
                let ([x, y], side) = sheet.corner(k);
                let tile = sheet.tile(k);
                let mut put = vec![0.; side * side * wide];
                let mut tally = Tally::default();
                let mut from = 0;
                for (i, &end) in tile.ends.iter().enumerate() {
                    let places = &tile.places[from..end as usize];
                    from = end as usize;
                    if !places.is_empty() {
                        let seed = ((y + i / side) * size + x + i % side) as u32;
                        // The rim repeats what lies beside it.
                        let mut rim = Tally::default();
                        bench.texel(places, seed, &mut put[i * wide..(i + 1) * wide], if tile.on[i] { &mut tally } else { &mut rim });
                    }
                }
                (tile, put, tally)
            })
            .collect();
        for (&k, (tile, put, t)) in batch.iter().zip(done) {
            let ([x, y], side) = sheet.corner(k);
            shared += tile.shared;
            on += tile.on.iter().filter(|o| **o).count();
            tally.join(t);
            for i in 0..side * side {
                if tile.ends[i] == if i == 0 { 0 } else { tile.ends[i - 1] } {
                    continue;
                }
                let to = (y + i / side) * size + x + i % side;
                full[to] = true;
                let mut at = i * wide;
                for (m, plane) in bench.maps.iter().zip(&mut out) {
                    let c = m.channels();
                    match plane {
                        Texels::Bytes(l) => (0..c).for_each(|j| l[to * c + j] = (put[at + j].clamp(0., 1.) * 255.).round() as u8),
                        Texels::Numbers(l) => l[to * c..(to + 1) * c].copy_from_slice(&put[at..at + c]),
                        Texels::Deep(_) => {}
                    }
                    at += c;
                }
            }
        }
    }
    let maps = bench.maps.iter().zip(out).map(|(&m, texels)| (m, finish(m, texels, size, &full))).collect();
    let (area, texels) = (0..low.triangles.len()).filter(|t| sheet.area(*t) > 0.).fold((0., 0.), |(a, b), t| (a + space[t], b + sheet.area(t)));
    let top = low.topology();
    let unsplit = top.edges.iter().filter(|e| e.hard && !e.seam).map(|e| top.points[e.ends[0] as usize].distance(top.points[e.ends[1] as usize])).sum();
    let report = Report {
        filled: on as f32 / (size * size) as f32,
        shared: shared as f32 / on.max(1) as f32,
        outside: sheet.outside,
        texel: (area / f32::max(texels, 1e-9)).sqrt(),
        unsplit,
        ..tally.report(low, cage)
    };
    Ok(Baked { maps, report })
}
/// Samples for colours of vertices, in all, and on one triangle.
const SAMPLES: f32 = 200_000.;
const EACH: [f32; 2] = [6., 400.];

pub(super) fn corners(low: &Mesh, high: &High, cage: &Cage, ask: &Ask, taken: &(dyn Fn(usize) -> bool + Sync)) -> Corners {
    let list: Vec<usize> = (0..low.triangles.len()).filter(|&t| taken(t) && low.cross(t).length() > 0.).collect();
    let space: Vec<f32> = (0..low.triangles.len()).map(|t| low.cross(t).length() as f32 / 2.).collect();
    let all: f32 = list.iter().map(|&t| space[t]).sum();
    let count: Vec<usize> = space.iter().map(|a| (a / all.max(1e-12) * SAMPLES).clamp(EACH[0], EACH[1]) as usize).collect();
    let step = space.iter().zip(&count).map(|(a, n)| (a / *n as f32).sqrt()).collect();
    let bench = Bench::new(low, high, cage, ask, step);
    let wide = bench.wide();
    let done: Vec<(Vec<f32>, Tally)> = list
        .par_iter()
        .map(|&t| {
            let mut tally = Tally::default();
            let mut put = vec![0.; count[t] * wide];
            for (i, (at, put)) in vertex::places(count[t]).zip(put.chunks_exact_mut(wide)).enumerate() {
                bench.texel(&[(t as u32, at)], (t * 401 + i) as u32, put, &mut tally);
            }
            (put, tally)
        })
        .collect();
    let mut maps = BTreeMap::new();
    let mut first = 0;
    for m in &bench.maps {
        let n = m.channels();
        let samples: Vec<_> = list
            .iter()
            .zip(&done)
            .map(|(&t, (put, _))| {
                let numbers = put.chunks_exact(wide).map(|p| std::array::from_fn(|c| if c < n { p[first + c] } else { 0. }));
                (t as u32, vertex::places(count[t]).zip(numbers).collect())
            })
            .collect();
        maps.insert(*m, vertex::fit(low, &samples));
        first += n;
    }
    let mut tally = Tally::default();
    done.into_iter().for_each(|d| tally.join(d.1));
    Corners { maps, report: tally.report(low, cage) }
}
/// The places with the most lost rays, not two in one spot.
fn worst(low: &Mesh, tally: &Tally, size: f32) -> Vec<Spot> {
    let mut list: Vec<(&u32, &[usize; 2])> = tally.bad.iter().filter(|b| b.1[0] > 0).collect();
    list.sort_by_key(|(t, b)| (std::cmp::Reverse(b[0]), **t));
    let mut out: Vec<Spot> = vec![];
    for (&t, &[bad, all]) in list {
        let [a, b, c] = low.triangles[t as usize].map(|i| low.positions[i as usize]);
        let at = (a + b + c) / 3.;
        if out.len() < 3 && out.iter().all(|s| s.at.distance(at) > size * 0.1) {
            out.push(Spot { at, out: (b - a).cross(c - a).normalize_or(Vec3::Y), share: bad as f32 / all.max(1) as f32 });
        }
    }
    out
}

/// Give numbers their range and fill the space between charts.
fn finish(map: Map, texels: Texels, size: usize, full: &[bool]) -> Picture {
    let channels = map.channels();
    let mut range = None;
    let texels = match texels {
        Texels::Bytes(mut l) => {
            fill(&mut l, channels, size, full, |x| f32::from(x), |x| x.round() as u8);
            Texels::Bytes(l)
        }
        Texels::Numbers(mut l) => {
            let seen = || l.chunks_exact(channels).zip(full).filter(|(_, f)| **f).flat_map(|(c, _)| c.iter().copied());
            let (mut lo, mut hi) = seen().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x)));
            if map == Map::Curvature {
                // Half gray is flat. A few sharp points must not leave the
                // rest without contrast.
                let mut all: Vec<f32> = seen().map(f32::abs).collect();
                let at = all.len().saturating_sub(1) * 98 / 100;
                let most = if all.is_empty() { 1. } else { *all.select_nth_unstable_by(at, f32::total_cmp).1 };
                (lo, hi) = (-most.max(1e-3), most.max(1e-3));
            }
            if map == Map::Thickness {
                lo = 0.;
            }
            if !(lo.is_finite() && hi - lo > 1e-9) {
                (lo, hi) = if lo.is_finite() { (lo, lo + 1e-6) } else { (0., 1.) };
            }
            fill(&mut l, channels, size, full, |x| x, |x| x);
            range = Some([lo, hi]);
            Texels::Deep(l.par_iter().map(|x| (((x - lo) / (hi - lo)).clamp(0., 1.) * 65535.).round() as u16).collect())
        }
        deep => deep,
    };
    Picture { size, channels, range, texels }
}
/// The space between charts takes the mean of what lies beside it, from
/// smaller and smaller copies of the image. So no size of the image mixes
/// anything foreign into a chart until two charts share a texel.
fn fill<T: Copy + Send + Sync>(list: &mut [T], channels: usize, size: usize, full: &[bool], read: impl Fn(T) -> f32 + Sync, write: impl Fn(f32) -> T + Sync) {
    let mut levels: Vec<(usize, Vec<f32>, Vec<bool>)> = vec![];
    let mut n = size;
    while n > 1 {
        let half = n / 2;
        let last = levels.last();
        let made: Vec<([f32; 4], bool)> = (0..half * half)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % half * 2, i / half * 2);
                let (mut sum, mut count) = ([0f32; 4], 0f32);
                for j in [y * n + x, y * n + x + 1, (y + 1) * n + x, (y + 1) * n + x + 1] {
                    if last.map_or_else(|| full[j], |l| l.2[j]) {
                        count += 1.;
                        (0..channels).for_each(|c| sum[c] += last.map_or_else(|| read(list[j * channels + c]), |l| l.1[j * channels + c]));
                    }
                }
                (sum.map(|x| x / count.max(1.)), count > 0.)
            })
            .collect();
        let values = made.iter().flat_map(|m| m.0[..channels].iter().copied()).collect();
        let mask = made.iter().map(|m| m.1).collect();
        levels.push((half, values, mask));
        n = half;
    }
    for k in (1..levels.len()).rev() {
        let (fine, coarse) = levels.split_at_mut(k);
        let ((n, fine, mask), (half, coarse, _)) = (&mut fine[k - 1], &coarse[0]);
        for i in (0..*n * *n).filter(|&i| !mask[i]) {
            let from = (i / *n / 2 * half + i % *n / 2) * channels;
            fine[i * channels..(i + 1) * channels].copy_from_slice(&coarse[from..from + channels]);
        }
    }
    let Some((half, coarse, _)) = levels.first() else { return };
    list.par_chunks_mut(channels).enumerate().filter(|(i, _)| !full[*i]).for_each(|(i, to)| {
        let from = (i / size / 2 * half + i % size / 2) * channels;
        to.iter_mut().zip(&coarse[from..]).for_each(|(t, c)| *t = write(*c));
    });
}
