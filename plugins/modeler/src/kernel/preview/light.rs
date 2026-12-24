//! A photographic studio: a bright dome, a large soft key light over the
//! viewer's right shoulder, where the hero view has the model's front, a weak
//! fill and a rim light from behind. What the model hides of each light comes
//! from many small depth maps drawn from all around, which also gives the open
//! shade in creases and the soft shadow on the floor (as in Pharr and Green, "Ambient Occlusion", GPU Gems 2004).
use super::{camera::Camera, scene::Scene};
use glam::{Vec3, Vec3Swizzles, vec3};
use rayon::prelude::*;

/// Axes of the dome. Each gives one map that serves both of its directions.
pub const AXES: usize = 64;
const DOME: usize = 256;
const LAMP: usize = 448;

/// Depth maps along one axis. `[toward, away]` hold how far the model reaches
/// each way at every texel.
struct Map {
    axis: Vec3,
    u: Vec3,
    v: Vec3,
    /// Texels for one metre.
    scale: f32,
    size: usize,
    center: Vec3,
    reach: Vec<[f32; 2]>,
}
impl Map {
    fn new(
        scene: &Scene,
        chosen: &(dyn Fn(u32) -> bool + Sync),
        axis: Vec3,
        size: usize,
        center: Vec3,
        radius: f32,
        both: bool,
    ) -> Self {
        let hint = if axis.y.abs() < 0.8 { Vec3::Y } else { Vec3::X };
        let u = hint.cross(axis).normalize();
        let v = axis.cross(u);
        let mut out = Self {
            axis,
            u,
            v,
            scale: size as f32 * 0.5 / (radius * 1.01),
            size,
            center,
            reach: vec![[f32::NEG_INFINITY, f32::INFINITY]; size * size],
        };
        let half = size as f32 * 0.5;
        let place: Vec<Vec3> = scene
            .positions
            .iter()
            .map(|&p| {
                let p = p - center;
                vec3(p.dot(u) * out.scale + half, p.dot(v) * out.scale + half, p.dot(axis))
            })
            .collect();
        for (range, _) in scene.parts.iter().zip(0..).filter(|(_, part)| chosen(*part)) {
            for id in range.clone().filter(|&id| !scene.look(id).clear() && !scene.tufts.contains_key(&id)) {
                let t = scene.triangles[id].map(|v| place[v as usize]);
                // A closed model blocks a lamp first with a face turned to it.
                if both || (t[1].xy() - t[0].xy()).perp_dot(t[2].xy() - t[0].xy()) > 0. {
                    out.fill(t);
                }
            }
        }
        out
    }
    /// Texel centres inside or on the edge. Being generous leaves no cracks.
    fn fill(&mut self, [a, b, c]: [Vec3; 3]) {
        let last = self.size as f32 - 1.;
        let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
        let (x0, x1) = ((lo.x - 0.5).ceil().max(0.), (hi.x - 0.5).floor().min(last));
        let (y0, y1) = ((lo.y - 0.5).ceil().max(0.), (hi.y - 0.5).floor().min(last));
        if x0 > x1 || y0 > y1 {
            return;
        }
        let (ab, ac) = (b - a, c - a);
        let area = ab.x * ac.y - ab.y * ac.x;
        if area.abs() < 1e-9 {
            return;
        }
        let inverse = 1. / area;
        // Barycentric weights of b and c as planes over the map.
        let (wbx, wby) = (ac.y * inverse, -ac.x * inverse);
        let (wcx, wcy) = (-ab.y * inverse, ab.x * inverse);
        for y in y0 as usize..=y1 as usize {
            let py = y as f32 + 0.5 - a.y;
            for x in x0 as usize..=x1 as usize {
                let px = x as f32 + 0.5 - a.x;
                let (wb, wc) = (px * wbx + py * wby, px * wcx + py * wcy);
                if wb < -1e-4 || wc < -1e-4 || wb + wc > 1.0001 {
                    continue;
                }
                let d = (a.z + wb * ab.z + wc * ac.z).clamp(lo.z, hi.z);
                let r = &mut self.reach[y * self.size + x];
                r[0] = r[0].max(d);
                r[1] = r[1].min(d);
            }
        }
    }
    #[inline]
    fn at(&self, x: f32, y: f32) -> [f32; 2] {
        if x >= 0. && y >= 0. && x < self.size as f32 && y < self.size as f32 {
            self.reach[y as usize * self.size + x as usize]
        } else {
            [f32::NEG_INFINITY, f32::INFINITY]
        }
    }
    /// How much of the light from `+axis` and from `-axis` arrives. `lean` tilts
    /// the line of sight. The map is exact only for its axis, so a first look
    /// finds how far away the blocker is and a second one leans by that much
    /// (after Fernando, "Percentage-closer soft shadows", 2005).
    #[inline]
    fn open(&self, p: Vec3, slack: f32, lean: [f32; 2], guess: f32) -> [f32; 2] {
        let p = p - self.center;
        let half = self.size as f32 * 0.5;
        let (x, y) = (p.dot(self.u) * self.scale + half, p.dot(self.v) * self.scale + half);
        let d = p.dot(self.axis) + slack;
        let soft = self.scale * 0.7;
        let look = |gap: &dyn Fn([f32; 2]) -> f32| {
            let first = gap(self.at(x + lean[0] * guess, y + lean[1] * guess));
            let far = if first > 0. { first.min(guess) } else { gap(self.at(x, y)).clamp(0., guess) };
            1. - (gap(self.at(x + lean[0] * far, y + lean[1] * far)) * soft).clamp(0., 1.)
        };
        [look(&|r| r[0] - d), look(&|r| d - 2. * slack - r[1])]
    }
}

