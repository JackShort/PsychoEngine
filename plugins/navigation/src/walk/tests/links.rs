//! Jump, drop, climb and ladder links, generated and authored, run through
//! the character controller.
use super::travel::{goals, travel, walker};
use super::*;

fn void() -> Terrain {
    parse(json!({"form":"void","water":"dry"}))
}
/// Two decks over nothing with a gap no walker can step across.
fn chasm(traversal: Value) -> (Terrain, Physics, Mesh) {
    let t = void();
    let mut p = Physics::default();
    wall(&mut p, "west", BodyKind::Static, [-3., -0.5, 0.], [3., 0.5, 2.]);
    wall(&mut p, "east", BodyKind::Static, [4., -0.5, 0.], [2.25, 0.5, 2.]);
    walker(&mut p, "walker", -4.25, 0.25);
    let c: Config = parse(json!({"bounds":[-6,-2,6,2],
        "profiles":{"walk":{"traversal":traversal}}}));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    (t, p, m)
}
/// A deck 2.5 m above flat ground with one sheer face at x = 0.
fn deck(config: Value) -> (Terrain, Physics, Mesh) {
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "deck", BodyKind::Static, [3., 1.25, 0.], [3., 1.25, 4.]);
    walker(&mut p, "walker", -4.25, 0.25);
    let m = Mesh::bake(&parse(config), &t, -2., &p).unwrap();
    (t, p, m)
}
fn route(m: &Mesh, t: &Terrain, p: &Physics, to: Point) -> Value {
    m.route(t, p, &parse(json!({"actor":"walker","to":to})), MAX_EXPANSIONS)
        .unwrap()
}

#[test]
fn a_generated_jump_carries_a_walker_across_a_gap() {
    let (t, p, m) = chasm(json!({}));
    let none = route(&m, &t, &p, [4.25, 0., 0.25]);
    assert_eq!(none["reachable"], false, "{none}");
    assert_eq!(m.layers["walk"].hops.len(), 0);

    let (t, p, m) = chasm(json!({"jumpDistance":3}));
    let l = &m.layers["walk"];
    assert!(l.hops.iter().all(|h| h.kind == Kind::Jump) && l.hops.len() >= 8);
    let r = route(&m, &t, &p, [4.25, 0., 0.25]);
    assert_eq!(r["reachable"], true, "{r}");
    assert_eq!(r["via"][0]["kind"], "jump", "{r}");
    // The jump costs its arc plus one metre, never less than the straight line.
    assert!(r["cost"].as_f64().unwrap() > 9.5, "{r}");
    let g = goals(json!({"walker":{"to":[4.25,0,0.25]}}));
    let run = |restore| travel(&m, &t, &mut p.clone(), &g, 600, restore);
    let a = run(0);
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("walker").unwrap());
    assert!(a.seen.contains("jumping"), "{:?}", a.seen);
    assert_eq!(a.agents.report("walker").unwrap()["plans"], 1);
    assert_eq!(a.digest, run(0).digest);
    // A snapshot taken in the air resumes the same arc.
    assert_eq!(a.digest, run(1).digest);
    // A shorter reach leaves the far deck out of the graph again.
    let (t, p, m) = chasm(json!({"jumpDistance":2}));
    assert_eq!(route(&m, &t, &p, [4.25, 0., 0.25])["reachable"], false);
}

#[test]
fn a_live_body_in_the_arc_closes_the_jump_until_it_leaves() {
    let (t, mut p, _) = chasm(json!({"jumpDistance":3}));
    wall(&mut p, "drone", BodyKind::Kinematic, [1., 1., 9.], [0.4, 0.4, 0.4]);
    let c: Config = parse(json!({"bounds":[-6,-2,6,2],
        "profiles":{"walk":{"traversal":{"jumpDistance":3}}}}));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_eq!(route(&m, &t, &p, [4.25, 0., 0.25])["reachable"], true);
    // Park it over the whole gap: every arc is blocked, none is forgotten.
    p.insert(
        "lid",
        &Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Box { half_extents: [0.6, 0.3, 2.] },
            ..Default::default()
        },
        [0.9, 0.9, 0.],
        UNIT,
    )
    .unwrap();
    let shut = route(&m, &t, &p, [4.25, 0., 0.25]);
    assert_eq!(shut["reachable"], false, "{shut}");
    assert_eq!(shut["blocked"]["body"], "lid", "{shut}");
}

#[test]
fn a_ladder_takes_a_walker_up_and_a_drop_brings_it_down() {
    let ladder = json!({"id":"rungs","kind":"ladder","from":[-0.75,0,0.25],"to":[0.25,2.5,0.25]});
    let (t, mut p, m) = deck(json!({"bounds":[-6,-4,6,4],"links":[ladder.clone()]}));
    let up = route(&m, &t, &p, [4.25, 2.5, 0.25]);
    assert_eq!(up["reachable"], true, "{up}");
    assert_eq!(up["via"][0]["id"], "rungs");
    let g = goals(json!({"walker":{"to":[4.25,2.5,0.25]}}));
    let a = travel(&m, &t, &mut p, &g, 900, 0);
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("walker").unwrap());
    assert!(a.seen.contains("climbing") && a.seen.contains("rungs"), "{:?}", a.seen);
    let top = p.pose("walker").unwrap().translation;
    assert!((top[1] - 3.4).abs() < 0.01, "{top:?}");
    // The same ladder is the only way back down without a drop.
    let down = route(&m, &t, &p, [-4.25, 0., 0.25]);
    assert_eq!(down["via"][0]["id"], "rungs", "{down}");
    assert_eq!(down["via"][0]["reverse"], true);
    let g = goals(json!({"walker":{"to":[-4.25,0,0.25]}}));
    let b = travel(&m, &t, &mut p.clone(), &g, 900, 3);
    assert_eq!(b.arrived.len(), 1, "{}", b.agents.report("walker").unwrap());
    assert!(b.seen.contains("climbing"));

    // An agent that may drop three metres steps off the edge instead.
    let (_, _, m) = deck(json!({"bounds":[-6,-4,6,4],"links":[ladder],
        "profiles":{"walk":{"traversal":{"dropHeight":3}}}}));
    let down = route(&m, &t, &p, [-4.25, 0., 0.25]);
    assert_eq!(down["via"][0]["kind"], "drop", "{down}");
    let run = |restore| travel(&m, &t, &mut p.clone(), &g, 900, restore);
    let c = run(0);
    assert_eq!(c.arrived.len(), 1, "{}", c.agents.report("walker").unwrap());
    assert!(c.seen.contains("dropping") && !c.seen.contains("climbing"), "{:?}", c.seen);
    assert!(c.arrived["walker"] < b.arrived["walker"]);
    assert_eq!(c.digest, run(1).digest);
}

