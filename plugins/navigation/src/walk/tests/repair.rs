//! Runtime rebake: a baked body moves or goes, and the mesh is repaired a
//! few columns per tick into exactly what a fresh bake would give.
use super::travel::{goals, journey, ring, walker};
use super::*;

/// Everything a bake decides, with span IDs replaced by column and rank.
pub(super) fn shape(m: &Mesh) -> Vec<String> {
    let mut rows = vec![];
    for (name, l) in &m.layers {
        let key = |k: Cell| {
            let s = &l.spans[k as usize];
            (s.column, l.columns[s.column].iter().position(|&n| n == k).unwrap())
        };
        for (c, list) in l.columns.iter().enumerate() {
            for (rank, &k) in list.iter().enumerate() {
                let s = &l.spans[k as usize];
                assert_eq!(s.column, c);
                let mut edges = s
                    .edges
                    .iter()
                    .map(|e| {
                        let link = e.link.map(|i| {
                            let link = l.link(&m.config, i);
                            let [a, b] = *l.links[i as usize].as_ref().unwrap();
                            (link.kind, key(a), key(b))
                        });
                        format!("{:?} {} {:?} {:?}", key(e.to), e.cost, link, e.sides.map(|s| s.map(key)))
                    })
                    .collect::<Vec<_>>();
                edges.sort();
                let bits = |p: Point| p.map(f32::to_bits);
                rows.push(format!("{name} {c} {rank} {:?} {:?} {} {edges:?}", bits(s.at), bits(s.normal), s.support));
            }
        }
        for (i, pair) in l.links.iter().enumerate().take(m.config.links.len()) {
            rows.push(format!("{name} link {i} {:?}", pair.as_ref().map(|p| p.map(key))));
        }
        let live = l.links.iter().skip(m.config.links.len()).filter(|p| p.is_ok()).count();
        rows.push(format!("{name} polygons {} portals {} generated {live}", l.polygons().len(), l.portals().len()));
    }
    rows.sort();
    rows
}
#[track_caller]
pub(super) fn same(a: Vec<String>, b: Vec<String>) {
    let (x, y): (BTreeSet<_>, BTreeSet<_>) = (a.iter().collect(), b.iter().collect());
    let only = |p: &BTreeSet<&String>, q: &BTreeSet<&String>| {
        p.difference(q).take(6).map(|s| s.chars().take(700).collect::<String>()).collect::<Vec<_>>()
    };
    assert!(a == b, "repaired only:\n{:#?}\nfresh only:\n{:#?}", only(&x, &y), only(&y, &x));
}
/// Step an idle follower set until the repair is finished. Every tick the
/// cache must equal the patch applied to the bake, as a restore would do.
pub(super) fn settle(m: &Mesh, t: &Terrain, p: &Physics, agents: &mut Agents, tick: &mut u32) -> u32 {
    let mut most = 0;
    for _ in 0..4000 {
        *tick += 1;
        let before = agents.summary()["rebake"]["columns"].as_u64().unwrap_or(0);
        agents.moves(m, t, p, *tick, &BTreeMap::new()).unwrap();
        let s = agents.summary();
        most = most.max(s["rebake"]["columns"].as_u64().unwrap_or(0) - before);
        let restored: Agents = serde_json::from_slice(&serde_json::to_vec(agents).unwrap()).unwrap();
        assert_eq!(format!("{:?}", agents.mesh(m)), format!("{:?}", restored.mesh(m)), "tick {tick}");
        if s["rebake"]["busy"] != true {
            return most as u32;
        }
    }
    panic!("rebake did not finish: {}", agents.summary());
}
pub(super) fn teleport(p: &mut Physics, id: &str, at: Point, turn: f32) {
    let q = glam::Quat::from_rotation_y(turn).to_array();
    p.apply(id, BodyAction::Teleport { translation: at, rotation: q }).unwrap();
}

