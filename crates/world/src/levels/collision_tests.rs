use super::*;
use crate::physics::ContactPhase;
use crate::{Body, BodyAction, BodyKind, Physics, Shape};

fn selection(src: &str, configure: impl FnOnce(&mut Value)) -> Project {
    let mut cfg = base();
    cfg["collision"] = json!({"tags":["solid"],"margin":2});
    configure(&mut cfg);
    let mut p = scene(src, cfg);
    let e = p
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "door")
        .unwrap();
    e.tags.push("solid".into());
    e.components.transform.translation = [-14.25, 2., -1.125];
    p
}

#[test]
fn owner_terrain_transforms_and_reference_lifetime_are_independent() {
    let p = selection(CROSSING, |_| {});
    preflight(&p).unwrap();
    let mut r = run(&p);
    let door = |r: &Run| game(r).physics.pose("door").unwrap().translation;
    // Dock elevation 0, hall elevation 2. In dock, the hall's real height
    // still governs the borrowed body's position.
    assert_eq!(door(&r), [17.75, 4., -1.125]);
    assert_eq!(game(&r).physics.cell_owner("door"), Some("hall"));
    assert!(!game(&r).poses.contains_key("door"));
    assert_eq!(
        r.level_view().unwrap()["refs"]["door"]["collision"]["borrowed"],
        true
    );
    r.advance(7).unwrap();
    assert_eq!(door(&r), [-14.25, 4., -1.125]);
    assert!(game(&r).poses.contains_key("door"));
    assert_eq!(
        r.level_view().unwrap()["refs"]["door"]["collision"]["borrowed"],
        false
    );
    r.advance(5).unwrap();
    assert_eq!(door(&r), [17.75, 4., -1.125]);
    assert!(!game(&r).poses.contains_key("door"));
}

#[test]
fn tiled_surface_pivot_matches_with_relief_and_fractional_offsets() {
    let mut p = selection(CROSSING, |g| {
        g["terrain"] = json!({"segments":64,"relief":2.51,"seed":187})
    });
    p.game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .scenes
        .get_mut("hall")
        .unwrap()
        .terrain = None;
    let mut r = run(&p);
    let y = game(&r).physics.pose("door").unwrap().translation[1];
    assert_ne!(y, 2.);
    r.advance(7).unwrap();
    assert_eq!(game(&r).physics.pose("door").unwrap().translation[1], y);
}

#[test]
fn selection_uses_referenced_vertices_and_excludes_other_floors() {
    let mut p = selection(CROSSING, |_| {});
    let wall = p
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "door")
        .unwrap();
    let body = wall.components.body.as_mut().unwrap();
    // All referenced vertices land beyond +18 m. An unused vertex, pivot
    // or mesh bounding sphere would each create a false positive.
    body.shape = Shape::Mesh {
        vertices: vec![[2., 0., 0.], [2., 0., 1.], [2., 1., 0.], [-5., 0., 0.]],
        triangles: vec![[0, 1, 2]],
    };
    let mut r = run(&p);
    assert!(game(&r).physics.pose("door").is_none());
    r.advance(7).unwrap();
    assert!(game(&r).physics.pose("door").is_some());
    for row in [
        json!([2000000001, 1, -1900000000]),
        json!([2000000002, 0, -1900000000]),
    ] {
        let p = selection("return {step(){return {}}}", |g| g["origins"]["hall"] = row);
        assert!(game(&run(&p)).physics.pose("door").is_none());
    }
}

fn contact_scene(offset: f32) -> Physics {
    let mut w = Physics::new(Default::default()).unwrap();
    let q = [0., 0., 0., 1.];
    let floor = Body {
        kind: BodyKind::Static,
        shape: Shape::Box {
            half_extents: [3., 0.5, 1.],
        },
        ..Default::default()
    };
    w.insert("floor", &floor, [16. + offset, 2., 0.], q)
        .unwrap();
    w.bind_cell("floor", "hall").unwrap();
    w.insert("actor", &Body::default(), [16.75 + offset, 3., 0.], q)
        .unwrap();
    w
}

