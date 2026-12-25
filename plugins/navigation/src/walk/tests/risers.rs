//! A capsule entering a stair sideways may also touch the next riser.
use super::*;
use travel::{goals, journey};

mod unsupported;

fn without(src: &Physics, drop_id: &str) -> Physics {
    let mut dst = Physics::new(src.config().clone()).unwrap();
    for (id, pose) in src.poses() {
        if id != drop_id {
            dst.insert(id, src.body(id).unwrap(), pose.translation, pose.rotation)
                .unwrap();
        }
    }
    dst
}

fn stairs(
    start: Point,
    to: Point,
    step: f32,
    floor: Option<f32>,
) -> (Terrain, Physics, Mesh, BTreeMap<String, Goal>) {
    let t = flat();
    let mut physics = Physics::default();
    let mut slab = |name: &str, lo: Point, hi: Point| {
        let lo = Vec3::from(lo);
        let hi = Vec3::from(hi);
        wall(
            &mut physics,
            name,
            BodyKind::Static,
            ((lo + hi) * 0.5).to_array(),
            ((hi - lo) * 0.5).to_array(),
        );
    };
    if let Some(y) = floor {
        slab("ground", [-5., 15., -5.], [5., y, 7.5]);
    } else {
        slab("in", [-5., 15., -5.], [1.26, 16., 7.5]);
        slab("out", [1.46, 15., -5.], [5., 16., 7.5]);
    }
    slab("roof", [-4., 18.5, -4.], [4., 18.65, 3.75]);
    slab("deck", [-4., 16.37, -5.], [4., 16.54, 2.35]);
    for i in 0..3 {
        let z = 2.35 + i as f32 * 1.15 / 3.;
        slab(
            &format!("riser{i}"),
            [-1., 15.88, z],
            [1., 16.405 - 0.135 * i as f32, z + 1.15 / 3.],
        );
    }
    physics
        .insert(
            "walker",
            &Body {
                kind: BodyKind::Kinematic,
                terrain: false,
                shape: Shape::Capsule {
                    radius: 0.23,
                    half_height: 0.54,
                },
                ..Default::default()
            },
            start,
            UNIT,
        )
        .unwrap();
    let c = parse(json!({
        "bounds": [-5, -5, 5, 7.5], "cell": 0.625,
        "avoidance": {"enabled": false},
        "profiles": {"walk": {
            "radius": 0.23, "height": 1.54, "stepHeight": step, "maxSlopeDegrees": 47,
            "supportRadius": 0.088, "padding": 0.012, "terrain": false
        }}
    }));
    let m = Mesh::bake(&c, &t, -2., &physics).unwrap();
    let g = goals(json!({"walker":{"to":to,"speed":2.0694563,"acceptance":0.13}}));
    (t, physics, m, g)
}

#[test]
fn stacked_risers_use_the_rounded_foot_and_can_be_approached_from_both_sides() {
    // The centre of the side cell is on the 27 cm tread, but a 23 cm foot
    // touches the following 40.5 cm tread there. Its true rise is 39.1 cm.
    for sign in [-1., 1.] {
        for (x, z, step, detour) in [
            (1.2301109, 2.798106, 0.295, true), // already in the tread column
            (2.8125, 2.8125, 0.295, true),      // held route from the flank
            (1.2301109, 2.798106, 0.400, false),
            (0.3125, 6., 0.295, false), // ordinary frontal ascent
        ] {
            let (t, mut p, m, g) = stairs(
                [x * sign, 16.770733, z],
                [0.3125 * sign, 16.54, 0.9375],
                step,
                Some(16.),
            );
            let mut farthest = z;
            let mut highest = 0f32;
            let mut last = 16.770733;
            let run = journey(&m, &t, &mut p, &g, 210, 13, |_, p, _| {
                let at = p.pose("walker").unwrap().translation;
                farthest = farthest.max(at[2]);
                highest = highest.max(at[1] - last);
                last = at[1];
            });
            let r = run.agents.report("walker").unwrap();
            assert!(run.arrived.contains_key("walker"), "{x}, {z}, {step}: {r}");
            assert_eq!(r["plans"], 1, "{r}");
            assert!(highest <= step + 0.004, "{highest}");
            if z < 3. {
                assert_eq!(farthest > 3.1, detour, "{x} {sign} {step} {farthest}");
            }
        }
    }
}

