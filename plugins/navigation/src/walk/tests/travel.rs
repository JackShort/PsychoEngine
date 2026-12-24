//! Headless scenes for avoidance, traversal links, rebaking, volumes and
//! streamed travel. Each steps the real physics world at 60 Hz.
use super::*;

pub(super) fn walker(p: &mut Physics, id: &str, x: f32, z: f32) {
    p.insert(
        id,
        &Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule {
                radius: 0.3,
                half_height: 0.6,
            },
            ..Default::default()
        },
        [x, 0.9, z],
        UNIT,
    )
    .unwrap();
}
pub(super) fn goals(v: Value) -> BTreeMap<String, Goal> {
    parse(v)
}
#[derive(Debug)]
pub(super) struct Trip {
    pub arrived: BTreeMap<String, u32>,
    /// Smallest horizontal gap between two walker surfaces, in metres.
    pub gap: f32,
    pub digest: String,
    pub agents: Agents,
    /// Every status and link a follower reported on the way.
    pub seen: BTreeSet<String>,
    /// Wall time spent in the navigation pass alone, per tick.
    pub cost: Vec<std::time::Duration>,
}
/// Step every held goal through the controller. Snapshots are exercised by
/// restoring the follower set from JSON on every `restore`th tick.
pub(super) fn travel(
    m: &Mesh,
    t: &Terrain,
    p: &mut Physics,
    goals: &BTreeMap<String, Goal>,
    ticks: u32,
    restore: u32,
) -> Trip {
    journey(m, t, p, goals, ticks, restore, |_, _, _| {})
}
/// The same, with a hook that may change the world before each tick.
pub(super) fn journey(
    m: &Mesh,
    t: &Terrain,
    p: &mut Physics,
    goals: &BTreeMap<String, Goal>,
    ticks: u32,
    restore: u32,
    mut before: impl FnMut(u32, &mut Physics, &Agents),
) -> Trip {
    let mut agents = Agents::default();
    let mut arrived = BTreeMap::new();
    let mut gap = f32::MAX;
    let mut hash = Vec::new();
    let mut cost = vec![];
    let mut seen = BTreeSet::new();
    for tick in 1..=ticks {
        if restore > 0 && tick % restore == 0 {
            agents = serde_json::from_slice(&serde_json::to_vec(&agents).unwrap()).unwrap();
        }
        before(tick, p, &agents);
        let clock = std::time::Instant::now();
        let intents = agents.moves(m, t, p, tick, goals).unwrap();
        cost.push(clock.elapsed());
        for (id, intent) in intents {
            p.apply(&id, BodyAction::MoveAndSlide(intent)).unwrap();
        }
        p.step_at(t, -2., tick).unwrap();
        let mut row = vec![];
        for id in goals.keys() {
            let at = p.pose(id).unwrap().translation;
            for x in at {
                hash.extend_from_slice(&x.to_bits().to_le_bytes());
            }
            row.push(at);
            let r = agents.report(id).unwrap();
            seen.extend(r["status"].as_str().map(str::to_string));
            seen.extend(r["link"].as_str().map(str::to_string));
            if r["status"] == "arrived" {
                arrived.entry(id.clone()).or_insert(tick);
            }
        }
        for (i, a) in row.iter().enumerate() {
            for b in &row[i + 1..] {
                if (a[1] - b[1]).abs() < 1.8 {
                    gap = gap.min(dist(*a, *b) - 0.6);
                }
            }
        }
        if arrived.len() == goals.len() {
            break;
        }
    }
    hash.extend_from_slice(&serde_json::to_vec(&agents).unwrap());
    Trip {
        arrived,
        gap,
        digest: world::digest(&hash),
        agents,
        seen,
        cost,
    }
}

/// A wall across the room with one opening that admits a single walker.
fn doorway() -> (Terrain, Physics, Mesh) {
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "north", BodyKind::Static, [0., 1., -2.15], [0.1, 1., 1.85]);
    wall(&mut p, "south", BodyKind::Static, [0., 1., 2.4], [0.1, 1., 1.6]);
    walker(&mut p, "east", 4.25, 0.25);
    walker(&mut p, "west", -4.25, 0.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    (t, p, m)
}

