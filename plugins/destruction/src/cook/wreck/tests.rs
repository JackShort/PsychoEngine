use super::*;
use std::collections::BTreeMap;

fn block(stream: &mut Stream, lo: Vec3, hi: Vec3) {
    let corner = |k: usize| Vec3::new([lo.x, hi.x][k & 1], [lo.y, hi.y][(k >> 1) & 1], [lo.z, hi.z][k >> 2]);
    for f in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
        let q = f.map(corner);
        let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize();
        let first = stream.vertices.len() as u32;
        stream.vertices.extend(q.map(|p| {
            let mut v = ModelVertex::new(p, n, [0.3, 5.].into());
            v.color = [200, 180, 150, 255];
            v
        }));
        stream.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
}
fn model(blocks: &[(Vec3, Vec3)]) -> Imported {
    let mut stream = Stream::default();
    for b in blocks {
        block(&mut stream, b.0, b.1);
    }
    let pieces = vec![Piece::measure(&stream, 0).unwrap()];
    Imported { model: Model { source: "test".into(), pieces, ..Default::default() }, stream, detail: Stream::default() }
}
fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}
/// The volume of each piece, and the edges that no neighbour shares.
fn measure(w: &Wreck) -> (Vec<f64>, usize) {
    let s = &w.model.stream;
    let joints = w.model.model.rig.nodes.len();
    let mut volume = vec![0f64; joints];
    let mut open = 0;
    let mut by_joint: BTreeMap<u16, Vec<[Vec3; 3]>> = BTreeMap::new();
    for t in s.indices.chunks_exact(3) {
        let c = [t[0], t[1], t[2]].map(|i| s.vertices[i as usize]);
        assert!(c.iter().all(|v| v.joints[0] == c[0].joints[0] && v.weights == [255, 0, 0, 0]));
        by_joint.entry(c[0].joints[0]).or_default().push(c.map(|v| v.pos.into()));
    }
    for (j, tris) in by_joint {
        let mut edges: BTreeMap<[[u32; 3]; 2], i32> = BTreeMap::new();
        for t in tris {
            let d = t.map(|p| p.as_dvec3());
            volume[j as usize] += d[0].dot(d[1].cross(d[2])) / 6.;
            let i = t.map(solids::bits);
            for k in 0..3 {
                let (a, b) = (i[k], i[(k + 1) % 3]);
                if a != b {
                    *edges.entry([a.min(b), a.max(b)]).or_default() += if a < b { 1 } else { -1 };
                }
            }
        }
        open += edges.values().filter(|&&n| n != 0).count();
    }
    (volume, open)
}

