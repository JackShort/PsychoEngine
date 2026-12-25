use super::*;
use world::{Body, BodyAction};
fn parse<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}
fn flat() -> Terrain {
    parse(json!({"form":"flat","water":"dry"}))
}
fn open() -> Config {
    parse(json!({"bounds":[-6,-4,6,4]}))
}
fn lane() -> Config {
    parse(json!({"bounds":[-6,-1,6,1]}))
}
fn world() -> Physics {
    let mut p = Physics::default();
    p.insert(
        "walker",
        &Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            },
            ..Default::default()
        },
        [-4.25, 0.9, 0.25],
        UNIT,
    )
    .unwrap();
    p
}
fn wall(p: &mut Physics, id: &str, kind: BodyKind, center: Point, size: Point) {
    p.insert(
        id,
        &Body {
            kind,
            shape: Shape::Box { half_extents: size },
            ..Default::default()
        },
        center,
        UNIT,
    )
    .unwrap()
}
fn plan(m: &Mesh, t: &Terrain, p: &Physics) -> Value {
    m.route(
        t,
        p,
        &parse(json!({"actor":"walker","to":[4.25,0,0.25]})),
        MAX_EXPANSIONS,
    )
    .unwrap()
}
fn prove(m: &Mesh, t: &Terrain, p: &Physics, changes: Value) -> Value {
    let src = p.clone();
    let proof = parse(
        json!({"actor":"walker","goal":{"to":[4.25,0,0.25]},"changes":changes,"ticks":400,"stride":55}),
    );
    let result = m.prove(t, -2., p, 0, &proof).unwrap();
    assert_eq!(src, *p);
    result
}
#[test]
fn bakes_convex_floors_refines_portals_and_follows_the_controller() {
    let t = flat();
    let mut p = world();
    let empty = Mesh::bake(&open(), &t, -2., &p).unwrap();
    assert_eq!(empty.layers["walk"].polygons.len(), 1);
    wall(&mut p, "pier", BodyKind::Static, [0., 1., 0.], [1., 1., 1.]);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let l = &m.layers["walk"];
    assert!(l.polygons.len() >= 4 && l.portals.len() > 3);
    let a = plan(&m, &t, &p);
    assert_eq!(a, plan(&m, &t, &p));
    assert!(
        a["reachable"] == true && a["cost"].as_f64().unwrap() > 8.5,
        "{a}"
    );
    assert!(a.get("polygons").is_none());
    let named = m.route(&t, &p, &parse(json!({"actor":"walker","to":[4.25,0,0.25],"polygons":true})), MAX_EXPANSIONS).unwrap();
    assert!(named["polygons"].as_array().unwrap().len() > 1 && named["path"] == a["path"]);
    let validation = m
        .check(&t, &p, &parse(json!({"ticket":a["ticket"]})))
        .unwrap();
    assert_eq!(validation["valid"], true);
    let proof = prove(&m, &t, &p, json!([]));
    assert_eq!(proof["controllerVerified"], true, "{proof}");
    assert!(proof["maxPenetration"].as_f64().unwrap() < 0.001);
}
#[test]
fn affected_corridors_invalidate_unrelated_motion_does_not_stop_travel() {
    let t = flat();
    let mut p = world();
    wall(
        &mut p,
        "crate",
        BodyKind::Kinematic,
        [0., 1., 3.],
        [0.5, 1., 0.7],
    );
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let a = plan(&m, &t, &p);
    let req: Check = parse(json!({"ticket":a["ticket"]}));
    let move_to = |z| BodyAction::Teleport {
        translation: [0., 1., z],
        rotation: UNIT,
    };
    p.apply("crate", move_to(-3.)).unwrap();
    let untouched = m.check(&t, &p, &req).unwrap();
    assert_eq!(untouched["valid"], true);
    assert_eq!(untouched["changed"], true);
    let proof = prove(
        &m,
        &t,
        &p,
        json!([{"tick":10,"id":"crate","action":move_to(0.)}]),
    );
    assert!(
        proof["agent"]["invalidations"] == 1 && proof["controllerVerified"] == true,
        "{proof}"
    );
    p.apply("crate", move_to(0.)).unwrap();
    let blocked = m.check(&t, &p, &req).unwrap();
    assert_eq!(blocked["valid"], false);
    assert_eq!(blocked["blocked"]["body"], "crate");
    let b = plan(&m, &t, &p);
    assert!(b["cost"].as_f64().unwrap() > a["cost"].as_f64().unwrap());
    assert_ne!(a["navigationRevision"], b["navigationRevision"]);
}
#[test]
fn access_gate_is_directional_and_reopens_on_a_tick() {
    let t = flat();
    let mut p = world();
    let mut c = lane();
    wall(
        &mut p,
        "gate",
        BodyKind::Static,
        [0., 1., 0.],
        [0.1, 1., 1.],
    );
    c.links = parse(json!([{"kind":"door","id":"arch","body":"gate","width":2,
        "from":[-0.75,0,0.25],"to":[0.75,0,0.25],"bidirectional":false}]));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let a = plan(&m, &t, &p);
    assert!(
        a["reachable"] == false && !a["blockers"].as_array().unwrap().is_empty(),
        "{a}"
    );
    let proof = prove(
        &m,
        &t,
        &p,
        json!([{"tick":31,"id":"gate","action":BodyAction::Enabled(false)}]),
    );
    assert_eq!(proof["controllerVerified"], true, "{proof}");
    assert_eq!(proof["links"], json!(["arch"]));
    p.apply("gate", BodyAction::Enabled(false)).unwrap();
    let open = plan(&m, &t, &p);
    assert_eq!(open["via"][0]["id"], "arch");
    p.apply(
        "walker",
        BodyAction::Teleport {
            translation: [4.25, 0.9, 0.25],
            rotation: UNIT,
        },
    )
    .unwrap();
    let reverse = m
        .route(
            &t,
            &p,
            &parse(json!({"actor":"walker","to":[-4.25,0,0.25]})),
            1000,
        )
        .unwrap();
    assert_eq!(reverse["reachable"], false);
}
#[test]
fn controller_steps_over_a_real_curb_and_respects_lower_headroom() {
    let t = flat();
    let mut p = world();
    let mut c = lane();
    wall(
        &mut p,
        "step",
        BodyKind::Static,
        [0., 0.09, 0.],
        [0.9, 0.09, 1.],
    );
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let run = prove(&m, &t, &p, json!([]));
    assert!(
        run["controllerVerified"] == true && run["steppedTicks"].as_u64().unwrap() > 0,
        "{run}"
    );
    wall(
        &mut p,
        "overhang",
        BodyKind::Static,
        [0., 1.45, 0.],
        [1., 0.1, 1.],
    );
    c.profiles.insert(
        "small".into(),
        Profile {
            radius: 0.2,
            height: 0.85,
            ..Default::default()
        },
    );
    let tunnel = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_eq!(plan(&tunnel, &t, &p)["reachable"], false);
    let route = tunnel
        .route(
            &t,
            &p,
            &parse(json!({"profile":"small","from":[-3.25,0,0.25],"to":[3.25,0,0.25]})),
            300,
        )
        .unwrap();
    assert_eq!(route["reachable"], true, "{route}");
}
#[test]
fn bounded_progress_survives_snapshot_and_has_no_starvation() {
    let t = flat();
    let mut p = world();
    let mut cfg = open();
    cfg.expansions_per_tick = 2;
    p.insert(
        "peer",
        p.body("walker").cloned().as_ref().unwrap(),
        [-4.25, 0.9, -1.25],
        UNIT,
    )
    .unwrap();
    let m = Mesh::bake(&cfg, &t, -2., &p).unwrap();
    let req: Request = parse(json!({"actor":"walker","to":[4.25,0,0.25]}));
    let fast = m.route(&t, &p, &req, 1).unwrap();
    assert_eq!(fast["status"], "budget");
    assert!(fast["reachable"].is_null());
    let goals = parse(json!({"walker":{"to":[4.25,0,0.25]},"peer":{"to":[4.25,0,-1.25]}}));
    let mut a = Agents::default();
    for tick in 1..=26 {
        let mut b: Agents = serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
        let first = a.moves(&m, &t, &p, tick, &goals).unwrap();
        let second = b.moves(&m, &t, &p, tick, &goals).unwrap();
        assert_eq!(first, second);
        assert_eq!(a, b);
        assert!(a.summary()["spent"].as_u64().unwrap() <= 2);
    }
    assert_eq!(a.report("walker").unwrap()["status"], "moving");
    assert_eq!(a.report("peer").unwrap()["status"], "moving");

    // A follower that stops for good joins the obstacles, which is no change
    // for itself. It does not plan again.
    let mut sealed = p.clone();
    wall(&mut sealed, "seal", BodyKind::Static, [0., 1., 0.], [0.1, 1., 8.]);
    let apart = Mesh::bake(&open(), &t, -2., &sealed).unwrap();
    let goals = parse(json!({"walker":{"to":[4.25,0,0.25]}}));
    let mut a = Agents::default();
    for tick in 1..=30 {
        a.moves(&apart, &t, &sealed, tick, &goals).unwrap();
    }
    let r = a.report("walker").unwrap();
    assert_eq!([&r["plans"], &r["status"]], [&json!(1), &json!("blocked")]);

    // A goal with a budget gives up on its own, waits, and tries again only
    // after a change. A goal that moves does not start the count again.
    let seek = |a: &mut Agents, tick, x: f32, budget: usize| {
        *a = serde_json::from_slice(&serde_json::to_vec(a).unwrap()).unwrap();
        let goals = parse(json!({"walker":{"to":[x,0,0.25],"budget":budget},"peer":{"to":[4.25,0,-1.25]}}));
        a.moves(&m, &t, &p, tick, &goals).unwrap();
        let r = a.report("walker").unwrap();
        (r["status"].as_str().unwrap().to_string(), r["blocked"]["reason"].clone(), r["search"]["retryIn"].as_u64().unwrap())
    };
    let gave_up = |wait| ("blocked".to_string(), json!("expansionLimit"), wait);
    let mut a = Agents::default();
    for tick in 1..=30 {
        seek(&mut a, tick, if tick % 2 == 0 { 4.25 } else { 3.75 }, 3);
    }
    let wait = seek(&mut a, 31, 4.25, 3);
    assert_eq!(wait, gave_up(wait.2));
    assert!((1..60).contains(&wait.2));
    for tick in 32..=200 {
        seek(&mut a, tick, 4.25, 3);
    }
    assert_eq!(seek(&mut a, 201, 4.25, 3), gave_up(0));
    let total = a.report("walker").unwrap()["totalExpansions"].clone();
    for tick in 202..=300 {
        assert_eq!(seek(&mut a, tick, 4.25, 3), gave_up(0));
    }
    assert_eq!(a.report("walker").unwrap()["totalExpansions"], total);
    let found = (301..=340).any(|tick| seek(&mut a, tick, 4.25, 1000).0 == "moving");
    assert!(found, "{:?}", a.report("walker"));
}