#[test]
fn moving_target_updates_preserve_progress_on_a_clear_walk_edge() {
    let t = flat();
    let p = world();
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let chase = |period: u32, restore: bool| {
        let mut actors = p.clone();
        let mut agents = Agents::default();
        let mut targets = goals(json!({"walker":{"to":[1.25,0,0.25],"speed":2.35}}));
        let mut x = -4.25;
        for tick in 1..=120 {
            if (tick - 1) % period == 0 {
                targets.get_mut("walker").unwrap().to[0] = 1.25 + tick as f32 * 0.03;
            }
            if restore && tick % 7 == 0 {
                agents = serde_json::from_slice(&serde_json::to_vec(&agents).unwrap()).unwrap();
            }
            let mut intents = agents.moves(&m, &t, &actors, tick, &targets).unwrap();
            let intent = intents.remove("walker").unwrap();
            actors
                .apply("walker", BodyAction::MoveAndSlide(intent))
                .unwrap();
            actors.step_at(&t, -2., tick).unwrap();
            let next = actors.pose("walker").unwrap().translation[0];
            assert!(
                next >= x - 0.0001,
                "period {period}, tick {tick}: {x} -> {next}"
            );
            x = next;
        }
        assert!(x > 0., "period {period}: stopped at {x}");
        x
    };
    let baseline = chase(121, false);
    for period in [1, 7, 15] {
        let run = chase(period, false);
        assert_eq!(run, chase(period, true));
        assert!((run - baseline).abs() < 0.01);
    }
}

#[test]
fn two_walkers_pass_each_other_in_a_doorway() {
    let (t, p, m) = doorway();
    let g = goals(json!({"east":{"to":[-4.25,0,0.25]},"west":{"to":[4.25,0,0.25]}}));
    let run = |restore| travel(&m, &t, &mut p.clone(), &g, 900, restore);
    let a = run(0);
    assert_eq!(a.arrived.len(), 2, "{:?} {}", a.arrived, a.agents.summary());
    assert!(a.gap > -0.01, "walkers overlapped by {}", -a.gap);
    // The same scene and goals reproduce every pose, with and without
    // restoring the follower set from a snapshot in the middle of the pass.
    let b = run(0);
    let c = run(7);
    assert_eq!(a.digest, b.digest);
    assert_eq!(a.digest, c.digest);
    assert_eq!(a.arrived, c.arrived);
}

/// Walkers on a ring, each bound for the opposite point.
pub(super) fn ring(count: usize, radius: f32, half: f32) -> (Terrain, Physics, Mesh, BTreeMap<String, Goal>) {
    let t = flat();
    let mut p = Physics::default();
    let mut g = serde_json::Map::new();
    for i in 0..count {
        let (z, x) = (i as f32 / count as f32 * std::f32::consts::TAU).sin_cos();
        let n = radius;
        let id = format!("w{i:02}");
        walker(&mut p, &id, x * n, z * n);
        g.insert(id, json!({"to":[-x * n, 0, -z * n],"acceptance":0.15}));
    }
    let c: Config = parse(json!({"bounds":[-half,-half,half,half]}));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    (t, p, m, parse(Value::Object(g)))
}

#[test]
fn a_ring_of_walkers_crosses_without_overlap_and_reproduces() {
    let (t, p, m, g) = ring(8, 3.5, 6.);
    let run = |restore| travel(&m, &t, &mut p.clone(), &g, 1500, restore);
    let a = run(0);
    assert_eq!(a.arrived.len(), 8, "{:?} {}", a.arrived, a.agents.summary());
    assert!(a.gap > -0.01, "walkers overlapped by {}", -a.gap);
    assert_eq!(a.digest, run(0).digest);
    assert_eq!(a.digest, run(5).digest);
}