#[test]
fn a_level_side_approach_beside_a_higher_curb_remains_open() {
    let (t, mut p, m, g) = stairs(
        [2.8125, 17.04, 2.8125],
        [0.3125, 16.27, 2.8125],
        0.295,
        Some(16.27),
    );
    let plan = m
        .route(
            &t,
            &p,
            &parse(json!({"actor":"walker","to":[0.3125,16.27,2.8125]})),
            MAX_EXPANSIONS,
        )
        .unwrap();
    assert_eq!(plan["reachable"], true, "{plan}");
    assert!(
        plan["path"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p[2] == 2.8125),
        "{plan}"
    );
    let run = travel::travel(&m, &t, &mut p, &g, 100, 0);
    assert!(
        run.arrived.contains_key("walker"),
        "{:?} {:?}",
        run.seen,
        p.pose("walker")
    );
    assert_eq!(run.agents.report("walker").unwrap()["plans"], 1);
}

#[test]
fn a_too_tall_step_or_a_gap_does_not_create_a_shortcut() {
    for (x, step, floor) in [(2.8125, 0.10, Some(16.)), (1.2301109, 0.295, None)] {
        let (t, mut p, m, g) = stairs(
            [x, 16.770733, 2.798106],
            [0.3125, 16.54, 0.9375],
            step,
            floor,
        );
        let run = travel::travel(&m, &t, &mut p, &g, 120, 13);
        let r = run.agents.report("walker").unwrap();
        assert_eq!(r["status"], "blocked", "{r}");
        assert_eq!(r["plans"], 1, "{r}");
        assert!((p.pose("walker").unwrap().translation[0] - x).abs() < 0.001);
    }
}

#[test]
fn the_access_to_a_riser_can_be_on_a_continuous_slope() {
    let x = 1.2301109;
    for slope in [0.05_f32, -0.05] {
        let angle = slope.atan();
        let (t, p, prior, g) = stairs(
            [x, 16.77012 + 0.23 * (1. / angle.cos() - 1.), 2.798106],
            [0.3125, 16.54, 0.9375],
            0.295,
            Some(16.),
        );
        let mut p = without(&p, "ground");
        p.insert(
            "ground",
            &Body {
                kind: BodyKind::Static,
                shape: Shape::Box {
                    half_extents: [5., 0.5, 7.5],
                },
                ..Default::default()
            },
            [0., 16. - x * slope - 0.5 / angle.cos(), 0.],
            glam::Quat::from_rotation_z(angle).to_array(),
        )
        .unwrap();
        let m = Mesh::bake(&prior.config, &t, -2., &p).unwrap();
        let run = travel::travel(&m, &t, &mut p, &g, 210, 13);
        let r = run.agents.report("walker").unwrap();
        assert!(run.arrived.contains_key("walker"), "{slope} {r}");
        assert_eq!(r["plans"], 1, "{r}");
    }
}

#[test]
fn a_walker_takes_every_step_under_a_low_ceiling_that_its_route_promises() {
    // 1.54 m tall, a 20 cm riser and 29.5 cm of step height. The ceiling runs
    // over both floors, or begins with the upper one.
    // As a body that may move, the ceiling is checked against the finished mesh.
    for (over, kind) in [-3., 0.].into_iter().flat_map(|z| [(z, BodyKind::Static), (z, BodyKind::Kinematic)]) {
        // The bake wants its padding, 12 mm here, over the head as well.
        for (gap, fits) in [(0.5, true), (0.05, true), (0.02, true), (0.01, false), (-0.002, false)] {
            let mut physics = Physics::default();
            let lid = 16.2 + 1.54 + gap;
            for (name, lo, hi) in [
                ("lower", [-1., 15., -3.], [1., 16., 0.]),
                ("upper", [-1., 15., 0.], [1., 16.2, 3.]),
                ("lid", [-1., lid, over], [1., lid + 0.3, 3.]),
            ] {
                let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
                let kind = if name == "lid" { kind } else { BodyKind::Static };
                wall(&mut physics, name, kind, ((lo + hi) * 0.5).to_array(), ((hi - lo) * 0.5).to_array());
            }
            let (t, mut p, prior, g) = stairs([0.3125, 16.77012, -1.5625], [0.3125, 16.2, 1.5625], 0.295, None);
            let walker = p.body("walker").unwrap().clone();
            p = physics;
            p.insert("walker", &walker, [0.3125, 16.77012, -1.5625], UNIT).unwrap();
            let m = Mesh::bake(&prior.config, &t, -2., &p).unwrap();
            let route = json!({"actor":"walker","to":[0.3125,16.2,1.5625]});
            let plan = m.route(&t, &p, &parse(route), MAX_EXPANSIONS).unwrap();
            let run = travel::travel(&m, &t, &mut p, &g, 160, 13);
            let arrived = run.arrived.contains_key("walker");
            assert_eq!(plan["reachable"], fits, "{over} {kind:?} {gap} {plan}");
            assert_eq!(arrived, fits, "{over} {kind:?} {gap} {:?}", run.agents.report("walker"));
        }
    }
}

