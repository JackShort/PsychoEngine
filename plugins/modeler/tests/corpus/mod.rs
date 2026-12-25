//! Named shapes every bevel method must handle. Nothing here knows how a bevel
//! is made. Shapes are built from plain numbers and the cutting kernel, so the
//! list runs before `shapes` and `csg` exist.
#![allow(dead_code)]
pub mod draw;
pub mod measure;

use glam::{DAffine3, DVec2, DVec3};
use manifold_rust::{
    manifold::Manifold,
    types::{MeshGL64, OpType},
};
use pe_modeler::kernel::{
    doc::{EdgeQuery, EdgeRule},
    solid::{Solid, Surface, SurfaceKind, WELD},
};
use std::{collections::HashMap, f64::consts::TAU};

pub struct Shape {
    pub name: &'static str,
    pub solid: Solid,
    pub edges: EdgeQuery,
    /// A small and a large width. Both must work.
    pub widths: [f64; 2],
    /// A width that cannot fit. The answer is a valid mesh or a fault that
    /// names the largest width.
    pub too_wide: f64,
    /// Volume after the bevel where a formula exists: width, segments.
    pub exact: Option<fn(f64, u32) -> f64>,
    /// The tightest curved surface beside the edge. There the ideal section,
    /// which assumes flat faces, is off by up to width / (2 * radius).
    pub radius: f64,
}

pub fn word(w: &str) -> EdgeQuery {
    EdgeQuery::Word(w.into())
}
pub fn between(a: &str, b: &str) -> EdgeQuery {
    EdgeQuery::Rule(EdgeRule { between: Some([a.into(), b.into()]), ..EdgeRule::default() })
}
fn shape(name: &'static str, solid: Solid, edges: EdgeQuery, widths: [f64; 2], too_wide: f64) -> Shape {
    Shape { name, solid, edges, widths, too_wide, exact: None, radius: f64::INFINITY }
}

/// Area removed from a square corner by a round of `n` steps and width one.
fn nick(n: u32) -> f64 {
    // The square less the polygon inscribed in the quarter circle.
    1. - f64::from(n) * (TAU / 4. / f64::from(n)).sin() / 2.
}