#[test]
fn a_single_file_corridor_is_cleared_by_the_lower_rank() {
    let t = flat();
    let mut p = Physics::default();
    // Two rooms joined by a passage one walker wide and three metres long.
    wall(&mut p, "north", BodyKind::Static, [0., 1., -2.15], [1.5, 1., 1.85]);
    wall(&mut p, "south", BodyKind::Static, [0., 1., 2.4], [1.5, 1., 1.6]);
    walker(&mut p, "east", 4.25, 0.25);
    walker(&mut p, "west", -4.25, 0.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let g = goals(json!({"east":{"to":[-4.25,0,0.25]},"west":{"to":[4.25,0,0.25]}}));
    let a = travel(&m, &t, &mut p.clone(), &g, 1500, 0);
    assert_eq!(a.arrived.len(), 2, "{:?} {}", a.arrived, a.agents.summary());
    assert!(a.gap > -0.01);
    // The higher rank keeps its first plan. Nobody replans around a peer.
    assert_eq!(a.agents.report("east").unwrap()["plans"], 1);
    assert!(a.arrived["east"] < a.arrived["west"]);
    // A larger priority reverses who gives way.
    let g = goals(json!({"east":{"to":[-4.25,0,0.25]},"west":{"to":[4.25,0,0.25],"priority":2}}));
    let b = travel(&m, &t, &mut p.clone(), &g, 1500, 0);
    assert_eq!(b.arrived.len(), 2, "{:?}", b.arrived);
    assert!(b.arrived["west"] < b.arrived["east"]);
}

#[test]
fn a_walker_can_cross_a_long_door_after_giving_way_at_the_landing() {
    let t = flat();
    let c: Config = parse(json!({
        "bounds": [-1.25, -5., 1.25, 5.],
        "cell": 0.625,
        "avoidance": { "enabled": true, "range": 3.4, "horizon": 0.67, "neighbors": 6 },
        "links": [{"id":"arch", "kind":"door", "body":"gate", "width": 2.5,
            "from":[-0.3125, 0., 0.9375], "to":[0.3125, 0., -1.5625]}]
    }));
    let mut p = Physics::default();
    // The first edge goes towards a bystander before turning back through
    // the opening. The direct crossing then passes several non-route cells.
    walker(&mut p, "walker", 0.3125, -1.03);
    walker(&mut p, "bystander", 0.05, -3.14);
    wall(&mut p, "gate", BodyKind::Static, [0., 1., -0.3], [1.25, 1., 0.1]);
    p.apply("gate", BodyAction::Enabled(false)).unwrap();
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let g = goals(json!({"walker":{"to":[0.3125, 0., 3.4375], "speed": 5.1}}));
    let trip = travel(&m, &t, &mut p.clone(), &g, 160, 17);
    assert_eq!(trip.digest, travel(&m, &t, &mut p.clone(), &g, 160, 0).digest);
    let r = trip.agents.report("walker").unwrap();
    assert!(trip.seen.contains("arch"), "{r}");
    assert_eq!(r["status"], "arrived", "{r}");
    assert_eq!(r["plans"], 1, "{r}");

    // Force two modest sideways shoves, each too small to count as a
    // teleport. Leaving the link still invalidates the plan.
    let mut shoves = 0;
    let mut displaced = false;
    let _ = journey(&m, &t, &mut p, &g, 80, 0, |_, p, agents| {
        let Some(r) = agents.report("walker") else { return };
        displaced |= r["invalidated"]["reason"] == "displaced";
        let mut at = p.pose("walker").unwrap().translation;
        if shoves < 2 && r["link"] == "arch" && at[2] > -1.08 {
            at[0] += 0.22;
            p.apply("walker", BodyAction::Teleport { translation: at, rotation: UNIT }).unwrap();
            shoves += 1;
        }
    });
    assert_eq!(shoves, 2);
    assert!(displaced);
}

#[test]
fn a_walker_steers_around_a_body_it_does_not_control() {
    let t = flat();
    let mut p = world();
    // A crowd member or player: a capsule moved by somebody else.
    walker(&mut p, "stranger", 1., -3.);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let g = goals(json!({"walker":{"to":[4.25,0,0.25]}}));
    let mut agents = Agents::default();
    let mut gap = f32::MAX;
    let mut steered = 0;
    for tick in 1..=400 {
        let intents = agents.moves(&m, &t, &p, tick, &g).unwrap();
        p.apply("walker", BodyAction::MoveAndSlide(intents["walker"].clone()))
            .unwrap();
        let cross = Profile::default().controller([0., 0., 0.03]);
        p.apply("stranger", BodyAction::MoveAndSlide(cross)).unwrap();
        p.step_at(&t, -2., tick).unwrap();
        let (a, b) = (p.pose("walker").unwrap(), p.pose("stranger").unwrap());
        gap = gap.min(dist(a.translation, b.translation) - 0.6);
        let r = agents.report("walker").unwrap();
        steered += usize::from(r["avoidance"]["steering"] == true);
        if r["status"] == "arrived" {
            break;
        }
    }
    let r = agents.report("walker").unwrap();
    assert_eq!(r["status"], "arrived", "{r}");
    // The route never treated the stranger as a blocker to plan around.
    assert_eq!(r["plans"], 1);
    assert!(steered > 10 && gap > 0., "steered {steered} gap {gap}");
    // With steering switched off the same walker is only stopped by contact.
    let mut c = open();
    c.avoidance.enabled = false;
    let rigid = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert_ne!(m.revision, rigid.revision);
    assert_eq!(m.revision, Mesh::bake(&open(), &t, -2., &p).unwrap().revision);
}

#[test]
fn a_gap_between_resting_bodies_opens_only_where_cell_centres_fit() {
    // Two bodies at rest stand 1.56 m apart in an opening, as arrived
    // followers on a ring do. The 0.96 m between them fits the 0.6 m body,
    // but a cell centre must stay radius plus padding clear of both.
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "north", BodyKind::Static, [0., 1., -2.75], [0.1, 1., 1.25]);
    wall(&mut p, "south", BodyKind::Static, [0., 1., 2.75], [0.1, 1., 1.25]);
    walker(&mut p, "hero", -4.25, 0.);
    walker(&mut p, "a", 0., -0.78);
    walker(&mut p, "b", 0., 0.78);
    let ask = |cell: f32| {
        let mut c = open();
        c.cell = cell;
        let m = Mesh::bake(&c, &t, -2., &p).unwrap();
        m.route(&t, &p, &parse(json!({"actor":"hero","to":[4.25,0,0]})), MAX_EXPANSIONS).unwrap()
    };
    let coarse = ask(0.5);
    assert_eq!(coarse["reachable"], false, "{coarse}");
    assert!(matches!(coarse["blocked"]["body"].as_str(), Some("a" | "b")), "{coarse}");
    let fine = ask(0.25);
    assert_eq!(fine["reachable"], true, "{fine}");
}