fn docks() -> (Terrain, Physics) {
    let t = parse(json!({"form":"void","water":"dry"}));
    let mut p = world();
    wall(
        &mut p,
        "west",
        BodyKind::Static,
        [-3.5, -0.25, 0.],
        [2.5, 0.25, 1.],
    );
    wall(
        &mut p,
        "east",
        BodyKind::Static,
        [3.5, -0.25, 0.],
        [2.5, 0.25, 1.],
    );
    (t, p)
}
#[test]
fn moving_bridge_cannot_connect_two_islands_until_present() {
    let (t, mut p) = docks();
    let mut c = lane();
    wall(
        &mut p,
        "bridge",
        BodyKind::Kinematic,
        [0., -0.10, 2.],
        [1., 0.10, 0.95],
    );
    c.links = parse(json!([{"id":"crossing","kind":"platform","body":"bridge",
        "from":[-1.25,0,0.25],"to":[1.25,0,0.25]}]));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let wait = plan(&m, &t, &p);
    assert_eq!(wait["reachable"], false, "{wait}");
    assert_eq!(wait["blockers"][0]["reason"], "platformAway");
    p.apply(
        "bridge",
        BodyAction::Teleport {
            translation: [0., -0.10, 0.],
            rotation: UNIT,
        },
    )
    .unwrap();
    let moving = prove(&m, &t, &p, json!([]));
    assert!(moving["controllerVerified"] == true, "{moving}");
    assert_eq!(moving["supports"], json!(["bridge", "east", "west"]));

    // Decks that touch need no bridge, wherever the seam lies in a cell.
    // A narrow gap between them stays closed.
    for (at, gap, reachable) in [(0., 0., true), (0.25, 0., true), (0.1, 0., true), (-0.15, 0.3, false)] {
        let (_, mut p) = docks();
        for (id, x) in [("west", at - 2.5), ("east", at + gap + 2.5)] {
            p.apply(id, BodyAction::Teleport { translation: [x, -0.25, 0.], rotation: UNIT }).unwrap();
        }
        let m = Mesh::bake(&lane(), &t, -2., &p).unwrap();
        for (from, to) in [(-1.75, 1.75), (1.75, -1.75)] {
            p.apply("walker", BodyAction::Teleport { translation: [from, 0.9, 0.25], rotation: UNIT }).unwrap();
            let route = m.route(&t, &p, &parse(json!({"actor":"walker","to":[to,0,0.25]})), MAX_EXPANSIONS).unwrap();
            assert_eq!(route["reachable"], reachable, "{at} {gap} {route}");
        }
    }
}