#[test]
fn a_repaired_mesh_equals_a_fresh_bake() {
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "pier", BodyKind::Static, [0., 1., 0.], [1., 1., 1.]);
    wall(&mut p, "deck", BodyKind::Static, [3.5, 0.6, -2.], [1.5, 0.6, 1.5]);
    wall(&mut p, "gate", BodyKind::Kinematic, [-3., 1., 0.], [0.1, 1., 0.6]);
    let c: Config = parse(json!({"bounds":[-6,-4,6,4],"rebakePerTick":9,
        "profiles":{"walk":{"traversal":{"dropHeight":2,"climbHeight":2,"jumpDistance":2}},
            "wide":{"radius":0.45}},
        "links":[{"id":"door","kind":"door","body":"gate","from":[-3.75,0,0.25],"to":[-2.25,0,0.25],"bidirectional":false},
            {"id":"hop","kind":"jump","from":[-5.25,0,-3.25],"to":[-5.25,0,3.25]}]}));
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    assert!(m.layers["walk"].stats.traversals > 20);
    let mut agents = Agents::default();
    let mut tick = 0;
    let fresh = |p: &Physics| shape(&Mesh::bake(&c, &t, -2., p).unwrap());
    // Nothing moved: the bake itself is served and nothing is stored.
    agents.moves(&m, &t, &p, 1, &BTreeMap::new()).unwrap();
    assert!(std::ptr::eq(agents.mesh(&m), &m));
    assert_eq!(serde_json::to_value(&agents).unwrap().get("patch"), None);

    // Slide and turn the pier, raise the deck's neighbour column of floor.
    teleport(&mut p, "pier", [1.3, 1., -0.4], 0.5);
    let most = settle(&m, &t, &p, &mut agents, &mut tick);
    assert!((1..=9).contains(&most), "{most} columns in one tick");
    same(shape(agents.mesh(&m)), fresh(&p));
    assert_ne!(agents.mesh(&m).revision, m.revision);
    // Move the deck, with its generated climbs and drops, across the room.
    teleport(&mut p, "deck", [-1., 0.6, 2.2], 0.);
    settle(&m, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&m)), fresh(&p));
    // Remove the pier altogether, then bring it back.
    p.apply("pier", BodyAction::Enabled(false)).unwrap();
    settle(&m, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&m)), fresh(&p));
    p.apply("pier", BodyAction::Enabled(true)).unwrap();
    settle(&m, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&m)), fresh(&p));
    // Everything back where it was baked: the same mesh as the bake.
    teleport(&mut p, "pier", [0., 1., 0.], 0.);
    teleport(&mut p, "deck", [3.5, 0.6, -2.], 0.);
    settle(&m, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&m)), shape(&m));
    let s = agents.summary();
    assert!(s["rebake"]["jobs"] == 5 && s["rebake"]["moved"].as_array().unwrap().is_empty(), "{s}");
    // Two changes in flight at once still converge.
    teleport(&mut p, "pier", [2., 1., 2.], 1.);
    agents.moves(&m, &t, &p, tick + 1, &BTreeMap::new()).unwrap();
    tick += 1;
    teleport(&mut p, "deck", [-3.5, 0.6, -2.], 0.3);
    settle(&m, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&m)), fresh(&p));
}

/// A wall across the room. The only way round is at the far north end.
fn divided() -> (Terrain, Physics, Mesh) {
    let t = flat();
    let mut p = Physics::default();
    wall(&mut p, "wall", BodyKind::Static, [0., 1., 0.6], [0.2, 1., 3.4]);
    walker(&mut p, "walker", -4.25, 3.25);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    (t, p, m)
}

#[test]
fn a_project_with_a_small_body_limit_bakes_the_same_mesh() {
    let (t, p, m) = divided();
    let mut small = Physics::with_body_limit(p.config().clone(), 8).unwrap();
    wall(&mut small, "wall", BodyKind::Static, [0., 1., 0.6], [0.2, 1., 3.4]);
    walker(&mut small, "walker", -4.25, 3.25);
    same(shape(&Mesh::bake(&open(), &t, -2., &small).unwrap()), shape(&m));
}