#[test]
fn a_generated_climb_scales_a_face_within_reach_only() {
    let config = |h: f32| json!({"bounds":[-6,-4,6,4],
        "profiles":{"walk":{"traversal":{"climbHeight":h}}}});
    let (t, p, low) = deck(config(2.));
    assert_eq!(route(&low, &t, &p, [4.25, 2.5, 0.25])["reachable"], false);
    assert_eq!(low.layers["walk"].stats.traversals, 0);
    let (t, p, m) = deck(config(3.));
    let l = &m.layers["walk"];
    assert!(l.stats.traversals >= 14 && l.hops.iter().all(|h| h.kind == Kind::Climb));
    let r = route(&m, &t, &p, [4.25, 2.5, 0.25]);
    assert_eq!(r["via"][0]["kind"], "climb", "{r}");
    // Two metres of cost for every metre climbed, on top of the distance.
    assert!(r["cost"].as_f64().unwrap() > 8.5 + 2.5 + 5., "{r}");
    let g = goals(json!({"walker":{"to":[4.25,2.5,0.25]}}));
    let run = |restore| travel(&m, &t, &mut p.clone(), &g, 900, restore);
    let a = run(0);
    assert_eq!(a.arrived.len(), 1, "{}", a.agents.report("walker").unwrap());
    assert_eq!(a.digest, run(4).digest);
    // Generated links change the bake, and only when asked for.
    let (_, _, plain) = deck(json!({"bounds":[-6,-4,6,4]}));
    assert_ne!(plain.revision, m.revision);
    let spelled = json!({"bounds":[-6,-4,6,4],"profiles":{"walk":{"traversal":{}}}});
    assert_eq!(plain.revision, deck(spelled).2.revision);
}

#[test]
fn authored_links_are_checked_against_the_static_bake() {
    let link = |v: Value| json!({"bounds":[-6,-4,6,4],"links":[v]});
    // A drop cannot rise and is always one way.
    let up = json!({"id":"x","kind":"drop","bidirectional":false,"from":[-0.75,0,0.25],"to":[0.25,2.5,0.25]});
    let (_, _, m) = deck(link(up));
    assert_eq!(m.layers["walk"].links[0], Err("dropRises".into()));
    let both: Config = parse(link(json!({"id":"x","kind":"drop","from":[0.25,2.5,0.25],"to":[-0.75,0,0.25]})));
    assert!(both.validate().unwrap_err().contains("one way"));
    // A jump straight through the deck is refused at the bake.
    let through = json!({"id":"x","kind":"jump","from":[-0.75,0,0.25],"to":[-0.75,0,3.25]});
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "deck", BodyKind::Static, [3., 1.25, 0.], [3., 1.25, 4.]);
    wall(&mut p, "fence", BodyKind::Static, [-0.75, 1.5, 1.75], [1., 1.5, 0.1]);
    let m = Mesh::bake(&parse(link(through)), &t, -2., &p).unwrap();
    assert_eq!(m.layers["walk"].links[0], Err("staticClearance".into()));
}

#[test]
fn a_blocked_course_falls_and_plans_again() {
    let (t, mut p, m) = chasm(json!({"jumpDistance":3}));
    let g = goals(json!({"walker":{"to":[4.25,0,0.25]}}));
    let mut agents = Agents::default();
    let mut seen = BTreeSet::new();
    for tick in 1..=800 {
        let intents = agents.moves(&m, &t, &p, tick, &g).unwrap();
        let r = agents.report("walker").unwrap();
        seen.extend(r["status"].as_str().map(str::to_string));
        if r["status"] == "jumping" && r["hop"] == 12 {
            // A shutter drops into the gap while the walker is in the air.
            wall(&mut p, "shutter", BodyKind::Kinematic, [1.2, 1., 0.], [0.1, 2., 2.]);
        }
        p.apply("walker", BodyAction::MoveAndSlide(intents["walker"].clone()))
            .unwrap();
        p.step_at(&t, -2., tick).unwrap();
    }
    let r = agents.report("walker").unwrap();
    assert!(seen.contains("falling"), "{seen:?} {r}");
    assert_eq!(r["invalidated"]["reason"], "missedLanding", "{r}");
    // Nothing is under the gap. The fall ends by its own limit, off the mesh.
    assert_eq!(r["status"], "blocked", "{r}");
    assert_eq!(r["blocked"]["reason"], "startOffMesh", "{r}");
}
