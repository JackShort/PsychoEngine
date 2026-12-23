//! Agents that fly or swim route through a lattice of open cells.
use super::repair::{same, settle, shape};
use super::travel::{goals, journey, travel};
use super::*;

/// The foot height of a 0.6 m body centred in a level of the test lattice.
fn rung(floor: f32, ceiling: f32, level: usize) -> f32 {
    let levels = (ceiling - floor).ceil();
    floor + (level as f32 + 0.5) * (ceiling - floor) / levels - 0.3
}
fn ball(p: &mut Physics, id: &str, x: f32, foot: f32, z: f32) {
    p.insert(
        id,
        &Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Sphere { radius: 0.3 },
            ..Default::default()
        },
        [x, foot + 0.3, z],
        UNIT,
    )
    .unwrap();
}
fn aviary(ceiling: f32) -> Config {
    parse(json!({"bounds":[-6,-4,6,4],"profiles":{"walk":{},
        "fly":{"medium":"fly","radius":0.3,"height":0.6,
            "volume":{"floor":0.5,"ceiling":ceiling}}}}))
}
fn ask(m: &Mesh, t: &Terrain, p: &Physics, profile: &str, actor: &str, to: Point) -> Value {
    m.route(t, p, &parse(json!({"profile":profile,"actor":actor,"to":to})), MAX_EXPANSIONS)
        .unwrap()
}
fn heights(route: &Value) -> Vec<f32> {
    let path: Vec<Point> = parse(route["path"].clone());
    path.iter().map(|p| p[1]).collect()
}

#[test]
fn a_flyer_routes_over_a_wall_no_walker_can_pass() {
    let t = flat();
    let mut p = world();
    // Three metres high and the full width of the room.
    wall(&mut p, "wall", BodyKind::Static, [0., 1.5, 0.], [0.2, 1.5, 4.]);
    let low = rung(0.5, 6., 0);
    ball(&mut p, "bird", -4.5, low, -2.5);
    let m = Mesh::bake(&aviary(6.), &t, -2., &p).unwrap();
    let (walk, fly) = (&m.layers["walk"], &m.layers["fly"]);
    assert_eq!((fly.grid.width, fly.grid.height), (12, 8));
    assert!(fly.spans.len() > 400 && fly.polygons.is_empty(), "{}", fly.spans.len());
    assert!(fly.spans.iter().all(|s| s.support.as_ref() == "@air" && s.at[1] >= 0.1));
    assert_eq!(walk.grid.width, 24);
    let grounded = plan(&m, &t, &p);
    assert_eq!(grounded["reachable"], false, "{grounded}");
    let over = ask(&m, &t, &p, "fly", "bird", [4.5, low, -2.5]);
    assert_eq!(over["reachable"], true, "{over}");
    let top = heights(&over).into_iter().fold(0., f32::max);
    assert!(top > 3.3 && top < 6., "{over}");
    assert!(over["cost"].as_f64().unwrap() > 10., "{over}");
    let g = goals(json!({"bird":{"profile":"fly","to":[4.5,low,-2.5]}}));
    let mut peak = 0f32;
    let a = journey(&m, &t, &mut p.clone(), &g, 900, 0, |_, p, _| {
        peak = peak.max(p.pose("bird").unwrap().translation[1])
    });
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("bird").unwrap());
    assert!(peak > 3.5, "{peak}");
    assert_eq!(a.agents.report("bird").unwrap()["plans"], 1);
    assert_eq!(a.digest, travel(&m, &t, &mut p.clone(), &g, 900, 1).digest);
    // A lower ceiling leaves no way over.
    let shut = Mesh::bake(&aviary(3.2), &t, -2., &p).unwrap();
    assert_eq!(ask(&shut, &t, &p, "fly", "bird", [4.5, low, -2.5])["reachable"], false);
}