pub fn all() -> Vec<Shape> {
    let mut out = vec![];
    // 1. A box.
    let size = DVec3::new(1., 0.6, 0.8);
    out.push(shape("box_all", cuboid(size), word("all"), [0.02, 0.2], 0.4));
    out.push(Shape {
        exact: Some(|w, n| {
            // Top loses a frame. Along a mitre the section shrinks towards the
            // corner, which removes the section's first moment twice per corner.
            let v = 1. * 0.6 * 0.8;
            let step = TAU / 4. / f64::from(n);
            // Sum over height slices of the exact inset rectangle.
            let mut lost = 0.;
            for k in 0..n {
                let (a, b) = (step * f64::from(k), step * f64::from(k + 1));
                let (y0, y1) = (w * a.sin(), w * b.sin());
                let (i0, i1) = (w * (1. - a.cos()), w * (1. - b.cos()));
                let area = |i: f64| (1. - 2. * i) * (0.8 - 2. * i);
                // Area is quadratic in height across a slice, so Simpson is exact.
                lost += (y1 - y0) * (0.8 - (area(i0) + 4. * area((i0 + i1) / 2.) + area(i1)) / 6.);
            }
            v - lost
        }),
        ..shape("box_top", cuboid(size), word("top"), [0.02, 0.35], 0.45)
    });
    out.push(Shape {
        exact: Some(|w, n| 1. * 0.6 * 0.8 - w * w * nick(n) * 1.),
        ..shape("box_one", cuboid(size), between("top", "front"), [0.02, 0.5], 0.9)
    });
    // 2. Round rims.
    out.push(shape("cylinder_rims", cylinder(0.4, 0.5, 32), word("all"), [0.015, 0.2], 0.3));
    let tube = subtract(&cylinder(0.4, 0.5, 48), &[(&cylinder(0.28, 0.7, 48), "bore")]);
    out.push(shape("tube_rims", tube, word("all"), [0.01, 0.05], 0.09));
    // 3. Plates with holes.
    let plate = cuboid(DVec3::new(1., 0.12, 1.));
    let hole = subtract(&plate, &[(&cylinder(0.25, 0.5, 40), "bore")]);
    out.push(shape("plate_hole", hole, word("bore"), [0.01, 0.05], 0.08));
    let wide = cuboid(DVec3::new(1.6, 0.1, 1.));
    let drills: Vec<Solid> = (0..40)
        .map(|i| {
            let (x, z) = (f64::from(i % 8), f64::from(i / 8));
            moved(&cylinder(0.05, 0.3, 20), DVec3::new(x * 0.19 - 0.665, 0., z * 0.19 - 0.38))
        })
        .collect();
    let tools: Vec<_> = drills.iter().map(|d| (d, "hole")).collect();
    out.push(shape("plate_forty_holes", subtract(&wide, &tools), word("all"), [0.004, 0.02], 0.06));
    // 4. Bores.
    let across = turned(&cylinder(0.2, 3., 40), DVec3::Z, 90.);
    let block = cuboid(DVec3::new(1., 0.7, 0.8));
    let drum = subtract(&cylinder(0.5, 0.9, 64), &[(&across, "bore")]);
    out.push(shape("bore_mouth", subtract(&block, &[(&across, "bore")]), word("bore"), [0.01, 0.1], 0.2));
    out.push(shape("bore_in_drum", drum, word("bore"), [0.01, 0.06], 0.3));
    let down = cylinder(0.27, 3., 48);
    let crossing = subtract(&block, &[(&down, "well"), (&across, "bore")]);
    out.push(shape("bores_crossing", crossing, between("well", "bore"), [0.008, 0.04], 0.3));
    let same = cylinder(0.2, 3., 40);
    let equal = subtract(&block, &[(&same, "well"), (&across, "bore")]);
    out.push(shape("bores_equal", equal, between("well", "bore"), [0.008, 0.03], 0.3));
    // 5. Convex and concave edges at one corner.
    let l = [[0., 0.], [1., 0.], [1., 0.4], [0.4, 0.4], [0.4, 1.], [0., 1.]];
    out.push(shape("l_block_all", extrude(&[&l], 0.5, Axis::Y), word("all"), [0.02, 0.12], 0.3));
    out.push(shape("l_block_top", extrude(&[&l], 0.5, Axis::Y), word("top"), [0.02, 0.15], 0.3));
    let one = between("top", "side.2");
    out.push(shape("l_block_one", extrude(&[&l], 0.5, Axis::Y), one, [0.02, 0.15], 0.6));
    let t = [[-0.6, 0.], [0.6, 0.], [0.6, 0.35], [0.2, 0.35], [0.2, 0.9], [-0.2, 0.9], [-0.2, 0.35], [-0.6, 0.35]];
    out.push(shape("t_block_all", extrude(&[&t], 0.4, Axis::Z), word("all"), [0.015, 0.1], 0.25));
    out.push(shape("t_block_inner", extrude(&[&t], 0.4, Axis::Z), word("concave"), [0.015, 0.2], 0.6));
    // 6. Joined shapes.
    let base = cuboid(DVec3::new(1., 0.3, 1.));
    let boss = join(&base, &moved(&named(cylinder(0.25, 0.5, 40), "boss"), DVec3::Y * 0.3));
    out.push(shape("boss_corner", boss, word("concave"), [0.02, 0.15], 0.4));
    let lean = turned(&named(cylinder(0.18, 1.2, 40), "pipe"), DVec3::Z, 45.);
    let lean = join(&base, &moved(&lean, DVec3::new(-0.3, 0.424, 0.)));
    out.push(shape("pipe_at_45", lean, word("concave"), [0.015, 0.08], 0.5));
    // 7. Sharp and blunt wedges.
    let (s, c) = 20f64.to_radians().sin_cos();
    let sharp = [[0., 0.], [1., 0.], [c, s]];
    out.push(shape("wedge_20", extrude(&[&sharp], 0.5, Axis::Z), word("all"), [0.004, 0.025], 0.2));
    out.push(shape("wedge_20_tip", extrude(&[&sharp], 0.5, Axis::Z), between("side.0", "side.2"), [0.01, 0.3], 1.2));
    let (s, c) = 80f64.to_radians().sin_cos();
    let blunt = [[-s, 0.], [-s, -0.4], [s, -0.4], [s, 0.], [0., c]];
    out.push(shape("wedge_160", extrude(&[&blunt], 0.5, Axis::Z), word("all"), [0.01, 0.12], 0.35));
    // 8. A pocket with rounded corners.
    let thick = cuboid(DVec3::new(1., 0.3, 0.8));
    let pocket = moved(&extrude(&[&rounded([0.6, 0.4], 0.1, 8)], 0.3, Axis::Y), DVec3::Y * 0.2);
    let pocketed = subtract(&thick, &[(&pocket, "pocket")]);
    out.push(shape("pocket_rim", pocketed.clone(), between("top", "pocket.side"), [0.01, 0.09], 0.25));
    out.push(shape("pocket_floor", pocketed.clone(), word("pocket.bottom"), [0.01, 0.08], 0.3));
    out.push(shape("pocket_both", pocketed, word("pocket"), [0.01, 0.045], 0.2));
    // 9. Slots.
    let trench = |w: f64, d: f64| moved(&cuboid(DVec3::new(w, d, 3.)), DVec3::Y * 0.15);
    let slot_a = trench(0.25, 0.3);
    let slot_b = turned(&trench(0.2, 0.3), DVec3::Y, 90.);
    let cross = subtract(&thick, &[(&slot_a, "a"), (&slot_b, "b")]);
    out.push(shape("slots_crossing", cross, word("all"), [0.01, 0.055], 0.3));
    let slot_c = turned(&trench(0.2, 0.18), DVec3::Y, 90.);
    let steps = subtract(&thick, &[(&slot_a, "a"), (&slot_c, "b")]);
    out.push(shape("slots_stepped", steps, word("all"), [0.008, 0.025], 0.3));
    let slot = moved(&extrude(&[&stadium(1., 0.12, 10)], 0.3, Axis::Y), DVec3::new(0.5, 0.2, 0.));
    let open = subtract(&thick, &[(&slot, "slot")]);
    out.push(shape("slot_through_side", open.clone(), word("all"), [0.01, 0.045], 0.3));
    out.push(shape("slot_floor", open.clone(), word("slot.bottom"), [0.01, 0.07], 0.3));
    out.push(shape("slot_rim", open, between("top", "slot.side"), [0.01, 0.09], 0.4));
    // 10. Outlines and a sphere.
    let hex: Vec<[f64; 2]> = ring(0.5, 6, 0.);
    let nut = subtract(&extrude(&[&hex], 0.35, Axis::Y), &[(&cylinder(0.26, 1., 36), "bore")]);
    out.push(shape("hex_nut", nut, word("all"), [0.01, 0.06], 0.2));
    out.push(shape("gear_top", extrude(&[&gear(14, 0.5, 0.11)], 0.2, Axis::Y), word("top"), [0.005, 0.02], 0.2));
    out.push(shape("gear_all", extrude(&[&gear(14, 0.5, 0.11)], 0.2, Axis::Y), word("all"), [0.004, 0.014], 0.2));
    let dome = keep_above(&sphere(0.5, 24, 48), 0.1);
    out.push(shape("sphere_cut", dome, word("all"), [0.015, 0.15], 0.6));
    // 11. A shape that already carries a round.
    let r = 0.15;
    let mut done = vec![[0., 0.], [1., 0.]];
    done.extend((0..=6).map(|i| {
        let (s, c) = (TAU / 24. * f64::from(i)).sin_cos();
        [1. - r + r * c, 0.7 - r + r * s]
    }));
    done.push([0., 0.7]);
    let mut done = extrude(&[&done], 0.5, Axis::Y);
    // The wall runs straight, round and straight again. Name the three apart.
    let round = done.surfaces.iter().position(|s| s.kind == SurfaceKind::Curved).unwrap();
    done.surfaces[round] = Surface::new("bevel", SurfaceKind::Bevel);
    let walls = [("right", DVec3::X), ("back", DVec3::NEG_Z)].map(|(n, d)| (done.surface(Surface::new(n, SurfaceKind::Flat)), d));
    for t in 0..done.triangles.len() {
        for (wall, d) in walls {
            if done.owner[t] == round as u32 && done.normal(t).dot(d) > 1. - 1e-9 {
                done.owner[t] = wall;
            }
        }
    }
    out.push(shape("again_top", done.clone(), word("top"), [0.01, 0.1], 0.5));
    let meets = EdgeQuery::Any(vec![between("top", "right"), between("top", "side.0")]);
    out.push(shape("again_part", done, meets, [0.01, 0.1], 0.5));
    // 12. Edges that crowd each other.
    let thin = cuboid(DVec3::new(1., 0.05, 0.8));
    out.push(shape("thin_plate", thin, word("all"), [0.005, 0.024], 0.05));
    let near = subtract(&plate, &[(&moved(&cylinder(0.2, 0.5, 40), DVec3::X * 0.28), "bore")]);
    out.push(shape("hole_near_side", near, word("all"), [0.004, 0.0095], 0.03));
    for (name, radius) in [("bores_crossing", 0.2), ("bores_equal", 0.2), ("bore_in_drum", 0.2), ("sphere_cut", 0.5)] {
        out.iter_mut().filter(|s| s.name == name).for_each(|s| s.radius = radius);
    }
    for s in &out {
        assert!(s.solid.closure().is_closed(), "{} is open before any bevel", s.name);
        assert!(s.solid.volume() > 0., "{} is inside out", s.name);
    }
    out
}
/// Awkward shapes for choosing edges at random. All edges of each are listed.
pub fn awkward() -> Vec<Shape> {
    let block = cuboid(DVec3::new(1., 0.7, 0.8));
    let mut out = vec![];
    let mut add = |name, solid: Solid, width: f64| {
        assert!(solid.closure().is_closed() && solid.volume() > 0., "{name} is not sound");
        out.push(Shape { radius: 0.1, ..shape(name, solid, word("all"), [width / 2., width], 1.) });
    };
    let drill = moved(&cylinder(0.2, 3., 32), DVec3::new(0.45, 0., 0.1));
    add("bore_through_corner", subtract(&block, &[(&drill, "bore")]), 0.01);
    let post = moved(&named(cylinder(0.2, 0.9, 32), "post"), DVec3::new(0.45, 0.3, 0.1));
    add("post_over_side", join(&block, &post), 0.01);
    let flush = moved(&named(cuboid(DVec3::new(0.4, 0.7, 0.4)), "block"), DVec3::new(0.6, 0., 0.2));
    add("flush_blocks", join(&block, &flush), 0.01);
    let spun = named(moved(&turned(&cuboid(DVec3::new(0.5, 0.5, 0.5)), DVec3::new(1., 0.4, 0.2).normalize(), 35.), DVec3::new(0.3, 0.3, 0.2)), "spun");
    add("tilted_blocks", join(&block, &spun), 0.008);
    add("tilted_cut", subtract(&block, &[(&spun, "cut")]), 0.008);
    let ball = named(moved(&sphere(0.3, 16, 32), DVec3::new(0.35, 0.3, 0.25)), "ball");
    add("ball_on_corner", join(&block, &ball), 0.008);
    add("ball_out_of_corner", subtract(&block, &[(&ball, "ball")]), 0.008);
    let mut spire = Solid::default();
    for i in 0..5 {
        spire.surface(Surface::new(if i == 4 { "base".into() } else { format!("side.{i}") }, SurfaceKind::Flat));
    }
    for p in [[-0.5, 0., 0.5], [0.5, 0., 0.5], [0.5, 0., -0.5], [-0.5, 0., -0.5], [0., 0.7, 0.]] {
        spire.point(DVec3::from_array(p));
    }
    spire.fan(&[3, 2, 1, 0], 4);
    for i in 0..4 {
        spire.triangle([i, (i + 1) % 4, 4], i);
    }
    add("pyramid", spire.clone(), 0.02);
    let mut skew = spire;
    skew.points[4] = DVec3::new(0.2, 0.7, 0.1);
    add("skewed_pyramid", skew, 0.02);
    // One free surface whose edges come from the angle between its faces.
    let mut free = extrude(&[&[[0., 0.], [1., 0.], [1., 0.4], [0.4, 0.4], [0.4, 1.], [0., 1.]]], 0.5, Axis::Y);
    free.owner.fill(0);
    free.surfaces.truncate(1);
    free.surfaces[0] = Surface::new("body", SurfaceKind::Free);
    add("free_l_block", free, 0.02);
    let stair = [[0., 0.], [0.9, 0.], [0.9, 0.2], [0.6, 0.2], [0.6, 0.4], [0.3, 0.4], [0.3, 0.6], [0., 0.6]];
    add("stairs", extrude(&[&stair], 0.5, Axis::Z), 0.02);
    out
}
pub fn find(name: &str) -> Shape {
    all().into_iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no shape is named {name}"))
}

