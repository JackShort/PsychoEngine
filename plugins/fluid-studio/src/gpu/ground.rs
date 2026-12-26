//! The light of a fire on the ground around it.
//!
//! A lamp that stands for a fire has to give the ground what the fire gives it.
//! That is less than one sees of the flames, since soot, smoke and the logs
//! are in the way. So it is summed from the cells of the gas: each sends its light
//! to points of rings around, and what lies between takes its share.
use crate::{
    doc::{Doc, Shape},
    mesh::{Field, Stand},
    volume::{CELLS, EDGE, Volume},
};
use glam::{IVec3, Quat, Vec3};
use half::f16;
use std::f32::consts::TAU;

/// Rays to each ring. The sum is then good to about a fiftieth.
const RAYS: usize = 2048;
/// Directions that are told apart, and the share of its light that gets past the
/// solids in one that counts. The others lie behind a wall, and a wall of the
/// game shades the lamp by itself.
const SIDES: usize = 16;
const OPEN: f32 = 0.25;
/// Steps of a ray in cells.
const STEP: f32 = 0.75;

/// A collider at a moment.
struct Solid<'a> {
    at: Vec3,
    back: Quat,
    reach: f32,
    what: What<'a>,
}
enum What<'a> {
    Shape(&'a Shape),
    /// With the distance in cells at which it begins, as the simulator makes thin
    /// walls about a cell thick.
    Model(Field, f32),
}
impl Solid<'_> {
    fn holds(&self, p: Vec3, cell: impl Fn(Vec3) -> IVec3) -> bool {
        let d = p - self.at;
        if d.length_squared() > self.reach * self.reach {
            return false;
        }
        match &self.what {
            What::Model(field, from) => field.get(cell(p).to_array()) < *from,
            What::Shape(shape) => {
                let q = self.back * d;
                let out = q.x.hypot(q.z);
                match **shape {
                    Shape::Sphere { .. } => true,
                    Shape::Box { size } => (q.abs() - Vec3::from(size) * 0.5).max_element() < 0.,
                    Shape::Capsule { radius, height } => (q - Vec3::Y * q.y.clamp(-height * 0.5, height * 0.5)).length() < radius,
                    Shape::Ring { radius, thick } => (out - radius).hypot(q.y) < thick,
                    Shape::Cone { radius, top, height } => q.y.abs() < height * 0.5 && out < radius + (top - radius) * (q.y / height + 0.5),
                    Shape::Model(_) => false,
                }
            }
        }
    }
}
fn solids<'a>(doc: &'a Doc, v: &Volume) -> Result<Vec<Solid<'a>>, String> {
    let origin = Vec3::from(v.origin);
    let of = |c: &'a crate::doc::Collider| {
        let (at, speed) = c.body.place(v.time);
        let turn = c.body.rotation();
        let what = match &c.body.shape {
            Shape::Model(m) => {
                let solid = m.solid.as_ref().ok_or("a model was not loaded")?;
                let stand = Stand { solid, time: v.time * m.pace, pace: m.pace, scale: Vec3::from(m.scale), turn, at: at - origin, speed, cell: v.cell };
                What::Model(Field::new(&stand, 3., false)?, if m.thick() < 2. * v.cell { 0.75 } else { 0. })
            }
            shape => What::Shape(shape),
        };
        Ok(Solid { at, back: turn.inverse(), reach: c.body.shape.reach() + v.cell, what })
    };
    doc.colliders.iter().map(of).collect()
}

