use super::*;
use crate::ground::{Surfaces, Tile};
use crate::terrain::{Brush, Trail};

fn two_triangle_mesh_body() -> Body {
    // Square in XZ at y = 0 split along diagonal (0)-(2):
    // tri 0: [0, 1, 2] = (0,0,0), (2,0,0), (2,0,2)  -> x > z half
    // tri 1: [0, 2, 3] = (0,0,0), (2,0,2), (0,0,2)  -> z > x half
    Body {
        kind: BodyKind::Static,
        shape: Shape::Mesh {
            vertices: vec![
                [0., 0., 0.],
                [2., 0., 0.],
                [2., 0., 2.],
                [0., 0., 2.],
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
        },
        surface: Some("stone".into()),
        surfaces: vec!["wood".into(), "glass".into()],
        triangle_surfaces: vec![0, NO_SURFACE],
        triangle_sections: vec![2, 5],
        uvs: vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
        ..Default::default()
    }
}

fn convex_box(center: [f32; 3], half: [f32; 3]) -> Shape {
    let [cx, cy, cz] = center;
    let [hx, hy, hz] = half;
    Shape::Convex {
        vertices: vec![
            [cx - hx, cy - hy, cz - hz],
            [cx + hx, cy - hy, cz - hz],
            [cx + hx, cy + hy, cz - hz],
            [cx - hx, cy + hy, cz - hz],
            [cx - hx, cy - hy, cz + hz],
            [cx + hx, cy - hy, cz + hz],
            [cx + hx, cy + hy, cz + hz],
            [cx - hx, cy + hy, cz + hz],
        ],
        triangles: vec![
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [3, 7, 6],
            [3, 6, 2],
            [0, 4, 7],
            [0, 7, 3],
            [1, 2, 6],
            [1, 6, 5],
        ],
    }
}

#[test]
fn mesh_raycast_reports_triangle_section_surface_and_barycentric_uv() {
    let mut w = Physics::default();
    let mesh = two_triangle_mesh_body();
    w.insert("floor", &mesh, [0.; 3], IDENTITY).unwrap();

    // Centroid of tri 0: ((0+2+2)/3, 0, (0+0+2)/3) = (4/3, 0, 2/3)
    // UVs of tri 0: (0,0), (1,0), (1,1) -> centroid UV = (2/3, 1/3)
    let c0 = w
        .query(&void(), &ray([4. / 3., 5., 2. / 3.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(c0.len(), 1);
    let h0 = &c0[0];
    assert_eq!(h0.id, "floor");
    assert_eq!(h0.triangle, Some(0));
    assert_eq!(h0.section, Some(2));
    assert_eq!(h0.surface.as_deref(), Some("wood"));
    assert_eq!(h0.part, None);
    let uv0 = h0.uv.expect("mesh uv");
    near(uv0[0], 2. / 3., 1e-4);
    near(uv0[1], 1. / 3., 1e-4);
    assert!(h0.valid());

    // Off-center point in tri 1: weights (0.2, 0.3, 0.5) on vertices 0, 2, 3:
    // pos = 0.2*(0,0,0) + 0.3*(2,0,2) + 0.5*(0,0,2) = (0.6, 0, 1.6)
    // uv  = 0.2*(0,0) + 0.3*(1,1) + 0.5*(0,1) = (0.3, 0.8)
    // tri 1 has NO_SURFACE -> falls back to Body.surface ("stone")!
    let c1 = w
        .query(&void(), &ray([0.6, 5., 1.6], [0., -1., 0.]))
        .unwrap();
    assert_eq!(c1.len(), 1);
    let h1 = &c1[0];
    assert_eq!(h1.triangle, Some(1));
    assert_eq!(h1.section, Some(5));
    assert_eq!(h1.surface.as_deref(), Some("stone"));
    assert_eq!(h1.part, None);
    let uv1 = h1.uv.expect("mesh uv");
    near(uv1[0], 0.3, 1e-4);
    near(uv1[1], 0.8, 1e-4);

    // Back-face hit from below produces identical triangle, section, surface and UV.
    let below = w
        .query(&void(), &ray([0.6, -5., 1.6], [0., 1., 0.]))
        .unwrap();
    assert_eq!(below[0].triangle, Some(1));
    assert_eq!(below[0].section, Some(5));
    assert_eq!(below[0].surface.as_deref(), Some("stone"));
    let uv_below = below[0].uv.expect("back-face uv");
    near(uv_below[0], 0.3, 1e-4);
    near(uv_below[1], 0.8, 1e-4);

    // QueryIndex and FrameQueries match Physics::query bit-for-bit.
    let q = ray([0.6, 5., 1.6], [0., -1., 0.]);
    assert_eq!(w.query_index().query(&void(), &q).unwrap(), c1);
    let frame = FrameQueries::default();
    assert_eq!(frame.cast(&w, &void(), &q).unwrap(), c1);
}

#[test]
fn transformed_mesh_uv_and_sweep_overlap_propagate_metadata() {
    let mut w = Physics::default();
    let mesh = two_triangle_mesh_body();
    let offset = [4., 2., -3.];
    let rot = q_y(std::f64::consts::FRAC_PI_2);
    w.insert("deck", &mesh, offset, rot).unwrap();

    // Local point (1.5, 0, 0.5) lies in tri 0 with uv (0.75, 0.25).
    let local = dvec3(1.5, 0., 0.5);
    let world = vec(offset) + quat(rot) * local;
    let start = arr(world + V::Y * 3.);

    // Raycast against rotated + translated mesh.
    let r = w.query(&void(), &ray(start, [0., -1., 0.])).unwrap();
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].triangle, Some(0));
    assert_eq!(r[0].section, Some(2));
    assert_eq!(r[0].surface.as_deref(), Some("wood"));
    let r_uv = r[0].uv.expect("transformed ray uv");
    near(r_uv[0], 0.75, 1e-4);
    near(r_uv[1], 0.25, 1e-4);

    // Sphere sweep onto the same point on tri 0.
    let sw = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: sphere(0.25),
                translation: start,
                rotation: IDENTITY,
                displacement: [0., -5., 0.],
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(sw.len(), 1);
    assert_eq!(sw[0].triangle, Some(0));
    assert_eq!(sw[0].section, Some(2));
    assert_eq!(sw[0].surface.as_deref(), Some("wood"));
    assert_eq!(sw[0].part, None);
    let sw_uv = sw[0].uv.expect("sweep uv");
    near(sw_uv[0], 0.75, 1e-3);
    near(sw_uv[1], 0.25, 1e-3);

    // Overlap with sphere touching tri 1 (local (0.5, 0, 1.5) -> uv (0.25, 0.75)).
    let local_1 = dvec3(0.5, 0.1, 1.5);
    let world_1 = arr(vec(offset) + quat(rot) * local_1);
    let ov = w
        .query(
            &void(),
            &PhysicsQuery::Overlap {
                shape: sphere(0.25),
                translation: world_1,
                rotation: IDENTITY,
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(ov.len(), 1);
    assert_eq!(ov[0].triangle, Some(1));
    assert_eq!(ov[0].section, Some(5));
    assert_eq!(ov[0].surface.as_deref(), Some("stone"));
    assert_eq!(ov[0].part, None);
    let ov_uv = ov[0].uv.expect("overlap uv");
    near(ov_uv[0], 0.25, 1e-3);
    near(ov_uv[1], 0.75, 1e-3);

    // Compound probe sweeping against mesh must report mesh triangle and NOT probe part!
    let probe = Shape::Compound {
        parts: vec![
            convex_box([-0.2, 0., 0.], [0.15, 0.15, 0.15]),
            convex_box([0.2, 0., 0.], [0.15, 0.15, 0.15]),
        ],
    };
    let cmp_sw = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: probe.clone(),
                translation: start,
                rotation: IDENTITY,
                displacement: [0., -5., 0.],
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(cmp_sw.len(), 1);
    assert_eq!(cmp_sw[0].triangle, Some(0));
    assert_eq!(cmp_sw[0].part, None);
    assert_eq!(cmp_sw[0].surface.as_deref(), Some("wood"));
    assert!(cmp_sw[0].uv.is_some());

    // Compound probe overlapping mesh must also report mesh triangle and NOT probe part.
    let cmp_ov = w
        .query(
            &void(),
            &PhysicsQuery::Overlap {
                shape: probe,
                translation: world_1,
                rotation: IDENTITY,
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(cmp_ov.len(), 1);
    assert_eq!(cmp_ov[0].triangle, Some(1));
    assert_eq!(cmp_ov[0].part, None);
    assert_eq!(cmp_ov[0].surface.as_deref(), Some("stone"));
}

#[test]
fn compound_queries_report_part_index_and_surface_fallback() {
    let mut w = Physics::default();
    let compound = Body {
        kind: BodyKind::Static,
        shape: Shape::Compound {
            parts: vec![
                convex_box([-1., 0., 0.], [0.5, 0.5, 0.5]),
                convex_box([1., 0., 0.], [0.5, 0.5, 0.5]),
            ],
        },
        surface: Some("metal".into()),
        part_surfaces: vec![Some("wood".into()), None],
        ..Default::default()
    };
    w.insert("gate", &compound, [0.; 3], IDENTITY).unwrap();
    w.insert(
        "box",
        &Body {
            kind: BodyKind::Static,
            shape: cube(0.5, 0.5, 0.5),
            surface: Some("brick".into()),
            ..Default::default()
        },
        [0., 0., 5.],
        IDENTITY,
    )
    .unwrap();

    // Ray hitting part 0 -> surface "wood", part 0.
    let h0 = w.query(&void(), &ray([-1., 3., 0.], [0., -1., 0.])).unwrap();
    assert_eq!(h0.len(), 1);
    assert_eq!(h0[0].part, Some(0));
    assert_eq!(h0[0].surface.as_deref(), Some("wood"));
    assert_eq!(h0[0].triangle, None);
    assert_eq!(h0[0].section, None);
    assert_eq!(h0[0].uv, None);

    // Ray hitting part 1 -> falls back to Body.surface "metal", part 1.
    let h1 = w.query(&void(), &ray([1., 3., 0.], [0., -1., 0.])).unwrap();
    assert_eq!(h1.len(), 1);
    assert_eq!(h1[0].part, Some(1));
    assert_eq!(h1[0].surface.as_deref(), Some("metal"));

    // Sweep hitting part 0 vs part 1.
    let sw0 = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: sphere(0.2),
                translation: [-1., 3., 0.],
                rotation: IDENTITY,
                displacement: [0., -4., 0.],
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(sw0[0].part, Some(0));
    assert_eq!(sw0[0].surface.as_deref(), Some("wood"));

    let sw1 = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: sphere(0.2),
                translation: [1., 3., 0.],
                rotation: IDENTITY,
                displacement: [0., -4., 0.],
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(sw1[0].part, Some(1));
    assert_eq!(sw1[0].surface.as_deref(), Some("metal"));

    // Overlap touching part 0 vs part 1.
    let ov0 = w
        .query(
            &void(),
            &PhysicsQuery::Overlap {
                shape: sphere(0.3),
                translation: [-1., 0.6, 0.],
                rotation: IDENTITY,
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(ov0[0].part, Some(0));
    assert_eq!(ov0[0].surface.as_deref(), Some("wood"));

    let ov1 = w
        .query(
            &void(),
            &PhysicsQuery::Overlap {
                shape: sphere(0.3),
                translation: [1., 0.6, 0.],
                rotation: IDENTITY,
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(ov1[0].part, Some(1));
    assert_eq!(ov1[0].surface.as_deref(), Some("metal"));

    // Compound probe sweeping against a primitive box must NOT report probe's part index.
    let probe = compound.shape.clone();
    let box_hit = w
        .query(
            &void(),
            &PhysicsQuery::Sweep {
                shape: probe,
                translation: [0., 3., 5.],
                rotation: IDENTITY,
                displacement: [0., -4., 0.],
                filter: QueryFilter::default(),
            },
        )
        .unwrap();
    assert_eq!(box_hit.len(), 1);
    assert_eq!(box_hit[0].id, "box");
    assert_eq!(box_hit[0].part, None);
    assert_eq!(box_hit[0].surface.as_deref(), Some("brick"));
}

#[test]
fn primitive_bodies_and_terrain_surface_resolution() {
    // Default terrain without surfaces or terrain_surface keeps surface: None.
    let mut w = Physics::default();
    w.insert(
        "crate",
        &Body {
            kind: BodyKind::Static,
            shape: cube(0.5, 0.5, 0.5),
            surface: Some("bark".into()),
            ..Default::default()
        },
        [0., 2., 0.],
        IDENTITY,
    )
    .unwrap();
    w.insert("plain", &solid(sphere(0.5)), [3., 2., 0.], IDENTITY)
        .unwrap();
    let flat = Terrain::default();
    let hits = w.query(&flat, &ray([0., 5., 0.], [0., -1., 0.])).unwrap();
    assert_eq!(hits[0].id, "crate");
    assert_eq!(hits[0].surface.as_deref(), Some("bark"));
    assert_eq!(hits[0].triangle, None);
    assert_eq!(hits[0].part, None);
    assert_eq!(hits[0].section, None);
    assert_eq!(hits[0].uv, None);
    assert_eq!(hits[1].id, GROUND_ID);
    assert_eq!(hits[1].surface, None);

    // Primitive without surface omits all optional fields in serialized JSON.
    let plain_hit = &w.query(&void(), &ray([3., 5., 0.], [0., -1., 0.])).unwrap()[0];
    let json = serde_json::to_value(plain_hit).unwrap();
    let obj = json.as_object().unwrap();
    for key in ["surface", "triangle", "part", "section", "uv"] {
        assert!(!obj.contains_key(key), "unexpected key {key} in {json}");
    }

    // PhysicsConfig.terrain_surface provides fallback surface on terrain hits.
    let w_cfg = Physics::new(PhysicsConfig {
        terrain_surface: Some("dirt".into()),
        ..Default::default()
    })
    .unwrap();
    let h_fb = w_cfg
        .query(&flat, &ray([0., 5., 0.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(h_fb[0].id, GROUND_ID);
    assert_eq!(h_fb[0].surface.as_deref(), Some("dirt"));

    // Terrain with configured surfaces resolves ground, trail, rock and shore deterministically.
    let rich_terrain = Terrain {
        form: Landform::Flat,
        water: crate::Water::Sea,
        elevation: 1.0,
        surfaces: Some(Surfaces {
            ground: Tile {
                material: "turf_mat".into(),
                meters: 4.,
            },
            trail: Some(Tile {
                material: "gravel_mat".into(),
                meters: 2.,
            }),
            variation: None,
            rock: Some(Tile {
                material: "cliff_mat".into(),
                meters: 4.,
            }),
            shore: Some(Tile {
                material: "sand_mat".into(),
                meters: 3.,
            }),
            cover: vec![],
        }),
        paths: vec![Trail {
            points: vec![[10., -5.], [10., 5.]],
            width: 2.0,
        }],
        brushes: vec![
            // Steep mound at (-10, 0) to trigger rock slope
            Brush {
                center: [-10., 0.],
                radius: 2.0,
                core: 0.0,
                add: 5.0,
                level: None,
            },
            // Basin dipping to sea level at (0, 12) to trigger shore
            Brush {
                center: [0., 12.],
                radius: 4.0,
                core: 0.5,
                add: -1.0,
                level: None,
            },
        ],
        ..Default::default()
    };
    rich_terrain.validate().unwrap();
    let ground_hit = w_cfg
        .query(&rich_terrain, &ray([0., 10., 0.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(ground_hit[0].surface.as_deref(), Some("turf_mat"));

    let trail_hit = w_cfg
        .query(&rich_terrain, &ray([10., 10., 0.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(trail_hit[0].surface.as_deref(), Some("gravel_mat"));

    let rock_hit = w_cfg
        .query(&rich_terrain, &ray([-9., 15., 0.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(rock_hit[0].surface.as_deref(), Some("cliff_mat"));

    let shore_hit = w_cfg
        .query(&rich_terrain, &ray([0., 10., 12.], [0., -1., 0.]))
        .unwrap();
    assert_eq!(shore_hit[0].surface.as_deref(), Some("sand_mat"));
}

#[test]
fn surface_and_mesh_metadata_validation_rejects_malformed_inputs() {
    let base_mesh = two_triangle_mesh_body();
    assert!(base_mesh.validate().is_ok());

    // Invalid surface names
    for bad in ["", " ", "wood/oak", "../etc", "-dash", &"a".repeat(65)] {
        let mut b = solid(sphere(0.5));
        b.surface = Some(bad.into());
        assert!(b.validate().is_err(), "expected error for surface {bad:?}");

        let mut cfg = PhysicsConfig::default();
        cfg.terrain_surface = Some(bad.into());
        assert!(cfg.validate().is_err(), "expected error for terrainSurface {bad:?}");
    }

    // Mismatched triangle_surfaces length
    let mut bad = base_mesh.clone();
    bad.triangle_surfaces = vec![0];
    assert!(bad.validate().is_err());

    // Out-of-bounds palette index
    let mut bad = base_mesh.clone();
    bad.triangle_surfaces = vec![0, 9];
    assert!(bad.validate().is_err());

    // Palette without triangle_surfaces
    let mut bad = base_mesh.clone();
    bad.triangle_surfaces.clear();
    assert!(bad.validate().is_err());

    // Invalid palette surface name
    let mut bad = base_mesh.clone();
    bad.surfaces[0] = "bad name!".into();
    assert!(bad.validate().is_err());

    // Mismatched triangle_sections length
    let mut bad = base_mesh.clone();
    bad.triangle_sections = vec![0, 1, 2];
    assert!(bad.validate().is_err());

    // Mismatched uvs length
    let mut bad = base_mesh.clone();
    bad.uvs.pop();
    assert!(bad.validate().is_err());

    // Non-finite and out-of-range UVs
    for bad_uv in [[f32::NAN, 0.], [0., f32::INFINITY], [20_000., 0.]] {
        let mut bad = base_mesh.clone();
        bad.uvs[0] = bad_uv;
        assert!(bad.validate().is_err());
    }

    // Mesh metadata on non-mesh body
    let mut bad = solid(cube(1., 1., 1.));
    bad.uvs = vec![[0., 0.]];
    assert!(bad.validate().is_err());

    // Compound part_surfaces on non-compound body
    let mut bad = solid(cube(1., 1., 1.));
    bad.part_surfaces = vec![Some("wood".into())];
    assert!(bad.validate().is_err());

    // Compound part_surfaces length mismatch & invalid name
    let compound = Shape::Compound {
        parts: vec![
            convex_box([-1., 0., 0.], [0.5, 0.5, 0.5]),
            convex_box([1., 0., 0.], [0.5, 0.5, 0.5]),
        ],
    };
    let mut bad = solid(compound.clone());
    bad.part_surfaces = vec![Some("wood".into())];
    assert!(bad.validate().is_err());
    bad.part_surfaces = vec![Some("wood".into()), Some("bad/surface".into())];
    assert!(bad.validate().is_err());

    // Hit::valid rejects invalid optional metadata
    let valid_hit = Hit {
        id: "a".into(),
        sensor: false,
        point: [0.; 3],
        normal: [0., 1., 0.],
        distance: 1.,
        fraction: 0.5,
        penetration: 0.,
        surface: Some("wood".into()),
        triangle: Some(0),
        part: None,
        section: Some(0),
        uv: Some([0.5, 0.5]),
        region: None,
        bone: None,
    };
    assert!(valid_hit.valid());
    let mut h = valid_hit.clone();
    h.uv = Some([f32::NAN, 0.]);
    assert!(!h.valid());
    let mut h = valid_hit.clone();
    h.surface = Some("bad surface".into());
    assert!(!h.valid());
    let mut h = valid_hit.clone();
    h.triangle = Some(MAX_MESH_TRIANGLES as u32);
    assert!(!h.valid());
    let mut h = valid_hit;
    h.part = Some(convex::MAX_PARTS as u32);
    assert!(!h.valid());
}

#[test]
fn backwards_compat_serialization_and_checkpoint_roundtrip() {
    // Existing Body JSON without surface/mesh metadata round-trips without adding new keys.
    let legacy_body = solid(sphere(0.5));
    let v = serde_json::to_value(&legacy_body).unwrap();
    let obj = v.as_object().unwrap();
    for key in [
        "surface",
        "partSurfaces",
        "surfaces",
        "triangleSurfaces",
        "triangleSections",
        "uvs",
    ] {
        assert!(!obj.contains_key(key), "legacy body emitted {key}");
    }
    assert_eq!(serde_json::from_value::<Body>(v).unwrap(), legacy_body);

    // Existing Hit JSON without optional fields deserializes cleanly.
    let legacy_hit: Hit = serde_json::from_str(
        r#"{"id":"wall","sensor":false,"point":[1,0,0],"normal":[-1,0,0],"distance":1,"fraction":0.5,"penetration":0}"#,
    )
    .unwrap();
    assert_eq!(legacy_hit.surface, None);
    assert_eq!(legacy_hit.triangle, None);
    assert_eq!(legacy_hit.part, None);
    assert_eq!(legacy_hit.section, None);
    assert_eq!(legacy_hit.uv, None);
    assert!(legacy_hit.valid());

    // Checkpoint round-trip with rich mesh metadata, negative zero UV canonicalization,
    // and character controller Movement.hits carrying triangle/section/surface/uv.
    let mut mesh = two_triangle_mesh_body();
    mesh.uvs[0] = [-0.0, -0.0];
    let mut w = Physics::default();
    w.insert("floor", &mesh, [0.; 3], IDENTITY).unwrap();
    w.insert("runner", &walker(), [1.2, 0.76, 0.4], IDENTITY)
        .unwrap();
    w.apply(
        "runner",
        BodyAction::MoveAndSlide(CharacterMove {
            displacement: [0.05, -0.1, 0.],
            ..Default::default()
        }),
    )
    .unwrap();
    w.step(&void(), 0.).unwrap();
    let m = w.pose("runner").unwrap().movement.as_ref().unwrap();
    assert!(m.grounded);
    let floor_hit = m.hits.iter().find(|h| h.id == "floor").expect("floor hit");
    assert_eq!(floor_hit.triangle, Some(0));
    assert_eq!(floor_hit.section, Some(2));
    assert_eq!(floor_hit.surface.as_deref(), Some("wood"));
    assert!(floor_hit.uv.is_some());

    let bytes = serde_json::to_vec(&w).unwrap();
    let restored: Physics = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(restored, w);
    assert_eq!(crate::fingerprint(&restored), crate::fingerprint(&w));
    // Canonicalized -0.0 -> +0.0 on uvs.
    assert_eq!(
        restored.body("floor").unwrap().uvs[0].map(f32::to_bits),
        [0.0f32.to_bits(), 0.0f32.to_bits()]
    );
}

#[test]
fn psychoscript_scene_and_frame_queries_receive_rich_hit_metadata() {
    use serde_json::json;
    let script = r#"
function step(f) {
  const [m0, m1, comp] = f.scene([
    {type:"ray", origin:[4/3, 5, 2/3], direction:[0, -1, 0], distance:10, filter:{terrain:false}},
    {type:"ray", origin:[0.6, 5, 1.6], direction:[0, -1, 0], distance:10, filter:{terrain:false}},
    {type:"ray", origin:[10, 5, 0], direction:[0, -1, 0], distance:10, filter:{terrain:false}}
  ])
  return {
    queries: {
      deferred: {type:"ray", origin:[4/3, 5, 2/3], direction:[0, -1, 0], distance:10, filter:{terrain:false}}
    },
    state: {
      m0: m0[0],
      m1: m1[0],
      comp: comp[0],
      deferred: (f.hits.deferred && f.hits.deferred[0]) || null
    }
  }
}
return {step}
"#;
    let floor = two_triangle_mesh_body();
    let gate = Body {
        kind: BodyKind::Static,
        shape: Shape::Compound {
            parts: vec![
                convex_box([-1., 0., 0.], [0.5, 0.5, 0.5]),
                convex_box([1., 0., 0.], [0.5, 0.5, 0.5]),
            ],
        },
        surface: Some("metal".into()),
        part_surfaces: vec![Some("wood".into()), None],
        ..Default::default()
    };
    let project: crate::Project = serde_json::from_value(json!({
        "game": {
            "schema": 1, "scene": "stage", "id": "hits", "name": "Hit metadata",
            "seed": 11, "tickLimit": 60, "armies": [], "rules": "logic",
            "environment": {}, "terrain": {"form": "void"},
            "play": {"sdk": {"version": 1}, "physics": {"gravity": [0, 0, 0]}}
        },
        "scripts": {"logic": script},
        "scene": {
            "schema": 1, "scene": "stage",
            "entities": [
                {"id": "cam", "name": "cam", "components": {
                    "Transform": {"translation": [0, 3, 6]},
                    "Camera": {"target": [0, 0, 0], "fov": 52}
                }},
                {"id": "floor", "name": "floor", "components": {
                    "Transform": {"translation": [0, 0, 0]},
                    "Body": floor
                }},
                {"id": "gate", "name": "gate", "components": {
                    "Transform": {"translation": [9, 0, 0]},
                    "Body": gate
                }}
            ]
        }
    }))
    .unwrap();
    let linked = crate::sdk::link(&project, script).unwrap();
    let mut run = crate::Run::new(&project, &crate::cook_rules(&linked).unwrap(), 11, 0).unwrap();
    run.advance(2).unwrap();
    let state = &run.state.play.as_ref().unwrap().state;
    assert_eq!(state["m0"]["surface"], "wood");
    assert_eq!(state["m0"]["triangle"], 0);
    assert_eq!(state["m0"]["section"], 2);
    assert!(state["m0"].get("part").is_none());
    near(state["m0"]["uv"][0].as_f64().unwrap() as f32, 2. / 3., 1e-4);
    near(state["m0"]["uv"][1].as_f64().unwrap() as f32, 1. / 3., 1e-4);

    assert_eq!(state["m1"]["surface"], "stone");
    assert_eq!(state["m1"]["triangle"], 1);
    assert_eq!(state["m1"]["section"], 5);

    // Gate is at X=9, so ray at X=10 hits part 1 (local +1) -> falls back to "metal".
    assert_eq!(state["comp"]["part"], 1);
    assert_eq!(state["comp"]["surface"], "metal");
    assert!(state["comp"].get("triangle").is_none());

    // Deferred query result in f.hits carries the same metadata.
    assert_eq!(state["deferred"]["surface"], "wood");
    assert_eq!(state["deferred"]["triangle"], 0);
    assert_eq!(state["deferred"]["section"], 2);
    assert!(state["deferred"]["uv"].is_array());
}