#[test]
fn ferry_link_walks_on_rides_platform_velocity_and_disembarks() {
    let (t, mut p) = docks();
    let mut c = lane();
    wall(
        &mut p,
        "ferry",
        BodyKind::Kinematic,
        [-0.5, -0.10, 0.],
        [0.5, 0.1, 0.95],
    );
    c.links = parse(json!([{"id":"sail","kind":"platform","body":"ferry",
        "from":[-1.25,0,0.25],"to":[1.25,0,0.25],
        "ride":{"board":[-0.5,0,0.25],"exit":[0.5,0,0.25],"tolerance":0.02}}]));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let proof = prove(
        &m,
        &t,
        &p,
        json!([
            {"tick":95,"id":"ferry","action":BodyAction::Velocity([1.,0.,0.])},
            {"tick":155,"id":"ferry","action":BodyAction::Velocity([0.,0.,0.])}
        ]),
    );
    assert_eq!(proof["controllerVerified"], true, "{proof}");
    assert!(
        proof["phases"]["riding"].as_u64().unwrap_or(0) > 45,
        "{proof}"
    );
    assert_eq!(proof["links"], json!(["sail"]));
    assert_eq!(proof["supports"], json!(["east", "ferry", "west"]));

    // Departure while the rider is on the deck but has not reached the
    // boarding marker. Continue walking relative to the moving platform.
    let early = prove(
        &m,
        &t,
        &p,
        json!([
            {"tick":70,"id":"ferry","action":BodyAction::Velocity([1.,0.,0.])},
            {"tick":130,"id":"ferry","action":BodyAction::Velocity([0.,0.,0.])}
        ]),
    );
    assert_eq!(early["controllerVerified"], true, "{early}");
    assert_eq!(early["supports"], json!(["east", "ferry", "west"]));
    wall(
        &mut p,
        "crate",
        BodyKind::Kinematic,
        [1.25, 0.6, 2.5],
        [0.2, 0.6, 0.4],
    );
    let obstructed = prove(
        &m,
        &t,
        &p,
        json!([
                {"tick":70,"id":"ferry","action":BodyAction::Velocity([1.,0.,0.])},
                {"tick":90,"id":"crate","action":BodyAction::Teleport{translation:[1.25,0.6,0.25], rotation:UNIT}},
                {"tick":130,"id":"ferry","action":BodyAction::Velocity([0.,0.,0.])},
                {"tick":155,"id":"crate","action":BodyAction::Enabled(false)}
        ]),
    );
    assert_eq!(obstructed["controllerVerified"], true, "{obstructed}");
    assert!(
        obstructed["phases"]["waiting"].as_u64().unwrap_or(0) >= 24,
        "{obstructed}"
    );
    assert_eq!(obstructed["blockedTicks"], 0);
}