#[test]
fn a_walker_reroutes_when_a_wall_is_removed() {
    let (t, p, m) = divided();
    let g = goals(json!({"walker":{"to":[4.25,0,3.25]}}));
    let run = |at: u32, restore: u32| {
        journey(&m, &t, &mut p.clone(), &g, 900, restore, |tick, p, _| {
            if tick == at {
                p.apply("wall", BodyAction::Enabled(false)).unwrap();
            }
        })
    };
    let long = run(0, 0);
    assert_eq!(long.arrived.len(), 1);
    assert_eq!(long.agents.summary().get("rebake"), None);
    let short = run(60, 0);
    assert_eq!(short.arrived.len(), 1, "{}", short.agents.report("walker").unwrap());
    assert!(short.arrived["walker"] + 100 < long.arrived["walker"], "{short:?}");
    let r = short.agents.report("walker").unwrap();
    assert!(r["plans"].as_u64().unwrap() >= 2 && r["invalidated"]["reason"] != "noProgress", "{r}");
    let s = short.agents.summary();
    assert!(s["rebake"]["columns"].as_u64().unwrap() > 20 && s["rebake"]["busy"] == false, "{s}");
    // The same removal replays exactly, also when every tick is restored
    // from a snapshot in the middle of the repair.
    assert_eq!(short.digest, run(60, 0).digest);
    assert_eq!(short.digest, run(60, 1).digest);
}

#[test]
fn a_wall_that_arrives_closes_the_way_and_the_route_goes_round() {
    let (t, mut p, _) = divided();
    // Bake with the wall parked outside the room, then move it in.
    teleport(&mut p, "wall", [0., 1., 30.], 0.);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let g = goals(json!({"walker":{"to":[4.25,0,3.25]}}));
    let direct = journey(&m, &t, &mut p.clone(), &g, 900, 0, |_, _, _| {});
    let run = |restore| {
        journey(&m, &t, &mut p.clone(), &g, 900, restore, |tick, p, _| {
            if tick == 30 {
                teleport(p, "wall", [0., 1., 0.6], 0.);
            }
        })
    };
    let round = run(0);
    assert_eq!(round.arrived.len(), 1, "{}", round.agents.report("walker").unwrap());
    assert!(round.arrived["walker"] > direct.arrived["walker"] + 100);
    assert_eq!(round.agents.report("walker").unwrap()["invalidated"]["reason"], "meshChanged");
    assert_eq!(round.digest, run(2).digest);
    // With the budget at zero the old contract holds: the change is refused.
    let mut c = open();
    c.rebake_per_tick = 0;
    let strict = Mesh::bake(&c, &t, -2., &p).unwrap();
    let mut q = p.clone();
    teleport(&mut q, "wall", [0., 1., 0.6], 0.);
    let e = Agents::default().moves(&strict, &t, &q, 1, &g).unwrap_err();
    assert!(e.contains("static navigation input wall changed"), "{e}");
}

#[test]
fn an_untouched_route_survives_a_repair_elsewhere() {
    let t = flat();
    let mut p = world();
    wall(&mut p, "shed", BodyKind::Static, [3., 1., -3.], [0.5, 1., 0.5]);
    let m = Mesh::bake(&open(), &t, -2., &p).unwrap();
    let g = goals(json!({"walker":{"to":[4.25,0,3.25]}}));
    let a = journey(&m, &t, &mut p.clone(), &g, 600, 0, |tick, p, _| {
        if tick == 20 {
            teleport(p, "shed", [-3., 1., -3.], 0.);
        }
    });
    let r = a.agents.report("walker").unwrap();
    assert_eq!(r["status"], "arrived", "{r}");
    assert!(r["plans"] == 1 && r["invalidations"] == 0, "{r}");
    assert_eq!(a.agents.summary()["rebake"]["jobs"], 1);
}