// Building blocks, centred on the origin.

pub fn cuboid(size: DVec3) -> Solid {
    let h = size / 2.;
    let outline = [[-h.x, -h.z], [h.x, -h.z], [h.x, h.z], [-h.x, h.z]];
    let mut s = extrude(&[&outline], size.y, Axis::Y);
    for (from, to) in [("side.0", "back"), ("side.1", "right"), ("side.2", "front"), ("side.3", "left")] {
        s.surfaces.iter_mut().filter(|s| s.name == from).for_each(|s| s.name = to.into());
    }
    s
}
pub fn cylinder(radius: f64, height: f64, n: u32) -> Solid {
    extrude(&[&ring(radius, n, 0.5)], height, Axis::Y)
}
pub fn ring(radius: f64, n: u32, turn: f64) -> Vec<[f64; 2]> {
    (0..n)
        .map(|i| (f64::from(i) + turn) * TAU / f64::from(n))
        .map(|a| [radius * a.cos(), radius * a.sin()])
        .collect()
}
pub fn rounded(size: [f64; 2], r: f64, n: u32) -> Vec<[f64; 2]> {
    let (x, y) = (size[0] / 2. - r, size[1] / 2. - r);
    let mut out = vec![];
    for (q, [sx, sy]) in [[1., 1.], [-1., 1.], [-1., -1.], [1., -1.]].into_iter().enumerate() {
        for i in 0..=n {
            let a = TAU / 4. * (q as f64 + f64::from(i) / f64::from(n));
            out.push([sx * x + r * a.cos(), sy * y + r * a.sin()]);
        }
    }
    out
}
pub fn stadium(length: f64, r: f64, n: u32) -> Vec<[f64; 2]> {
    let mut out = vec![];
    for (side, start) in [(1., -TAU / 4.), (-1., TAU / 4.)] {
        for i in 0..=n {
            let a = start + TAU / 2. * f64::from(i) / f64::from(n);
            out.push([side * (length / 2. - r) + r * a.cos(), r * a.sin()]);
        }
    }
    out
}
pub fn gear(teeth: u32, radius: f64, depth: f64) -> Vec<[f64; 2]> {
    let mut out = vec![];
    for i in 0..teeth {
        for (at, r) in [(0.25, radius - depth), (0.37, radius), (0.63, radius), (0.75, radius - depth)] {
            let a = (f64::from(i) + at) * TAU / f64::from(teeth);
            out.push([r * a.cos(), r * a.sin()]);
        }
    }
    out
}
pub enum Axis {
    Y,
    Z,
}
/// Outlines turn counter-clockwise in a plane whose normal is the axis. The
/// first is the outer one. Walls split into `side.0`, `side.1`... at corners
/// sharper than 30 degrees, as recipes do.
pub fn extrude(outlines: &[&[[f64; 2]]], height: f64, axis: Axis) -> Solid {
    let mut s = Solid::default();
    let top = s.surface(Surface::new("top", SurfaceKind::Flat));
    let bottom = s.surface(Surface::new("bottom", SurfaceKind::Flat));
    let flat: Vec<f64> = outlines.iter().flat_map(|o| o.iter().flatten()).copied().collect();
    let place = |x: f64, y: f64, h: f64| match axis {
        // With +Y towards the viewer, x runs right and -z runs up.
        Axis::Y => DVec3::new(x, h, -y),
        Axis::Z => DVec3::new(x, y, h),
    };
    let n = flat.len() as u32 / 2;
    for h in [-height / 2., height / 2.] {
        flat.chunks(2).for_each(|p| {
            s.point(place(p[0], p[1], h));
        });
    }
    let mut holes = vec![];
    let mut at = 0;
    for o in outlines {
        if at > 0 {
            holes.push(at);
        }
        at += o.len();
    }
    let p = |i: u32| DVec2::new(flat[i as usize * 2], flat[i as usize * 2 + 1]);
    for t in earcutr::earcut(&flat, &holes, 2).unwrap().chunks(3) {
        let [a, b, c] = [t[0] as u32, t[1] as u32, t[2] as u32];
        let turn = (p(b) - p(a)).perp_dot(p(c) - p(a));
        if turn.abs() < 1e-14 {
            continue;
        }
        let [a, b, c] = if turn > 0. { [a, b, c] } else { [a, c, b] };
        s.triangle([a + n, b + n, c + n], top);
        s.triangle([a, c, b], bottom);
    }
    let (mut first, mut count) = (0u32, 0);
    let total: usize = outlines.iter().map(|o| corners(o).len()).sum();
    for o in outlines {
        let m = o.len() as u32;
        let sharp = corners(o);
        let start = sharp.first().copied().unwrap_or(0);
        let mut side = u32::MAX;
        for step in 0..m {
            let i = (start + step) % m;
            if step == 0 || sharp.contains(&i) {
                let name = if total == 0 { "side".into() } else { format!("side.{count}") };
                side = s.surface(Surface::new(name, SurfaceKind::Flat));
                count += 1;
            }
            let next_sharp = sharp.contains(&((i + 1) % m));
            if !next_sharp || sharp.is_empty() {
                s.surfaces[side as usize].kind = SurfaceKind::Curved;
            }
            let j = (i + 1) % m;
            s.fan(&[first + i, first + j, first + j + n, first + i + n], side);
        }
        first += m;
    }
    s
}
/// Corners sharper than 30 degrees. A straight run of one edge between two of
/// them is a flat wall.
fn corners(o: &[[f64; 2]]) -> Vec<u32> {
    let n = o.len();
    let p = |i: usize| DVec2::from_array(o[i % n]);
    (0..n)
        .filter(|&i| {
            let (a, b) = (p(i) - p(i + n - 1), p(i + 1) - p(i));
            a.perp_dot(b).atan2(a.dot(b)).abs() > 30f64.to_radians()
        })
        .map(|i| i as u32)
        .collect()
}
pub fn sphere(radius: f64, rows: u32, columns: u32) -> Solid {
    let mut s = Solid::default();
    let side = s.surface(Surface::new("side", SurfaceKind::Curved));
    let south = s.point(DVec3::Y * -radius);
    for i in 1..rows {
        let a = TAU / 2. * f64::from(i) / f64::from(rows);
        for j in 0..columns {
            let b = TAU * f64::from(j) / f64::from(columns);
            s.point(DVec3::new(a.sin() * b.cos(), -a.cos(), -a.sin() * b.sin()) * radius);
        }
    }
    let north = s.point(DVec3::Y * radius);
    let at = |i: u32, j: u32| 1 + (i - 1) * columns + j % columns;
    for j in 0..columns {
        s.triangle([south, at(1, j + 1), at(1, j)], side);
        s.triangle([north, at(rows - 1, j), at(rows - 1, j + 1)], side);
        for i in 1..rows - 1 {
            s.fan(&[at(i, j), at(i, j + 1), at(i + 1, j + 1), at(i + 1, j)], side);
        }
    }
    s
}
pub fn moved(s: &Solid, by: DVec3) -> Solid {
    let mut s = s.clone();
    s.transform(DAffine3::from_translation(by));
    s
}
pub fn turned(s: &Solid, axis: DVec3, degrees: f64) -> Solid {
    let mut s = s.clone();
    s.transform(DAffine3::from_axis_angle(axis, degrees.to_radians()));
    s
}
pub fn named(mut s: Solid, label: &str) -> Solid {
    for x in &mut s.surfaces {
        x.name = format!("{label}.{}", x.name);
    }
    s
}

