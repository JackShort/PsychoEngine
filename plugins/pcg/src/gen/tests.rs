use super::*;
use world::{Terrain, Transform};
use serde_json::{Value, json};

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}
fn near(x: f64, y: f64, eps: f64) {
    assert!((x - y).abs() <= eps, "{x} != {y} ± {eps}")
}
fn near3(a: [f32; 3], b: [f32; 3], eps: f64) {
    assert!(
        vector(a).distance(vector(b)) <= eps,
        "{a:?} != {b:?} ± {eps}"
    )
}
fn line() -> Value {
    json!({"kind":"linear","points":[[0,0,0],[0,0,-10]]})
}

#[test]
fn bezier_parameter_distance_and_degenerate_handles() {
    let t = Terrain::default();
    let c: Curve = from(json!({"kind":"bezier","points":[[0,0,0],[0,0,0],[0,0,0],[8,0,0]]}));
    let arc = c.prepare(&t).unwrap();
    near(arc.length(), 8., 1e-9);
    near3(arc.at_parameter(0.5).unwrap().position, [1., 0., 0.], 1e-6);
    near3(arc.at_distance(4.).unwrap().position, [4., 0., 0.], 0.00051);
    near3(arc.at_distance(0.).unwrap().tangent, [1., 0., 0.], 1e-6);
    assert!(arc.at_distance(-1.).is_err());
    assert!(arc.at_parameter(f64::NAN).is_err());
    assert!(
        arc.samples(&from(json!({"parameters":[0.],"segments":3})))
            .is_err()
    );
    let c: Curve = from(
        json!({"kind":"bezier","points":[[1,0,0],[1,0,-0.55228475],[0.55228475,0,-1],[0,0,-1]]}),
    );
    let arc = c.prepare(&t).unwrap();
    near(arc.length(), std::f64::consts::FRAC_PI_2, 0.0004);
    let mid = arc.at_distance(arc.length() * 0.5).unwrap();
    near3(mid.position, [0.70710677, 0., -0.70710677], 0.0005);
    near3(mid.tangent, [-0.70710677, 0., -0.70710677], 0.0005);
}

#[test]
fn transported_frames_are_orthonormal_periodic_and_reusable() {
    for curve in [
        json!({"closed":true,"points":[[-4,0,0],[0,5,-3],[3,2,1],[2,3,5],[0,-4,6]],"twist":[2,12,45,0,6]}),
        json!({"kind":"linear","closed":true,"points":[[-3,0,0],[0,4,-3],[3,0,0],[0,4,3]]}),
        json!({"points":[[0,0,0],[0,4,0],[2,8,0],[3,10,3]]}),
    ] {
        let c: Curve = from(curve);
        let t = Terrain::default();
        let table = c.prepare(&t).unwrap();
        let samples = table.samples(&from(json!({"segments":128}))).unwrap();
        let other = table.samples(&from(json!({"segments":32}))).unwrap();
        for (i, s) in samples.iter().enumerate() {
            if i % 4 == 0 {
                assert_eq!(*s, other[i / 4]);
            }
            near(vector(s.tangent).dot(vector(s.right)), 0., 1e-6);
            let q = DQuat::from_array(s.rotation.map(f64::from)).normalize();
            near3(xyz(q * DVec3::NEG_Z), s.tangent, 1e-6);
            near3(xyz(q * DVec3::Y), s.up, 1e-6);
            near3(xyz(q * DVec3::X), s.right, 1e-6);
        }
        if c.closed {
            near3(samples[0].position, samples[128].position, 1e-6);
            near3(samples[0].right, samples[128].right, 1e-6);
        }
    }
}

#[test]
fn profile_channels_uv_seams_and_coincident_lod_rows() {
    let input: Sweep = from(json!({
        "curve":{"points":[[0,0,0],[0,0,-5],[0,0,-10]],"widths":[1,2,4],"twist":[0,0,90],"elevation":[0,0,1]},
        "segments":32,"lods":[16,8],"profile":[[-0.5,0],[0,0.1],[0.5,0]],"uvMeters":[1,2]
    }));
    let result = input.build(&Terrain::default()).unwrap();
    assert_eq!(result.levels.len(), 3);
    near3(result.mouths[0][0], [-0.5, 0., 0.], 1e-6);
    near(
        vector(result.mouths[1][0]).distance(vector(result.mouths[1][2])),
        4.,
        1e-5,
    );
    let lod = &result.levels[0];
    for (i, p) in result.levels[2].positions.iter().enumerate() {
        let full = (i / 3) * 12 + i % 3;
        assert_eq!(*p, lod.positions[full]);
        assert_eq!(result.levels[2].uv[i], lod.uv[full]);
    }
    for i in 0..32 {
        near(
            f64::from(lod.uv[i * 3 + 3][1] - lod.uv[i * 3][1]),
            result.length / 64.,
            1e-6,
        );
    }
    let mut left = input.clone();
    left.end = Some(4.);
    let mut right = input;
    right.start = 4.;
    let a = left.build(&Terrain::default()).unwrap();
    let b = right.build(&Terrain::default()).unwrap();
    assert_eq!(a.mouths[1], b.mouths[0]);
    assert_eq!(a.levels[0].uv.last().unwrap()[1], b.levels[0].uv[0][1]);
}

