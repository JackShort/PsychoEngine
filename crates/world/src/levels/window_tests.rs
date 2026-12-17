use super::*;
use crate::levels::window::Segment;

fn window_game() -> Project {
    let mut cfg = base();
    cfg["terrain"] = json!({"segments":32,"relief":0.61,"seed":619});
    cfg["visibility"] = json!({"tags":["indoors","marker"],"limit":16});
    let mut p = scene(CROSSING, cfg);
    let hall = p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .scenes
        .get_mut("hall")
        .unwrap();
    hall.terrain = Some(
        serde_json::from_value(json!({
            "turf":"#12AC69",
            "brushes":[{"center":[-10,2],"radius":5,"add":1.88}],
            "paths":[{"width":2,"points":[[-16,1],[-9,2],[-3,-8]]}]
        }))
        .unwrap(),
    );
    for id in ["inside", "door", "marker"] {
        let e = p.scene.entities.iter_mut().find(|e| e.id == id).unwrap();
        e.components.visual =
            Some(serde_json::from_value(json!({"kind":"box","color":"#ABBACC"})).unwrap());
    }
    p.scene
        .entities
        .iter_mut()
        .find(|e| e.id == "beacon")
        .unwrap()
        .tags
        .push("marker".into());
    p
}

#[test]
fn overlapping_lattices_share_exact_samples_normals_paths_and_appearance() {
    let p = window_game();
    p.validate().unwrap();
    preflight(&p).unwrap();
    let a = project(&p, "dock").unwrap();
    let b = project(&p, "hall").unwrap();
    let a = a.game.terrain();
    let b = b.game.terrain();
    let pa = a.cell_patch.as_deref().unwrap();
    let pb = b.cell_patch.as_deref().unwrap();
    assert_eq!(pa.samples, 99 * 99);
    assert_eq!(pa.owners.len(), 2);
    assert_eq!(pa.shared_samples, 33);
    assert_eq!(pa.max_gap, 0.);
    assert_eq!(pa.owners["hall"], [1, 0]);
    assert_eq!(pb.owners["dock"], [-1, 0]);
    assert!(a.height(22., 2.) > 1.2);
    for j in -48..=48 {
        for i in -16..=48 {
            assert_eq!(pa.colors(i, j), pb.colors(i - 32, j));
            let (x, z) = (i as f32, j as f32);
            for k in [0., 0.125, 0.75] {
                assert_eq!(a.height(x + k, z), b.height(x - 32. + k, z));
                assert_eq!(a.normal(x + k, z), b.normal(x - 32. + k, z));
                assert_eq!(a.road(x + k, z), b.road(x - 32. + k, z));
            }
        }
    }
    let a2 = project(&p, "dock").unwrap();
    assert_eq!(a, a2.game.terrain());
}

#[test]
fn arbitrary_height_source_still_matches_each_triangle_plane() {
    let p = window_game();
    let a = project(&p, "hall").unwrap();
    let t = a.game.terrain();
    let mut nonplanar = 0;
    for i in -16..16 {
        for j in -16..16 {
            let (x, z) = (i as f32, j as f32);
            let [a, b, c, d] = [
                t.height(x, z),
                t.height(x + 1., z),
                t.height(x + 1., z + 1.),
                t.height(x, z + 1.),
            ];
            if (a + c - b - d).abs() > 0.001 {
                nonplanar += 1;
            }
            assert!((t.height(x + 0.75, z + 0.25) - (a * 0.25 + b * 0.50 + c * 0.25)).abs() < 1e-6);
            assert!((t.height(x + 0.25, z + 0.75) - (a * 0.25 + d * 0.50 + c * 0.25)).abs() < 1e-6);
        }
    }
    assert!(nonplanar > 200);
}

