//! Routes to a place in another level: across a cell boundary, through an
//! authored exit, and through the level swaps of a scripted run.
use super::travel::walker;
use super::*;
use crate::levels::cells;
use crate::{Run, cook_rules, sdk};

fn grid() -> cells::Grid {
    parse(json!({"size":16,"origins":{"west":[0,0,0],"mid":[1,0,0],"east":[2,0,0],
        "isle":[5,0,0],"attic":[0,1,0]}}))
}
fn place(level: &str) -> cells::Plan {
    let grid = grid();
    cells::Plan {
        origin: grid.origins[level],
        grid,
        neighbors: vec![],
        owners: Default::default(),
    }
}
/// Bounds that reach two metres into the neighbours on either side.
fn field() -> Config {
    parse(json!({"bounds":[-10,-8,10,8]}))
}
/// Hold one goal until the follower stops, then report where and how.
fn leg(
    m: &Mesh,
    t: &Terrain,
    p: &mut Physics,
    frame: &Frame<'_>,
    goal: &Value,
    restore: u32,
    hash: &mut blake3::Hasher,
) -> Value {
    let goals: BTreeMap<String, Goal> = parse(json!({"hero":goal}));
    let mut agents = Agents::default();
    for tick in 1..=1500 {
        if restore > 0 && tick % restore == 0 {
            agents = serde_json::from_slice(&serde_json::to_vec(&agents).unwrap()).unwrap();
        }
        for (id, intent) in agents.travel(m, t, p, tick, &goals, frame).unwrap() {
            p.apply(&id, BodyAction::MoveAndSlide(intent)).unwrap();
        }
        p.step_at(t, -2., tick).unwrap();
        for x in p.pose("hero").unwrap().translation {
            hash.update(&x.to_bits().to_le_bytes());
        }
        let r = agents.report("hero").unwrap();
        if matches!(r["status"].as_str(), Some("arrived" | "handoff" | "blocked")) {
            hash.update(&serde_json::to_vec(&agents).unwrap());
            return r;
        }
    }
    panic!("the follower never stopped: {}", agents.report("hero").unwrap());
}
/// Walk the three cells in turn, swapping by hand where the script would.
fn trek(restore: u32) -> (Vec<Value>, String) {
    let t = flat();
    let goal = json!({"to":[3,0,-4],"level":"east"});
    let mut hash = blake3::Hasher::new();
    let mut reports = vec![];
    let mut at = [-5., 0.9, 0.];
    for level in ["west", "mid", "east"] {
        let mut p = Physics::default();
        walker(&mut p, "hero", at[0], at[2]);
        if level == "mid" {
            // A fence across most of the middle cell.
            wall(&mut p, "fence", BodyKind::Static, [0., 1., -3.], [0.2, 1., 5.]);
        }
        let m = Mesh::bake(&field(), &t, -2., &p).unwrap();
        let plan = place(level);
        let frame = Frame { level: Some(level), cells: Some(&plan) };
        let r = leg(&m, &t, &mut p, &frame, &goal, restore, &mut hash);
        let here = p.pose("hero").unwrap().translation;
        if let Some(next) = r["handoff"]["level"].as_str() {
            at = plan.grid.rebase(level, next, here).unwrap();
        }
        reports.push(json!({"level":level,"at":here,"report":r}));
    }
    (reports, hash.finalize().to_hex().to_string())
}

#[test]
fn a_route_to_another_cell_crosses_each_boundary_in_turn() {
    let (legs, digest) = trek(0);
    let (west, mid, east) = (&legs[0], &legs[1], &legs[2]);
    assert_eq!(west["report"]["status"], "handoff", "{west}");
    assert_eq!(west["report"]["handoff"]["level"], "mid");
    assert_eq!(west["report"]["level"], "east");
    // Held just past the side of the cell, on ground both levels bake.
    let x = west["at"][0].as_f64().unwrap();
    assert!(x > 8. && x < 8.5, "{west}");
    let left = west["report"]["handoff"]["remaining"].as_f64().unwrap();
    assert!((left - 26.75f64.hypot(4.25)).abs() < 0.05, "{west}");
    assert_eq!(mid["report"]["status"], "handoff", "{mid}");
    assert_eq!(mid["report"]["handoff"]["level"], "east");
    // Round the open end of the fence, then out across the far side.
    assert!(mid["at"][0].as_f64().unwrap() > 8., "{mid}");
    assert!(mid["report"]["totalExpansions"].as_u64().unwrap() > 400, "{mid}");
    assert_eq!(east["report"]["status"], "arrived", "{east}");
    let end: Point = parse(east["at"].clone());
    assert!(dist(end, [3., 0., -4.]) < 0.1, "{east}");
    assert!(east["report"]["handoff"].is_null());
    assert_eq!(digest, trek(0).1);
    assert_eq!(digest, trek(7).1, "a snapshot restore changed the trip");
}

