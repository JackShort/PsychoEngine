use super::*;
use crate::kernel::mesh::{Set, UvSet};
use glam::{Mat2, Vec4};

/// A net of n by n cells over the unit square, with the UVs on top.
fn net(n: usize, place: impl Fn(f32, f32) -> (Vec3, Vec3), uv: impl Fn(f32, f32) -> Vec2) -> Mesh {
    let mut out = Mesh { uvs: vec![UvSet { name: "uv".into(), at: vec![] }], ..Mesh::default() };
    for j in 0..=n {
        for i in 0..=n {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            let (p, normal) = place(u, v);
            out.positions.push(p);
            out.normals.push(normal.normalize());
            out.uvs[0].at.push(uv(u, v));
            if i < n && j < n {
                let a = (j * (n + 1) + i) as u32;
                let b = a + n as u32 + 1;
                out.triangles.extend([[a, b, a + 1], [a + 1, b, b + 1]]);
            }
        }
    }
    out.make_tangents().unwrap();
    out
}
fn straight(u: f32, v: f32) -> Vec2 {
    Vec2::new(u, v)
}
fn plane(uv: impl Fn(f32, f32) -> Vec2) -> Mesh {
    net(4, |u, v| (Vec3::new(u - 0.5, 0., v - 0.5), Vec3::Y), uv)
}
/// A slice of a ball of radius 1 whose top is `HIGH` over the plane.
const HIGH: f32 = 0.1;
fn cap(u: f32, v: f32) -> (Vec3, Vec3) {
    let (x, z) = (u - 0.5, v - 0.5);
    let y = (1. - x * x - z * z).sqrt();
    (Vec3::new(x, y - 1. + HIGH, z), Vec3::new(x, y, z))
}
fn ask(size: usize, maps: &[Map]) -> Ask {
    Ask { size, maps: maps.to_vec(), ..Ask::default() }
}
fn plain(mesh: &Mesh) -> Source<'_> {
    Source { mesh, paint: None, kin: None }
}
/// The normal that the player makes from the map at a place of the cheap mesh.
fn seen(low: &Mesh, map: &Picture, t: usize, at: [f32; 2]) -> Vec3 {
    let low = target(low, None).unwrap();
    let uv: Vec2 = (0..3).map(|k| low.uvs[0].at[low.triangles[t][k] as usize] * [1. - at[0] - at[1], at[0], at[1]][k]).sum();
    let p = uv * map.size as f32 - 0.5;
    let (q, f) = (p.floor(), p - p.floor());
    let mut raw = Vec4::ZERO;
    for (dx, dy, w) in [(0., 0., (1. - f.x) * (1. - f.y)), (1., 0., f.x * (1. - f.y)), (0., 1., (1. - f.x) * f.y), (1., 1., f.x * f.y)] {
        let on = |x: f32| x.clamp(0., map.size as f32 - 1.) as usize;
        raw += Vec4::from_array(map.at(on(q.x + dx), on(q.y + dy))) * w;
    }
    let d = ((raw * 255. - 128.) / 127.).truncate().truncate();
    let [n, along, up] = frame(&low, t, at);
    (n * (1. - d.length_squared()).max(0.035).sqrt() + along * d.x + up * d.y).normalize()
}
/// The largest angle in degrees between what the map shows and the truth, on
/// places well inside each triangle.
fn off(low: &Mesh, map: &Picture, truth: impl Fn(Vec3) -> Vec3) -> f32 {
    let mut most = 0f32;
    for (t, tri) in low.triangles.iter().enumerate() {
        for at in [[0.33, 0.33], [0.1, 0.1], [0.8, 0.1], [0.1, 0.8], [0.45, 0.45]] {
            let p: Vec3 = (0..3).map(|k| low.positions[tri[k] as usize] * [1. - at[0] - at[1], at[0], at[1]][k]).sum();
            most = most.max(seen(low, map, t, at).angle_between(truth(p).normalize()).to_degrees());
        }
    }
    most
}