#[test]
fn a_flyer_uses_a_window_reacts_to_a_shutter_and_to_a_rebake() {
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "sill", BodyKind::Static, [0., 1., 0.], [0.2, 1., 4.]);
    wall(&mut p, "lintel", BodyKind::Static, [0., 5.8, 0.], [0.2, 2.2, 4.]);
    let low = rung(0.5, 6., 0);
    ball(&mut p, "bird", -4.5, low, 0.5);
    let c = aviary(6.);
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let through = ask(&m, &t, &p, "fly", "bird", [4.5, low, 0.5]);
    assert_eq!(through["reachable"], true, "{through}");
    assert!(heights(&through).iter().all(|&y| y < 3.2), "{through}");
    // A body the bake never saw closes the opening for the live overlay.
    wall(&mut p, "shutter", BodyKind::Kinematic, [0., 2.8, 0.], [0.3, 0.8, 4.]);
    let closed = ask(&m, &t, &p, "fly", "bird", [4.5, low, 0.5]);
    assert_eq!(closed["reachable"], false, "{closed}");
    assert_eq!(closed["blocked"]["body"], "shutter");
    // Taking the lintel away repairs the lattice above the shutter.
    p.apply("lintel", BodyAction::Enabled(false)).unwrap();
    let mut agents = Agents::default();
    let mut tick = 0;
    settle(&m, &t, &p, &mut agents, &mut tick);
    let live = agents.mesh(&m);
    let mut bare = p.clone();
    bare.apply("shutter", BodyAction::Enabled(false)).unwrap();
    same(shape(live), shape(&Mesh::bake(&c, &t, -2., &p).unwrap()));
    let over = ask(live, &t, &p, "fly", "bird", [4.5, low, 0.5]);
    assert_eq!(over["reachable"], true, "{over}");
    assert!(heights(&over).into_iter().fold(0., f32::max) > 3.9, "{over}");
    // A follower flies it, replanning as the wall above the shutter goes.
    let g = goals(json!({"bird":{"profile":"fly","to":[4.5,low,0.5]}}));
    let mut q = p.clone();
    q.apply("lintel", BodyAction::Enabled(true)).unwrap();
    let run = |restore| {
        journey(&m, &t, &mut q.clone(), &g, 900, restore, |tick, p, _| {
            if tick == 90 {
                p.apply("lintel", BodyAction::Enabled(false)).unwrap();
            }
        })
    };
    let a = run(0);
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("bird").unwrap());
    assert!(a.arrived["bird"] > 90);
    assert_eq!(a.digest, run(1).digest);
}

#[test]
fn a_swimmer_stays_under_the_surface_and_a_flyer_above_it() {
    let t: Terrain = parse(json!({"form":"flat","water":"sea"}));
    let level = t.height(0., 0.) + 4.;
    let bed = t.height(0., 0.);
    let mut p = Physics::default();
    // A reef from the bed to above the surface, open at its south end.
    wall(&mut p, "reef", BodyKind::Static, [0., bed + 2.5, -1.5], [0.2, 3., 2.5]);
    let c: Config = parse(json!({"bounds":[-6,-4,6,4],"profiles":{"walk":{},
        "swim":{"medium":"swim","radius":0.3,"height":0.6,
            "volume":{"floor":bed + 0.5,"ceiling":level}},
        "fly":{"medium":"fly","radius":0.3,"height":0.6,
            "volume":{"floor":bed + 0.5,"ceiling":level + 4.}}}}));
    let deep = rung(bed + 0.5, level, 0);
    ball(&mut p, "fish", -4.5, deep, -2.5);
    let m = Mesh::bake(&c, &t, level, &p).unwrap();
    let (swim, fly) = (&m.layers["swim"], &m.layers["fly"]);
    assert_eq!(m.layers["walk"].spans.len(), 0);
    assert!(swim.spans.len() > 200 && fly.spans.len() > 200);
    assert!(swim.spans.iter().all(|s| s.support.as_ref() == "@water" && s.at[1] + 0.3 <= level));
    assert!(fly.spans.iter().all(|s| s.at[1] >= level));
    let r = ask(&m, &t, &p, "swim", "fish", [4.5, deep, -2.5]);
    assert_eq!(r["reachable"], true, "{r}");
    assert!(heights(&r).iter().all(|&y| y + 0.3 <= level), "{r}");
    // Round the open end of the reef: farther than the straight nine metres.
    assert!(r["cost"].as_f64().unwrap() > 12., "{r}");
    let g = goals(json!({"fish":{"profile":"swim","to":[4.5,deep,-2.5],"speed":2}}));
    let a = travel(&m, &t, &mut p.clone(), &g, 900, 0);
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("fish").unwrap());
    assert_eq!(a.digest, travel(&m, &t, &mut p.clone(), &g, 900, 2).digest);
}

#[test]
fn flyers_keep_apart_where_their_heights_overlap() {
    let t = flat();
    let mut p = Physics::default();
    let low = rung(0.5, 6., 1);
    ball(&mut p, "east", 4.5, low, 0.5);
    ball(&mut p, "west", -4.5, low, 0.5);
    let m = Mesh::bake(&aviary(6.), &t, -2., &p).unwrap();
    let g = goals(json!({"east":{"profile":"fly","to":[-4.5,low,0.5]},
        "west":{"profile":"fly","to":[4.5,low,0.5]}}));
    let a = travel(&m, &t, &mut p.clone(), &g, 900, 0);
    assert_eq!(a.arrived.len(), 2, "{}", a.agents.summary());
    assert!(a.gap > -0.01, "flyers overlapped by {}", -a.gap);
    assert_eq!(a.digest, travel(&m, &t, &mut p.clone(), &g, 900, 3).digest);
}