#[test]
fn a_partial_route_names_the_level_that_takes_over() {
    let t = flat();
    let mut p = Physics::default();
    walker(&mut p, "hero", -5., 0.);
    let m = Mesh::bake(&field(), &t, -2., &p).unwrap();
    let plan = place("west");
    let frame = Frame { level: Some("west"), cells: Some(&plan) };
    let ask = |v: Value| m.route_in(&t, &p, &parse(v), MAX_EXPANSIONS, &frame);
    let r = ask(json!({"actor":"hero","to":[3,0,-4],"level":"east"})).unwrap();
    assert_eq!(r["reachable"], true, "{r}");
    assert_eq!(r["partial"], true);
    assert_eq!(r["level"], "east");
    assert_eq!(r["handoff"]["level"], "mid");
    let path: Vec<Point> = parse(r["path"].clone());
    let end = *path.last().unwrap();
    assert!(end[0] > 8. && end[0] < 8.5, "{r}");
    assert_eq!(r["handoff"]["exit"], json!(end));
    // A goal in the loaded level is an ordinary route.
    let home = ask(json!({"actor":"hero","to":[3,0,-4],"level":"west"})).unwrap();
    assert_eq!(home["reachable"], true);
    assert!(home["partial"].is_null() && home["handoff"].is_null(), "{home}");
    // No level owns the cell on the way to the isle. One straight up or
    // down has no side to leave by.
    let mut q = Physics::default();
    walker(&mut q, "hero", 0., 0.);
    let east = place("east");
    let frame = Frame { level: Some("east"), cells: Some(&east) };
    for level in ["isle", "attic"] {
        let plan = if level == "isle" { &east } else { &plan };
        let frame = Frame { level: frame.level.filter(|_| level == "isle").or(Some("west")), cells: Some(plan) };
        let r = m
            .route_in(&t, &q, &parse(json!({"actor":"hero","to":[0,0,0],"level":level})), MAX_EXPANSIONS, &frame)
            .unwrap();
        assert_eq!(r["reachable"], false, "{r}");
        assert_eq!(r["reason"], "noExit", "{r}");
    }
    // A wall along the facing side closes it.
    let mut shut = p.clone();
    wall(&mut shut, "rampart", BodyKind::Static, [7., 1., 0.], [0.2, 1., 8.]);
    let walled = Mesh::bake(&field(), &t, -2., &shut).unwrap();
    let frame = Frame { level: Some("west"), cells: Some(&plan) };
    let r = walled
        .route_in(&t, &shut, &parse(json!({"actor":"hero","to":[3,0,-4],"level":"east"})), MAX_EXPANSIONS, &frame)
        .unwrap();
    assert_eq!((&r["reachable"], &r["reason"]), (&json!(false), &json!("noExit")), "{r}");
    for (bad, message) in [
        (json!({"actor":"hero","to":[0,0,0],"level":"nowhere"}), "unknown navigation level"),
        (json!({"actor":"hero","to":[0,0,0],"exit":[1,0,1]}), "needs the level"),
    ] {
        assert!(ask(bad).unwrap_err().contains(message));
    }
    let e = m
        .route(&t, &p, &parse(json!({"actor":"hero","to":[0,0,0],"level":"east"})), MAX_EXPANSIONS)
        .unwrap_err();
    assert!(e.contains("play.levels"), "{e}");
}

#[test]
fn an_authored_exit_joins_levels_that_share_no_grid() {
    let t = flat();
    let mut p = Physics::default();
    walker(&mut p, "hero", -5., 0.);
    let m = Mesh::bake(&field(), &t, -2., &p).unwrap();
    let frame = Frame { level: Some("yard"), cells: None };
    let goal = json!({"to":[1,0,1],"level":"cellar","exit":[4.25,0,2.25]});
    let mut hash = blake3::Hasher::new();
    let r = leg(&m, &t, &mut p, &frame, &goal, 0, &mut hash);
    assert_eq!(r["status"], "handoff", "{r}");
    assert_eq!(r["handoff"]["level"], "cellar");
    assert!(r["handoff"]["remaining"].is_null(), "{r}");
    assert!(dist(p.pose("hero").unwrap().translation, [4.25, 0., 2.25]) < 0.1);
    // In the cellar the same goal is an ordinary one, and the exit is unused.
    let frame = Frame { level: Some("cellar"), cells: None };
    let r = leg(&m, &t, &mut p, &frame, &goal, 0, &mut hash);
    assert_eq!(r["status"], "arrived", "{r}");
    assert!(dist(p.pose("hero").unwrap().translation, [1., 0., 1.]) < 0.1);
    let frame = Frame { level: Some("yard"), cells: None };
    let goals: BTreeMap<String, Goal> = parse(json!({"hero":{"to":[1,0,1],"level":"cellar"}}));
    let e = Agents::default().travel(&m, &t, &p, 1, &goals, &frame).unwrap_err();
    assert!(e.contains("needs an exit"), "{e}");
}