#[test]
fn a_ball_over_a_plane_gives_the_height_and_the_normals_of_the_formula() {
    let (low, high) = (plane(straight), net(300, cap, straight));
    let baked = bake(&low, &[plain(&high)], &ask(256, &[Map::Normal, Map::Height, Map::ObjectNormal, Map::Position, Map::Curvature])).unwrap();
    let height = &baked.maps[&Map::Height];
    let [lo, hi] = height.range.unwrap();
    let bend = &baked.maps[&Map::Curvature];
    for y in 0..256 {
        for x in 0..256 {
            let (u, v) = ((x as f32 + 0.5) / 256., (y as f32 + 0.5) / 256.);
            let (p, n) = cap(u, v);
            let h = lo + height.at(x, y)[0] * (hi - lo);
            assert!((h - p.y).abs() < (hi - lo) / 255., "{x} {y}: {h} for {}", p.y);
            // V runs along +Z, so up the image is -Z.
            for (map, want) in [(Map::Normal, [n.x, -n.z, n.y]), (Map::ObjectNormal, n.to_array())] {
                let got = baked.maps[&map].at(x, y);
                for k in 0..3 {
                    let got = (got[k] * 255. - 128.) / 127.;
                    assert!((got - want[k]).abs() < 1. / 127., "{map:?} {x} {y}: {got} for {}", want[k]);
                }
            }
            if (8..248).contains(&x) && (8..248).contains(&y) {
                let [a, b] = bend.range.unwrap();
                let k = a + bend.at(x, y)[0] * (b - a);
                assert!((k - 1.).abs() < 0.05, "a ball of one metre bends by {k}");
            }
        }
    }
    assert_eq!((baked.report.missed, baked.report.back, baked.report.shared, baked.report.beyond), (0., 0., 0., 0.));
    assert!((baked.report.filled - 1.).abs() < 1e-6 && (baked.report.texel - 1. / 256.).abs() < 1e-5);
}

/// A hilly sheet.
fn hills(u: f32, v: f32) -> (Vec3, Vec3) {
    let (a, b) = (u * 9., v * 7.);
    let p = Vec3::new(u, 0.06 * a.sin() * b.cos(), v);
    (p, Vec3::new(-0.54 * a.cos() * b.cos(), 1., 0.42 * a.sin() * b.sin()))
}
#[test]
fn a_mesh_baked_onto_itself_is_flat_and_keeps_its_colours() {
    let mesh = net(24, hills, |u, v| Vec2::new(0.1 + u * 0.8, 0.1 + v * 0.8));
    let color = |uv: Vec2| Vec3::new(uv.x, uv.y, 0.3);
    let paint = |t: usize, at: [f32; 2], _: f32| {
        let uv: Vec2 = (0..3).map(|k| mesh.uvs[0].at[mesh.triangles[t][k] as usize] * [1. - at[0] - at[1], at[0], at[1]][k]).sum();
        Look { color: color(uv), rough: uv.x, ..Look::default() }
    };
    let maps = [Map::Normal, Map::BentNormal, Map::Ao, Map::Albedo, Map::Roughness, Map::Height];
    let baked = bake(&mesh, &[Source { mesh: &mesh, paint: Some(&paint), kin: None }], &ask(128, &maps)).unwrap();
    // The place in the image and the same place from above.
    for y in 14..114 {
        for x in 14..114 {
            let n = baked.maps[&Map::Normal].at(x, y).map(|v| (v * 255.).round() as i32);
            assert!((n[0] - 128).abs() <= 1 && (n[1] - 128).abs() <= 1 && n[2] == 255, "{x} {y}: {n:?}");
            let uv = Vec2::new((x as f32 + 0.5) / 128., (y as f32 + 0.5) / 128.);
            let c = baked.maps[&Map::Albedo].at(x, y);
            assert!((c[0] * c[0] - uv.x).abs() < 0.01 && (c[1] * c[1] - uv.y).abs() < 0.01, "{c:?} for {uv}");
            assert!((baked.maps[&Map::Roughness].at(x, y)[0] - uv.x).abs() < 0.01);
        }
    }
    // The empty rim holds what lies beside it, not black.
    assert!(baked.maps[&Map::Albedo].at(2, 64)[2] > 0.5);
    // Valleys see less of the sky than hills, and no more than all of it.
    let ao = &baked.maps[&Map::Ao];
    let at = |u: f32, v: f32| ao.at(((0.1 + u * 0.8) * 128.) as usize, ((0.1 + v * 0.8) * 128.) as usize)[0];
    let (hill, valley) = (at(0.1745, 0.02), at(0.5236, 0.02));
    assert!(hill > 0.97 && valley < hill - 0.03, "{hill} {valley}");
}