/// Neighbouring pixels look in this many different ways.
pub const TURNS: usize = 16;
type Leans = [[[f32; 2]; AXES]; TURNS];
/// A place in a disc of radius `wide`, different for each map and turn. The two
/// steps are the plastic number's, which spread points evenly (Roberts 2018).
fn leans(wide: f32) -> Leans {
    std::array::from_fn(|turn| {
        std::array::from_fn(|map| {
            let k = (turn + map * 5) as f32;
            let far = wide * (0.5 + k * 0.569_840_3).fract().sqrt();
            let (sin, cos) = libm::sincosf((0.5 + k * 0.754_877_7).fract() * std::f32::consts::TAU);
            [cos * far, sin * far]
        })
    })
}

/// Light from every direction, shared by all tiles with the same pose.
pub struct Dome {
    maps: Vec<Map>,
    radius: f32,
    leans: Leans,
}
/// How open a point is along some dome axes, both ways.
pub struct Open {
    first: usize,
    step: usize,
    seen: [[f32; 2]; AXES],
}
/// Neighbouring pixels share the axes and the lamps between them, an eighth each.
const SHARE: usize = 8;
impl Open {
    fn along<'a>(&'a self, maps: &'a [Map]) -> impl Iterator<Item = (&'a Map, &'a [f32; 2])> {
        maps.iter().zip(&self.seen).skip(self.first).step_by(self.step)
    }
}
impl Dome {
    pub fn new(scene: &Scene, chosen: &(dyn Fn(u32) -> bool + Sync), center: Vec3, radius: f32) -> Self {
        let maps: Vec<Map> = (0..AXES)
            .into_par_iter()
            .map(|i| {
                // Evenly spread over the upper half (Vogel's golden angle).
                let y = 1. - (i as f32 + 0.5) / AXES as f32;
                let r = (1. - y * y).sqrt();
                let a = i as f32 * 2.399_963_2;
                Map::new(scene, chosen, vec3(r * libm::cosf(a), y, r * libm::sinf(a)), DOME, center, radius, true)
            })
            .collect();
        // Half the angle between neighbouring axes, about 10 degrees.
        let leans = leans(0.165 * maps[0].scale);
        Self { maps, radius, leans }
    }
    /// One texel, the finest detail the dome can resolve, in metres.
    pub fn grain(&self) -> f32 {
        1. / self.maps[0].scale
    }
    /// `turn` picks where inside its own share of the sky each axis
    /// looks. Averaging neighbours with different turns gives smooth shade from
    /// few maps.
    ///
    /// No turn at all looks along every axis, for a pixel without neighbours.
    pub fn open(&self, p: Vec3, turn: Option<usize>) -> Open {
        let slack = self.grain() * 0.5;
        let guess = self.radius * 0.5;
        let (first, step) = turn.map_or((0, 1), |t| (t % SHARE, SHARE));
        let mut seen = [[0.; 2]; AXES];
        for i in (first..AXES).step_by(step) {
            seen[i] = self.maps[i].open(p, slack, self.leans[turn.unwrap_or(0)][i], guess);
        }
        Open { first, step, seen }
    }
    /// The share of the dome's diffuse light that arrives.
    pub fn ambient(&self, open: &Open, n: Vec3, up: Vec3) -> f32 {
        let (mut sum, mut whole) = (0., 0.);
        for (m, o) in open.along(&self.maps) {
            let c = m.axis.dot(n);
            let (c, o, d) = if c >= 0. { (c, o[0], m.axis) } else { (-c, o[1], -m.axis) };
            let l = sky(d.dot(up)) * c;
            sum += l * o;
            whole += l;
        }
        sum / whole.max(1e-6)
    }
    /// How much a reflection around `r` escapes the model. A wide lobe even for
    /// polished surfaces, because a sharp one would show single maps as streaks.
    pub fn escape(&self, open: &Open, r: Vec3) -> f32 {
        let (mut sum, mut whole) = (0., 0.);
        for (m, o) in open.along(&self.maps) {
            let c = m.axis.dot(r);
            let (c, o) = if c >= 0. { (c, o[0]) } else { (-c, o[1]) };
            let w = c * c * c;
            sum += w * o;
            whole += w;
        }
        sum / whole.max(1e-6)
    }
}
impl Dome {
    /// Diffuse light of the open dome on a surface facing `n`.
    pub fn brightness(&self, n: Vec3, up: Vec3) -> f32 {
        // The cosine-weighted mean of a value linear in height is two thirds up.
        sky(n.dot(up) * (2. / 3.))
    }
}
/// Dome brightness by height. The floor returns some light.
fn sky(y: f32) -> f32 {
    0.62 + 0.38 * y
}