/// Run with `cargo test --release -p world --features compiler --lib measure_ -- --ignored --nocapture`.
#[test]
#[ignore = "wall-clock measurement"]
fn measure_steering_cost_per_tick() {
    for (count, radius, half) in [(32, 8., 12.), (128, 28., 32.)] {
        let (t, p, mut m, g) = ring(count, radius, half);
        let mut row = vec![];
        for steering in [true, false] {
            let mut c = m.config.clone();
            c.avoidance.enabled = steering;
            m = Mesh::bake(&c, &t, -2., &p).unwrap();
            let run = travel(&m, &t, &mut p.clone(), &g, 2400, 0);

            let total: std::time::Duration = run.cost.iter().sum();
            let mean = total.as_secs_f64() * 1e6 / run.cost.len() as f64;
            let worst = run.cost.iter().max().unwrap().as_secs_f64() * 1e6;
            let mut sorted = run.cost.clone();
            sorted.sort();
            let p99 = sorted[sorted.len() * 99 / 100].as_secs_f64() * 1e6;
            row.push(format!(
                "steering={steering} ticks={} arrived={} overlap={:.3}m mean={mean:.0}us p99={p99:.0}us worst={worst:.0}us",
                run.cost.len(),
                run.arrived.len(),
                (-run.gap).max(0.)
            ));
        }
        println!("{count} followers: {}", row.join(" | "));
    }
}