#[test]
fn closed_sweep_has_caps_correct_winding_and_uv_seam() {
    for profile in [
        json!([[-1, -1], [1, -1], [1, 1], [-1, 1]]),
        json!([[-1, 1], [1, 1], [1, -1], [-1, -1]]),
    ] {
        let sweep: Sweep = from(
            json!({"curve":line(),"segments":4,"profile":profile,"closedProfile":true,"caps":true}),
        );
        let result = sweep.build(&Terrain::default()).unwrap();
        let mesh = &result.levels[0];
        let info = mesh.info().unwrap();
        near(info.signed_volume, 40., 1e-6);
        near(info.area, 88., 1e-6);
        assert_eq!(mesh.positions[0], mesh.positions[4]);
        assert_eq!(mesh.normals[0], mesh.normals[4]);
        assert_ne!(mesh.uv[0], mesh.uv[4]);
        near3(mesh.normals[25], [0., 0., 1.], 1e-6);
        near3(mesh.normals[29], [0., 0., -1.], 1e-6);
    }
}

#[test]
fn curve_conforms_every_vertex_and_produces_a_queryable_surface() {
    let mut t = Terrain::default();
    t.brushes
        .push(from(json!({"center":[0,-5],"radius":3,"add":0.7})));
    let sweep: Sweep = from(
        json!({"curve":{"conform":true,"points":[[0,0.2,0],[0,0.2,-5],[0,0.2,-10]],"widths":[2]},"segments":32}),
    );
    let generated = sweep.build(&t).unwrap();
    let mesh = &generated.levels[0];
    for &[x, y, z] in &mesh.positions {
        near(f64::from(y - t.height(x, z)), 0.2, 2e-6);
    }
    let mut physics = world::Physics::default();
    let anchor = mesh.info().unwrap().bounds.center();
    let body = world::Body {
        kind: world::BodyKind::Static,
        shape: mesh.collider(anchor).unwrap(),
        ..Default::default()
    };
    physics
        .insert("deck", &body, anchor, [0., 0., 0., 1.])
        .unwrap();
    let hit = physics
        .query(
            &t,
            &from(json!({"type":"ray","origin":[0,5,-5],"direction":[0,-1,0],"distance":10})),
        )
        .unwrap();
    assert_eq!(hit[0].id, "deck");
    near(f64::from(hit[0].point[1] - t.height(1., -5.)), 0.2, 1e-4);
    assert_eq!(hit[1].id, world::physics::GROUND_ID);
}