#[test]
fn turned_and_mirrored_uvs_show_the_same_light() {
    let truth = |p: Vec3| cap(p.x + 0.5, p.z + 0.5).1;
    let high = net(200, cap, straight);
    let turn = |angle: f32| move |u: f32, v: f32| Mat2::from_angle(angle) * Vec2::new(u - 0.5, v - 0.5) * 0.65 + 0.5;
    let mirror = |u: f32, v: f32| Vec2::new(1. - u, v) * 0.9 + 0.05;
    for (name, low) in [("straight", plane(straight)), ("turned", plane(turn(0.6))), ("upside down", plane(turn(3.))), ("mirrored", plane(mirror))] {
        let baked = bake(&low, &[plain(&high)], &ask(256, &[Map::Normal])).unwrap();
        let most = off(&low, &baked.maps[&Map::Normal], truth);
        assert!(most < 0.6, "{name}: {most} degrees");
    }
    // The left half folded over onto the right one shows two places.
    let half = |from: f32, way: f32| {
        net(4, move |u, v| (Vec3::new(from + u * 0.5, 0., v - 0.5), Vec3::Y), move |u, v| Vec2::new(if way > 0. { u } else { 1. - u }, v) * 0.9 + 0.05)
    };
    let mut fold = half(0., 1.);
    fold.append(&half(-0.5, -1.));
    let baked = bake(&fold, &[plain(&high)], &ask(128, &[Map::Normal])).unwrap();
    assert!(baked.report.shared > 0.9, "{:?}", baked.report);
    assert!(off(&fold, &baked.maps[&Map::Normal], truth) < 0.8, "both halves are alike, so both are right");
}

/// A tube of `sides` around Y, one metre wide and high, its UVs unrolled.
fn tube(sides: usize, rows: usize) -> Mesh {
    let at = |u: f32, v: f32| {
        let a = u * std::f32::consts::TAU;
        let n = Vec3::new(a.cos(), 0., a.sin());
        ((n * 0.5).with_y(0.5 - v), n)
    };
    let mut out = net(sides.max(rows), |u, v| at((u * sides as f32).round() / sides as f32, (v * rows as f32).round() / rows as f32), |u, v| Vec2::new((u * sides as f32).round() / sides as f32, (v * rows as f32).round() / rows as f32) * 0.9 + 0.05);
    out.triangles.retain(|t| {
        let [a, b, c] = t.map(|i| out.positions[i as usize]);
        (b - a).cross(c - a).length() > 1e-9
    });
    // Turned so that it faces out.
    let [a, b, c] = out.corners(0).map(|p| p.as_vec3());
    if (b - a).cross(c - a).dot(a.with_y(0.)) < 0. {
        out.triangles.iter_mut().for_each(|t| t.swap(1, 2));
    }
    out.compact();
    out.make_tangents().unwrap();
    out
}
#[test]
fn a_seam_on_a_round_side_leaves_no_line() {
    let (low, high) = (tube(12, 1), tube(256, 1));
    let round = |p: Vec3| p.with_y(0.);
    let baked = bake(&low, &[plain(&high)], &ask(256, &[Map::Normal])).unwrap();
    let map = &baked.maps[&Map::Normal];
    let most = off(&low, map, round);
    assert!(most < 1., "{most} degrees");
    // Just left and just right of the seam, where filtering reads the rim.
    let mut ends = vec![];
    for (t, tri) in low.triangles.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (tri[k] as usize, tri[(k + 1) % 3] as usize);
            let on = |i: usize| low.positions[i].z.abs() < 1e-5 && low.positions[i].x > 0.;
            if on(a) && on(b) {
                let mut w = [0.002; 3];
                (w[k], w[(k + 1) % 3]) = (0.499, 0.499);
                ends.push(seen(&low, map, t, [w[1], w[2]]));
            }
        }
    }
    assert_eq!(ends.len(), 2);
    assert!(ends[0].angle_between(ends[1]).to_degrees() < 1., "{ends:?}");
}