/// Scenes in which followers are stopped by the world, by each other, or pass
/// freely: ticks to finish, plans and searched cells over eight layouts each.
/// One jam moves these numbers a lot. Compare rules over 64 layouts.
/// Run with `cargo test --release -p world --features compiler --lib measure_ -- --ignored --nocapture`.
#[test]
#[ignore = "measurement"]
fn measure_flocks_beside_stopped_followers() {
    const LAYOUTS: usize = 8;
    /// Arrivals, ticks they took, ticks until all or the limit, plans, cells, late layouts.
    #[derive(Default)]
    struct Sum(usize, u64, u64, u64, u64, usize);
    let print = |name: &str, count: usize, limit: u32, run: &dyn Fn(f32) -> Trip| {
        let mut sum = Sum::default();
        for k in 0..LAYOUTS {
            let run = run(k as f32 / LAYOUTS as f32);
            sum.0 += run.arrived.len();
            for id in run.agents.followers.keys() {
                sum.1 += u64::from(run.arrived.get(id).copied().unwrap_or(limit));
                let r = run.agents.report(id).unwrap();
                sum.3 += r["plans"].as_u64().unwrap();
                sum.4 += r["totalExpansions"].as_u64().unwrap();
            }
            sum.2 += run.cost.len() as u64;
            sum.5 += usize::from(run.arrived.len() < count);
        }
        let n = LAYOUTS as f64;
        let all = n * count as f64;
        println!(
            "{name}: arrived {}/{} layouts unfinished {} mean arrival {:.0} last {:.0} plans/follower {:.2} cells/follower {:.0}",
            sum.0, LAYOUTS * count, sum.5, sum.1 as f64 / all, sum.2 as f64 / n, sum.3 as f64 / all, sum.4 as f64 / all
        );
    };
    let cage = |p: &mut Physics, id: &str, x: f32, z: f32, half: f32| {
        for (k, [dx, dz, hx, hz]) in
            [[-half, 0., 0.1, half], [half, 0., 0.1, half], [0., -half, half, 0.1], [0., half, half, 0.1]]
                .into_iter()
                .enumerate()
        {
            wall(p, &format!("{id}{k}"), BodyKind::Kinematic, [x + dx, 1., z + dz], [hx, 1., hz]);
        }
    };
    // Shut into a room each, or both into one, with goals outside.
    for (together, budget) in [(false, 2048), (false, 64), (true, 2048), (true, 64)] {
        print(&format!("trapped, one room {together}, {budget} cells a tick"), 2, 900, &|jitter| {
            let t = flat();
            let mut p = Physics::default();
            cage(&mut p, "left", -4., 0., 3.5);
            cage(&mut p, "right", 4., 0., 3.5);
            walker(&mut p, "a", if together { 3. + jitter * 0.3 } else { -4. + jitter }, 0.);
            walker(&mut p, "b", if together { 5. } else { 4. }, jitter);
            let c = parse(json!({"bounds":[-10,-10,10,10],"expansionsPerTick":budget}));
            let m = Mesh::bake(&c, &t, -2., &p).unwrap();
            let g = goals(json!({"a":{"to":[0,0,-8]},"b":{"to":[0,0,8]}}));
            travel(&m, &t, &mut p, &g, 900, 0)
        });
    }
    // Walkers on a ring with one shut up in the middle of it.
    print("ring of 16 round a trapped one", 17, 1500, &|jitter| {
        let (t, mut p, m, mut g) = ring(16, 6. + jitter * 0.4, 9.);
        cage(&mut p, "cage", 0., 0., 0.9);
        walker(&mut p, "caged", 0., 0.);
        g.extend(goals(json!({"caged":{"to":[8,0,8]}})));
        travel(&m, &t, &mut p, &g, 1500, 0)
    });
    for (count, radius, half) in [(8, 3.5, 6.), (16, 6., 9.), (32, 14., 18.)] {
        print(&format!("ring of {count}"), count, 1500, &|jitter| {
            let (t, mut p, m, g) = ring(count, radius + jitter * 0.4, half);
            travel(&m, &t, &mut p, &g, 1500, 0)
        });
    }
    for (count, radius, half) in [(16, 6., 9.), (32, 9., 13.)] {
        print(&format!("ring of {count}, a wall moves"), count, 2400, &|jitter| {
            let (t, mut p, m, g) = ring(count, radius + jitter * 0.4, half);
            wall(&mut p, "slab", BodyKind::Static, [0., 1., 2.4], [4.5, 1., 0.2]);
            let m = Mesh::bake(&m.config, &t, -2., &p).unwrap();
            journey(&m, &t, &mut p, &g, 2400, 0, |tick, p, _| {
                if tick == 10 {
                    p.apply("slab", BodyAction::Teleport { translation: [0., 1., -2.4], rotation: UNIT }).unwrap();
                }
            })
        });
    }
    // A flock goes to the next room through a door that shuts on the way.
    // With `both` a second one comes the other way to places of its own. With
    // `cart` a body moves far away, so that every stopped follower looks for
    // another way on each tick.
    for (count, both, cart) in [(12, false, false), (12, false, true), (24, false, false), (12, true, false), (12, true, true), (24, true, false)] {
        print(&format!("door, {count}, both ways {both}, cart {cart}"), count, 3600, &|jitter| {
            let t = flat();
            let mut p = Physics::default();
            wall(&mut p, "north", BodyKind::Static, [0., 1., -7.], [0.15, 1., 5.5]);
            wall(&mut p, "south", BodyKind::Static, [0., 1., 7.], [0.15, 1., 5.5]);
            wall(&mut p, "door", BodyKind::Kinematic, [0., 1., 30.], [0.15, 1., 1.4]);
            wall(&mut p, "cart", BodyKind::Kinematic, [11., 1., 11.], [0.3, 1., 0.3]);
            let mut g = serde_json::Map::new();
            for i in 0..count {
                let side = if both && i % 2 == 1 { -1. } else { 1. };
                let k = if both { i / 2 } else { i };
                let (x, z) = (3. + 1.7 * (k / 6) as f32 + jitter * 0.4, 1.7 * (k % 6) as f32);
                let id = format!("w{i:02}");
                // Start in one half of a room and stop in the other half.
                walker(&mut p, &id, side * x, side * (z + 1.));
                g.insert(id, json!({"to":[-side * x, 0, side * (z + 1.)],"acceptance":0.15}));
            }
            let g: BTreeMap<String, Goal> = parse(Value::Object(g));
            let m = Mesh::bake(&parse(json!({"bounds":[-12,-12,12,12]})), &t, -2., &p).unwrap();
            journey(&m, &t, &mut p, &g, 3600, 0, |tick, p, _| {
                let mut put = |id: &str, translation| {
                    p.apply(id, BodyAction::Teleport { translation, rotation: UNIT }).unwrap()
                };
                if tick == 60 {
                    put("door", [0., 1., 0.])
                }
                if tick == 360 {
                    put("door", [0., 1., 30.])
                }
                if cart {
                    put("cart", [11., 1., 11. - 0.01 * (tick % 60) as f32])
                }
            })
        });
    }
}