#[test]
fn repeated_deformed_and_rigid_meshes_follow_path_and_keep_uvs() {
    for deform in [false, true] {
        let repeat: Repeat = from(json!({
            "curve":line(),"deform":deform,"count":5,
            "mesh":{"positions":[[-1,0,0],[1,0,0],[1,0,-1],[-1,0,-1]],"indices":[0,1,2,2,3,0]}
        }));
        let mesh = repeat.build(&Terrain::default()).unwrap();
        assert_eq!(mesh.positions.len(), 20);
        for j in 0..4 {
            assert_eq!(mesh.positions[4 * j + 2], mesh.positions[4 * j + 5])
        }
        assert_eq!(mesh.uv[0], mesh.uv[4]);
        for &n in &mesh.normals {
            near3(n, [0., 1., 0.], 1e-6)
        }
        let mirrored = mesh
            .transformed(&Transform {
                scale: [-1., 2., 1.],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(&mirrored.indices[..3], &[0, 2, 1]);
        near3(mirrored.normals[0], [0., 1., 0.], 1e-6);
    }
}

#[test]
fn junction_shares_the_road_mouth_and_rejects_crossing_edges() {
    let mut join = Junction {
        mouths: vec![],
        center: None,
        uv_meters: [1.; 2],
    };
    for end in [[5., 0., 0.], [-5., 0., 0.], [0., 0., 5.], [0., 0., -5.]] {
        let sweep: Sweep = from(
            json!({"curve":{"points":[[0,0,0],end]},"start":1.,"profile":[[-0.5,0],[0,0.1],[0.5,0]]}),
        );
        join.mouths
            .push(sweep.build(&Terrain::default()).unwrap().mouths[0].clone());
    }
    let mesh = join.build().unwrap();
    for v in join.mouths.iter().flatten() {
        assert!(mesh.positions.contains(v));
    }
    assert!(mesh.normals.iter().all(|n| n[1] > 0.95));
    join.mouths[0].swap(0, 1);
    assert!(join.build().is_err());
}

mod polygons {
    use super::*;
    fn polygon(v: Value) -> PolygonResult {
        from::<Polygon>(v).build(&Terrain::default()).unwrap()
    }
    fn square() -> Value {
        json!({"outer":[[0,0],[0,10],[10,10],[10,0],[0,0]]})
    }
    fn annulus() -> Value {
        json!({"outer":[[0,0],[10,0],[10,10],[0,10]],"holes":[[[3,3],[7,3],[7,7],[3,7]]]})
    }
    #[test]
    fn boolean_operations_keep_holes_islands_and_lexical_order() {
        let base = square();
        let inside = json!({"outer":[[3,3],[3,7],[7,7],[7,3]]});
        let result = polygon(json!({"op":"subtract","regions":[base],"other":[inside]}));
        near(result.area(), 84., 1e-6);
        assert_eq!(result.regions[0].holes.len(), 1);
        let strip = json!({"outer":[[4,-1],[6,-1],[6,11],[4,11]]});
        for (op, expected, count) in [
            ("union", 96., 1),
            ("subtract", 72., 2),
            ("intersect", 12., 2),
            ("xor", 84., 5),
        ] {
            let input = json!({"op":op,"regions":result.regions,"other":[strip]});
            let out = polygon(input.clone());
            assert_eq!(out, polygon(input));
            near(out.area(), expected, 1e-6);
            assert_eq!(out.regions.len(), count, "{op} {out:?}");
        }
        let clip = polygon(json!({"op":"clip","regions":[base],"bounds":[1,-1,5,9]}));
        near(clip.area(), 36., 1e-6);
        let clipped =
            polygon(json!({"op":"clipPath","regions":[annulus()],"path":[[-3,5],[13,5]]}));
        assert_eq!(clipped.paths.len(), 2);
        let length = clipped
            .paths
            .iter()
            .map(|p| DVec2::from_array(p[0]).distance(DVec2::from_array(p[1])))
            .sum::<f64>();
        near(length, 6., 1e-6);
    }
    #[test]
    fn infinite_and_finite_cuts_and_offsets_report_collapses() {
        let square = square();
        let line = polygon(json!({"op":"split","regions":[square],"line":[[3,4],[3,5]]}));
        assert_eq!(line.regions.len(), 2);
        near(line.regions[0].area(), 30., 1e-4);
        let path =
            polygon(json!({"op":"split","regions":[annulus()],"path":[[3,-1],[4,5],[5,11]]}));
        assert_eq!(path.regions.len(), 2);
        near(path.area(), 84., 1e-5);
        for (distance, expected) in [(-1., 28.), (1., 140.), (-6., 0.)] {
            let result = polygon(json!({"op":"offset","regions":[annulus()],"distance":distance}));
            near(result.area(), expected, 1e-5);
            assert_eq!(result.collapsed, expected == 0.);
        }
    }
    #[test]
    fn triangle_centers_never_fill_holes_in_a_concave_polygon() {
        let r = json!({"outer":[[0,0],[4,0],[4,2],[2,2],[2,4],[0,4]],"holes":[[[0.5,0.5],[1.5,0.5],[1.5,1.5],[0.5,1.5]]]});
        let result = polygon(json!({"op":"triangulate","regions":[r],"height":3.}));
        let m = result.mesh.unwrap();
        near(m.info().unwrap().area, 11., 1e-6);
        for f in m.indices.chunks_exact(3) {
            let p = f
                .iter()
                .map(|&i| vector(m.positions[i as usize]))
                .sum::<DVec3>()
                / 3.;
            assert!(result.regions[0].contains([p.x, p.z]));
            assert_eq!(p.y, 3.);
        }
        for n in m.normals {
            assert_eq!(n, [0., 1., 0.]);
        }
    }
    #[test]
    fn reject_broken_rings_and_inverted_bounds() {
        for input in [
            json!({"op":"triangulate","regions":[{"outer":[[0,0],[3,2],[1,2],[2,0]]}]}),
            json!({"op":"triangulate","regions":[{"outer":[[0,0],[4,0],[0,4]],"holes":[[[1,1],[5,1],[1,2]]]}]}),
            json!({"op":"clip","bounds":[2,0,1,1],"regions":[square()]}),
            json!({"op":"offset","regions":[square()],"distance":0}),
            json!({"op":"split","regions":[square()],"line":[[0,1],[0,1]]}),
        ] {
            assert!(from::<Polygon>(input).build(&Terrain::default()).is_err());
        }
    }
}

fn brush(id: &str, x: f32, add: f32) -> Value {
    json!({"id":id,"input":{"type":"brush","value":{"center":[x,0],"radius":3,"add":add}}})
}
#[test]
fn layers_are_reversible_ordered_and_retain_manual_changes() {
    let mut t = Terrain::default();
    t.brushes
        .push(from(json!({"center":[40,0],"radius":1,"add":3})));
    let mut s = TerrainStack::default();
    let mut last = Changes::default();
    macro_rules! edit {
        ($v:expr) => {{
            (s, t, last) = s.apply(&t, from($v)).unwrap();
            let restored: TerrainStack = from(json!(s));
            assert_eq!(restored, s);
            near(t.height(40., 0.) as f64, 3., 1e-6);
            assert!(!last.affects([38., -2., 42., 2.]));
        }};
    }
    assert!(!last.all);
    edit!(brush("raise", 0., 2.));
    edit!(
        json!({"id":"flatten","input":{"type":"brush","value":{"center":[0,0],"radius":4,"level":5}}})
    );
    near(t.height(0., 0.) as f64, 5., 1e-6);
    edit!(json!({"id":"flatten","index":0}));
    assert_eq!(last.reused, ["flatten", "raise"]);
    near(t.height(0., 0.) as f64, 7., 1e-6);
    let mut change = brush("raise", 0., 4.);
    change["action"] = json!("override");
    edit!(change);
    edit!(brush("raise", 0., -2.));
    near(t.height(0., 0.) as f64, 9., 1e-6);
    edit!(json!({"id":"raise","action":"remove"}));
    assert!(s.orphans.contains_key("raise"));
    edit!(brush("raise", 0., -2.));
    assert!(s.orphans.is_empty());
    near(t.height(0., 0.) as f64, 9., 1e-6);
    edit!(json!({"id":"raise","action":"clearOverride"}));
    near(t.height(0., 0.) as f64, 3., 1e-6);
    let old = (s.clone(), t.clone());
    let mut bad = brush("raise", 0., 50.);
    bad["index"] = json!(7);
    assert!(s.apply(&t, from(bad)).is_err());
    assert_eq!((s, t), old);
}

#[test]
fn layer_dependency_changes_recompute_only_intersecting_curve_paths() {
    let s = TerrainStack::default();
    let t = Terrain::default();
    let (s, t, _) = s.apply(&t, from(brush("hill", 0., 1.))).unwrap();
    let path = |id: &str, x: f32| {
        json!({"id":id,"input":{"type":"curvePath","value":{
            "curve":{"points":[[x,0,-5],[x+1.,0,1],[x,0,6]],"conform":true},
            "width":1.,"segments":20
        }}})
    };
    let mut first = path("near", 0.);
    first["dependsOn"] = json!(["hill"]);
    let (s, t, _) = s.apply(&t, from(first)).unwrap();
    let (s, t, _) = s.apply(&t, from(path("far", 24.))).unwrap();
    let previous = t.paths.clone();
    let (s, t, e) = s.apply(&t, from(brush("hill", 0., 4.))).unwrap();
    assert_ne!(previous[0], t.paths[0]);
    assert_eq!(previous[1], t.paths[1]);
    assert_eq!(e.recomputed, ["hill", "near"]);
    assert_eq!(e.reused, ["far"]);
    assert!(s.apply(&t, from(json!({"id":"near","index":0}))).is_err());
    let (s, t, _) = s
        .apply(&t, from(json!({"id":"hill","enabled":false})))
        .unwrap();
    assert_eq!(s.layers[1].blocked_by, ["hill"]);
    assert_eq!(t.paths.len(), 1);
    let (s, t, _) = s
        .apply(&t, from(json!({"id":"hill","action":"remove"})))
        .unwrap();
    assert_eq!(s.layers[0].blocked_by, ["hill"]);
    let mut add = brush("hill", 0., 1.);
    add["index"] = json!(0);
    let (s, t, _) = s.apply(&t, from(add)).unwrap();
    assert!(s.layers[1].active);
    assert_eq!(t.paths, previous);
    let (same, rebuilt, _) = s.rebase(&t).unwrap();
    assert_eq!(same, s);
    assert_eq!(rebuilt, t);
}

#[test]
fn named_random_streams_resume_at_exact_offsets() {
    for (distribution, words) in [
        (json!({"type":"normal","mean":3,"deviation":1.5}), 512),
        (json!({"type":"uniform","min":5,"max":7}), 256),
        (
            json!({"type":"integer","min":-2147483648i64,"max":2147483647}),
            256,
        ),
        (json!({"type":"weighted","weights":[1,0,3,0]}), 256),
    ] {
        let request: RandomRequest = from(
            json!({"state":{"seed":7,"stream":"trees"},"distribution":distribution,"count":256}),
        );
        let expected = request.draw().unwrap();
        assert_eq!(expected.words, words);
        let mut first = request.clone();
        first.count = Some(59);
        let result = first.draw().unwrap();
        let mut more = request.clone();
        more.state = from(json!(result.next));
        more.count = Some(197);
        let rest = more.draw().unwrap();
        assert_eq!(expected.next, rest.next);
        let merged = result
            .values
            .into_iter()
            .chain(rest.values)
            .collect::<Vec<_>>();
        assert_eq!(merged, expected.values);
        let mut branch = request.clone();
        branch.state.stream = "weather".into();
        assert_ne!(branch.draw().unwrap().values, expected.values);
        if distribution["type"] == "weighted" {
            assert!(merged.iter().all(|v| *v == 0. || *v == 2.));
        }
    }
}
#[test]
fn seeded_noise_is_spatial_continuous_and_does_not_advance_a_stream() {
    let mut request: RandomRequest = from(json!({"state":{"seed":8,"cursor":123},"distribution":{
        "type":"noise","octaves":4,"wavelength":4,
        "points":[[0.1,0.2],[4.00001,-2.1],[3.99999,-2.1],[2.1,0.3],[0.1,0.2]]
    }}));
    let data = request.draw().unwrap();
    assert_eq!(data.words, 0);
    assert_eq!(data.next, request.state);
    assert_eq!(data.values[0], data.values[4]);
    near(data.values[1], data.values[2], 0.0001);
    assert_ne!(data.values[0], data.values[3]);
    request.state.cursor = 9000;
    assert_eq!(data.values, request.draw().unwrap().values);
    request.state.seed += 1;
    assert_ne!(data.values, request.draw().unwrap().values);
    let stream = RandomStream::new(request.state).unwrap();
    let mut branch = stream.fork(52);
    let state = branch.state().clone();
    assert_eq!(
        branch.unit().unwrap(),
        RandomStream::new(state).unwrap().unit().unwrap()
    );
}

#[test]
fn spatial_queries_use_authoritative_transforms_and_filters() {
    let mut p = world::fixtures::example();
    p.scene.entities.clear();
    p.game.terrain = Some(Terrain {
        elevation: 1.,
        ..Default::default()
    });
    for (id, x, sensor) in [("z", 1., false), ("a", -1., false), ("gate", 0., true)] {
        let e = from(json!({"id":id,"name":id,"tags":["fixture"],"components":{
            "Transform":{"translation":[x,2,0]},
            "Body":{"kind":"static","sensor":sensor,"shape":{"type":"sphere","radius":0.5}}
        }}));
        p.scene.entities.push(e);
    }
    let space = AuthoredSpace::new(&p).unwrap();
    let nearest = space
        .query(&from(
            json!({"type":"nearest","origin":[0,3,0],"filter":{"tags":["fixture"],"limit":1}}),
        ))
        .unwrap();
    assert_eq!(nearest.total, 2);
    assert!(nearest.truncated);
    assert_eq!(nearest.hits[0].id, "a");
    for (plane, origin, bounds, v) in [
        ("xy", [0, 3, 99], [-2, 2, 77, 2, 4, 88], 3.),
        ("xz", [0, 99, 0], [-2, 77, -1, 2, 88, 1], 0.),
    ] {
        let mut input = json!({"type":"nearest","origin":origin,"maxDistance":1.});
        assert_eq!(space.query(&from(input.clone())).unwrap().total, 0);
        input["plane"] = json!(plane);
        let projected = space.query(&from(input)).unwrap();
        assert_eq!(projected.total, 2);
        assert_eq!(projected.hits[0].id, "a");
        assert_eq!(projected.hits[0].distance, Some(1.));
        assert_eq!(projected.hits[0].position, [-1., 3., 0.]);
        let shape = json!({"type":"region","plane":plane,"bounds":bounds,"regions":[{
            "outer":[[-2,v-1.],[2,v-1.],[2,v+1.],[-2,v+1.]],
            "holes":[[[-0.4,v-0.4],[0.4,v-0.4],[0.4,v+0.4],[-0.4,v+0.4]]]
        }],"filter":{"sensors":true}});
        let region = space.query(&from(shape)).unwrap();
        assert_eq!(region.total, 2);
        assert_eq!(region.hits[1].id, "z");
    }
    let found = space
        .query(&from(json!({"type":"region","regions":[{
        "outer":[[-2,-1],[2,-1],[2,1],[-2,1]],
        "holes":[[[-0.4,-0.4],[0.4,-0.4],[0.4,0.4],[-0.4,0.4]]]
    }],"filter":{"sensors":true}})))
        .unwrap();
    assert_eq!(
        found.hits.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["a", "z"]
    );
    let hit = space
        .cast(&from(
            json!({"type":"ray","origin":[1,5,0],"direction":[0,-1,0],"distance":6}),
        ))
        .unwrap();
    assert_eq!(hit[0].id, "z");
    near(hit[0].point[1] as f64, 3.5, 1e-6);
    let rows = space
        .sample(
            &world::Navigation::cook(&p),
            &from(json!({"points":[[1,0],[70,30]],"overhead":4})),
        )
        .unwrap();
    assert_eq!(rows[0].height, Some(1.));
    assert_eq!(rows[0].normal, Some([0., 1., 0.]));
    assert_eq!(rows[0].surface.as_deref(), Some("turf"));
    assert_eq!(rows[0].overhead.as_ref().unwrap().id, "z");
    assert_eq!(rows[1].walkable, None);
    assert_eq!(rows[1].overhead, None);
}

#[test]
fn scatter_honors_mask_spacing_surface_normals_and_independent_slots() {
    let mut t = Terrain::default();
    t.brushes
        .push(from(json!({"center":[0,0],"radius":5,"add":1.5})));
    let mut spec: Scatter = from(
        json!({"state":{"seed":98,"stream":"canopy"},"count":128,"bounds":[-6,-6,6,6],
        "spacing":0.45,"regions":[{"outer":[[-5,-5],[5,-5],[5,5],[-5,5]],"holes":[[[-1,-1],[1,-1],[1,1],[-1,1]]]}],
        "alignNormal":true,"scale":[0.7,1.5]}),
    );
    let forest = spec.build(&t, 0., None).unwrap();
    assert!(forest.placements.len() > 100);
    assert!(forest.rejected.region > 0 && forest.rejected.spacing > 0);
    for (i, p) in forest.placements.iter().enumerate() {
        let [x, y, z] = p.transform.translation;
        assert!(spec.regions[0].contains([f64::from(x), f64::from(z)]));
        assert_eq!(y, t.height(x, z));
        near3(
            xyz(DQuat::from_array(p.transform.rotation.map(f64::from)) * DVec3::Y),
            t.normal(x, z).to_array(),
            1e-5,
        );
        for other in &forest.placements[..i] {
            let [u, _, v] = other.transform.translation;
            assert!((u - x).hypot(v - z) >= 0.4499)
        }
    }
    spec.spacing = 0.;
    let all = spec.build(&t, 0., None).unwrap();
    spec.count = 64;
    let first = spec.build(&t, 0., None).unwrap();
    spec.state = first.next;
    let last = spec.build(&t, 0., None).unwrap();
    assert_eq!(
        all.placements,
        first
            .placements
            .into_iter()
            .chain(last.placements)
            .collect::<Vec<_>>()
    );
    // On a Void baseline (e.g. when partitioned 3D mesh terrain replaces the legacy heightfield),
    // fallback scatter places upright instances at y = 0 without reporting legacy holes.
    assert!(serde_json::to_value(&all.rejected).unwrap().get("hole").is_none());
    t.form = world::Landform::Void;
    spec.state.cursor = 0;
    let void_scatter = spec.build(&t, 0., None).unwrap();
    assert_eq!(void_scatter.placements.len(), 64);
    assert!(void_scatter.placements.iter().all(|p| {
        p.transform.translation[1] == 0.
            && (DQuat::from_array(p.transform.rotation.map(f64::from)) * DVec3::Y - DVec3::Y)
                .length()
                < 1e-6
    }));
}

mod fitting {
    use super::*;
    use world::{
        Body, BodyKind, Physics, Shape,
        physics::{PhysicsQuery, QueryFilter},
    };

    fn prism() -> Mesh {
        let floor = [[0., 0.], [2., 0.], [2., 1.], [1., 1.], [1., 2.], [0., 2.]];
        let positions = [0., 1.]
            .into_iter()
            .flat_map(|y| floor.map(|[x, z]| [x, y, z]))
            .collect();
        let mut indices = vec![];
        for [a, b, c] in [[0, 1, 3], [1, 2, 3], [0, 3, 5], [3, 4, 5]] {
            indices.extend([a, b, c, c + 6, b + 6, a + 6]);
        }
        for i in 0..6 {
            let j = (i + 1) % 6;
            indices.extend([i, i + 6, j, j, i + 6, j + 6]);
        }
        Mesh {
            positions,
            indices,
            ..Default::default()
        }
    }
    fn fit(input: &Mesh, kind: FitKind) -> CollisionFit {
        FitSettings {
            kind,
            ..Default::default()
        }
        .fit(input)
        .unwrap()
    }
    fn hits(fit: &CollisionFit, x: f32, z: f32) -> usize {
        let mut p = Physics::new(Default::default()).unwrap();
        for (i, c) in fit.shapes.iter().enumerate() {
            p.insert(
                &format!("part{i}"),
                &Body {
                    kind: BodyKind::Static,
                    shape: c.shape.clone(),
                    ..Default::default()
                },
                c.translation,
                c.rotation,
            )
            .unwrap()
        }
        p.query(
            &Terrain::default(),
            &PhysicsQuery::Ray {
                origin: [x, 2., z],
                direction: [0., -1., 0.],
                distance: 3.,
                filter: QueryFilter {
                    terrain: false,
                    ..Default::default()
                },
            },
        )
        .unwrap()
        .len()
    }
    #[test]
    fn convex_solid_is_opt_in_and_refuses_oversized_hulls(){
        let input=prism();
        let shell=fit(&input,FitKind::Hull);
        let solid=fit(&input,FitKind::Convex);
        assert!(matches!(&shell.shapes[0].shape,world::Shape::Mesh{..}));
        assert!(matches!(&solid.shapes[0].shape,world::Shape::Convex{..}));
        near(solid.shapes[0].volume.unwrap(),3.5,1e-6);
        assert_eq!(hits(&solid,1.25,1.25),1);
        let mut cloud = Mesh::default();
        for i in 0..65 {
            // A strictly convex parabola and a single apex.
            let x = (i as f32-32.) / 32.;
            cloud.positions.push([x,x*x,0.]);
        }
        cloud.positions.push([0.,0.,1.]);
        let error=FitSettings{kind:FitKind::Convex,..Default::default()}.fit(&cloud).unwrap_err();
        assert!(error.contains("above 64/124"),"{error}");
    }

    #[test]
    fn compound_cook_preserves_the_notch_under_one_body() {
        let input=prism();
        let solid=fit(&input,FitKind::Compound);
        assert_eq!(solid.shapes.len(),1);
        near(solid.info.volume.unwrap(),3.,1e-6);
        assert_eq!(hits(&solid,1.25,1.25),0);
        assert_eq!(hits(&solid,0.25,1.25),1);
        assert_eq!(hits(&solid,1.25,0.25),1);
        let analysis=solid.shapes[0].shape.compound_properties(4.,[0.;3]).unwrap();
        assert_eq!(analysis.parts.len(),2);
        assert_eq!(solid.info.query_cost.body_checks,243);
        assert_eq!(solid.info.query_cost.peak_tests,2);
        assert_eq!(analysis.triangles,solid.info.collision_triangles);
        assert!(solid.info.residuals.unwrap().max_outside<1e-6);
        let mut w=Physics::default();
        w.insert("moving",&Body{shape:solid.shapes[0].shape.clone(),..Default::default()},[0.,2.,0.],[0.,0.,0.,1.]).unwrap();
    }

    #[test]
    fn convex_decomposition_fills_each_lobe_but_preserves_the_notch() {
        let input = prism();
        let full = fit(&input, FitKind::Hull);
        let split = fit(&input, FitKind::Decompose);
        assert_eq!(split.info.shape_count, 2);
        near(full.info.volume.unwrap(), 3.5, 1e-9);
        near(split.info.volume.unwrap(), 3., 1e-9);
        assert_eq!(hits(&full, 1.25, 1.25), 1);
        assert_eq!(hits(&split, 1.25, 1.25), 0);
        assert_eq!(hits(&split, 0.25, 1.25), 1);
        assert_eq!(hits(&split, 1.25, 0.25), 1);
        let exact = fit(&input, FitKind::Mesh);
        assert_eq!(hits(&exact, 1.25, 1.25), 0);
        assert_eq!(hits(&exact, 0.75, 1.25), 1);
        assert_eq!(split.info.query_cost.rays, 243);
        assert_eq!(split.info.query_cost.body_checks, 486);
        assert!(split.info.query_cost.narrow_phase_tests > 0);
        assert!(split.info.query_cost.peak_tests < split.info.collision_triangles);
        assert!(split.info.residuals.as_ref().unwrap().max_outside < 1e-6);
        for opts in [
            FitSettings {
                kind: FitKind::Decompose,
                max_shapes: 1,
                ..Default::default()
            },
            FitSettings {
                kind: FitKind::Decompose,
                tolerance: 0.3,
                ..Default::default()
            },
        ] {
            assert_eq!(opts.fit(&input).unwrap().shapes, full.shapes);
        }
    }
    #[test]
    fn rotated_capsule_and_oriented_bounds_enclose_source() {
        let q = DQuat::from_rotation_z(0.8);
        let positions = [-4., 4.]
            .into_iter()
            .flat_map(|y| {
                [-0.5, 0.5].into_iter().flat_map(move |x| {
                    [-0.5, 0.5].map(move |z| xyz(q * DVec3::new(x, y, z) + DVec3::new(12., 1., 0.)))
                })
            })
            .collect();
        let input = Mesh {
            positions,
            ..Default::default()
        };
        let rot = q.as_quat().to_array();
        let oriented = FitSettings {
            rotation: Some(rot),
            ..Default::default()
        }
        .fit(&input)
        .unwrap();
        near(oriented.info.volume.unwrap(), 8., 2e-5);
        let sphere = fit(&input, FitKind::Sphere);
        let automatic = fit(&input, FitKind::Capsule);
        let manual = FitSettings {
            kind: FitKind::Capsule,
            axis: Some([0., 1., 0.]),
            ..Default::default()
        }
        .fit(&input)
        .unwrap();
        let Shape::Capsule {
            radius,
            half_height,
        } = automatic.shapes[0].shape
        else {
            panic!()
        };
        near(f64::from(radius), 0.5f64.sqrt(), 1e-5);
        assert!(half_height > 3.99);
        assert!(
            automatic.info.volume < manual.info.volume
                && automatic.info.volume < sphere.info.volume
        );
        for candidate in [&oriented, &sphere, &automatic, &manual] {
            assert!(candidate.info.residuals.as_ref().unwrap().max_outside < 1e-8);
            assert_eq!(candidate.info.query_cost.peak_tests, 1);
        }
    }

    #[test]
    fn hull_is_order_independent_manifold_and_covers_random_clouds() {
        let mut key = 3719u32;
        let mut next = || {
            key = world::mix(key.wrapping_add(13));
            key as f32 / (u32::MAX as f32) * 2. - 1.
        };
        for round in 0..40 {
            let mut input = Mesh {
                positions: (0..(8 + round * 6))
                    .map(|_| [next(), next(), next()])
                    .collect(),
                ..Default::default()
            };
            let a = fit(&input, FitKind::Hull);
            assert_eq!(
                a.info.collision_triangles + 4,
                2 * a.info.collision_vertices
            );
            assert!(a.info.residuals.as_ref().unwrap().max_outside < 2e-6);
            input.positions.reverse();
            assert_eq!(a.shapes, fit(&input, FitKind::Hull).shapes);
        }
    }
    #[test]
    fn disconnected_diagonal_beams_separate_even_with_overlapping_axis_projections() {
        let mut source = Mesh::default();
        let q = DQuat::from_rotation_y(std::f64::consts::FRAC_PI_4);
        for offset in [-1., 1.] {
            let base = source.positions.len() as u32;
            for corner in 0..8 {
                let side = |m| if corner & m == 0 { -1. } else { 1. };
                source.positions.push(xyz(q * DVec3::new(
                    4. * side(1),
                    0.5 * side(2),
                    offset + 0.25 * side(4),
                )))
            }
            for [a, b, c, d] in [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [1, 3, 7, 5],
                [0, 4, 6, 2],
            ] {
                source.indices.extend([a, b, c, a, c, d].map(|i| base + i));
            }
        }
        let fit = fit(&source, FitKind::Decompose);
        assert_eq!(fit.shapes.len(), 2);
        near(fit.info.volume.unwrap(), 8., 1e-5);
        assert_eq!(hits(&fit, 0., 0.), 0);
    }
    #[test]
    fn transformed_sheet_retains_the_requested_thickness() {
        let q = DQuat::from_rotation_y(1.1) * DQuat::from_rotation_z(0.67);
        let source = Mesh {
            positions: [[0., 0.], [2., 0.], [2., 2.], [0., 2.]]
                .map(|[x, y]| xyz(DVec3::new(301., 15., 382.) + q * DVec3::new(x, y, 0.)))
                .to_vec(),
            ..Default::default()
        };
        let fit = fit(&source, FitKind::Hull);
        assert_eq!(fit.info.padded_hulls, 1);
        near(fit.info.volume.unwrap(), 0.04, 1e-5);
        assert!(fit.info.residuals.unwrap().max_outside < 0.00001);
    }
    #[test]
    fn planar_hulls_are_padded_and_bad_topology_rejected() {
        let mut source = Mesh {
            positions: vec![[0., 0., 0.], [2., 0., 0.], [0., 0., 2.]],
            ..Default::default()
        };
        let slab = fit(&source, FitKind::Hull);
        assert_eq!(slab.info.padded_hulls, 1);
        near(slab.info.volume.unwrap(), 0.02, 1e-8);
        assert_eq!(hits(&slab, 0.5, 0.5), 1);
        source.indices = vec![0, 1, 2, 0, 0, 1];
        assert_eq!(fit(&source, FitKind::Mesh).info.dropped_triangles, 1);
        source.positions[2] = [1., 0., 0.];
        for kind in [FitKind::Mesh, FitKind::Decompose, FitKind::Hull] {
            assert!(
                FitSettings {
                    kind,
                    ..Default::default()
                }
                .fit(&source)
                .is_err()
            );
        }
        source.indices[0] = 999;
        assert!(FitSettings::default().fit(&source).is_err());
    }
    #[test]
    fn lifted_fit_and_mesh_caps_accept_256_shapes_and_4m_vertices() {
        assert_eq!(MAX_VERTICES, 4_194_304);
        assert_eq!(MAX_INDICES, 12_582_912);
        let input = prism();
        for kind in [FitKind::Decompose, FitKind::Compound] {
            let ok = FitSettings {
                kind,
                max_shapes: 256,
                ..Default::default()
            }
            .fit(&input);
            assert!(ok.is_ok(), "{kind:?} with max_shapes=256 failed: {ok:?}");
            let over = FitSettings {
                kind,
                max_shapes: 257,
                ..Default::default()
            }
            .fit(&input);
            assert!(over.is_err(), "{kind:?} with max_shapes=257 should fail");
        }
    }
}