#[test]
fn preserve_only_copresent_contacts_without_an_explicit_placement() {
    let mut src = contact_scene(0.);
    let terrain = crate::Terrain::default();
    for _ in 0..90 {
        src.step(&terrain, 0.).unwrap()
    }
    let mut cfg = base();
    cfg["collision"] = json!({"tags":["solid"]});
    let grid: Grid = serde_json::from_value(cfg).unwrap();
    let mut request: Request =
        serde_json::from_value(json!({"to":"hall","carry":{"entities":["actor"],"rebase":true}}))
            .unwrap();
    assert_eq!(src.events().len(), 1);
    assert!(src.pose("actor").unwrap().sleeping);
    let mut dst = contact_scene(-32.);
    dst.transfer_solids(&src, &grid, "dock", "hall", &request)
        .unwrap();
    assert_eq!(dst.pose("actor").unwrap().support.as_deref(), Some("floor"));
    assert_eq!(dst.events()[0].point[0], src.events()[0].point[0] - 32.);
    dst.step(&terrain, 0.).unwrap();
    assert_eq!(dst.events()[0].phase, ContactPhase::Stay);
    assert!(dst.pose("actor").unwrap().sleeping);
    let mut wrong = contact_scene(-32.01);
    assert!(
        wrong
            .transfer_solids(&src, &grid, "dock", "hall", &request)
            .is_err()
    );
    request.place.insert("actor".into(), Default::default());
    let mut teleported = contact_scene(-32.);
    teleported
        .transfer_solids(&src, &grid, "dock", "hall", &request)
        .unwrap();
    assert!(teleported.pose("actor").unwrap().support.is_none());
    assert!(teleported.events().is_empty());
    assert!(!teleported.pose("actor").unwrap().sleeping);
    teleported.step(&terrain, 0.).unwrap();
    assert_eq!(teleported.events()[0].phase, ContactPhase::Begin);
}

#[test]
fn authority_survives_checkpoint_and_rejects_dynamic_or_missing_targets() {
    let src = contact_scene(0.);
    let json = serde_json::to_value(&src).unwrap();
    let mut w: Physics = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(src, w);
    assert_eq!(w.cell_owner("floor"), Some("hall"));
    for action in [
        BodyAction::Enabled(false),
        BodyAction::Rotation([0., 1., 0., 0.]),
        BodyAction::Teleport {
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
        },
    ] {
        assert!(w.apply("floor", action).unwrap_err().contains("immutable"));
        assert_eq!(src, w);
    }
    for id in ["actor", "missing"] {
        let mut data = json.clone();
        data["cellOwners"][id] = json!("hall");
        assert!(serde_json::from_value::<Physics>(data).is_err());
    }
}

#[test]
fn continuous_contact_and_mask_through_a_diagonal_corner() {
    for (mask, blocked) in [(4, true), (1, false)] {
        let mut p = selection("return {step(){return {}}}", |grid| {
            grid["origins"]["hall"] = json!([2000000001, 0, -1899999999]);
        });
        for e in &mut p.scene.entities {
            if e.id == "hero" {
                e.components.transform.translation = [14.125, 4., 14.125];
                let b = e.components.body.as_mut().unwrap();
                b.velocity = [420., 0., 420.];
                b.ccd = true;
                b.mask = mask;
            } else if e.id == "door" {
                e.components.transform.translation[2] = -14.25;
                let b = e.components.body.as_mut().unwrap();
                b.shape = Shape::Box {
                    half_extents: [0.01, 1., 2.],
                };
                b.layer = 4;
            }
        }
        let mut r = run(&p);
        assert_eq!(game(&r).physics.cell_owner("door"), Some("hall"));
        r.step().unwrap();
        let w = &game(&r).physics;
        assert_eq!(status(&r).id, "dock");
        let point = w.pose("hero").unwrap().translation;
        assert_eq!(point[0] < 17.75, blocked, "{point:?}");
        assert_eq!(
            w.events()
                .iter()
                .any(|e| (e.a == "door" || e.b == "door") && e.phase == ContactPhase::Begin),
            blocked
        );
    }
}