const TREK: &str = r#"return {step(f){
    const nav=f.actors.hero.navigation
    const out={actors:{hero:{navigate:{to:[3,0,-4],level:"east"}}}}
    if(nav&&nav.status==="handoff"&&!f.level.pending)
        out.level={to:nav.handoff.level,carry:{entities:["hero"],rebase:true}}
    return out
}}"#;
fn project() -> Project {
    parse(json!({
        "game":{"schema":1,"id":"trek","name":"Trek","scene":"catalog","seed":1,"tickLimit":2000,
            "armies":[],"rules":"main","terrain":{"form":"flat","water":"dry"},"environment":{},
            "play":{"state":{},"physics":{"gravity":[0,0,0]},
                "navigation":{"bounds":[-10,-8,10,8]},
                "levels":{"version":1,"initial":"west","shared":["camera","hero"],"leadTicks":2,
                    "scenes":{"west":{},"mid":{"tags":["mid"]},"east":{"tags":["east"]}},
                    "cells":{"size":16,"origins":{"west":[0,0,0],"mid":[1,0,0],"east":[2,0,0]}}
                }
            }},
        "scene":{"schema":1,"scene":"catalog","entities":[
            {"id":"camera","name":"Default","components":{"Transform":{"translation":[0,14,12]},"Camera":{"target":[0,0,0],"fov":50}}},
            {"id":"hero","name":"Traveller","components":{"Transform":{"translation":[-5,0.9,0]},"Driver":{},
                "Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}}},
            {"id":"fence","name":"Fence","tags":["mid"],"components":{"Transform":{"translation":[0,1,-3]},"Driver":{"receive":false},
                "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.2,1,5]}}}},
            {"id":"post","name":"Post","tags":["east"],"components":{"Transform":{"translation":[0,1,-4]},"Driver":{"receive":false},
                "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5,1,0.5]}}}}
        ]},
        "scripts":{"main":TREK},
    }))
}

#[test]
fn a_scripted_walker_follows_one_goal_through_two_level_swaps() {
    let p = project();
    p.validate().unwrap();
    crate::levels::preflight(&p).unwrap();
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut r = Run::new(&p, &code, 17, 0).unwrap();
    let mut visits = vec![(0, "west".to_string())];
    let mut done = None;
    for tick in 1..=1500 {
        r.step().unwrap();
        let level = r.active_level().unwrap().id.clone();
        if visits.last().unwrap().1 != level {
            visits.push((tick, level));
        }
        let game = r.state.play.as_ref().unwrap();
        if game.actor("hero").unwrap()["navigation"]["status"] == "arrived" {
            done = Some(tick);
            break;
        }
    }
    let done = done.expect("the walker never arrived");
    let names = visits.iter().map(|v| v.1.as_str()).collect::<Vec<_>>();
    assert_eq!(names, ["west", "mid", "east"], "{visits:?}");
    let game = r.state.play.as_ref().unwrap();
    assert!(dist(game.poses["hero"].translation, [3., 0., -4.]) < 0.1);
    // Each swap came after the walker had crossed the side of its cell.
    assert!(visits[1].0 > 250 && visits[2].0 > visits[1].0 + 300, "{visits:?}");
    assert_eq!(r.events.iter().filter(|e| e.kind == "level.loaded").count(), 2);
    // The whole trip is one replayable recording.
    let save = r.recording();
    let mut again = Run::new(&p, &code, 17, 0).unwrap();
    again.advance(done).unwrap();
    assert_eq!(save, again.recording());
    // Seek into the middle level and play forward to the same end.
    r.seek(visits[1].0 + 40).unwrap();
    assert_eq!(r.active_level().unwrap().id, "mid");
    r.advance(done - visits[1].0 - 40).unwrap();
    assert_eq!(save, r.recording());
}