/// The lamps, fixed to one camera so that every view is lit well.
pub struct Studio {
    key: Vec<Map>,
    rim: Map,
    middle: Vec3,
    radius: f32,
    leans: Leans,
    fill: Vec3,
    pub up: Vec3,
    right: Vec3,
    back: Vec3,
    panels: [Panel; 3],
}
const KEY: Vec3 = vec3(0.50, 0.66, 0.56);
const RIM: Vec3 = vec3(-0.55, 0.45, -0.70);
const FILL: Vec3 = vec3(-0.80, 0.05, 0.60);
/// Half the width of the key light: a disc about 14 degrees across.
const SPREAD: f32 = 0.12;
const LAMPS: usize = 16;

impl Studio {
    pub fn new(
        scene: &Scene,
        camera: &Camera,
        chosen: &(dyn Fn(u32) -> bool + Sync),
        center: Vec3,
        radius: f32,
    ) -> Self {
        let (right, lift, back) = (camera.right.as_vec3(), camera.up.as_vec3(), camera.back.as_vec3());
        let turn = |d: Vec3| (right * d.x + lift * d.y + back * d.z).normalize();
        let key = turn(KEY);
        let (u, v) = (key.cross(lift).normalize(), key.cross(key.cross(lift).normalize()));
        let mut maps: Vec<Map> = (0..=LAMPS)
            .into_par_iter()
            .map(|i| {
                // Evenly over the disc, by the golden angle again.
                let far = SPREAD * ((i as f32 + 0.5) / LAMPS as f32).sqrt();
                let (sin, cos) = libm::sincosf(i as f32 * 2.399_963_2);
                let lamp = (key + u * (cos * far) + v * (sin * far)).normalize();
                let d = if i == LAMPS { turn(RIM) } else { lamp };
                Map::new(scene, chosen, d, LAMP, center, radius, scene.plane.is_some())
            })
            .collect();
        let rim = maps.pop().unwrap_or_else(|| unreachable!("the rim map is always drawn"));
        let panels = [
            Panel::new(KEY, [0.42, 0.42], 2.4, &turn),
            Panel::new(vec3(-0.93, 0.10, 0.30), [0.14, 0.8], 1.5, &turn),
            Panel::new(RIM, [0.5, 0.2], 1.6, &turn),
        ];
        let leans = leans(SPREAD * 0.25 * rim.scale);
        Self {
            key: maps,
            rim,
            middle: center,
            radius,
            leans,
            fill: turn(FILL),
            up: if back.y < -0.5 { -Vec3::Y } else { Vec3::Y },
            right,
            back,
            panels,
        }
    }
    pub fn grain(&self) -> f32 {
        1. / self.rim.scale
    }
    /// The share of the key light that reaches a surface facing `n`.
    pub fn key_share(&self, p: Vec3, n: Vec3, turn: Option<usize>) -> f32 {
        let slack = self.grain() * 0.5;
        let (mut sum, mut whole) = (0., 0.);
        let (first, step) = turn.map_or((0, 1), |t| (t % SHARE, SHARE));
        for (i, m) in self.key.iter().enumerate().skip(first).step_by(step) {
            let c = n.dot(m.axis);
            if c > 0. {
                sum += c * m.open(p, slack, self.leans[turn.unwrap_or(0)][i], self.radius * 2.)[0];
                whole += c;
            }
        }
        if whole > 0. { sum / whole } else { 0. }
    }
    /// Key light on a surface facing `n` with nothing in the way.
    pub fn key(&self, n: Vec3) -> f32 {
        self.key.iter().map(|m| n.dot(m.axis).max(0.)).sum::<f32>() / self.key.len() as f32
    }
    pub fn rim(&self, p: Vec3, n: Vec3) -> f32 {
        let c = n.dot(self.rim.axis);
        if c <= 0. { 0. } else { c * self.rim.open(p, self.grain() * 0.5, [0.; 2], 0.)[0] }
    }
    pub fn fill(&self, n: Vec3) -> f32 {
        (n.dot(self.fill) * 0.6 + 0.4).max(0.)
    }
    /// What a mirror at `p` of some roughness sees: a dark horizon between a pale
    /// floor and a bright ceiling, with three soft boxes. The contrast is what
    /// makes metal read as metal. The room is as bright as a clear sky over open
    /// ground in the player.
    pub fn mirror(&self, p: Vec3, d: Vec3, roughness: f32) -> f32 {
        // The room stands close around the model, so a flat face shows a
        // stretch of it and not one point.
        let d = (d * 2.5 + (p - self.middle) / self.radius.max(1e-9)).normalize();
        let blur = 0.06 + roughness * 0.75;
        let y = d.dot(self.up);
        let floor = 0.50 - 0.22 * step(-0.75 - blur, -0.12, y);
        let ceiling = 0.24 * step(-0.12, 0.10 + blur * 0.4, y) + 0.42 * step(0.1, 0.85 + blur * 0.3, y);
        // One side of the room is brighter, so upright faces differ too.
        let side = 1. + 0.28 * d.dot(self.right);
        // A large pale screen around the camera, so a face that looks straight at
        // the viewer does not mirror a dark room.
        let screen = 0.30 * step(0.2 - blur * 0.5, 1., d.dot(self.back));
        // Dark flags stand between the lamps, as around a product on a table.
        // Roughness averages them away, so only a polished face shows them.
        let flags =
            (libm::sinf(d.dot(self.right) * 11. + y * 3.) * 1.6).clamp(-1., 1.) * libm::expf(-60. * blur * blur);
        0.88 * ((floor + ceiling) * side + screen) * (1. + 0.55 * flags)
            + self.panels.iter().map(|p| p.light(d, blur)).sum::<f32>()
    }
}
fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
/// A rectangular lamp as the mirrored room shows it.
struct Panel {
    toward: Vec3,
    u: Vec3,
    v: Vec3,
    half: [f32; 2],
    power: f32,
}
impl Panel {
    /// `middle` is in camera axes: right, up and toward the viewer.
    fn new(middle: Vec3, half: [f32; 2], power: f32, turn: &impl Fn(Vec3) -> Vec3) -> Self {
        let n = middle.normalize();
        let u = Vec3::Y.cross(n).normalize();
        Self { toward: turn(n), u: turn(u), v: turn(n.cross(u)), half, power }
    }
    /// Its light toward `d`, blurred at its edges.
    fn light(&self, d: Vec3, blur: f32) -> f32 {
        let c = d.dot(self.toward);
        if c <= 0.05 {
            return 0.;
        }
        let side = |x: f32, h: f32| step(h + blur, h - blur, x.abs() / c) * h / (h + blur * 0.35);
        self.power * side(d.dot(self.u), self.half[0]) * side(d.dot(self.v), self.half[1]) * step(0.05, 0.3, c)
    }
}