/// A body that needs time to speed up and to turn takes the follower's step as a wish.
fn heavy(m: &Mesh, t: &Terrain, p: &mut Physics, goal: Value, ticks: u32, restore: u32) -> (Vec<Point>, Value) {
    let g = goals(json!({ "walker": goal }));
    let mut agents = Agents::default();
    let mut speed = Vec2::ZERO;
    let mut way = vec![];
    for tick in 1..=ticks {
        if restore > 0 && tick % restore == 0 {
            agents = serde_json::from_slice(&serde_json::to_vec(&agents).unwrap()).unwrap();
        }
        let intents = agents.moves(m, t, p, tick, &g).unwrap();
        let mut step = intents["walker"].clone();
        let wish = vec2(step.displacement[0], step.displacement[2]) * world::HZ as f32;
        // 5 m/s² at 3 m/s: it needs 0.9 m to stop.
        speed += (wish - speed).clamp_length_max(5. / world::HZ as f32);
        step.displacement[0] = speed.x / world::HZ as f32;
        step.displacement[2] = speed.y / world::HZ as f32;
        p.apply("walker", BodyAction::MoveAndSlide(step)).unwrap();
        p.step_at(t, -2., tick).unwrap();
        way.push(p.pose("walker").unwrap().translation);
        if agents.report("walker").unwrap()["status"] == "arrived" {
            break;
        }
    }
    (way, agents.report("walker").unwrap())
}
fn length(way: &[Point]) -> f32 {
    way.windows(2).map(|w| dist(w[0], w[1])).sum()
}