/// A cube with a place of its own for each side, and the same with round
/// edges.
fn cube(split: bool, round: f32) -> Mesh {
    let mut out = Mesh { uvs: vec![UvSet { name: "uv".into(), at: vec![] }], ..Mesh::default() };
    let n = if round > 0. { 40 } else { 1 };
    for (k, axis) in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::NEG_X, Vec3::NEG_Y, Vec3::NEG_Z].into_iter().enumerate() {
        let (u, v) = (axis.yzx().abs(), axis.zxy().abs());
        let (u, v) = if u.cross(v).dot(axis) > 0. { (u, v) } else { (v, u) };
        let from = Vec2::new((k % 3) as f32, (k / 3) as f32) / 3. + if split { 0.03 } else { 0. };
        let wide = if split { 0.27 } else { 1. / 3. };
        let side = net(n, |a, b| {
            let p = axis * 0.5 + u * (a - 0.5) + v * (0.5 - b);
            let core = p.clamp(Vec3::splat(round - 0.5), Vec3::splat(0.5 - round));
            let normal = if round > 0. { (p - core).normalize() } else { axis };
            (if round > 0. { core + normal * round } else { p }, normal)
        }, |a, b| from + Vec2::new(a, b) * wide);
        out.append(&side);
    }
    out.make_tangents().unwrap();
    out
}
use glam::Vec3Swizzles;
#[test]
fn a_hard_edge_with_split_uvs_becomes_round() {
    let high = cube(true, 0.05);
    let truth = |p: Vec3| {
        let core = p.clamp(Vec3::splat(-0.45), Vec3::splat(0.45));
        p - core
    };
    let low = cube(true, 0.);
    let baked = bake(&low, &[plain(&high)], &ask(512, &[Map::Normal])).unwrap();
    let r = &baked.report;
    assert!((r.unsplit, r.missed, r.back) == (0., 0., 0.) && r.extrude < 0.05, "{r:?}");
    // In the middle of a side it is flat, and at the edge it leans half way.
    let map = &baked.maps[&Map::Normal];
    let mut rounded = 0;
    for (t, tri) in low.triangles.iter().enumerate() {
        for i in 0..200 {
            let at = [i as f32 / 200., 0.004];
            let p: Vec3 = (0..3).map(|k| low.positions[tri[k] as usize] * [1. - at[0] - at[1], at[0], at[1]][k]).sum();
            let n = seen(&low, map, t, at);
            let face = low.normals[tri[0] as usize];
            let flat = [0, 1, 2].iter().filter(|&&k| p[k].abs() < 0.4).count() == 2;
            if flat {
                assert!(n.angle_between(face).to_degrees() < 1.5, "{p}: {n}");
            } else if p.abs().min_element() < 0.4 {
                assert!(n.angle_between(truth(p)).to_degrees() < 12., "{p}: {n} for {}", truth(p).normalize());
                rounded += usize::from(n.angle_between(face) > 0.6);
            }
        }
    }
    assert!(rounded > 20, "{rounded}");
    // Sides that touch in the image but not in the light are named.
    let mut joined = cube(false, 0.);
    joined.uvs[0].at.iter_mut().zip(&joined.positions).for_each(|(uv, p)| *uv = Vec2::new(p.x * 0.4 + p.y * 0.1, p.z * 0.4 - p.y * 0.1) + 0.5);
    let r = bake(&joined, &[plain(&high)], &ask(64, &[Map::Normal])).unwrap().report;
    assert!((r.unsplit - 12.).abs() < 1e-3, "twelve edges of a metre: {}", r.unsplit);
}

#[test]
fn rays_that_find_nothing_are_counted_and_shown() {
    let high = net(100, |u, v| cap(u * 0.5, v), straight);
    let low = plane(straight);
    let r = bake(&low, &[plain(&high)], &ask(128, &[Map::Normal])).unwrap().report;
    assert!((r.missed - 0.5).abs() < 0.02, "{r:?}");
    assert!(r.worst[0].at.x > 0. && r.worst[0].share > 0.9 && r.worst[0].out.dot(Vec3::Y) > 0.99, "{:?}", r.worst);
    // From too near the surface rays start under the top of the ball.
    let high = net(100, cap, straight);
    let near = Ask { extrude: Some(0.05), reach: Some(0.), ..ask(128, &[Map::Normal]) };
    let r = bake(&low, &[plain(&high)], &near).unwrap().report;
    assert!(r.beyond > 0.2 && r.missed > 0.2, "{r:?}");
    // Turned over, only its inner side is there.
    let mut over = high.clone();
    over.triangles.iter_mut().for_each(|t| t.swap(1, 2));
    let wide = Ask { extrude: Some(0.2), reach: Some(0.2), ..ask(64, &[Map::Normal]) };
    assert_eq!(bake(&low, &[plain(&over)], &wide).unwrap().report.back, 1.);
}

#[test]
fn the_same_input_gives_the_same_bytes_with_any_number_of_threads() {
    let (low, a, b) = (plane(straight), net(60, cap, straight), net(20, hills, straight));
    let maps: Vec<Map> = Map::ALL.iter().map(|m| m.1).collect();
    let run = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().unwrap();
        pool.install(|| bake(&low, &[plain(&a), plain(&b)], &ask(128, &maps)).unwrap())
    };
    let (one, many) = (run(1), run(7));
    assert_eq!(one.report, many.report);
    for (m, p) in &one.maps {
        assert!(p.png() == many.maps[m].png(), "{m:?}");
    }
    assert_eq!(one.maps.len(), Map::ALL.len());
}