#[test]
fn mismatched_tiles_refuse_a_crack_and_support_explicit_weld_tolerance() {
    let mut p = window_game();
    let levels = p.game.play.as_mut().unwrap().levels.as_mut().unwrap();
    levels
        .scenes
        .get_mut("hall")
        .unwrap()
        .terrain
        .as_mut()
        .unwrap()
        .elevation = 0.025;
    assert!(p.validate().unwrap_err().contains("terrain seam"));
    let error = project(&p, "dock").unwrap_err();
    assert!(error.contains("terrain seam") && error.contains("hall") && error.contains("dock"));
    let levels = p.game.play.as_mut().unwrap().levels.as_mut().unwrap();
    levels
        .cells
        .as_mut()
        .unwrap()
        .terrain
        .as_mut()
        .unwrap()
        .max_seam = 0.03;
    let a = project(&p, "dock").unwrap();
    let b = project(&p, "hall").unwrap();
    assert_eq!(a.game.terrain().cell_patch.as_ref().unwrap().max_gap, 0.025);
    for z in -16..16 {
        assert_eq!(
            a.game.terrain().height(16., z as f32),
            b.game.terrain().height(-16., z as f32)
        );
    }
}
#[test]
fn noncanonical_windows_are_refused_and_global_extremes_never_wrap() {
    for bad in [
        json!({"segments":9}),
        json!({"segments":0}),
        json!({"segments":256}),
        json!({"relief":33}),
        json!({"maxSeam":-0.1}),
    ] {
        let mut cfg = base();
        cfg["terrain"] = bad;
        assert!(
            project(&scene(CROSSING, cfg), "dock")
                .unwrap_err()
                .contains("cells.terrain")
        );
    }
    let mut p = window_game();
    let grid = p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap();
    grid.origins.insert("dock".into(), [i32::MAX, 12, i32::MIN]);
    grid.origins.insert("hall".into(), [i32::MIN, 12, i32::MIN]);
    grid.size = 2048;
    grid.terrain.as_mut().unwrap().segments = 16;
    let q = presentation(&p, "dock").unwrap();
    let patch = q.game.terrain().cell_patch.as_ref().unwrap();
    assert_eq!(patch.owners.len(), 1);
    assert_eq!(patch.spacing, 128.);
    assert!(q.by_id("door").is_none());
    assert!(q.game.terrain().normal(3035., -3022.).is_finite());
    q.game.terrain().validate().unwrap();
}

#[test]
fn standins_strip_behavior_and_respect_hierarchy_budget_and_ownership() {
    let mut p = window_game();
    let mut child = p.by_id("marker").unwrap().clone();
    child.id = "panel".into();
    child.parent = Some("door".into());
    p.scene.entities.push(child);
    let c = config(&p).unwrap();
    let layout = Layout::new(&p, c).unwrap();
    let mut active = layout.project(&p, c, "dock").unwrap();
    let count = active.scene.entities.len();
    assert!(active.by_id("door").is_none() && active.by_id("inside").is_none());
    let stats = layout.append_scenery(&p, c, &mut active).unwrap();
    assert_eq!(
        (stats.roots, stats.entities, stats.skipped_dynamic),
        (1, 2, 1)
    );
    assert_eq!(stats.sample["door"], "hall");
    let e = active.by_id("door").unwrap();
    let t = &e.components;
    assert!(t.body.is_none() && t.collider.is_none() && t.driver.is_none() && t.visual.is_some());
    assert!(e.tags.is_empty() && t.custom.is_empty());
    assert_eq!(t.transform.translation, [37., 2., 0.]);
    assert_eq!(
        active.by_id("panel").unwrap().parent.as_deref(),
        Some("door")
    );
    assert!(active.by_id("inside").is_none());
    assert_eq!(active.scene.entities.len(), count + 2);
    let mut r = run(&p);
    assert_eq!(r.level_members(), Some(count));
    assert!(r.level_project("dock").unwrap().by_id("door").is_none());
    assert_eq!(r.level_presentation("dock").unwrap(), active);
    assert_eq!(
        r.level_view().unwrap()["refs"]["door"]["status"],
        "unloaded"
    );
    assert!(!game(&r).poses.contains_key("door"));
    r.advance(5).unwrap();
    let cold = presentation(&p, "hall").unwrap();
    r.prepare_level();
    assert_eq!(r.level_presentation("hall").unwrap(), cold);
    r.advance(2).unwrap();
    assert_eq!(r.level_presentation("hall").unwrap(), cold);
    let grid = p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap();
    grid.visibility.as_mut().unwrap().limit = 1;
    assert!(presentation(&p, "dock").unwrap().by_id("door").is_none());
}

#[test]
fn segment_reports_unassigned_intervals_corner_ties_and_endpoints() {
    let p = window_game();
    let c = config(&p).unwrap();
    let layout = Layout::new(&p, c).unwrap();
    let scene = layout.project(&p, c, "dock").unwrap();
    let trace = |from, to| layout.trace(c, &scene, Segment { from, to });
    let a = trace([0., 0., 0.], [80., 0., 0.]).unwrap();
    assert_eq!(a.lookups, 3);
    assert_eq!(
        a.intervals
            .iter()
            .map(|s| s.owner.as_deref())
            .collect::<Vec<_>>(),
        [Some("dock"), Some("hall"), None]
    );
    assert_eq!(a.intervals[0].metres, 16.);
    assert_eq!(a.intervals[1].start, 0.2);
    assert_eq!(
        a.intervals[1].ground,
        Some(scene.game.terrain().height(32., 0.))
    );
    assert_eq!(a.intervals[2].ground, None);
    assert!((a.unowned_metres - 32.).abs() < 1e-10);
    let b = trace([16., 0., 16.], [-48., 0., -48.]).unwrap();
    assert_eq!(b.lookups, 2);
    assert_eq!(b.intervals[0].owner.as_deref(), Some("dock"));
    assert_eq!(b.intervals[1].start, 0.5);
    let c = trace([-16., 0., -16.], [16., 0., -16.]).unwrap();
    assert_eq!(c.intervals.len(), 1);
    assert_eq!(c.to.cell, g_origin(1));
    assert!(trace([0.; 3], [0.; 3]).is_err());
    assert!(trace([-9999.; 3], [9999.; 3]).is_err());
}
fn g_origin(i: i32) -> [i32; 3] {
    [2_000_000_000 + i, 0, -1_900_000_000]
}