// Cuts.

pub fn subtract(from: &Solid, tools: &[(&Solid, &str)]) -> Solid {
    let tools: Vec<Solid> = tools.iter().map(|(t, l)| named((*t).clone(), l)).collect();
    let mut items = vec![from];
    items.extend(&tools);
    boolean(&items, OpType::Subtract)
}
pub fn join(a: &Solid, b: &Solid) -> Solid {
    boolean(&[a, b], OpType::Add)
}
/// The part above a height, with a face named `cut` under it.
pub fn keep_above(s: &Solid, y: f64) -> Solid {
    let mut half = named(moved(&cuboid(DVec3::splat(20.)), DVec3::Y * (10. + y)), "keep");
    half.surfaces.iter_mut().filter(|s| s.name == "keep.bottom").for_each(|s| s.name = "cut".into());
    boolean(&[s, &half], OpType::Intersect)
}
fn boolean(items: &[&Solid], op: OpType) -> Solid {
    // Every flat face gets its own number, so that the kernel may tidy inside
    // a face but never across the facets of a curved surface.
    let mut surfaces: Vec<Surface> = vec![];
    let mut faces: Vec<u32> = vec![];
    let mut solids = vec![];
    for item in items {
        let face = facets(item);
        let base = faces.len() as u64;
        let count = face.iter().max().map_or(0, |m| m + 1) as usize;
        faces.resize(faces.len() + count, 0);
        for (t, &f) in face.iter().enumerate() {
            faces[base as usize + f as usize] = item.owner[t] + surfaces.len() as u32;
        }
        surfaces.extend_from_slice(&item.surfaces);
        solids.push(Manifold::from_mesh_gl64(&MeshGL64 {
            num_prop: 3,
            vert_properties: item.points.iter().flat_map(|p| p.to_array()).collect(),
            tri_verts: item.triangles.iter().flatten().map(|&i| u64::from(i)).collect(),
            face_id: face.iter().map(|&f| base + u64::from(f)).collect(),
            ..MeshGL64::default()
        }));
    }
    let done = Manifold::batch_boolean(&solids, op).get_mesh_gl64(-1);
    let mut out = Solid { surfaces, ..Solid::default() };
    let stride = done.num_prop as usize;
    out.points = done.vert_properties.chunks(stride).map(|p| DVec3::new(p[0], p[1], p[2])).collect();
    for (t, f) in done.tri_verts.chunks(3).zip(&done.face_id) {
        out.triangle([t[0] as u32, t[1] as u32, t[2] as u32], faces[*f as usize]);
    }
    out.weld(WELD);
    out
}
fn facets(s: &Solid) -> Vec<u32> {
    let edges = s.directed();
    let mut face = vec![u32::MAX; s.triangles.len()];
    let mut next = 0;
    let twins: HashMap<(u32, u32), u32> = edges;
    for seed in 0..face.len() {
        if face[seed] != u32::MAX {
            continue;
        }
        face[seed] = next;
        let mut stack = vec![seed];
        while let Some(t) = stack.pop() {
            let c = s.triangles[t];
            for k in 0..3 {
                let Some(&o) = twins.get(&(c[(k + 1) % 3], c[k])) else { continue };
                let o = o as usize;
                if face[o] == u32::MAX && s.owner[o] == s.owner[seed] && s.normal(o).dot(s.normal(seed)) > 1. - 1e-12 {
                    face[o] = next;
                    stack.push(o);
                }
            }
        }
        next += 1;
    }
    face
}