/// The region of a streamed world with 4 m cells, two in a row along Z. The
/// first is centred on the frame, so the tiles meet at `z = 2`.
fn two_tiles(c: &Config, t: &Terrain, p: &Physics) -> Mesh {
    let tiles = [0, 1].map(|cell| {
        let mut own = Physics::default();
        for (id, pose) in p.poses() {
            let body = p.body(id).unwrap();
            if body.kind == BodyKind::Static {
                let [x, y, z] = pose.translation;
                own.insert(id, body, [x, y, z - 4. * cell as f32], pose.rotation).unwrap();
            }
        }
        ([0, 0, cell], Arc::new(tiles::bake(c, 4, t, -2., &own).unwrap()))
    });
    let exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync> =
        Arc::new(|c| c[0] == 0 && c[1] == 0 && (0..2).contains(&c[2]));
    let join = |tiles: &[_]| tiles::assemble(c, 4, [0; 3], -2., tiles, exists.clone()).unwrap();
    let mesh = join(&tiles);
    // The second cell may also arrive later.
    let first = join(&tiles[..1]);
    let grown = tiles::update_in(&first, c, 4, [0; 3], [0; 3], -2., None, &tiles, exists.clone()).unwrap();
    let edges = |m: &Mesh| {
        let l = &m.layers["walk"];
        (0..l.len() as Cell).map(|k| l.edges(k).collect::<Vec<_>>()).collect::<Vec<_>>()
    };
    assert_eq!(edges(&mesh), edges(&grown));
    mesh
}

/// Every floor of a mesh within a distance along X and Z, with its steps there, whatever the IDs are.
fn floors(m: &Mesh, half: f32) -> Vec<String> {
    let l = &m.layers["walk"];
    let within = |n: &Cell| l.at(*n)[0].abs() < half && l.at(*n)[2].abs() < half;
    let foot = |n: Cell| l.at(n);
    (0..l.grid.count())
        .flat_map(|column| l.column(column))
        .filter(within)
        .map(|n| {
            let mut steps = l
                .edges(n)
                .filter(|e| within(&e.to))
                .map(|e| format!("{:?} {} {:?}", foot(e.to), e.cost, e.sides.map(|s| s.map(foot))))
                .collect::<Vec<_>>();
            steps.sort();
            let v = l.span(n);
            format!("{:?} {:?} {} {steps:?}", v.at, v.normal, v.support)
        })
        .collect()
}