#[test]
fn mistakes_are_explained() {
    let (low, high) = (plane(straight), net(4, cap, straight));
    let says = |low: &Mesh, ask: Ask, code: &str, words: &str| {
        let e = bake(low, &[plain(&high)], &ask).err().unwrap();
        assert!(e.code == code && e.to_string().contains(words), "{e}");
    };
    says(&low, ask(100, &[]), "bake_size", "128");
    says(&low, Ask { uv: Some("paint".into()), ..Ask::default() }, "bake_uvs", "`paint`. It has uv");
    says(&Mesh { uvs: vec![], ..low.clone() }, Ask::default(), "bake_uvs", "no UVs");
    says(&low, Ask { slots: vec![3], ..Ask::default() }, "bake_target", "materials");
    says(&low, Ask { extrude: Some(-1.), ..Ask::default() }, "bake_distance", "`extrude`");
}

/// What the surface of `mesh` is painted with: stripes over space.
fn stripes(mesh: &Mesh) -> impl Fn(usize, [f32; 2], f32) -> Look + Sync {
    move |t, at, _| {
        let [a, b, c] = mesh.triangles[t].map(|i| mesh.positions[i as usize]);
        let p = a + (b - a) * at[0] + (c - a) * at[1];
        Look { color: (p * 3.).map(|x| x.sin() * 0.5 + 0.5), ..Look::default() }
    }
}
#[test]
fn a_mesh_without_uvs_gets_its_own_and_keeps_its_surface() {
    use crate::kernel::mesh::Piece;
    let ball = |turn: f32| {
        let mut m = tube(24, 3);
        m.positions.iter_mut().zip(&mut m.normals).for_each(|(p, n)| {
            let r = 1. - (p.y * turn).powi(2);
            (*p, *n) = (Vec3::new(p.x * r, p.y, p.z * r), *n);
        });
        m
    };
    let mut set = Set { materials: vec!["a".into(), "b".into()], ..Set::default() };
    let mirror = glam::DAffine3::from_scale_rotation_translation(glam::DVec3::new(-1., 1., 1.), glam::DQuat::from_rotation_z(0.4), glam::DVec3::X * 3.);
    for (place, turn) in [(glam::DAffine3::IDENTITY, 1.), (mirror, 1.2)] {
        let mut mesh = ball(turn);
        mesh.materials = (0..mesh.triangles.len() as u32).map(|t| u32::from(t < 20)).collect();
        set.pieces.push(Piece { name: "ball".into(), place, mesh });
    }
    let before = set.clone();
    let old = unfold(&mut set, &|m| m == 0, 512).unwrap();
    for ((new, was), old) in set.pieces.iter().zip(&before.pieces).zip(&old) {
        assert_eq!(new.mesh.triangles.len(), was.mesh.triangles.len());
        for (t, tri) in new.mesh.triangles.iter().enumerate() {
            for (k, &i) in tri.iter().enumerate() {
                assert_eq!((old[i as usize], new.mesh.positions[i as usize]), (was.mesh.triangles[t][k], was.mesh.positions[was.mesh.triangles[t][k] as usize]));
                if was.mesh.material(t) == 1 {
                    let v = old[i as usize] as usize;
                    assert_eq!((new.mesh.uvs[0].at[i as usize], new.mesh.tangents[i as usize]), (was.mesh.uvs[0].at[v], was.mesh.tangents[v]));
                }
            }
        }
    }
    // Baked onto the new layout, both show what the surface shows there, and
    // no two places share a texel.
    let (low, high) = (set.whole(), before.whole());
    let paint = stripes(&high);
    let asks = Ask { slots: vec![0], ..ask(512, &[Map::Albedo, Map::Normal]) };
    let baked = bake(&low, &[Source { mesh: &high, paint: Some(&paint), kin: None }], &asks).unwrap();
    assert!(baked.report.shared < 0.001 && baked.report.missed < 0.001 && baked.report.filled > 0.4, "{:?}", baked.report);
    let color = &baked.maps[&Map::Albedo];
    for (t, tri) in low.triangles.iter().enumerate().filter(|(t, _)| low.material(*t) == 0) {
        let [uv, p] = [0, 1].map(|what| tri.iter().map(|&i| if what == 0 { low.uvs[0].at[i as usize].extend(0.) } else { low.positions[i as usize] }).sum::<Vec3>() / 3.);
        let c = color.at((uv.x * 512.) as usize, (uv.y * 512.) as usize);
        let want = (p * 3.).map(|x| x.sin() * 0.5 + 0.5);
        assert!((Vec3::new(c[0] * c[0], c[1] * c[1], c[2] * c[2]) - want).abs().max_element() < 0.03, "{t}: {c:?} for {want}");
        let n = seen(&low, &baked.maps[&Map::Normal], t, [0.33, 0.33]);
        let [a, b, c] = tri.map(|i| low.normals[i as usize]);
        assert!(n.angle_between(a + b + c).to_degrees() < 1.2, "{t}: {n}");
    }
}

