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
#[test]
fn multi_level_clustering_builds_nested_connected_hierarchies() {
    let whole = model(&[(v(0., 0., 0.), v(16., 12., 16.))]);
    let recipe = Recipe { size: Some([2.5; 3]), rubble: 0., levels: 2, cluster_scale: 2.0, ..Default::default() };
    let w = cut(&whole, &recipe).unwrap();
    assert_eq!(w.table["version"], 2);
    assert_eq!(w.table["levels"], 2);
    let counts = w.report["clustersPerLevel"].as_array().unwrap();
    let l0 = counts[0].as_u64().unwrap();
    let l1 = counts[1].as_u64().unwrap();
    let total = w.table["parts"].as_array().unwrap().len() as u64;
    assert!(l0 < total && l1 < l0 && l1 >= 1, "expected strict coarsening {total} -> {l0} -> {l1}");
    // Verify strict nesting: every level-0 cluster maps to exactly one level-1 parent.
    let mut parent = BTreeMap::new();
    for row in w.table["clusters"].as_array().unwrap() {
        let c0 = row[0].as_u64().unwrap();
        let c1 = row[1].as_u64().unwrap();
        if let Some(&prev) = parent.get(&c0) {
            assert_eq!(prev, c1, "level-0 cluster {c0} split across level-1 parents {prev} and {c1}");
        }
        parent.insert(c0, c1);
    }
    let join_levels: Vec<u64> = w.table["joins"].as_array().unwrap().iter().map(|j| j[3].as_u64().unwrap()).collect();
    assert!(join_levels.contains(&0) && join_levels.contains(&1) && join_levels.contains(&2), "{join_levels:?}");
}

#[test]
fn multi_material_auto_resolution_and_table_parsing() {
    let mut stream = Stream::default();
    let mut pieces = vec![];
    for (name, lo, hi) in [
        ("ConcreteWall", v(0., 0., 0.), v(8., 6., 1.)),
        ("GlassWindow", v(2., 2., 1.), v(6., 4., 1.2)),
        ("WoodBeam", v(0., 6., 0.), v(8., 6.6, 1.2)),
    ] {
        let first = stream.indices.len();
        block(&mut stream, lo, hi);
        let mut p = Piece::measure(&stream, first).unwrap();
        p.material_name = Some(name.into());
        pieces.push(p);
    }
    let whole = Imported { model: Model { source: "multi".into(), pieces, ..Default::default() }, stream, detail: Stream::default() };
    let w = cut(&whole, &Recipe { size: Some([2., 2., 2.]), rubble: 0., ..Default::default() }).unwrap();
    assert_eq!(w.table["version"], 2);
    let table = crate::wreck::table::Table::read(&w.table, Mat4::IDENTITY).unwrap();
    let names: Vec<&str> = table.materials.iter().map(|m| m.name.as_str()).collect();
    assert!(names.contains(&"concrete") && names.contains(&"glass") && names.contains(&"wood"), "{names:?}");
    let used_mats: std::collections::BTreeSet<u16> = table.parts.iter().map(|p| p.material).collect();
    assert!(used_mats.len() >= 2, "expected multiple materials across pieces: {used_mats:?}");
    let glass = table.materials.iter().find(|m| m.name == "glass").unwrap();
    let wood = table.materials.iter().find(|m| m.name == "wood").unwrap();
    assert_eq!(glass.style, 1);
    assert_eq!(wood.style, 2);
    assert!(glass.brittleness > 0.9 && wood.density < 1000.);
}

#[test]
fn all_fracture_patterns_cut_cleanly_and_conserve_volume() {
    let whole = model(&[(v(0., 0., 0.), v(10., 6., 8.))]);
    for pattern in [
        Pattern::Masonry { stagger: 0.5 },
        Pattern::Directional { grain: [0., 1., 0.], elongation: 3.0 },
        Pattern::Clustered { centers: vec![[5., 3., 4.]], spread: 2.0 },
        Pattern::Radial { center: Some([5., 3., 4.]), axis: [0., 0., 1.], rings: 3, spokes: 6 },
        Pattern::Planar {
            planes: vec![
                CutPlane { point: [5., 3., 4.], normal: [1., 0., 0.] },
                CutPlane { point: [5., 3., 4.], normal: [0., 1., 0.] },
                CutPlane { point: [5., 3., 4.], normal: [0., 0., 1.] },
            ],
        },
    ] {
        let recipe = Recipe { size: Some([2.5; 3]), rubble: 0., pattern: pattern.clone(), ..Default::default() };
        let w = cut(&whole, &recipe).unwrap_or_else(|e| panic!("{pattern:?} failed: {e}"));
        let (volume, open) = measure(&w);
        let sum: f64 = volume.iter().sum();
        assert!(volume.len() >= 4, "{pattern:?} produced too few pieces: {}", volume.len());
        assert!((sum - 480.).abs() < 2.5, "{pattern:?} volume mismatch: {sum}");
        assert_eq!(open, 0, "{pattern:?} left {open} open edges");
        // Verify runtime Table::read accepts the output cleanly.
        let table = crate::wreck::table::Table::read(&w.table, Mat4::IDENTITY).unwrap();
        assert_eq!(table.parts.len(), volume.len());
    }
}

