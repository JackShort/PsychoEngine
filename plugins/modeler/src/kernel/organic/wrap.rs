//! One closed surface around a heap of triangles, whatever they are: parts
//! that cross each other, sheets with open edges, tiles over boards.
//!
//! The heap is grown by a gap and what lies outside of that is shrunk by the
//! same gap, as in Nooruddin and Turk, "Simplification and Repair of Polygonal
//! Models Using Volumetric Techniques" (2003). Whatever is narrower than twice
//! the gap closes, flat and convex places come back to where they were, and
//! with only the outer skin of the grown heap kept, all that lies inside is
//! gone. Both steps are distances on a sparse grid, so no triangle needs a
//! right side, and the skin is closed by the way it is made (Portaneri et al.,
//! "Alpha Wrapping with an Offset", 2022, wrap the same offset another way).
//!
//! Shrinking a sheet by what it grew leaves nothing. So what is thinner than
//! the grid can hold is found first and keeps a skin of its own.
use super::{
    apart,
    contour::Contour,
    field::{Distance, Scratch, Value},
    grid::Grid,
    quadric,
    web::Web,
};
use crate::kernel::{
    check::body::Body,
    finish::ray::Scene,
    solid::{Bounds, Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::BTreeMap;

pub struct Ask {
    /// Side of a grid cell in metres. Nothing finer shows.
    pub cell: f64,
    /// Openings up to twice as wide as this close, and at most two cells wider.
    pub gap: f64,
}
/// Points and counter-clockwise triangles of a closed surface.
pub type Skin = (Vec<DVec3>, Vec<[u32; 3]>);

/// Half as thick as a bar must be for a grid to find it wherever it runs, in
/// cells: a little more than half the diagonal of a square.
const THIN: f64 = 0.72;
/// How far off its sheet such a skin ends up, in cells. It is made further off,
/// where the grid can hold it.
const LEFT: f64 = 0.2;
/// How far before another body a room ends that it closes, in cells.
const BEFORE: f64 = 2.;
/// A loose skin shorter than this many cells is dust.
const DUST: f64 = 2.5;

/// None if nothing is left, which takes a heap smaller than a few cells.
/// `sheet` says which triangles may be thin on purpose. The others only fill.
/// `beside` are those of other bodies, which may close a room like a door does.
/// The room is then solid up to a little before them.
pub fn wrap(heap: &[[DVec3; 3]], sheet: impl Fn(usize) -> bool + Sync, beside: &[[DVec3; 3]], ask: &Ask) -> Option<Skin> {
    let bounds = Bounds::of(heap.iter().flatten().copied())?;
    let middle = bounds.center();
    // Near zero single precision goes further.
    let near: Vec<[glam::Vec3; 3]> = heap.par_iter().map(|t| t.map(|p| (p - middle).as_vec3())).collect();
    let bounds = Bounds { min: bounds.min - middle, max: bounds.max - middle };
    let wide = |b: Bounds, by: f64| Bounds { min: b.min - by, max: b.max + by };
    let skin = |near: &[[glam::Vec3; 3]], bounds: Bounds| {
        let grown = Grown { heap: Scene::new(near), by: ask.gap };
        let (points, triangles) = outer(contour(&grown, wide(bounds, ask.gap), ask.cell), 0.)?;
        Some(Body::new(&Solid { points, owner: vec![0; triangles.len()], triangles, surfaces: vec![Surface::new("skin", SurfaceKind::Flat)] }))
    };
    let rooms = Bounds::of(beside.iter().flatten().map(|p| *p - middle)).and_then(|b| {
        let others: Vec<[glam::Vec3; 3]> = beside.par_iter().map(|t| t.map(|p| (p - middle).as_vec3())).collect();
        let all = Bounds { min: b.min.min(bounds.min), max: b.max.max(bounds.max) };
        Some(Rooms { all: skin(&[&near[..], &others[..]].concat(), all)?, others: Scene::new(&others), off: BEFORE * ask.cell })
    });
    let shrunk = Shrunk { skin: skin(&near, bounds)?, rooms, by: ask.gap, thin: Scene::new(&[]), half: THIN * ask.cell };
    let thin: Vec<[glam::Vec3; 3]> = near.par_iter().enumerate().filter(|(t, c)| sheet(*t) && shrunk.loses(**c)).map(|(_, c)| *c).collect();
    let shrunk = Shrunk { thin: Scene::new(&thin), ..shrunk };
    let (mut points, triangles) = outer(contour(&shrunk, wide(bounds, shrunk.half), ask.cell), DUST * ask.cell)?;
    points.par_iter_mut().for_each(|p| *p = shrunk.settle(*p, LEFT * ask.cell) + middle);
    Some(apart::untie((points, triangles)))
}
fn contour(field: &dyn Distance, bounds: Bounds, cell: f64) -> Skin {
    Contour::new(field, &Grid::new(field, bounds, cell)).mesh()
}

/// Fewer triangles, quickly, with nothing but the shape to go by. The skin
/// stays as it is where that is not possible.
pub fn sparse((points, triangles): Skin, most: usize) -> Skin {
    if triangles.len() <= most {
        return (points, triangles);
    }
    match Web::new(points.clone(), triangles.clone()) {
        Some(mut web) => {
            quadric::simplify(&mut web, most);
            apart::untie(web.finish())
        }
        None => (points, triangles),
    }
}

/// Everything within a distance of the heap.
struct Grown {
    heap: Scene,
    by: f64,
}
impl Distance for Grown {
    fn at(&self, p: DVec3, _: &[u32], _: &mut Scratch) -> Value {
        let (d, triangle, q) = self.heap.closest(p.as_vec3(), f32::INFINITY, |_| true).unwrap_or((f32::INFINITY, 0, p.as_vec3()));
        Value { distance: f64::from(d) - self.by, normal: (p - q.as_dvec3()).normalize_or(DVec3::Y), item: 0, triangle }
    }
    fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        let d = f64::from(self.heap.closest(p.as_vec3(), (self.by + reach) as f32 * 1.001, |_| true)?.0);
        ((d - self.by).abs() <= reach * 1.001).then(|| items.to_vec())
    }
    fn everything(&self) -> Vec<u32> {
        vec![0]
    }
}
/// What a body and the others hold together, without the surroundings of the
/// others.
struct Rooms {
    all: Body,
    others: Scene,
    off: f64,
}
/// What stays further than a distance inside a skin, and all that is thin.
struct Shrunk {
    skin: Body,
    rooms: Option<Rooms>,
    by: f64,
    thin: Scene,
    half: f64,
}
impl Shrunk {
    fn body(&self, p: DVec3) -> Option<(f64, DVec3, u32)> {
        let within = |skin: &Body| {
            let n = skin.nearest(p, f64::INFINITY)?;
            let face = skin.normals[n.triangle as usize];
            let out = if n.signed.abs() < 1e-9 { face } else { ((p - n.point) / n.signed).normalize_or(face) };
            Some((n.signed + self.by, out, n.triangle))
        };
        let own = within(&self.skin)?;
        let room = self.rooms.as_ref().filter(|_| own.0 > 0.).and_then(|r| {
            let all = within(&r.all)?;
            let (d, t, q) = r.others.closest(p.as_vec3(), f32::INFINITY, |_| true)?;
            let before = r.off - f64::from(d);
            Some(if before > all.0 { (before, (q.as_dvec3() - p).normalize_or(DVec3::Y), t) } else { all })
        });
        Some(room.filter(|r| r.0 < own.0).unwrap_or(own))
    }
    /// Whether a triangle lies at the outside of something that the grid could
    /// miss. A wall is thick behind most of its places.
    fn loses(&self, [a, b, c]: [glam::Vec3; 3]) -> bool {
        let [a, b, c] = [a, b, c].map(|p| p.as_dvec3());
        let inward = -(b - a).cross(c - a).normalize_or_zero();
        let places = [[1., 1., 1.], [4., 1., 1.], [1., 4., 1.], [1., 1., 4.]].map(|w: [f64; 3]| (a * w[0] + b * w[1] + c * w[2]) / w.iter().sum::<f64>());
        let lost = |p: &&DVec3| {
            let outside = |p: DVec3| self.body(p).map_or(0., |b| b.0);
            // Deeper ones lie in a gap that closed.
            outside(**p) > -0.5 * self.half && (1..=4).any(|k| outside(**p + inward * (self.half * 0.5 * f64::from(k))) > 0.)
        };
        places.iter().filter(lost).count() >= 2
    }
    /// The skin of a sheet, back from where it was made to `off` over it.
    fn settle(&self, p: DVec3, off: f64) -> DVec3 {
        let Some((d, _, q)) = self.thin.closest(p.as_vec3(), 1.2 * self.half as f32, |_| true) else { return p };
        let q = q.as_dvec3();
        if f64::from(d) <= off || self.body(p).is_some_and(|b| b.0 < 0.2 * self.half) {
            return p;
        }
        q + (p - q) * (off / f64::from(d))
    }
}
impl Distance for Shrunk {
    fn at(&self, p: DVec3, _: &[u32], _: &mut Scratch) -> Value {
        let (distance, normal, triangle) = self.body(p).unwrap_or((f64::INFINITY, DVec3::Y, 0));
        let own = Value { distance, normal, item: 0, triangle };
        // A sheet counts only where it is nearer than the body.
        let most = (distance + self.half).max(0.) as f32;
        match self.thin.closest(p.as_vec3(), most, |_| true) {
            Some((d, triangle, q)) if f64::from(d) - self.half < distance => Value { distance: f64::from(d) - self.half, normal: (p - q.as_dvec3()).normalize_or(DVec3::Y), item: 1, triangle },
            _ => own,
        }
    }
    fn relevant(&self, p: DVec3, reach: f64, items: &[(u32, u32)]) -> Option<Vec<(u32, u32)>> {
        let d = self.at(p, &[], &mut Scratch::default()).distance;
        (d.abs() <= reach * 1.001).then(|| items.to_vec())
    }
    fn everything(&self) -> Vec<u32> {
        vec![0]
    }
}

/// The skins that can be reached from outside, without those of hollows and
/// of what is in them, and without any shorter than `least`.
fn outer((points, triangles): Skin, least: f64) -> Option<Skin> {
    struct Part {
        triangles: Vec<u32>,
        bounds: Bounds,
        volume: f64,
    }
    let mut root: Vec<u32> = (0..points.len() as u32).collect();
    fn find(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    for t in &triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2])] {
            let (a, b) = (find(&mut root, a), find(&mut root, b));
            root[a.max(b) as usize] = a.min(b);
        }
    }
    let mut parts: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (t, tri) in triangles.iter().enumerate() {
        parts.entry(find(&mut root, tri[0])).or_default().push(t as u32);
    }
    let corners = |t: u32| triangles[t as usize].map(|i| points[i as usize]);
    // A hollow faces inward, so its volume is less than nothing.
    let solid: Vec<Part> = parts
        .into_values()
        .filter_map(|triangles| {
            let bounds = Bounds::of(triangles.iter().flat_map(|&t| corners(t)))?;
            let volume = triangles.iter().map(|&t| { let [a, b, c] = corners(t).map(|p| p - bounds.min); a.dot(b.cross(c)) / 6. }).sum();
            Some(Part { triangles, bounds, volume })
        })
        .filter(|p| p.volume > 0. && p.bounds.size().length() >= least)
        .collect();
    let holds = |a: &Part, p: DVec3| {
        // Twice the turns of the surface around the point, by the solid angle
        // of each triangle (Van Oosterom and Strackee, 1983).
        let turns: f64 = a.triangles.iter().map(|&t| {
            let [a, b, c] = corners(t).map(|q| q - p);
            let (x, y, z) = (a.length(), b.length(), c.length());
            libm::atan2(a.dot(b.cross(c)), x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y)
        }).sum();
        turns > std::f64::consts::PI
    };
    let hidden = |i: usize| {
        let own = &solid[i];
        solid.iter().enumerate().any(|(k, a)| k != i && a.bounds.min.cmple(own.bounds.min).all() && a.bounds.max.cmpge(own.bounds.max).all() && holds(a, corners(own.triangles[0])[0]))
    };
    let mut kept: Vec<u32> = (0..solid.len()).into_par_iter().filter(|&i| !hidden(i)).collect::<Vec<_>>().into_iter().flat_map(|i| solid[i].triangles.iter().copied()).collect();
    kept.sort_unstable();
    let (mut new, mut out) = (vec![u32::MAX; points.len()], (vec![], vec![]));
    for t in kept {
        out.1.push(triangles[t as usize].map(|i| {
            if new[i as usize] == u32::MAX {
                new[i as usize] = out.0.len() as u32;
                out.0.push(points[i as usize]);
            }
            new[i as usize]
        }));
    }
    (!out.1.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::{check::body::Body, organic::tests::{ball, block}};

    fn heap(list: &[Solid]) -> Vec<[DVec3; 3]> {
        list.iter().flat_map(|s| s.triangles.iter().map(|t| t.map(|i| s.points[i as usize]))).collect()
    }
    fn body((points, triangles): Skin) -> Body {
        let out = Body::new(&Solid { points, owner: vec![0; triangles.len()], triangles, surfaces: vec![Surface::new("skin", SurfaceKind::Flat)] });
        assert!(out.closed);
        out
    }
    /// Every place of the surface, by how far it is from a box around zero.
    fn off(b: &Body, half: DVec3) -> f64 {
        let one = |p: &DVec3| {
            let q = p.abs() - half;
            (q.max(DVec3::ZERO).length() + q.max_element().min(0.)).abs()
        };
        b.points.iter().map(one).fold(0., f64::max)
    }

    #[test]
    fn a_box_comes_back_as_it_was_without_what_is_in_it() {
        let ask = Ask { cell: 0.05, gap: 0.08 };
        // The hollow has a ball in it.
        let mut inner = block([0.8; 3], [0.; 3]);
        inner.triangles.iter_mut().for_each(|t| t.swap(0, 1));
        let all = heap(&[block([1.; 3], [0.; 3]), inner, ball(0.1, [0.; 3])]);
        let b = body(wrap(&all, |_| true, &[], &ask).unwrap());
        assert_eq!(b.shells, 1);
        assert!(off(&b, DVec3::splat(0.5)) < 0.006, "{}", off(&b, DVec3::splat(0.5)));
    }
    #[test]
    fn gaps_close_up_to_a_width_and_wider_ones_stay() {
        let ask = Ask { cell: 0.03, gap: 0.05 };
        for (gap, shells) in [(0.08, 1), (0.17, 2)] {
            let x = 0.5 + gap / 2.;
            let b = body(wrap(&heap(&[block([1.; 3], [-x, 0., 0.]), block([1.; 3], [x, 0., 0.])]), |_| true, &[], &ask).unwrap());
            assert_eq!(b.shells, shells, "{gap}");
        }
    }
    #[test]
    fn a_sheet_stays_and_has_two_sides() {
        let ask = Ask { cell: 0.04, gap: 0.06 };
        for turn in [glam::DQuat::IDENTITY, glam::DQuat::from_euler(glam::EulerRot::XYZ, 0.4, 0.7, 0.3)] {
            let c = [[-0.5, 0., -0.5], [0.5, 0., -0.5], [0.5, 0., 0.5], [-0.5, 0., 0.5]].map(|p| turn * DVec3::from_array(p));
            let sheet = [[c[0], c[1], c[2]], [c[0], c[2], c[3]]];
            let b = body(wrap(&sheet, |_| true, &[], &ask).unwrap());
            assert_eq!(b.shells, 1);
            // Inside at its middle, and outside soon after.
            let at = |y: f64| b.nearest(turn * DVec3::new(0.1, y, 0.1), 9.).unwrap().signed;
            assert!(at(0.) < -0.002 && at(0.012) > 0. && at(-0.012) > 0.);
            assert!(wrap(&sheet, |_| false, &[], &ask).is_none());
        }
    }
    #[test]
    fn a_room_behind_a_door_is_solid_and_the_door_has_no_double() {
        let ask = Ask { cell: 0.04, gap: 0.04 };
        // A box with a room, open at +X, a lid in the opening and a bar that
        // stands out of the lid.
        let walls = [block([0.1, 1., 1.], [-0.45, 0., 0.]), block([1., 0.1, 1.], [0., 0.45, 0.]), block([1., 0.1, 1.], [0., -0.45, 0.]), block([1., 1., 0.1], [0., 0., 0.45]), block([1., 1., 0.1], [0., 0., -0.45])];
        let lid = heap(&[block([0.1, 0.8, 0.8], [0.45, 0., 0.]), block([0.6, 0.1, 0.1], [0.8, 0., 0.])]);
        let at = |beside: &[[DVec3; 3]], x: f64| body(wrap(&heap(&walls), |_| true, beside, &ask).unwrap()).nearest(DVec3::new(x, 0., 0.), 9.).unwrap().signed;
        assert!(at(&[], 0.) > 0.2);
        assert!(at(&lid, 0.) < -0.2 && at(&lid, 0.45) > 0. && at(&lid, 1.) > 0.3);
    }
    #[test]
    fn the_same_heap_gives_the_same_skin() {
        let all = heap(&[ball(0.5, [0.; 3]), block([1.; 3], [0.4, 0.2, 0.1])]);
        let ask = Ask { cell: 0.04, gap: 0.06 };
        assert_eq!(wrap(&all, |_| true, &[], &ask), wrap(&all, |_| true, &[], &ask));
    }
}