/// Run with `cargo test --release -p world --features compiler --lib measure_ -- --ignored --nocapture`.
#[test]
#[ignore = "wall-clock measurement"]
fn measure_rebake_cost_per_tick() {
    for (count, radius, half) in [(32, 8., 12.), (128, 28., 32.)] {
        for budget in [8, 32, 128] {
            let (t, mut p, m, g) = ring(count, radius, half);
            // A 12 m wall the crowd has to walk round, moved across the room.
            wall(&mut p, "slab", BodyKind::Static, [0., 1., radius * 0.4], [6., 1., 0.2]);
            let mut c = m.config.clone();
            c.rebake_per_tick = budget;
            let m = Mesh::bake(&c, &t, -2., &p).unwrap();
            // The repair alone, with nobody walking.
            let mut idle = Agents::default();
            let mut alone = vec![];
            let mut q = p.clone();
            for tick in 1..=400 {
                if tick == 10 {
                    teleport(&mut q, "slab", [0., 1., -radius * 0.4], 0.);
                }
                let clock = std::time::Instant::now();
                idle.moves(&m, &t, &q, tick, &BTreeMap::new()).unwrap();
                if tick >= 10 && (tick == 10 || idle.summary()["rebake"]["busy"] == true) {
                    alone.push(clock.elapsed().as_secs_f64() * 1e6);
                }
            }
            let mut busy = vec![];
            let run = journey(&m, &t, &mut p, &g, 2400, 0, |tick, p, agents| {
                if tick == 10 {
                    teleport(p, "slab", [0., 1., -radius * 0.4], 0.);
                }
                busy.push(agents.summary()["rebake"]["busy"] == true || tick == 10);
            });
            let us = |d: &std::time::Duration| d.as_secs_f64() * 1e6;
            let (mut on, mut off) = (vec![], vec![]);
            for (cost, busy) in run.cost.iter().zip(&busy) {
                if *busy { on.push(us(cost)) } else { off.push(us(cost)) }
            }
            let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
            let worst = |v: &[f64]| v.iter().copied().fold(0., f64::max);
            let s = run.agents.summary();
            println!(
                "{count} followers, {} spans, rebakePerTick={budget}: {} columns over {} ticks | repair alone mean={:.0}us worst={:.0}us | with crowd, repair ticks mean={:.0}us worst={:.0}us, other ticks mean={:.0}us worst={:.0}us | arrived={}",
                m.layers["walk"].spans.len(),
                s["rebake"]["columns"],
                on.len(),
                mean(&alone),
                worst(&alone),
                mean(&on),
                worst(&on),
                mean(&off),
                worst(&off),
                run.arrived.len()
            );
        }
    }
}
#[test]
fn a_crowd_recovers_when_a_wall_moves_through_its_routes() {
    let (t, mut p, m, g) = ring(16, 6., 9.);
    wall(&mut p, "slab", BodyKind::Static, [0., 1., 2.4], [4.5, 1., 0.2]);
    let m = Mesh::bake(&m.config, &t, -2., &p).unwrap();
    let run = |restore| {
        journey(&m, &t, &mut p.clone(), &g, 2400, restore, |tick, p, _| {
            if tick == 10 {
                teleport(p, "slab", [0., 1., -2.4], 0.);
            }
        })
    };
    let a = run(0);
    // Plans fail while the floor under the wall is missing, and walkers end
    // up resting against each other. Nobody may stay stopped for good.
    let late = g
        .keys()
        .filter(|id| !a.arrived.contains_key(*id))
        .map(|id| format!("{id} {}", a.agents.report(id).unwrap()))
        .collect::<Vec<_>>();
    assert!(late.is_empty(), "{late:#?}");
    assert!(a.gap > -0.01, "walkers overlapped by {}", -a.gap);
    assert_eq!(a.digest, run(9).digest);
}

