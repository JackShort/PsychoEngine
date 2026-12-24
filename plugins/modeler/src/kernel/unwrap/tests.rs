use super::*;
use crate::kernel::{Solid, eval, recipe};
use glam::DVec2;
use std::collections::BTreeMap;

fn model(text: &str) -> Model {
    let run = recipe::program(text, &serde_json::Map::new()).unwrap_or_else(|f| panic!("{f:?}"));
    eval::evaluate(&run.doc, &mut eval::Cache::default()).unwrap_or_else(|f| panic!("{f:?}")).0
}
fn whole(text: &str) -> (Model, Layout) {
    let m = model(text);
    let l = unwrap(&m, &|_| true, &[]).unwrap();
    (m, l)
}
fn double_area(t: &[[f32; 2]; 3]) -> f64 {
    let [a, b, c] = t.map(|p| DVec2::new(f64::from(p[0]), f64::from(p[1])));
    -(b - a).perp_dot(c - a)
}
/// Every texel centre of a 1024 image belongs to at most one triangle, charts
/// keep their distance, and every triangle keeps its winding.
fn sound(m: &Model, l: &Layout) {
    const N: usize = 1024;
    let mut owner = vec![(u32::MAX, u32::MAX); N * N];
    let mut chart_of: BTreeMap<(usize, u32), u32> = BTreeMap::new();
    let mut n = 0;
    for (i, list) in l.charts.iter().enumerate() {
        for c in list {
            c.triangles.iter().for_each(|&t| assert!(chart_of.insert((i, t), n).is_none(), "in two charts"));
            n += 1;
        }
    }
    for (i, uvs) in l.uvs.iter().enumerate().filter(|(i, _)| l.twin[*i] == *i) {
        assert_eq!(uvs.len(), m.parts[i].solid.triangles.len());
        for (t, uv) in uvs.iter().enumerate() {
            let Some(&chart) = chart_of.get(&(i, t as u32)) else { panic!("part {i} triangle {t} has no chart") };
            let area = double_area(uv);
            let solid = m.parts[i].solid.cross(t).length();
            assert!(area > -1e-9, "part {i} triangle {t} is mirrored: {area}");
            assert!(uv.iter().flatten().all(|x| (0. ..=1.).contains(x)));
            if solid < 1e-9 {
                continue;
            }
            let p = uv.map(|p| p.map(|x| f64::from(x) * N as f64));
            let lo = [0, 1].map(|k| p.iter().map(|q| q[k]).fold(f64::INFINITY, f64::min).floor().max(0.) as usize);
            let hi = [0, 1].map(|k| p.iter().map(|q| q[k]).fold(0., f64::max).ceil().min(N as f64) as usize);
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let q = [x as f64 + 0.5, y as f64 + 0.5];
                    let inside = (0..3).all(|k| {
                        let (a, b) = (p[k], p[(k + 1) % 3]);
                        let side = (b[0] - a[0]) * (q[1] - a[1]) - (b[1] - a[1]) * (q[0] - a[0]);
                        side < -1e-6 * ((b[0] - a[0]).hypot(b[1] - a[1]))
                    });
                    if inside {
                        let old = std::mem::replace(&mut owner[y * N + x], (chart, t as u32));
                        assert!(old.0 == u32::MAX, "texel {x},{y} belongs to {old:?} and to {:?}", (chart, t));
                    }
                }
            }
        }
    }
    for y in 0..N - 2 {
        for x in 0..N - 2 {
            let a = owner[y * N + x].0;
            for (dx, dy) in [(1, 0), (0, 1), (2, 0), (0, 2), (1, 1)] {
                let b = owner[(y + dy) * N + x + dx].0;
                assert!(a == u32::MAX || b == u32::MAX || a == b, "charts {a} and {b} touch at {x},{y}");
            }
        }
    }
}
/// Texels for a square metre of each triangle, against the average.
fn spread(s: &Solid, uvs: &Uvs) -> [f64; 2] {
    let list: Vec<f64> = uvs
        .iter()
        .enumerate()
        .filter(|(t, _)| s.cross(*t).length() > 1e-8)
        .map(|(t, uv)| double_area(uv) / s.cross(t).length())
        .collect();
    let mean = list.iter().sum::<f64>() / list.len() as f64;
    [list.iter().fold(f64::INFINITY, |a, &b| a.min(b)) / mean, list.iter().fold(0f64, |a, &b| a.max(b)) / mean]
}

