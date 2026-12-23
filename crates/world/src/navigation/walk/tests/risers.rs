//! A capsule entering a stair sideways may also touch the next riser.
use super::*;
use travel::{goals, journey};

mod unsupported;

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
        let (t, mut p, prior, g) = stairs(
            [x, 16.77012 + 0.23 * (1. / angle.cos() - 1.), 2.798106],
            [0.3125, 16.54, 0.9375],
            0.295,
            Some(16.),
        );
        p.remove("ground").unwrap();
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
    for over in [-3., 0.] {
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
                wall(&mut physics, name, BodyKind::Static, ((lo + hi) * 0.5).to_array(), ((hi - lo) * 0.5).to_array());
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
            assert_eq!(plan["reachable"], fits, "{over} {gap} {plan}");
            assert_eq!(arrived, fits, "{over} {gap} {:?}", run.agents.report("walker"));
        }
    }
}