#[test]
fn dataflow_modifier_ops_override_materials_seams_anchors_and_clusters() {
    let whole = model(&[(v(0., 0., 0.), v(12., 8., 8.))]);
    let recipe = Recipe {
        size: Some([3., 3., 3.]),
        rubble: 0.,
        levels: 1,
        ops: vec![
            Modifier::Material {
                region: Some(Region::Box { center: [6., 7., 4.], half_extents: [7., 2., 5.] }),
                material: "metal".into(),
            },
            Modifier::WeakPlane {
                point: [6., 4., 4.],
                normal: [0., 1., 0.],
                thickness: 0.6,
                multiplier: 0.2,
            },
            Modifier::Unbreakable {
                region: Some(Region::Sphere { center: [2., 1., 4.], radius: 2.5 }),
                material: None,
            },
            Modifier::Cluster {
                region: Some(Region::Box { center: [6., 7., 4.], half_extents: [7., 2., 5.] }),
                material: None,
                level: 0,
                id: 99,
            },
        ],
        ..Default::default()
    };
    let w = cut(&whole, &recipe).unwrap();
    let table = crate::wreck::table::Table::read(&w.table, Mat4::IDENTITY).unwrap();
    assert!(table.materials.iter().any(|m| m.name == "metal"));
    assert!(table.parts.iter().any(|p| table.materials[usize::from(p.material)].name == "metal"));
    assert!(table.parts.iter().any(|p| p.low));
    assert!(table.joins.iter().any(|j| (j.strength - 0.2).abs() < 0.01));
    assert!(table.parts.iter().any(|p| p.cluster.first() == Some(&99)));
}

#[test]
fn radial_grid_fits_a_model_smaller_than_the_default_pitch() {
    let whole = model(&[(Vec3::ZERO, v(0.08, 0.06, 0.08))]);
    let recipe = Recipe {
        pattern: Pattern::Radial { center: None, axis: [0., 0., 1.], rings: 2, spokes: 4 },
        rubble: 0.,
        grain: 0.,
        ..Default::default()
    };
    let w = cut(&whole, &recipe).unwrap();
    assert!(w.report["pieces"].as_u64().unwrap() > 1, "{}", w.report);
    let (volumes, open) = measure(&w);
    assert_eq!(open, 0);
    assert!((volumes.iter().sum::<f64>() - 0.000384).abs() < 1e-6, "{volumes:?}");
}

#[test]
fn oversized_fracture_grids_are_refused_before_allocating_sites() {
    let whole = model(&[(Vec3::ZERO, v(4096., 4096., 4096.))]);
    for pattern in [
        Pattern::Voronoi,
        Pattern::Masonry { stagger: 0.5 },
        Pattern::Directional { grain: [0., 1., 0.], elongation: 3. },
        Pattern::Clustered { centers: vec![[1., 1., 1.]], spread: 1. },
        Pattern::Planar { planes: vec![CutPlane { point: [1.; 3], normal: [1., 0., 0.] }] },
    ] {
        let recipe = Recipe { pattern, size: Some([1.; 3]), ..Default::default() };
        let error = cut(&whole, &recipe).err().expect("grid too large");
        assert!(error.to_string().contains("over the limit of 65536"), "{error}");
    }
}

#[test]
fn canonical_masonry_office_matches_arm64_and_venom() {
    let mut stream = Stream::default();
    let corner = |k: usize| {
        Vec3::new(
            if (k & 1) != 0 { 8.0 } else { -8.0 },
            if ((k >> 1) & 1) != 0 { 24.0 } else { 0.0 },
            if ((k >> 2) & 1) != 0 { 8.0 } else { -8.0 },
        )
    };
    for f in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
        let q = f.map(corner);
        let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize();
        let first = stream.vertices.len() as u32;
        stream.vertices.extend(q.map(|p| ModelVertex::new(p, n, [0.0, 0.0].into())));
        stream.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
    let pieces = vec![Piece::measure(&stream, 0).unwrap()];
    let whole = Imported {
        model: Model { source: "office.obj".into(), pieces, ..Default::default() },
        stream,
        detail: Stream::default(),
    };
    let recipe = Recipe {
        size: Some([4.0, 4.0, 4.0]),
        rubble: 0.5,
        pattern: Pattern::Masonry { stagger: 0.5 },
        ..Default::default()
    };
    let w = cut(&whole, &recipe).unwrap();
    let total_volume = w.report["volume"].as_f64().unwrap();
    assert_eq!(w.report["openSolids"], 0);
    assert_eq!(w.report["pieces"], 96);
    assert_eq!(w.report["joins"], 482);
    assert_eq!(w.report["standing"], 16);
    assert_eq!(w.report["heaps"], 16);
    assert_eq!(w.report["patches"], 8);
    assert_eq!(w.report["cutTriangles"], 389_318);
    assert_eq!(w.report["breakFaces"], 351_438);
    assert_eq!(w.report["triangles"], 69_230);
    assert_eq!(w.model.stream.vertices.len(), 68_688);
    assert!((total_volume - 6143.922).abs() < 0.001, "volume={total_volume:.6}");
}