#[test]
fn a_box_has_six_charts_and_a_cylinder_unrolls_in_one_piece() {
    let (m, l) = whole("part(\"a\", box(1, 2, 3))");
    sound(&m, &l);
    assert_eq!(l.charts[0].len(), 6);
    assert!(l.filled > 0.6, "{}", l.filled);
    let (m, l) = whole("part(\"a\", cylinder(0.5, 3))");
    sound(&m, &l);
    assert_eq!(l.charts[0].len(), 3);
    let [least, most] = spread(&m.parts[0].solid, &l.uvs[0]);
    assert!(least > 0.99 && most < 1.01, "{least} {most}");
}
#[test]
fn a_seam_lies_at_the_back() {
    let (m, l) = whole("part(\"a\", cylinder(0.5, 1))");
    let s = &m.parts[0].solid;
    let side = l.charts[0].iter().find(|c| s.surfaces[s.owner[c.triangles[0] as usize] as usize].name == "side").unwrap();
    // The two ends of the unrolled side touch the same upright line.
    let wide = side.uv.iter().flatten().fold(DVec2::ZERO, |m, &p| m.max(p));
    let along = if wide.x > wide.y { 0 } else { 1 };
    for (&t, uv) in side.triangles.iter().zip(&side.uv) {
        for (p, corner) in uv.iter().zip(s.corners(t as usize)) {
            if p[along] < 1e-6 {
                assert!(corner.z > 0.3, "{corner}");
            }
        }
    }
}
#[test]
fn bevels_stay_with_a_neighbour() {
    let (m, l) = whole("part(\"a\", box(1, 1, 1).bevel(\"all\", 0.05, { segments: 3 }))");
    sound(&m, &l);
    assert!(l.charts[0].len() <= 14, "{} charts", l.charts[0].len());
}
#[test]
fn difficult_shapes_never_overlap() {
    for text in [
        "part(\"a\", torus(0.5, 0.15))",
        "part(\"a\", sphere(0.5))",
        "part(\"a\", cylinder(0.5, 1, { top: 0 }))",
        "part(\"a\", sweep(0.02, helix(0.2, 0.08, 6)))",
        "part(\"a\", tube(0.3, 0.02, 0.05).bevel(\"all\", 0.004))",
        "part(\"a\", union(sphere(0.3), sphere(0.2).move([0.35, 0.1, 0]), capsule(0.1, 0.8)))",
        "part(\"a\", extrude(gear(18, 0.2, 0.03, { bore: 0.05 }), 0.04).bevel(\"top\", 0.002))",
        "part(\"a\", box(0.4, 0.1, 0.4).cut(cylinder(0.01, 1).grid([6, 1, 6], [0.05, 0, 0.05], { centered: true }), \"hole\").bevel(\"top\", 0.004))",
        "part(\"pole\", cylinder(0.02, 6))",
        "part(\"a\", extrude(polygon([[0, 0], [0.723, 0], [0.723, 0.096], [0.096, 0.096], [0.096, 0.479], [0, 0.479]]), 0.413)
  .add(box(0.825, 0.041, 0.502).turn(\"x\", 8.675).scale(0.878).move([0.069, 0.179, 0.173])).bevel(\"all\", 0.02, { segments: 4, fit: 0.05 }))",
    ] {
        let (m, l) = whole(text);
        sound(&m, &l);
        let [least, most] = spread(&m.parts[0].solid, &l.uvs[0]);
        println!("{text}: {} charts, {:.2} filled, {least:.2} to {most:.2}", l.charts[0].len(), l.filled);
        assert!(least > 0.2 && most < 3., "{text}: {least} to {most}");
    }
}
#[test]
fn no_triangle_stretches_far_more_one_way_than_the_other() {
    for shape in [
        "revolve([[0, 0], [0.473, 0], [0.264, 0.213], [0.328, 0.387], [0, 0.772]], { segments: 24 }).bend(\"x\", 96)",
        "cylinder(0.5, 1, { top: 0 }).bend(\"x\", 40)",
        "union(sphere(0.3), sphere(0.2).move([0.35, 0.1, 0]))",
    ] {
        let (m, l) = whole(&format!("part(\"a\", {shape})"));
        sound(&m, &l);
        let s = &m.parts[0].solid;
        let mut worst = 1f64;
        for (&t, uv) in l.charts[0].iter().flat_map(|c| c.triangles.iter().zip(&c.uv)) {
            let [a, b, c] = s.corners(t as usize);
            let x = (b - a).normalize();
            let (e1, e2) = (b - a, c - a);
            let (p, q) = (DVec2::new(e1.length(), 0.), DVec2::new(e2.dot(x), e2.dot(s.normal(t as usize).cross(x))));
            // The longest and the shortest that a line of one metre gets.
            let (mut lo, mut hi) = (f64::INFINITY, 0f64);
            for k in 0..180 {
                let way = DVec2::from_angle(f64::from(k).to_radians());
                let (v, u) = (way.y / q.y, (way.x - way.y / q.y * q.x) / p.x);
                let long = ((uv[1] - uv[0]) * u + (uv[2] - uv[0]) * v).length();
                (lo, hi) = (lo.min(long), hi.max(long));
            }
            worst = worst.max(hi / lo);
        }
        println!("{shape}: {} charts, {worst:.2}", l.charts[0].len());
        assert!(worst < 2.2 && l.charts[0].len() < 20, "{shape}: {} charts, {worst}", l.charts[0].len());
    }
}
#[test]
fn thousands_of_charts_still_fit_and_keep_apart() {
    let (m, l) = whole("part(\"a\", box(0.02, 0.03, 0.01).grid([30, 1, 30], [0.05, 0, 0.05], { centered: true }))");
    assert!(l.charts[0].len() > 5000, "{}", l.charts[0].len());
    sound(&m, &l);
    println!("{:.2} filled", l.filled);
    assert!(l.filled > 0.35);
}
#[test]
fn what_nobody_sees_gets_fewer_texels() {
    let m = model("part(\"a\", union(box(1, 0.05, 1), box(0.9, 0.02, 0.9).move([0, 0.037, 0])))");
    let s = &m.parts[0].solid;
    // The lower side of the upper board looks at the gap between the two.
    let low = (0..s.triangles.len()).map(|t| s.normal(t).y < -0.9 && s.corners(t)[0].y > 0.).collect::<Vec<_>>();
    assert!(low.contains(&true));
    let l = unwrap_with(&m, &|_| true, &[], std::slice::from_ref(&low), &|_, _| false, &|_, _| true, None, &mut Kept::default()).unwrap();
    sound(&m, &l);
    let density = |t: usize| double_area(&l.uvs[0][t]) / s.cross(t).length();
    let hidden = low.iter().position(|x| *x).unwrap();
    let top = (0..low.len()).find(|&t| s.normal(t).y > 0.9 && s.corners(t)[0].y > 0.04).unwrap();
    assert!((density(top) / density(hidden) - 16.).abs() < 0.5);
}
#[test]
fn a_small_image_keeps_as_much_room_between_charts_as_a_large_one() {
    // Small tiles, so that the room between them is most of the image.
    let m = model("part(\"a\", box(0.05, 0.02, 0.05).grid([9, 1, 9], [0.1, 0, 0.1]))");
    // Texels from the middle of each one that a chart covers to the nearest
    // of another chart.
    let room = |atlas: usize| {
        let l = unwrap_with(&m, &|_| true, &[], &[], &|_, _| false, &|_, _| true, Some(atlas as u64), &mut Kept::default()).unwrap();
        let mut boxes: Vec<[f64; 4]> = vec![];
        for c in &l.charts[0] {
            let of = |k: usize| c.triangles.iter().flat_map(|&t| l.uvs[0][t as usize]).map(move |p| f64::from(p[k]) * atlas as f64);
            boxes.push([of(0).fold(f64::INFINITY, f64::min), of(0).fold(0., f64::max), of(1).fold(f64::INFINITY, f64::min), of(1).fold(0., f64::max)]);
        }
        let mut least = f64::INFINITY;
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[..i] {
                let (x, y) = ((a[0] - b[1]).max(b[0] - a[1]), (a[2] - b[3]).max(b[2] - a[3]));
                least = least.min(x.max(y));
            }
        }
        least
    };
    let rooms = [256, 512, 1024].map(room);
    println!("{rooms:.2?}");
    assert!(rooms.iter().all(|r| *r >= 1.99), "{rooms:?}");
}
#[test]
fn equal_parts_share_charts_and_a_heavier_part_gets_more_texels() {
    let text = "const w = cylinder(0.125, 0.0625)
part(\"a\", w.move([0, 0.5, 0]), { joint: spin({ axis: \"y\", at: [0, 0.5, 0] }) })
part(\"b\", w.move([0, 1.5, 0]), { joint: spin({ axis: \"y\", at: [0, 1.5, 0] }) })
part(\"c\", box(0.1, 0.1, 0.1))";
    let m = model(text);
    let l = unwrap(&m, &|_| true, &[1., 1., 3.]).unwrap();
    assert_eq!(l.twin, [0, 0, 2]);
    assert_eq!(l.uvs[0], l.uvs[1]);
    let density = |i: usize| double_area(&l.uvs[i][0]) / m.parts[i].solid.cross(0).length();
    assert!((density(2) / density(0) - 9.).abs() < 0.1, "{}", density(2) / density(0));
    let again = unwrap(&m, &|_| true, &[1., 1., 3.]).unwrap();
    assert_eq!(l.uvs, again.uvs);
}