#[test]
fn a_material_only_shows_its_kin() {
    let low = plane(straight);
    let mut both = net(8, |u, v| (Vec3::new(u - 0.5, 0.02, v - 0.5), Vec3::Y), straight);
    let under = net(8, |u, v| (Vec3::new(u - 0.5, 0.01, v - 0.5), Vec3::Y), straight);
    both.materials = vec![1; both.triangles.len()];
    both.append(&under);
    let kin = |_: u32, m: u32| m == 0;
    let height = |kin: Option<&Kin>| bake(&low, &[Source { mesh: &both, paint: None, kin }], &ask(16, &[Map::Height])).unwrap().maps[&Map::Height].range.unwrap()[0];
    assert!((height(None) - 0.02).abs() < 1e-5 && (height(Some(&kin)) - 0.01).abs() < 1e-5);
}

/// Boards that the cheap mesh still has under tiles show the tiles.
#[test]
fn the_outer_one_of_two_layers_shows() {
    let layer = |y: f32| net(8, move |u, v| (Vec3::new(u - 0.5, y, v - 0.5), Vec3::Y), straight);
    let mut both = layer(0.);
    both.append(&layer(0.03));
    let half = both.triangles.len() / 2;
    let paint = |t: usize, _: [f32; 2], _: f32| Look { color: if t < half { Vec3::X } else { Vec3::Y }, ..Look::default() };
    let green = |layers: f32| {
        let source = Source { mesh: &both, paint: Some(&paint), kin: None };
        let c = bake(&both, &[source], &Ask { layers, slots: vec![], ..ask(32, &[Map::Albedo]) }).unwrap().maps[&Map::Albedo].at(16, 16);
        c[1]
    };
    assert_eq!((green(0.), green(0.05)), (0., 1.));
}
/// A number plate just behind the edge of a bumper keeps all of its number.
#[test]
fn a_small_plate_does_not_show_what_stands_beside_it() {
    let mut plate = cube(true, 0.);
    plate.positions.iter_mut().for_each(|p| *p *= Vec3::new(0.5, 0.11, 0.01));
    let count = plate.triangles.len();
    plate.append(&net(2, |u, v| (Vec3::new(u - 0.5, -0.058 - 0.1 * v, 0.03), Vec3::Z), |u, v| Vec2::new(0.03 + 0.94 * u, 0.7 + 0.27 * v)));
    let paint = |t: usize, _: [f32; 2], _: f32| Look { color: if t < count { Vec3::X } else { Vec3::Y }, ..Look::default() };
    let shown = |more: Ask| {
        let map = &bake(&plate, &[Source { mesh: &plate, paint: Some(&paint), kin: None }], &Ask { slots: vec![], ..more }).unwrap().maps[&Map::Albedo];
        // The chart of the front.
        let texels: Vec<f32> = (90..123).flat_map(|x| (5..37).map(move |y| (x, y))).map(|(x, y)| map.at(x, y)[1]).collect();
        texels.iter().sum::<f32>() / texels.len() as f32
    };
    let [near, far] = [Ask { layers: 0.05, ..ask(128, &[Map::Albedo]) }, Ask { extrude: Some(0.05), ..ask(128, &[Map::Albedo]) }].map(shown);
    assert_eq!((near, far), (0., 0.));
}

/// A cheap plate that lies a little inside the detailed one shows its front,
/// each letter in its place, although the rays slant at its corners. So does
/// one that lost its thickness and has one corner left at the front.
#[test]
fn a_plate_that_lies_too_deep_keeps_its_letters() {
    let deep = |p: Vec3| p * Vec3::new(1., 1., 0.33);
    let folded = |p: Vec3| p.with_z(if p.z < 0. || p.x > 0. && p.y > 0. { p.z } else { 0. });
    for (name, bend) in [("deep", &deep as &dyn Fn(Vec3) -> Vec3), ("folded", &folded)] {
        plate_keeps_its_letters(name, bend);
    }
}
fn plate_keeps_its_letters(name: &str, bend: &dyn Fn(Vec3) -> Vec3) {
    let mut high = cube(true, 0.);
    high.positions.iter_mut().for_each(|p| *p *= Vec3::new(0.5, 0.11, 0.012));
    let mut low = high.clone();
    low.positions.iter_mut().for_each(|p| *p = bend(*p));
    // Red tells how far up a place is, from 0 to 1.
    let paint = |t: usize, at: [f32; 2], _: f32| {
        let [a, b, c] = high.triangles[t].map(|i| high.positions[i as usize]);
        Look { color: Vec3::X * ((a + (b - a) * at[0] + (c - a) * at[1]).y / 0.11 + 0.5), ..Look::default() }
    };
    let made = bake(&low, &[Source { mesh: &high, paint: Some(&paint), kin: None }], &Ask { slots: vec![], ..ask(128, &[Map::Normal, Map::Albedo]) }).unwrap();
    // The chart of the front.
    for (x, y) in (90..123).flat_map(|x| (5..37).map(move |y| (x, y))) {
        let n = Vec3::from_slice(&made.maps[&Map::Normal].at(x, y)[..3]);
        assert!(n.z > 0.99 && (n.x - 0.5).abs() < 0.01 && (n.y - 0.5).abs() < 0.01, "{name} {x} {y}: {n}");
    }
    let rows: Vec<Vec<f32>> = (5..37).map(|y| (90..123).map(|x| made.maps[&Map::Albedo].at(x, y)[0]).collect()).collect();
    let columns: Vec<Vec<f32>> = (0..33).map(|x| rows.iter().map(|r| r[x]).collect()).collect();
    // The height runs along one side of the chart. Along the other it is even.
    let wide = |l: &[Vec<f32>]| l.iter().map(|r| r.iter().copied().fold(f32::MIN, f32::max) - r.iter().copied().fold(f32::MAX, f32::min)).fold(0., f32::max);
    let uneven = wide(&rows).min(wide(&columns));
    // Texels at the border are partly outside, which is half a texel, or 0.015.
    assert!(uneven < 0.02, "{name}: {uneven}");
}