#[test]
fn stacked_decks_in_one_mesh_keep_their_own_polygons() {
    let t: Terrain = parse(json!({"form":"void","water":"dry"}));
    let mut p = world();
    let mut vertices = vec![];
    let mut triangles = vec![];
    for y in [0., 3.] {
        let a = vertices.len() as u16;
        vertices.extend([[-6., y, -1.], [-6., y, 1.], [6., y, 1.], [6., y, -1.]]);
        triangles.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
    }
    p.insert(
        "levels",
        &Body {
            kind: BodyKind::Static,
            shape: Shape::Mesh {
                vertices,
                triangles,
            },
            ..Default::default()
        },
        [0.; 3],
        UNIT,
    )
    .unwrap();
    let m = Mesh::bake(&lane(), &t, -2., &p).unwrap();
    assert_eq!(m.layers["walk"].polygons.len(), 2);
    assert_eq!(plan(&m, &t, &p)["reachable"], true);
    let jump = m
        .route(
            &t,
            &p,
            &parse(json!({"actor":"walker","to":[4.25,3,0.25]})),
            256,
        )
        .unwrap();
    assert_eq!(jump["reachable"], false);
    let above = m
        .route(
            &t,
            &p,
            &parse(json!({"from":[-4.25,3,0.25],"to":[4.25,3,0.25]})),
            256,
        )
        .unwrap();
    assert_eq!(above["reachable"], true);
}

#[test]
fn a_door_opened_after_its_frontier_was_examined_resumes_without_new_input() {
    let t = flat();
    let mut p = world();
    wall(
        &mut p,
        "gate",
        BodyKind::Static,
        [0., 1., 0.],
        [0.1, 1., 1.],
    );
    let mut c = lane();
    c.expansions_per_tick = 1;
    c.links = parse(json!([{"id":"door","kind":"door","width":2.,"body":"gate",
        "from":[-0.75,0,0.25],"to":[0.75,0,0.25]}]));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    // Reach the closed link while some cells behind the walker are still
    // pending. Seeing it open must not leave an already-expanded dead end.
    let q = prove(
        &m,
        &t,
        &p,
        json!([{"tick":14,"id":"gate","action":BodyAction::Enabled(false)}]),
    );
    assert_eq!(q["controllerVerified"], true, "{}", q["agent"]);
}