#[test]
fn adjacent_camera_preserves_interpolation_and_a_script_can_cut_deliberately() {
    for cut in [false, true] {
        let src = r#"return {step(f){
            if(f.tick===1)return {level:{to:"hall",carry:{camera:true,rebase:true}}}
            if(f.tick===3)return {camera:{eye:[-31,4,8],target:[-31,0,0],fov:50,cut:CUT}}
            return {}
        }}"#
        .replace("CUT", if cut { "true" } else { "false" });
        let p = scene(&src, base());
        let mut r = run(&p);
        r.advance(3).unwrap();
        let a = game(&r);
        assert_eq!(a.camera.cut, cut);
        assert_eq!(a.previous_camera.eye, [-32., 4., 8.]);
        assert_eq!(
            a.camera.interpolated(&a.previous_camera, 0.5).eye[0],
            if cut { -31. } else { -31.5 }
        );
        let digest = r.state.clone();
        r.seek(2).unwrap();
        r.advance(1).unwrap();
        assert_eq!(r.state, digest);
    }
}

#[test]
fn seam_ray_and_fast_body_agree_in_both_coordinate_frames() {
    let p = window_game();
    let hit = |level: &str, x: f32| {
        let scene = project(&p, level).unwrap();
        let mut physics = crate::Physics::default();
        let t = scene.game.terrain();
        let z = 0.375;
        let query = crate::physics::PhysicsQuery::Ray {
            origin: [x, 8., z],
            direction: [0., -1., 0.],
            distance: 20.,
            filter: Default::default(),
        };
        let hits = physics.query(t, &query).unwrap();
        assert_eq!(hits.len(), 1);
        let ground = &hits[0];
        assert_eq!(ground.id, "@terrain");
        assert!((ground.point[1] - t.height(x, z)).abs() < 0.0005);
        let body = crate::Body {
            shape: crate::Shape::Sphere { radius: 0.35 },
            velocity: [0., -125., 0.],
            ccd: true,
            lock_rotation: true,
            ..Default::default()
        };
        physics
            .insert("ball", &body, [x, 1.55, z], [0., 0., 0., 1.])
            .unwrap();
        physics.step(t, -10.).unwrap();
        let state = physics.pose("ball").unwrap();
        let [a, b, c] = state.translation;
        assert!(b > t.height(a, c) + 0.34);
        (ground.point[1], state.translation, state.velocity)
    };
    let a = hit("dock", 16.);
    let b = hit("hall", -16.);
    assert_eq!(a.0, b.0);
    assert!((a.1[0] - b.1[0] - 32.).abs() <= 0.0001);
    for i in 0..3 {
        if i > 0 {
            assert!((a.1[i] - b.1[i]).abs() < 0.0001);
        }
        assert!((a.2[i] - b.2[i]).abs() < 0.0001);
    }
}

#[test]
fn static_projection_without_tiles_preserves_surface_relative_height() {
    let mut p = window_game();
    let grid = p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap();
    grid.origins
        .insert("hall".into(), [2_000_000_001, 1, -1_900_000_000]);
    assert!(presentation(&p, "dock").unwrap().by_id("door").is_none());
    let config = p.game.play.as_mut().unwrap().levels.as_mut().unwrap();
    config.cells.as_mut().unwrap().terrain = None;
    config
        .scenes
        .get_mut("hall")
        .unwrap()
        .terrain
        .as_mut()
        .unwrap()
        .elevation = 3.;
    config.scenes.get_mut("dock").unwrap().terrain = Some(crate::Terrain {
        elevation: 1.5,
        ..Default::default()
    });
    let scene = presentation(&p, "dock").unwrap();
    let e = scene.by_id("door").unwrap();
    let [x, y, z] = e.components.transform.translation;
    assert_eq!([x, z], [37., 0.]);
    assert_eq!(y + scene.game.terrain().height(x, z), 37.);
    let cfg = p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap();
    cfg.visibility.as_mut().unwrap().tags.clear();
    assert!(p.validate().unwrap_err().contains("cells.visibility"));
}