#[test]
fn a_cut_block_keeps_its_volume_and_every_piece_is_closed() {
    let whole = model(&[(v(0., 0., 0.), v(12., 6., 8.))]);
    for seed in 1..5 {
        let recipe = Recipe { size: Some([3., 3., 3.]), rubble: 0., seed, ..Default::default() };
        let w = cut(&whole, &recipe).unwrap();
        let (volume, open) = measure(&w);
        assert!(volume.len() > 12, "{}", w.report);
        assert!(volume.iter().all(|&v| v > 0.), "{volume:?}");
        let sum: f64 = volume.iter().sum();
        assert!((sum - 576.).abs() < 1., "{sum}");
        println!("seed {seed} {}", w.report);
        assert_eq!(open, 0, "seed {seed}");
    }
}
#[test]
fn a_thick_block_has_closed_pieces_deep_inside_it() {
    let whole = model(&[(v(0., 0., 0.), v(10., 10., 10.))]);
    let recipe = Recipe { size: Some([2.5; 3]), rough: 0.4, rubble: 0., ..Default::default() };
    let w = cut(&whole, &recipe).unwrap();
    let (volume, open) = measure(&w);
    println!("{}", w.report);
    assert_eq!((volume.len(), open), (64, 0));
    assert!((volume.iter().sum::<f64>() - 1000.).abs() < 1.);
    // The eight in the middle never see the surface, and are as large as the others.
    let deep = w.table["parts"].as_array().unwrap().iter().filter(|p| (0..3).all(|k| {
        let (c, h) = (p[k].as_f64().unwrap(), p[k + 3].as_f64().unwrap());
        c - h > 0.01 && c + h < 9.99
    }));
    assert_eq!(deep.count(), 8);
}
#[test]
fn small_solids_stay_whole_and_breaks_run_around_them() {
    let mut bricks = vec![];
    for y in 0..10 {
        for x in 0..12 {
            let at = v(x as f32 * 0.5 + (y % 2) as f32 * 0.25, y as f32 * 0.3, 0.);
            bricks.push((at, at + v(0.5, 0.3, 0.25)));
        }
    }
    let w = cut(&model(&bricks), &Recipe { size: Some([1.5, 1.5, 1.5]), rubble: 0., ..Default::default() }).unwrap();
    assert_eq!(w.report["breakFaces"], 0);
    assert_eq!(w.report["triangles"], 1440);
    assert!(w.report["pieces"].as_u64().unwrap() >= 6, "{}", w.report);
    // Every piece hangs on its neighbours and the lowest ones stand.
    let parts = w.table["parts"].as_array().unwrap().len() as u64;
    let mut seen = vec![false; parts as usize];
    for j in w.table["joins"].as_array().unwrap() {
        seen[j[0].as_u64().unwrap() as usize] = true;
        seen[j[1].as_u64().unwrap() as usize] = true;
    }
    assert!(seen.iter().all(|&s| s), "{}", w.table);
    let standing = w.report["standing"].as_u64().unwrap();
    assert!(standing > 1 && standing < parts, "{}", w.report);
}
#[test]
fn the_same_recipe_gives_the_same_pieces() {
    let whole = model(&[(v(-5., 0., -4.), v(5., 9., 4.)), (v(-7., 9., -6.), v(7., 9.4, 6.))]);
    let run = |seed| cut(&whole, &Recipe { seed, pieces: 40, ..Default::default() }).unwrap();
    let (a, b, c) = (run(3), run(3), run(4));
    assert_eq!(a.table, b.table);
    assert_eq!(bytemuck::cast_slice::<_, u8>(&a.model.stream.vertices), bytemuck::cast_slice::<_, u8>(&b.model.stream.vertices));
    assert_eq!(a.model.stream.indices, b.model.stream.indices);
    assert_ne!(a.table, c.table);
}
#[test]
fn heaps_follow_the_pieces_and_use_the_paint_of_the_model() {
    let whole = model(&[(v(0., 0., 0.), v(20., 10., 12.))]);
    let w = cut(&whole, &Recipe { pieces: 40, ..Default::default() }).unwrap();
    let parts = w.table["parts"].as_array().unwrap().len();
    let mounds = w.table["mounds"].as_array().unwrap().len();
    assert!(mounds > 0);
    assert_eq!(w.model.model.rig.nodes.len(), parts + mounds);
    let mut colors = 0;
    for c in w.model.stream.vertices.iter().filter(|v| v.joints[0] as usize >= parts) {
        colors += 1;
        assert!(c.color[0] >= c.color[2] && c.uv == [0.3, 5.], "{c:?}");
    }
    assert!(colors > 100);
}
#[test]
fn recipes_outside_their_range_are_refused() {
    let whole = model(&[(v(0., 0., 0.), v(4., 4., 4.))]);
    for r in [
        Recipe { pieces: 1, ..Default::default() },
        Recipe { jitter: 0.6, ..Default::default() },
        Recipe { size: Some([0., 1., 1.]), ..Default::default() },
        Recipe { rubble: 2., ..Default::default() },
    ] {
        assert!(cut(&whole, &r).is_err());
    }
    assert!(cut(&whole, &Recipe { size: Some([0.1; 3]), ..Default::default() }).is_err());
}
#[test]
fn every_piece_gets_a_shape_that_the_physics_takes() {
    let whole = model(&[(v(-5., 0., -4.), v(5., 9., 4.)), (v(-7., 9., -6.), v(7., 9.4, 6.)), (v(-7., 9.4, -6.), v(7., 9.6, -5.95))]);
    let w = cut(&whole, &Recipe { pieces: 60, ..Default::default() }).unwrap();
    let shells = w.table["shells"].as_array().unwrap();
    assert_eq!(shells.len(), w.table["parts"].as_array().unwrap().len());
    for (s, p) in shells.iter().zip(w.table["parts"].as_array().unwrap()) {
        let n: Vec<f32> = s[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32 / 1000.).collect();
        let t: Vec<u16> = s[1].as_array().unwrap().iter().map(|v| v.as_u64().unwrap() as u16).collect();
        let shape = world::physics::Shape::Convex {
            vertices: n.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
            triangles: t.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
        };
        shape.validate().unwrap();
        for c in n.chunks_exact(3) {
            for k in 0..3 {
                let (at, half) = (p[k].as_f64().unwrap() as f32, p[k + 3].as_f64().unwrap() as f32);
                assert!((c[k] - at).abs() < half + 0.04, "{c:?} {p}");
            }
        }
    }
}
#[test]
fn what_lies_on_the_ground_stays_in_one_piece() {
    // A floor slab, four walls on it, steps and a brick.
    let whole = model(&[
        (v(-8., 0., -6.), v(8., 0.3, 6.)),
        (v(-8., 0.3, -6.), v(8., 9., -5.5)),
        (v(-8., 0.3, 5.5), v(8., 9., 6.)),
        (v(-8., 0.3, -5.5), v(-7.5, 9., 5.5)),
        (v(7.5, 0.3, -5.5), v(8., 9., 5.5)),
        (v(-2., 0., 6.1), v(2., 0.5, 8.)),
    ]);
    let w = cut(&whole, &Recipe { pieces: 24, ..Default::default() }).unwrap();
    let flags: Vec<u64> = w.table["parts"].as_array().unwrap().iter().map(|p| p[7].as_u64().unwrap()).collect();
    assert!(flags.contains(&2) && w.report["onGround"].as_u64().unwrap() <= 2, "{}", w.report);
    for p in w.table["parts"].as_array().unwrap().iter().filter(|p| p[7] == 2) {
        assert!(p[1].as_f64().unwrap() + p[4].as_f64().unwrap() < 0.6, "{p}");
    }
}