#[test]
fn joined_tiles_hold_the_floors_and_steps_of_a_whole_bake() {
    // Nine cells of 8 m. The bodies lie on and over the lines between them, at places that a shift
    // by a cell doesn't round.
    let mut p = Physics::default();
    for (name, at, half) in [
        ("bridge", [4., 3., 4.], [3., 0.125, 3.]),
        ("deck", [4., 5.5, 4.], [1.5, 0.125, 5.]),
        ("step", [4., 0.125, -2.], [1.5, 0.125, 1.]),
        ("wall", [-4., 1., 0.], [0.25, 1., 2.]),
        // A step that is open only down, as its lintel is lower than a head on it.
        ("upper", [0., 0.125, -5.75], [1., 0.125, 1.75]),
        ("lintel", [0., 2.5, -3.5], [1., 0.5625, 0.125]),
    ] {
        wall(&mut p, name, BodyKind::Static, at, half);
    }
    let c = |half: i32| parse::<Config>(json!({"bounds":[-half,-half,half,half],"avoidance":{"enabled":false}}));
    let t = flat();
    // The bake keeps a body clear of its bounds.
    let whole = floors(&Mesh::bake(&c(14), &t, -20., &p).unwrap(), 12.);
    let tiles = (-1..=1)
        .flat_map(|x| (-1..=1).map(move |z| [x, 0, z]))
        .map(|cell| {
            let mut own = Physics::default();
            for (id, pose) in p.poses() {
                let [x, y, z] = pose.translation;
                let at = [x - 8. * cell[0] as f32, y, z - 8. * cell[2] as f32];
                own.insert(id, p.body(id).unwrap(), at, pose.rotation).unwrap();
            }
            (cell, Arc::new(tiles::bake(&c(4), 8, &t, -20., &own).unwrap()))
        })
        .collect::<Vec<_>>();
    let exists: Arc<dyn Fn([i32; 3]) -> bool + Send + Sync> = Arc::new(|_| true);
    let mut mesh = tiles::assemble(&c(4), 8, [0; 3], -20., &tiles, exists.clone()).unwrap();
    assert!(!mesh.tiled.as_ref().unwrap().once.is_empty());
    assert!(whole.len() > 48 * 48);
    assert_eq!(floors(&mesh, 12.), whole);
    // Also when any of them goes and comes back.
    for gone in 0..tiles.len() {
        let mut some = tiles.clone();
        some.remove(gone);
        for live in [&some, &tiles] {
            mesh = tiles::update_in(&mesh, &c(4), 8, [0; 3], [0; 3], -20., None, live, exists.clone()).unwrap();
        }
        assert_eq!(floors(&mesh, 12.), whole, "{gone}");
    }
}

#[test]
fn a_route_past_a_lintel_beside_a_step_leads_where_a_walker_gets_through() {
    for (tiled, kind) in [
        (false, BodyKind::Static),
        (true, BodyKind::Static),
        (false, BodyKind::Kinematic),
        (true, BodyKind::Kinematic),
    ] {
        lintels(tiled, kind);
    }
}

/// The step lies near the line between two cells, which with `tiled` is also
/// the line between two tiles. A kinematic lintel isn't part of the mesh.
fn lintels(tiled: bool, kind: BodyKind) {
    // A lintel 20 cm deep ends `gap` before a 20 cm step at z = `shift`, with
    // `room` over the head of a 1.8 m body on the lower floor. The body rises
    // where its foot meets the step, up to 30 cm before it.
    let line = if tiled { 2. } else { 0. };
    let mut only_down = 0;
    for (shift, room, gap, up, down) in [
        (0.02, 0.05, 0.1, false, false),
        (0.02, 0.1, 0.4, false, true),
        (0.02, 0.1, 0.65, true, true),
        (0.02, 0.35, 0., true, true),
        (0.25, 0.15, 0.1, false, false),
        (0.37, 0.15, 0.4, false, true),
        (0.48, 0.1, 0.4, false, true),
    ] {
        only_down += usize::from(down && !up);
        let (low, high) = ([0.25, 0., line - 1.75], [0.25, 0.2, line + 1.75]);
        for (from, to, fits) in [(low, high, up), (high, low, down)] {
            let mut p = Physics::default();
            for (name, lo, hi) in [
                ("lower", [-1., -1., -3.], [1., 0., shift]),
                ("upper", [-1., -1., shift], [1., 0.2, 3.]),
                ("lintel", [-1., 1.8 + room, shift - gap - 0.2], [1., 3., shift - gap]),
            ] {
                let (lo, hi) = (Vec3::from(lo) + Vec3::Z * line, Vec3::from(hi) + Vec3::Z * line);
                let kind = if name == "lintel" { kind } else { BodyKind::Static };
                wall(&mut p, name, kind, ((lo + hi) * 0.5).to_array(), ((hi - lo) * 0.5).to_array());
            }
            let walker = Body {
                kind: BodyKind::Kinematic,
                terrain: false,
                shape: Shape::Capsule { radius: 0.3, half_height: 0.6 },
                ..Default::default()
            };
            p.insert("walker", &walker, [from[0], from[1] + 0.901, from[2]], UNIT).unwrap();
            let c = parse(json!({"bounds":[-1,-3,1,3],"avoidance":{"enabled":false},
                "profiles":{"walk":{"terrain":false}}}));
            let t = flat();
            let m = if tiled { two_tiles(&c, &t, &p) } else { Mesh::bake(&c, &t, -2., &p).unwrap() };
            let route = parse(json!({"actor":"walker","to":to}));
            let plan = m.route(&t, &p, &route, MAX_EXPANSIONS).unwrap();
            assert_eq!(plan["reachable"], fits, "{tiled} {kind:?} {shift} {room} {gap} {from:?} {plan}");
            // From below, the upper floor is a region that only leads here.
            if down && !up && from == low {
                let all = m.regions(&t, &p, "walk", Some("walker"), None, (0, 9)).unwrap();
                assert_eq!(all["total"], 2, "{all}");
                assert_eq!(all["unreachableRegions"], 1, "{all}");
                let other = all["rows"].as_array().unwrap().iter().find(|r| r["reachable"] == false).unwrap();
                assert_eq!(other["outgoing"], json!([all["startRegion"]]), "{all}");
                assert_eq!(other["incoming"], json!([]), "{all}");
            }
            let g = goals(json!({"walker":{"to":to,"speed":1.4,"acceptance":0.13}}));
            let run = travel::travel(&m, &t, &mut p, &g, 260, 13);
            let r = run.agents.report("walker");
            assert_eq!(run.arrived.contains_key("walker"), fits, "{tiled} {kind:?} {shift} {room} {gap} {from:?} {r:?}");
            // The controller alone, without a route, agrees.
            if !fits {
                let start = BodyAction::Teleport { translation: [from[0], from[1] + 0.901, from[2]], rotation: UNIT };
                p.apply("walker", start).unwrap();
                let ahead = [0., 0., (to[2] - from[2]).signum() * 1.4 / 60.];
                for tick in 1..=260 {
                    p.apply("walker", BodyAction::MoveAndSlide(c.profiles["walk"].controller(ahead))).unwrap();
                    p.step_at(&t, -2., tick).unwrap();
                }
                let z = p.pose("walker").unwrap().translation[2];
                assert!((z - from[2]).abs() < 3., "{tiled} {kind:?} {shift} {room} {gap} {from:?} {z}");
            }
        }
    }
    assert_eq!(only_down, 3);
}