#[test]
fn step_down_needs_a_real_walkable_landing() {
    let (t, mut p) = docks();
    p.apply(
        "walker",
        BodyAction::Teleport {
            translation: [-1.03, 0.9, 0.25],
            rotation: UNIT,
        },
    )
    .unwrap();
    let motion = Profile::default().controller([0.05, 0., 0.]);
    let mut unsupported = false;
    for tick in 1..=12 {
        p.apply("walker", BodyAction::MoveAndSlide(motion.clone()))
            .unwrap();
        p.step_at(&t, -2., tick).unwrap();
        let movement = p.pose("walker").unwrap().movement.as_ref().unwrap();
        assert!(!movement.stepped, "unexpected step into void: {movement:?}");
        if !movement.grounded {
            unsupported = true;
        }
        if unsupported {
            assert_eq!(movement.support, None);
        }
    }
    assert!(unsupported);
}

#[test]
fn wading_depth_terrain_mask_and_grade_change_the_candidate_surface() {
    let p = world();
    let mut c = lane();
    let sea: Terrain = parse(json!({"form":"flat","water":"sea","wadeDepth":0.12}));
    let shallow = Mesh::bake(&c, &sea, 0.1, &p).unwrap();
    assert_eq!(plan(&shallow, &sea, &p)["reachable"], true);
    let deep = Mesh::bake(&c, &sea, 0.2, &p).unwrap();
    assert_eq!(plan(&deep, &sea, &p)["reachable"], false);
    assert!(
        deep.inspect(&sea, &p, "walk", None, false).unwrap()["stats"]["submerged"]
            .as_u64()
            .unwrap()
            > 0
    );
    c.profiles.get_mut("walk").unwrap().wade_depth = Some(0.25);
    let taller = Mesh::bake(&c, &sea, 0.2, &p).unwrap();
    assert_eq!(plan(&taller, &sea, &p)["reachable"], true);
    c.profiles.get_mut("walk").unwrap().mask = 0;
    let masked = Mesh::bake(&c, &sea, 0.1, &p).unwrap();
    assert!(masked.layers["walk"].spans.is_empty());
    assert!(
        masked
            .inspect(&sea, &p, "walk", Some("walker"), false)
            .is_err()
    );
    let t: Terrain = parse(json!({"form":"flat","field":{"origin":[-1,-1],"rows":2,
        "columns":3,"spacing":1,"cm":[0,75,0,0,75,0]}}));
    let mut c = lane();
    c.profiles.get_mut("walk").unwrap().max_slope_degrees = 20.;
    let restricted = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_eq!(plan(&restricted, &t, &p)["reachable"], false);
    assert!(
        restricted.inspect(&t, &p, "walk", None, false).unwrap()["stats"]["slope"]
            .as_u64()
            .unwrap()
            > 0
    );
    c.profiles.get_mut("walk").unwrap().max_slope_degrees = 50.;
    let able = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_eq!(plan(&able, &t, &p)["reachable"], true);
}

#[test]
fn components_preserve_one_way_access_and_exclude_closed_cells() {
    let t = flat();
    let mut p = world();
    let mut c = lane();
    wall(
        &mut p,
        "gate",
        BodyKind::Static,
        [0., 1., 0.],
        [0.1, 1., 1.],
    );
    c.links = parse(json!([{"kind":"door","id":"arch","body":"gate","width":2,
        "from":[-0.75,0,0.25],"to":[0.75,0,0.25],"bidirectional":false}]));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let before = m
        .regions(&t, &p, "walk", Some("walker"), None, (0, 1))
        .unwrap();
    assert_eq!(before["total"], 2, "{before}");
    assert_eq!(before["next"], 1);
    assert_eq!(before["unreachableRegions"], 1);
    assert!(before["blockedCells"].as_u64().unwrap() > 0);
    p.apply("gate", BodyAction::Enabled(false)).unwrap();
    let forward = m
        .regions(&t, &p, "walk", Some("walker"), None, (0, 2))
        .unwrap();
    assert_eq!(forward["total"], 2, "{forward}");
    assert_eq!(forward["unreachableRegions"], 0);
    assert_eq!(forward["reachableCells"], forward["freeCells"]);
    assert_eq!(forward["rows"][0]["outgoing"][0], forward["rows"][1]["id"]);
    assert_eq!(forward["rows"][1]["incoming"][0], forward["rows"][0]["id"]);
    // A free-space query still sees the walker's body in this narrow hall.
    let observer = m
        .regions(&t, &p, "walk", None, Some([4.25, 0., 0.25]), (0, 2))
        .unwrap();
    assert_eq!(observer["unreachableRegions"], 2);
    p.apply(
        "walker",
        BodyAction::Teleport {
            translation: [4.25, 0.9, 0.25],
            rotation: UNIT,
        },
    )
    .unwrap();
    let reverse = m
        .regions(&t, &p, "walk", Some("walker"), None, (0, 2))
        .unwrap();
    assert_eq!(reverse["unreachableRegions"], 1);
    assert_eq!(reverse["rows"][0]["reachable"], false);
    assert_eq!(reverse["rows"][1]["reachable"], true);
    let absent = m
        .regions(&t, &p, "walk", None, Some([7., 0., 0.]), (0, 2))
        .unwrap();
    assert_eq!(absent["reachableCells"], Value::Null);
}