/// What [`light`] finds. All of it is like the strength of a lamp: a white ground at
/// 1 m below a lamp of 1 gets 1.
pub struct Found {
    /// What the ground gets at each distance, and the share of the directions that
    /// this was taken from.
    pub rings: Vec<(Vec3, f32)>,
    /// What gets out of the gas to the sides, which is what a camera sees.
    pub sides: Vec3,
}
/// `glow` is what a metre of gas sends out, and `at` the middle of the rings.
pub fn light(doc: &Doc, v: &Volume, at: Vec3, rings: &[f32], glow: impl Fn([f32; 4]) -> Vec3 + Sync) -> Result<Found, String> {
    let floor = doc.ground.unwrap_or(at.y);
    let origin = Vec3::from(v.origin);
    let table = v.table();
    let index = |c: IVec3| {
        let l = c.rem_euclid(IVec3::splat(EDGE));
        table.get(c.div_euclid(IVec3::splat(EDGE)).to_array()).map(|b| b as usize * CELLS + (l.x + EDGE * (l.y + EDGE * l.z)) as usize)
    };
    // Between the middles of the cells it is blended, as in a picture.
    let gas = |p: Vec3| {
        let q = (p - origin) / v.cell - 0.5;
        let (c, f) = (q.floor(), q - q.floor());
        let mut out = [0.; 4];
        for k in 0..8 {
            let d = IVec3::new(k & 1, k >> 1 & 1, k >> 2);
            let w = Vec3::select(d.cmpeq(IVec3::ONE), f, 1. - f).element_product();
            if let Some(i) = index(c.as_ivec3() + d) {
                (0..4).for_each(|n| out[n] += w * v.gas[i][n].to_f32());
            }
        }
        out
    };
    // Rays start where light gets out of the gas: of thick fire that is a thin skin. A
    // twentieth of them starts wherever something glows, as light finds other ways
    // out than to the four sides that this looks at.
    let mut cells: Vec<(f64, u32)> = vec![];
    let mut all = 0f64;
    let sent: Vec<f32> = super::draw::sent(v, doc.look.density, &glow).into_iter().map(Vec3::element_sum).collect();
    let bright = |g: [f16; 4]| glow(g.map(f16::to_f32)).element_sum();
    let sums = [sent.iter().sum::<f32>(), v.gas.iter().map(|g| bright(*g)).sum()].map(|s| s.max(1e-20));
    let worth = |c: IVec3| index(c).map_or(0., |i| 0.95 * sent[i] / sums[0] + 0.05 * bright(v.gas[i]) / sums[1]);
    for b in (0..v.places.len()).filter(|b| v.most[*b][1] > 250. && v.most[*b][0] + v.most[*b][3] > 0.) {
        for i in b * CELLS..(b + 1) * CELLS {
            // Blended cells have some of what their neighbors have.
            let c = corner(v, i);
            let most = [IVec3::X, IVec3::Y, IVec3::Z].into_iter().flat_map(|d| [c + d, c - d]).map(worth).fold(worth(c), f32::max);
            if most > 0. {
                all += f64::from(most);
                cells.push((all, i as u32));
            }
        }
    }
    if cells.is_empty() {
        return Ok(Found { rings: vec![(Vec3::ZERO, 0.); rings.len()], sides: Vec3::ZERO });
    }
    let solids = solids(doc, v)?;
    let cell = |p: Vec3| ((p - origin) / v.cell).floor().as_ivec3();
    let edge = v.cell * EDGE as f32;
    let (low, high) = crate::volume::bounds(v.places.iter().copied()).map_or((Vec3::ZERO, Vec3::ZERO), |(low, size)| {
        let low = IVec3::from(low);
        (origin + low.as_vec3() * edge, origin + (low + IVec3::from(size)).as_vec3() * edge)
    });
    let (low, high) = solids.iter().fold((low, high), |(a, b), s| (a.min(s.at - s.reach), b.max(s.at + s.reach)));
    // How much of the light gets from one point to another past the gas, and
    // whether a solid lies between.
    let way = |from: Vec3, to: Vec3| {
        let ahead = (to - from).normalize();
        // Nothing lies beyond the box around it all.
        let ends = (0..3).map(|k| if ahead[k].abs() < 1e-6 { f32::MAX } else { ((if ahead[k] > 0. { high[k] } else { low[k] }) - from[k]) / ahead[k] });
        let ends = ends.fold(from.distance(to), f32::min);
        let steps = (ends / (v.cell * STEP)).ceil().max(1.);
        let (mut thick, mut open) = (0., true);
        for n in 0..steps as usize {
            let p = from + ahead * (ends * (n as f32 + 0.5) / steps);
            let g = gas(p);
            thick += g[0] + g[3];
            open = open && !solids.iter().any(|s| s.holds(p, cell));
        }
        ((-thick * doc.look.density * ends / steps).exp(), open)
    };
    // Numbers that lie evenly between 0 and 1 (Roberts 2018), so that the same
    // fire always gives the same lamp.
    let spread = |n: usize, by: f64| ((n as f64 + 0.5) * by).fract() as f32;
    // One of the points that send light, and the light, with nothing in its way.
    let source = |n: usize| {
        let pick = (n as f64 + 0.5) / RAYS as f64 * all;
        let k = cells.partition_point(|c| c.0 < pick).min(cells.len() - 1);
        let share = (cells[k].0 - if k > 0 { cells[k - 1].0 } else { 0. }) / all;
        let within = Vec3::new(spread(n, 0.8566748838545029), spread(n, 0.7338918566271260), spread(n, 0.6287067210378087));
        let from = origin + (corner(v, cells[k].1 as usize).as_vec3() + within) * v.cell;
        (from, glow(gas(from)) * (v.cell.powi(3) / (share * RAYS as f64) as f32))
    };
    let turn = |n: usize| spread(n, 0.5385972572236101);
    let side = |turn: f32| Vec3::new((turn * TAU).cos(), 0., (turn * TAU).sin());
    let ring = |far: f32| {
        // Past the gas alone, and past the solids too.
        let mut sides = [[Vec3::ZERO; 2]; SIDES];
        for n in 0..RAYS {
            let (from, light) = source(n);
            let to = Vec3::new(at.x, floor, at.z) + side(turn(n)) * far;
            let (up, square) = (from.y - floor, from.distance_squared(to));
            if up <= 0. || light == Vec3::ZERO {
                continue;
            }
            let (clear, open) = way(from, to);
            let gets = light * (clear * up / (square * square.sqrt()));
            let sum = &mut sides[(turn(n) * SIDES as f32) as usize % SIDES];
            sum[0] += gets;
            if open {
                sum[1] += gets;
            }
        }
        let open: Vec<_> = sides.iter().filter(|[gas, past]| past.element_sum() > OPEN * gas.element_sum()).collect();
        if open.is_empty() {
            return (sides.iter().map(|s| s[0]).sum(), 0.);
        }
        let share = open.len() as f32 / SIDES as f32;
        (open.iter().map(|s| s[1]).sum::<Vec3>() / share, share)
    };
    let sides = || (0..RAYS).map(|n| { let (from, light) = source(n); light * way(from, from + side(turn(n)) * 1e4).0 }).sum();
    std::thread::scope(|s| {
        let rings: Vec<_> = rings.iter().map(|r| s.spawn(|| ring(*r))).collect();
        let sides = sides();
        let rings = rings.into_iter().map(|r| r.join().map_err(|_| "the light on the ground could not be summed".to_owned()));
        Ok(Found { rings: rings.collect::<Result<_, _>>()?, sides })
    })
}
/// The place of a cell among all.
fn corner(v: &Volume, i: usize) -> IVec3 {
    let l = (i % CELLS) as i32;
    IVec3::from(v.places[i / CELLS]) * EDGE + IVec3::new(l % EDGE, l / EDGE % EDGE, l / (EDGE * EDGE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(soot: f32) -> Volume {
        let mut v = Volume { cell: 0.05, turns: [1., 0.], ..Volume::default() };
        // With air around it, as a fire has.
        let fire = |p: &[i32; 3]| (-1..1).contains(&p[0]) && (0..2).contains(&p[1]) && (-1..1).contains(&p[2]);
        v.places = (0..64).map(|n| [n % 4 - 2, n / 4 % 4 - 1, n / 16 - 2]).collect();
        v.gas = v.places.iter().flat_map(|p| [if fire(p) { [0., 1500., 0., soot] } else { [0.; 4] }.map(f16::from_f32); CELLS]).collect();
        v.bound();
        v
    }
    fn doc(rest: &str) -> Doc {
        crate::recipe::run(&format!("fluid({{ cell: 0.05 }})\nground()\nsource(\"fire\", sphere(0.2), {{ fuel: 1, heat: 1500 }})\nlook({{ density: 40 }})\n{rest}"), &Default::default()).unwrap().doc
    }
    fn on(rest: &str, soot: f32) -> Vec<(f32, f32)> {
        light(&doc(rest), &block(soot), Vec3::ZERO, &[8., 16.], |g| Vec3::X * g[3] * 40.).unwrap().rings.into_iter().map(|(l, share)| (l.x, share)).collect()
    }

    /// A cube of 0.8 m on the ground, against what a camera would see of it.
    #[test]
    fn the_ground_gets_the_light_of_a_fire_past_its_soot_and_the_solids() {
        let lamp = |far: f32| 0.4 / 0.4f32.hypot(far).powi(3);
        // So thin that all of it gets out, and so thick that only its sides shine:
        // those are 1 in brightness, and a square turned any way is 4/pi wide. The
        // cells are blended, which makes thick fire half a cell wider all around.
        for (soot, sends) in [(1e-3, 0.8f32.powi(3) * 0.04), (1., 0.85 * 0.825 * 4. / std::f32::consts::PI)] {
            for ((got, share), far) in on("", soot).into_iter().zip([8., 16.]) {
                let right = sends * lamp(far);
                println!("soot {soot}, {far} m: {got:.6}, {:+.1} %", (got / right - 1.) * 100.);
                assert!((got / right - 1.).abs() < 0.08 && share == 1.);
            }
        }
        let free = on("", 1e-3);
        let part = |rest: &str| on(rest, 1e-3).into_iter().zip(&free).map(|(a, b)| (a.0 / b.0, a.1)).collect::<Vec<_>>();
        // A sill hides the lower half from far away, a wall on one side leaves the others.
        let sill = part("collider(\"sill\", ring(1, 0.3))");
        println!("sill {sill:?}");
        assert!(sill.iter().all(|s| s.1 == 1. && (0.3..0.95).contains(&s.0)));
        let wall = part("collider(\"wall\", box(0.1, 4, 20).at(1, 2, 0))");
        println!("wall {wall:?}");
        assert!(wall.iter().all(|s| (0.4..0.8).contains(&s.1) && (s.0 - 1.).abs() < 0.2));
        let shut = part("collider(\"wall\", ring(1, 0.9))");
        assert!(shut.iter().all(|s| s.1 == 0. && (s.0 - 1.).abs() < 1e-3), "{shut:?}");
    }
}