#[test]
fn breaking_and_restoring_a_static_wall_in_place_rebakes_navigation_automatically() {
    let t = flat();
    let mut p = Physics::default();
    // Solid static wall completely sealing X = 0 across the room (-4..4 in Z).
    wall(&mut p, "wall", BodyKind::Static, [0., 1., 0.], [0.4, 1., 4.0]);
    let c: Config = parse(json!({"bounds": [-6, -4, 6, 4], "cell": 0.5, "rebakePerTick": 32}));
    let base = Mesh::bake(&c, &t, -2., &p).unwrap();

    // Initially, no route exists across X = 0.
    let mut agents = Agents::default();
    let req = |from: [f32; 3], to: [f32; 3]| Request {
        profile: "walk".into(),
        actor: None,
        from: Some(from),
        to,
        exit: None,
        to_level: None,
        budget: Some(2000),
    };
    let blocked = agents.mesh(&base).route(&t, &p, &req([-3., 0., 0.], [3., 0., 0.]), 2000).unwrap();
    assert_eq!(blocked["reachable"], json!(false), "intact wall must block route: {blocked}");

    // Replace the wall in place (same pose!) with a breached mesh leaving a central 2m gap
    // around Z = 0, mimicking `destruction.breakable` calling `physics.replace_own`.
    let pillar = |z_lo: f32, z_hi: f32| -> (Vec<[f32; 3]>, Vec<[u16; 3]>) {
        let lo = [-0.4f32, 0., z_lo];
        let hi = [0.4f32, 2., z_hi];
        let verts: Vec<[f32; 3]> = (0..8)
            .map(|k| [[lo[0], hi[0]][k & 1], [lo[1], hi[1]][(k >> 1) & 1], [lo[2], hi[2]][k >> 2]])
            .collect();
        let quads = [[0u16, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let tris = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
        (verts, tris)
    };
    let (mut verts, mut tris) = pillar(-4.0, -1.2);
    let (v2, t2) = pillar(1.2, 4.0);
    let off = verts.len() as u16;
    verts.extend(v2);
    tris.extend(t2.into_iter().map(|tri| tri.map(|i| i + off)));
    let breached = world::Body {
        kind: BodyKind::Static,
        shape: Shape::Mesh { vertices: verts, triangles: tris },
        ..Default::default()
    };
    p.replace_own("wall", Some(&breached), [0., 1., 0.], [0., 0., 0., 1.]).unwrap();
    assert_eq!(p.shape_version("wall"), 1);

    let mut tick = 0;
    settle(&base, &t, &p, &mut agents, &mut tick);
    let opened = agents.mesh(&base).route(&t, &p, &req([-3., 0., 0.], [3., 0., 0.]), 2000).unwrap();
    assert_eq!(opened["reachable"], json!(true), "breached wall must rebake open path automatically: {opened}");

    // Completely demolishing the wall (`replace_own(None)`) also rebakes cleanly without error.
    p.replace_own("wall", None, [0., 1., 0.], [0., 0., 0., 1.]).unwrap();
    settle(&base, &t, &p, &mut agents, &mut tick);
    let demolished = agents.mesh(&base).route(&t, &p, &req([-3., 0., 2.5], [3., 0., 2.5]), 2000).unwrap();
    assert_eq!(demolished["reachable"], json!(true), "demolished wall must remain walkable: {demolished}");

    // Restoring the original intact wall (`return_own`) seals navigation back up!
    let intact = world::Body {
        kind: BodyKind::Static,
        shape: Shape::Box { half_extents: [0.4, 1., 4.0] },
        ..Default::default()
    };
    p.return_own("wall", Some(&intact), [0., 1., 0.], [0., 0., 0., 1.]).unwrap();
    settle(&base, &t, &p, &mut agents, &mut tick);
    let sealed = agents.mesh(&base).route(&t, &p, &req([-3., 0., 0.], [3., 0., 0.]), 2000).unwrap();
    assert_eq!(sealed["reachable"], json!(false), "repaired wall must seal navmesh again: {sealed}");
}

/// A building of stones loses one after another. Only the ground around each is worked out again,
/// and the result is still the bake of what stands.
#[test]
fn a_wall_that_loses_a_stone_is_repaired_only_there() {
    let t = flat();
    let mut p = Physics::default();
    let stones = |gone: &[usize]| {
        let (mut vertices, mut triangles, mut sections) = (vec![], vec![], vec![]);
        for i in (0..20usize).filter(|i| !gone.contains(i)) {
            let first = vertices.len() as u16;
            let z = i as f32 - 10.;
            vertices.extend((0..8).map(|k| [[-0.4, 0.4][k & 1], [-1f32, 1.][k >> 1 & 1], [z, z + 1.][k >> 2]]));
            for q in [[0u16, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
                let q = q.map(|v| v + first);
                triangles.extend([[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
                sections.extend([i as u16; 2]);
            }
        }
        world::Body {
            kind: BodyKind::Static,
            shape: Shape::Mesh { vertices, triangles },
            triangle_sections: sections,
            ..Default::default()
        }
    };
    let (at, turn) = ([0., 1., 0.], [0., 0., 0., 1.]);
    p.insert("wall", &stones(&[]), at, turn).unwrap();
    let c: Config = parse(json!({"bounds": [-6, -14, 6, 14], "cell": 0.5}));
    let base = Mesh::bake(&c, &t, -2., &p).unwrap();
    let mut agents = Agents::default();
    let mut tick = 0;
    let columns = |a: &Agents| a.summary()["rebake"]["columns"].as_u64().unwrap_or(0);
    let mut before = 0;
    for (gone, most) in [(&[4][..], 90), (&[4, 5], 90), (&[4, 5, 17], 90)] {
        p.replace_own("wall", Some(&stones(gone)), at, turn).unwrap();
        settle(&base, &t, &p, &mut agents, &mut tick);
        let fresh = Mesh::bake(&c, &t, -2., &p).unwrap();
        same(shape(agents.mesh(&base)), shape(&fresh));
        let work = columns(&agents) - before;
        assert!((1..=most).contains(&work), "{work} columns for a stone");
        before = columns(&agents);
    }
    // Several changes between two looks add up, and a save in between forgets none of them.
    p.replace_own("wall", Some(&stones(&[4, 5, 17, 0])), at, turn).unwrap();
    let mut p: Physics = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
    p.replace_own("wall", Some(&stones(&[5, 17, 0])), at, turn).unwrap();
    settle(&base, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&base)), shape(&Mesh::bake(&c, &t, -2., &p).unwrap()));
    let work = columns(&agents) - before;
    assert!((90..=180).contains(&work), "{work} columns for two stones");
    before = columns(&agents);
    // More changes than are remembered mean the whole wall.
    for k in 0..6 {
        p.replace_own("wall", Some(&stones(&[k])), at, turn).unwrap();
    }
    settle(&base, &t, &p, &mut agents, &mut tick);
    same(shape(agents.mesh(&base)), shape(&Mesh::bake(&c, &t, -2., &p).unwrap()));
    assert!(columns(&agents) - before > 200);
}

/// The engine and a plugin each move their own followers in one world, one tick after the other.
/// What the first has repaired serves the second, and either could go on alone.
#[test]
fn two_sets_of_followers_share_one_repair() {
    let (t, mut p, _) = divided();
    let c = Config { rebake_per_tick: 5, ..open() };
    let m = Mesh::bake(&c, &t, -2., &p).unwrap();
    let (mut a, mut b, mut alone) = (Agents::default(), Agents::default(), Agents::default());
    p.apply("wall", BodyAction::Enabled(false)).unwrap();
    let none = BTreeMap::new();
    for tick in 1..400 {
        a.moves(&m, &t, &p, tick, &none).unwrap();
        b.moves(&m, &t, &p, tick + 1, &none).unwrap();
        assert!(std::ptr::eq(a.mesh(&m), b.mesh(&m)), "tick {tick}: repaired twice");
        // In a world of its own nobody has done the work.
        let apart = p.clone();
        alone.moves(&m, &t, &apart, tick, &none).unwrap();
        assert_eq!(format!("{:?}", alone.mesh(&m)), format!("{:?}", a.mesh(&m)));
        assert_eq!(serde_json::to_value(&alone).unwrap(), serde_json::to_value(&a).unwrap());
        if tick == 5 {
            // One that comes out of a snapshot finds its way back to the common map.
            b = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        }
        if a.summary()["rebake"]["busy"] != true {
            assert!(tick > 8);
            return same(shape(a.mesh(&m)), shape(&Mesh::bake(&c, &t, -2., &p).unwrap()));
        }
    }
    panic!("never finished")
}