#[test]
fn supported_footprint_can_exclude_thin_rails() {
    let t: Terrain = parse(json!({"form":"void","water":"dry"}));
    let mut p = world();
    wall(
        &mut p,
        "beam",
        BodyKind::Static,
        [0., -0.5, 0.25],
        [6., 0.5, 0.10],
    );
    let mut c = lane();
    let strict = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert!(strict.layers["walk"].spans.is_empty());
    c.profiles.get_mut("walk").unwrap().support_radius = Some(0.08);
    let relaxed = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_eq!(plan(&relaxed, &t, &p)["reachable"], true);
    assert_eq!(
        prove(&relaxed, &t, &p, json!([]))["controllerVerified"],
        true
    );
}

#[test]
fn inspection_marks_include_all_live_decks_portals_and_a_path() {
    let t = flat();
    let mut p = world();
    wall(
        &mut p,
        "pillar",
        BodyKind::Static,
        [0., 1., 0.],
        [0.3, 1., 0.65],
    );
    wall(
        &mut p,
        "crate",
        BodyKind::Kinematic,
        [2., 0.7, 0.],
        [0.3, 0.7, 0.65],
    );
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let settings =
        parse(json!({"actor":"walker","profile":"walk","to":[4.25,0,0.25],"ceiling":1.}));
    let mut marks = vec![];
    let outline = m
        .overlay(&t, &p, &settings, |kind, _, _| marks.push(kind))
        .unwrap();
    for kind in [
        Mark::Clear,
        Mark::Blocked,
        Mark::Edge,
        Mark::Portal,
        Mark::Path,
    ] {
        assert!(marks.contains(&kind), "missing {kind:?}");
    }
    assert_eq!(outline["path"]["reachable"], true);
    assert_eq!(outline["walkableRows"].as_array().unwrap().len(), 16);
    assert!(
        outline["walkableRows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().contains('0'))
    );
    assert_eq!(
        outline["navigationRevision"],
        plan(&m, &t, &p)["navigationRevision"]
    );
}

#[test]
fn elevator_rises_from_a_void_gap_and_allows_a_level_exit() {
    let (t, mut p) = docks();
    p.apply(
        "east",
        BodyAction::Teleport {
            translation: [3.5, 2.75, 0.],
            rotation: UNIT,
        },
    )
    .unwrap();
    wall(
        &mut p,
        "lift",
        BodyKind::Kinematic,
        [0., -0.1, 0.],
        [0.99, 0.1, 0.95],
    );
    let mut cfg = lane();
    cfg.links = parse(json!([{"id":"rise","kind":"platform","body":"lift",
      "from":[-1.25,0,0.25],"to":[1.25,3,0.25],
      "ride":{"board":[0,0,0.25],"exit":[0,3,0.25],"tolerance":0.01}}]));
    let mesh = Mesh::bake(&cfg, &t, -2., &p).unwrap();
    let proof = mesh
        .prove(
            &t,
            -2.,
            &p,
            0,
            &parse(json!({
                "actor":"walker","goal":{"to":[4.25,3.,0.25]},"changes":[
                    {"tick":110,"id":"lift","action":BodyAction::Velocity([0.,1.5,0.])},
                    {"tick":230,"id":"lift","action":BodyAction::Velocity([0.,0.,0.])}
                ],"ticks":380,"stride":30
            })),
        )
        .unwrap();
    assert_eq!(proof["controllerVerified"], true, "{proof}");
    assert!(proof["verticalError"].as_f64().is_some_and(|v| v < 0.005));
    assert_eq!(proof["supports"], json!(["east", "lift", "west"]));
    assert!(
        proof["phases"]["riding"].as_u64().unwrap_or(0) >= 119,
        "{proof}"
    );
}

#[test]
fn stacked_compound_navigation_bakes_all_levels_under_one_support() {
    let t: Terrain = parse(json!({"form":"void","water":"dry"}));
    let mut p = world();
    let deck = |y:f32| Shape::Convex {
        vertices: vec![
            [-6., y-0.1,-1.], [6., y-0.1,-1.], [6., y,-1.], [-6., y,-1.],
            [-6., y-0.1,1.], [6., y-0.1,1.], [6., y,1.], [-6., y,1.]
        ],
        triangles: vec![
            [0,2,1],[0,3,2],[4,5,6],[4,6,7],[0,1,5],[0,5,4],
            [3,7,6],[3,6,2],[0,4,7],[0,7,3],[1,2,6],[1,6,5]
        ],
    };
    p.insert("levels",&Body {
        kind: BodyKind::Static,
        shape: Shape::Compound {parts: vec![deck(0.),deck(3.)]},
        ..Default::default()
    },[0.;3],UNIT).unwrap();
    let m=Mesh::bake(&lane(),&t,-2.,&p).unwrap();
    assert_eq!(m.layers["walk"].polygons.len(),2);
    assert_eq!(plan(&m,&t,&p)["reachable"],true);
    let route=|y:f32| m.route(
        &t,&p,
        &parse(json!({"from":[-4.25,y,0.25],"to":[4.25,3,0.25]})),
        256
    ).unwrap();
    assert_eq!(route(3.)["reachable"],true);
    assert_eq!(route(0.)["reachable"],false);
    let proof=prove(&m,&t,&p,json!([]));
    assert_eq!(proof["controllerVerified"],true,"{proof}");
}

#[test]
fn walk_nav_host_seam_preserves_snap_probe_rebake_mesh_and_bit_exact_serialization() {
    crate::register_sim();
    let t = flat();
    let mut p = world();
    wall(&mut p, "crate", BodyKind::Static, [0., 1., 0.], [0.5, 1., 1.]);
    let cfg = open();
    let world_mesh = world::navigation::walk::Mesh::bake(&cfg, &t, -2., &p).unwrap();
    let concrete_mesh = Mesh::bake(&cfg, &t, -2., &p).unwrap();
    assert_eq!(world_mesh.revision(), concrete_mesh.revision);
    assert_eq!(world_mesh.config(), &concrete_mesh.config);

    // Snap and NavProbe through the opaque world wrappers.
    let snapped = world_mesh.snap("walk", [-4.1, 0.0, 0.1], 2.0).unwrap();
    assert_eq!(snapped, concrete_mesh.snap("walk", [-4.1, 0.0, 0.1], 2.0).unwrap());
    assert!(snapped.is_some());
    let probe = world::navigation::walk::NavProbe::new(
        &world_mesh,
        &t,
        &p,
        "walk",
        Some("walker"),
        None,
    )
    .unwrap();
    let (cost, exp, hit_budget) = probe.path_cost([4.25, 0., 0.25], 4096).unwrap();
    assert!(cost.is_some_and(|c| c > 8.0) && exp > 0 && !hit_budget);
    drop(probe);

    // Drive both world::Agents and concrete Agents through a runtime rebake and verify
    // repaired mesh handle, details, summary, Clone/PartialEq, and BIT-EXACT JSON bytes.
    let goals: BTreeMap<String, Goal> = parse(json!({"walker":{"to":[4.25,0,0.25]}}));
    let mut wa = world::navigation::walk::Agents::default();
    let mut ca = Agents::default();
    assert_eq!(
        serde_json::to_vec(&wa).unwrap(),
        serde_json::to_vec(&ca).unwrap()
    );
    p.apply("crate", BodyAction::Enabled(false)).unwrap();
    for tick in 1..=6 {
        let wm = wa.travel(&world_mesh, &t, &p, tick, &goals).unwrap();
        let cm = ca.moves(&concrete_mesh, &t, &p, tick, &goals).unwrap();
        assert_eq!(wm, cm);
        assert_eq!(
            serde_json::to_vec(&wa).unwrap(),
            serde_json::to_vec(&ca).unwrap(),
            "TypedJson bridge must match direct serde bit-for-bit at tick {tick}"
        );
    }
    let repaired_world = wa.mesh(&world_mesh);
    let repaired_concrete = ca.mesh(&concrete_mesh);
    assert_ne!(repaired_world.revision(), world_mesh.revision());
    assert_eq!(repaired_world.revision(), repaired_concrete.revision);
    assert_eq!(wa.summary(), ca.summary());
    assert_eq!(
        wa.details(repaired_world, &t, &p, "walker").unwrap(),
        ca.details(repaired_concrete, &t, &p, "walker").unwrap()
    );

    // Roundtrip serde + PartialEq + Clone across the dyn WalkAgentsHandle boundary.
    let json_bytes = serde_json::to_vec(&wa).unwrap();
    let mut restored: world::navigation::walk::Agents = serde_json::from_slice(&json_bytes).unwrap();
    assert_eq!(wa.clone(), wa);
    // Lazily rebuilding the repaired mesh after restore matches the original repaired revision.
    assert_eq!(restored.mesh(&world_mesh).revision(), repaired_world.revision());
    let next_orig = wa.travel(&world_mesh, &t, &p, 7, &goals).unwrap();
    let next_restored = restored.travel(&world_mesh, &t, &p, 7, &goals).unwrap();
    assert_eq!(next_orig, next_restored);
    assert_eq!(restored, wa);
    assert_eq!(serde_json::to_vec(&restored).unwrap(), serde_json::to_vec(&wa).unwrap());
}

#[test]
fn skyscraper_bakes_ten_stacked_floors_and_high_altitude_surfaces() {
    let t: Terrain = parse(json!({"form":"void","water":"dry"}));
    let mut p = Physics::default();
    for floor in 0..10 {
        let top_y = floor as f32 * 3.0;
        wall(
            &mut p,
            &format!("floor_{floor}"),
            BodyKind::Static,
            [0., top_y - 0.25, 0.],
            [3., 0.25, 3.],
        );
    }
    // Also place walkable decks above the old 13 km vertical ray ceiling.
    wall(&mut p, "sky_low", BodyKind::Static, [0., 20_000. - 0.25, 0.], [3., 0.25, 3.]);
    wall(&mut p, "sky_high", BodyKind::Static, [0., 20_004. - 0.25, 0.], [3., 0.25, 3.]);

    let cfg: Config = parse(json!({"bounds":[-3,-3,3,3],"cell":1.0}));
    let mesh = Mesh::bake(&cfg, &t, -100., &p).unwrap();
    let layer = &mesh.layers["walk"];
    let centre_col = layer.grid.column([0.5, 0., 0.5]).unwrap();
    assert_eq!(
        layer.columns[centre_col].len(),
        12,
        "all 10 skyscraper floors plus 2 sky decks must bake into the same column"
    );
    assert!(layer.pick([0.5, 27.0, 0.5]).is_some());
    assert!(layer.pick([0.5, 20_004.0, 0.5]).is_some());

    // Routing works on floor 10 and above 13 km altitude (within ±100 km world coordinates).
    let upper = mesh
        .route(
            &t,
            &p,
            &parse(json!({"from":[-1.5, 27.0, 0.5], "to":[1.5, 27.0, 0.5]})),
            MAX_EXPANSIONS,
        )
        .unwrap();
    assert_eq!(upper["reachable"], true, "{upper}");
    let sky = mesh
        .route(
            &t,
            &p,
            &parse(json!({"from":[-1.5, 20_004.0, 0.5], "to":[1.5, 20_004.0, 0.5]})),
            MAX_EXPANSIONS,
        )
        .unwrap();
    assert_eq!(sky["reachable"], true, "{sky}");

    // Whatever the heights round to, the search for floors ends at the lowest one.
    let cfg: Config = parse(json!({"bounds":[-1,-1,1,1],"cell":1.0}));
    for i in 0..300 {
        let mut p = Physics::default();
        wall(&mut p, "low", BodyKind::Static, [0., 0.25 + 0.0041 * i as f32, 0.], [1., 0.25, 1.]);
        wall(&mut p, "high", BodyKind::Static, [0., 5.21 + 0.031 * i as f32, 0.], [1., 0.25, 1.]);
        let mesh = Mesh::bake(&cfg, &t, -100., &p).unwrap();
        assert!(mesh.layers["walk"].columns.iter().all(|c| c.len() == 2), "{i}");
    }
}

#[test]
fn wide_nav_tile_exceeds_u16_span_and_column_limits() {
    let t = flat();
    let p = Physics::default();
    let cfg: Config = parse(json!({"bounds":[-64,-64,64,64],"cell":0.5}));
    // 128 m tile at 0.5 m cell -> k = 256 -> 65,536 spans (> u16::MAX = 65,535).
    let tile = tiles::bake(&cfg, 128, &t, -10., &p).unwrap();
    assert_eq!(tile.side, 256);
    assert_eq!(tile.spans(), 65_536);
    assert!(tile.valid_cache(&cfg, 128));

    let raw = serde_json::to_vec(&tile).unwrap();
    let decoded: tiles::Tile = serde_json::from_slice(&raw).unwrap();
    assert!(decoded.valid_cache(&cfg, 128));
    assert_eq!(decoded.digest, tile.digest);

    let assembled = tiles::assemble(
        &cfg,
        128,
        [0, 0, 0],
        -10.,
        &[([0, 0, 0], Arc::new(tile))],
        Arc::new(|c| c == [0, 0, 0]),
    )
    .unwrap();
    assert_eq!(assembled.layers["walk"].len(), 65_536);

    // Verify u32 column & span indices work cleanly even when k >= 256 (column > u16::MAX).
    let wide = tiles::PackedLayer {
        supports: vec![Arc::from(GROUND_ID)],
        columns: vec![70_000, 70_001],
        support_idx: vec![0, 0],
        mask: vec![1, 2],
        ys: vec![0., 0.],
        xy_overrides: vec![],
        normals: vec![[0., 1., 0.]; 2],
        extra: vec![],
        seams_ortho: vec![],
        seams_diag: vec![],
        seams_once: vec![],
    };
    assert!(wide.valid_cache(300));
}

mod crossing;
mod links;
mod repair;
mod risers;
mod sdk_nav;
mod stream_nav;
mod travel;
mod volumes;