/// A floor with a wall of some height along x = -0.5.
fn corner(height: f32) -> Mesh {
    let mut out = net(2, |u, v| (Vec3::new(u * 40. - 0.5, 0., v * 40. - 20.), Vec3::Y), straight);
    out.append(&net(2, |u, v| (Vec3::new(-0.5, (1. - u) * height, v * 40. - 20.), Vec3::X), straight));
    out
}
#[test]
fn the_shade_beside_a_wall_follows_the_formula() {
    let (low, high) = (plane(straight), corner(0.3));
    let maps = bake(&low, &[plain(&high)], &Ask { rays: 1024, far: Some(1e5), near: Some(1e5), ..ask(16, &[Map::Ao, Map::Cavity, Map::BentNormal]) }).unwrap().maps;
    for x in 0..16 {
        // A long wall hides (1 - cos) / 2 of what a floor sees.
        let d = (x as f32 + 0.5) / 16.;
        let want = (1. + d / d.hypot(0.3)) / 2.;
        let [ao, near] = [Map::Ao, Map::Cavity].map(|m| maps[&m].at(x, 8)[0]);
        assert!((ao - want).abs() < 0.02 && near == ao, "{x}: {ao} for {want}");
    }
    // Close to a high wall the sky is a quarter of a ball, whose middle leans
    // by atan(2 / pi).
    let high = corner(30.);
    let bent = &bake(&low, &[plain(&high)], &Ask { rays: 1024, far: Some(1e5), ..ask(64, &[Map::BentNormal]) }).unwrap().maps[&Map::BentNormal];
    let c = Vec3::from_slice(&bent.at(0, 32)[..3]) * 255. / 127. - 128. / 127.;
    assert!(((c.x / c.z).atan().to_degrees() - 32.5).abs() < 2.5 && c.y.abs() < 0.03, "{c}");
    // What is further away than `far` shades nothing.
    let none = bake(&low, &[plain(&high)], &Ask { far: Some(0.1), ..ask(16, &[Map::Ao]) }).unwrap().maps;
    assert!(none[&Map::Ao].at(8, 8)[0] > 0.99 && none[&Map::Ao].at(0, 8)[0] < 0.9);
}
#[test]
fn thickness_and_curvature_have_the_size_of_the_shape() {
    // Rays spread like light from a matt surface go twice as far as straight.
    for thick in [0.01, 0.02] {
        let mut slab = plane(straight);
        slab.append(&net(4, |u, v| (Vec3::new(0.5 - u, -thick, v - 0.5), Vec3::NEG_Y), straight));
        let low = plane(straight);
        let p = &bake(&low, &[plain(&slab)], &Ask { rays: 1024, reach: Some(0.001), ..ask(16, &[Map::Thickness]) }).unwrap().maps[&Map::Thickness];
        let found = p.at(8, 8)[0] * p.range.unwrap()[1];
        assert!((found / thick - 2.).abs() < 0.25, "{found} for {thick}");
    }
    for r in [0.5f32, 2.] {
        let ball = net(24, |u, v| {
            let (a, b) = (u * std::f32::consts::TAU, (0.1 + 0.8 * v) * std::f32::consts::PI);
            let n = Vec3::new(libm::sinf(b) * libm::cosf(a), libm::cosf(b), libm::sinf(b) * libm::sinf(a));
            (n * r, n)
        }, straight);
        let p = &bake(&ball, &[plain(&ball)], &ask(32, &[Map::Curvature])).unwrap().maps[&Map::Curvature];
        let [lo, hi] = p.range.unwrap();
        let found = lo + (hi - lo) * p.at(16, 16)[0];
        assert!((found.abs() * r - 1.).abs() < 0.1 && found.is_sign_positive() == (ball.volume() > 0.), "{found} for {r}");
    }
}
#[test]
fn every_channel_of_a_material_arrives() {
    let (low, high) = (plane(straight), plane(straight));
    let paint = |_: usize, _: [f32; 2], _: f32| Look { color: Vec3::new(0.25, 0.09, 0.64), rough: 0.6, metal: 0.2, glow: Vec3::new(0.04, 1., 0.), open: 0.4, ..Look::default() };
    let all = [Map::Albedo, Map::Roughness, Map::Metallic, Map::Emission, Map::Occlusion];
    let maps = bake(&low, &[Source { mesh: &high, paint: Some(&paint), kin: None }], &ask(16, &all)).unwrap().maps;
    // The player squares colours.
    for (m, want) in all.into_iter().zip([[0.5, 0.3, 0.8], [0.6, 0., 0.], [0.2, 0., 0.], [0.2, 1., 0.], [0.4, 0., 0.]]) {
        let c = maps[&m].at(5, 9);
        assert!((0..3).all(|k| (c[k] - want[k]).abs() < 0.003), "{}: {c:?}", m.name());
    }
}
#[test]
fn colours_of_vertices_come_nearest_over_the_whole_surface() {
    let low = net(6, |u, v| (Vec3::new(u - 0.5, 0., v - 0.5), Vec3::Y), straight);
    let high = plane(straight);
    // Waves that a grid this coarse can only hold roughly.
    let wave = |p: Vec3| 0.5 + 0.4 * libm::sinf(p.x * 8.) * libm::cosf(p.z * 6.);
    let place = |mesh: &Mesh, t: usize, at: [f32; 2]| {
        let [a, b, c] = mesh.triangles[t].map(|i| mesh.positions[i as usize]);
        a + (b - a) * at[0] + (c - a) * at[1]
    };
    let paint = |t: usize, at: [f32; 2], _: f32| Look { color: Vec3::splat(wave(place(&high, t, at)).powi(2)), ..Look::default() };
    let made = vertices(&low, &[Source { mesh: &high, paint: Some(&paint), kin: None }], &ask(16, &[Map::Albedo])).unwrap();
    let fitted: Vec<f32> = made.maps[&Map::Albedo].iter().map(|c| c.unwrap()[0]).collect();
    let direct: Vec<f32> = low.positions.iter().map(|p| wave(*p)).collect();
    let off = |l: &[f32]| {
        let mut sum = 0.;
        for t in 0..low.triangles.len() {
            for at in vertex::places(50) {
                let w = [1. - at[0] - at[1], at[0], at[1]];
                let c: f32 = (0..3).map(|k| l[low.triangles[t][k] as usize] * w[k]).sum();
                sum += (c - wave(place(&low, t, at))).powi(2);
            }
        }
        (sum / 50. / low.triangles.len() as f32).sqrt()
    };
    assert!(off(&fitted) < off(&direct) * 0.75, "{} against {}", off(&fitted), off(&direct));
    assert_eq!(made.report.missed, 0.);
}

/// cargo test -p pe-modeler --lib a_million -- --ignored --nocapture
#[test]
#[ignore = "takes long and only prints"]
fn a_million_triangles() {
    let bump = |n: usize| net(n, |u, v| {
        let (a, b) = (u * std::f32::consts::TAU, (0.05 + 0.9 * v) * std::f32::consts::PI);
        let n = Vec3::new(libm::sinf(b) * libm::cosf(a), libm::cosf(b), libm::sinf(b) * libm::sinf(a));
        (n * (1. + 0.01 * libm::sinf(u * 300.) * libm::sinf(v * 170.)), n)
    }, straight);
    let (low, high) = (bump(40), bump(708));
    println!("{} onto {}", high.triangles.len(), low.triangles.len());
    for size in [2048, 4096] {
        for maps in [vec![Map::Normal, Map::Height], vec![Map::Normal, Map::Height, Map::Ao]] {
            let clock = std::time::Instant::now();
            let r = bake(&low, &[plain(&high)], &ask(size, &maps)).unwrap().report;
            println!("{size} {:?}: {:.1} s, {} missed", maps.iter().map(|m| m.name()).collect::<Vec<_>>(), clock.elapsed().as_secs_f32(), r.missed);
        }
    }
}