#[test]
fn a_low_ceiling_over_a_tilted_floor_keeps_the_passages_a_walker_takes() {
    // The slope turns a body aside, and a follower steers back.
    for (tilt, axis) in [(20f32, [1., 0., 1.]), (30., [1., 0., 1.]), (30., [1., 0., 0.4]), (30., [0., 0., 1.])] {
        let turn = glam::Quat::from_axis_angle(Vec3::from(axis).normalize(), tilt.to_radians());
        let normal = turn * Vec3::Y;
        let floor = |x: f32, z: f32| -(normal.x * x + normal.z * z) / normal.y;
        let mut p = Physics::default();
        // The head has 10 cm over it along the normal, less than a step.
        for (name, away) in [("floor", -0.5), ("ceiling", 0.6 + 1.2 * normal.y + 0.1 + 0.5)] {
            let slab = Body {
                kind: BodyKind::Static,
                shape: Shape::Box { half_extents: [6., 0.5, 6.] },
                ..Default::default()
            };
            p.insert(name, &slab, (normal * away).to_array(), turn.to_array()).unwrap();
        }
        let c = parse(json!({"bounds":[-2,-2,2,2],"avoidance":{"enabled":false},
            "profiles":{"walk":{"terrain":false}}}));
        let t = flat();
        let m = Mesh::bake(&c, &t, -20., &p).unwrap();
        let ends = [[-1.25, -1.25], [1.25, 1.25], [1.25, -1.25], [-1.25, 1.25]];
        for from in ends {
            for to in ends {
                if from == to { continue }
                let at = |[x, z]: [f32; 2]| [x, floor(x, z), z];
                let route = parse(json!({"from":at(from),"to":at(to)}));
                let plan = m.route(&t, &p, &route, MAX_EXPANSIONS).unwrap();
                assert_eq!(plan["reachable"], true, "{tilt} {axis:?} {from:?} {to:?} {plan}");
            }
        }
        // Every neighbour is joined there and back: 6 by 6 cells with their
        // diagonals, in the room and on its roof.
        assert_eq!(m.layers["walk"].stats.connections, 440, "{tilt} {axis:?}");
    }
}