#[test]
fn a_body_with_momentum_rounds_a_corner_when_it_looks_ahead() {
    let t = flat();
    let mut p = Physics::default();
    // One wall to go round, with the way past its south end.
    wall(&mut p, "wall", BodyKind::Static, [0., 1., -1.5], [0.1, 1., 2.5]);
    walker(&mut p, "walker", -3.25, -2.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let goal = json!({"to":[3.25,0,-2.25],"acceptance":0.35,"lookAhead":1.5});
    let (way, r) = heavy(&m, &t, &mut p.clone(), goal.clone(), 600, 0);
    assert_eq!(r["status"], "arrived", "{r}");
    assert_eq!(r["plans"], 1, "{r}");
    // Round the end of the wall it is 9.9 m on straight lines. Walking from cell to cell, a body
    // that cannot stop at once runs past the cells and comes back for them.
    let blind = heavy(&m, &t, &mut p.clone(), json!({"to":[3.25,0,-2.25],"acceptance":0.35}), 600, 0);
    let (ahead, blind) = (length(&way), length(&blind.0));
    assert!(ahead < 11.5 && blind > ahead * 1.1, "walked {ahead} m, and {blind} m without");
    // The same steps come out of a run that goes through a snapshot.
    assert_eq!(way, heavy(&m, &t, &mut p.clone(), goal, 600, 7).0);
}

#[test]
fn looking_ahead_walks_straight_over_open_ground() {
    let t = flat();
    let mut p = Physics::default();
    walker(&mut p, "walker", -4.25, -3.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let to = [4.25, 0., 0.75];
    let walked = |ahead: f32| {
        let g = goals(json!({"walker":{"to":to,"lookAhead":ahead}}));
        let mut p = p.clone();
        let mut way = vec![];
        let trip = journey(&m, &t, &mut p, &g, 600, 0, |_, p, _| way.push(p.pose("walker").unwrap().translation));
        assert_eq!(trip.arrived.len(), 1, "{}", trip.agents.summary());
        length(&way)
    };
    let line = dist([-4.25, 0., -3.25], to);
    assert!(walked(4.) < line * 1.01, "{} m of {line}", walked(4.));
    assert!(walked(0.) > line * 1.05, "{} m of {line}", walked(0.));
}

#[test]
fn a_partial_goal_ends_beside_what_covers_it_or_at_the_nearest_reachable_cell() {
    let t = flat();
    let mut p = Physics::default();
    walker(&mut p, "walker", -4.25, 0.25);
    walker(&mut p, "sentry", 2.25, 0.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let goal = |partial: bool| goals(json!({"walker":{"to":[2.25,0,0.25],"partial":partial}}));
    let refused = travel(&m, &t, &mut p.clone(), &goal(false), 300, 0);
    assert_eq!(refused.agents.report("walker").unwrap()["blocked"]["reason"], "targetBlocked");
    let mut there = p.clone();
    let trip = travel(&m, &t, &mut there, &goal(true), 400, 9);
    let r = trip.agents.report("walker").unwrap();
    assert_eq!((&r["status"], &r["partial"]), (&json!("arrived"), &json!(true)), "{r}");
    let at = there.pose("walker").unwrap().translation;
    assert!(at[0] < 2. && dist(at, [2.25, 0., 0.25]) < 1.3, "on its own side: {at:?}");

    // A closed room: the wall in front of the goal is as far as it goes.
    let mut p = Physics::default();
    walker(&mut p, "walker", -4.25, 0.25);
    wall(&mut p, "whole", BodyKind::Static, [0., 1., 0.], [0.1, 1., 4.]);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let trip = travel(&m, &t, &mut p, &goal(true), 400, 0);
    assert_eq!(trip.arrived.len(), 1, "{}", trip.agents.report("walker").unwrap());
    let at = p.pose("walker").unwrap().translation;
    assert!(at[0] > -1.3 && at[0] < 0., "at the wall: {at:?}");
}

#[test]
fn a_giant_goes_round_by_the_gap_that_is_wide_enough() {
    let t = flat();
    let mut p = Physics::default();
    // The nearer gap is 14 m wide, the one further on 40 m. The body is 19.2 m across.
    wall(&mut p, "north", BodyKind::Static, [0., 12., -35.], [1., 12., 25.]);
    wall(&mut p, "south", BodyKind::Static, [0., 12., 12.], [1., 12., 8.]);
    p.insert(
        "walker",
        &Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule { radius: 9.6, half_height: 0.4 },
            ..Default::default()
        },
        [-35., 10., -3.],
        UNIT,
    )
    .unwrap();
    let config: Config = parse(json!({"bounds":[-60,-60,60,60],"cell":2,"expansionsPerTick":20000,"profiles":{
        "giant":{"radius":9.6,"height":20,"supportRadius":2},"man":{}}}));
    let m = Mesh::bake(&config, &t, -2., &p).unwrap();
    let g = goals(json!({"walker":{"to":[35,0,-3],"profile":"giant","speed":12,"acceptance":1,"lookAhead":12}}));
    let mut way = vec![];
    let trip = journey(&m, &t, &mut p, &g, 1500, 0, |_, p, _| way.push(p.pose("walker").unwrap().translation));
    assert_eq!(trip.arrived.len(), 1, "{}", trip.agents.summary());
    let crossing = way.windows(2).find(|w| w[0][0] < 0. && w[1][0] >= 0.).unwrap()[1];
    assert!(crossing[2] > 29., "clear of the wall's end: {crossing:?}");
}
