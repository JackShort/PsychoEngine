use super::*;
use super::live::rule;
use crate::{Run, cook_rules, sdk};

/// A generated world of `w` x `w` implicit cells around `start`, with one
/// crate per cell, a sparse mobile cart stamp and a fast shared hero.
pub(crate) fn world(src: &str, start: Cell, w: i32, size: u32, velocity: [f32; 3]) -> Project {
    let min = [start[0] - w / 2, start[1], start[2] - w / 2];
    let max = [min[0] + w - 1, start[1], min[2] + w - 1];
    let stamps = json!([
        {"id":"crate","prefab":"crate","count":2,"seed":4,"margin":2,"spacing":3,"yaw":true,"skipInitial":true},
        {"id":"cart","prefab":"cart","count":1,"chance":0.2,"seed":8,"margin":3}
    ]);
    let stream = json!({"extent":{"min":min,"max":max},"assign":true,
        "budget":{"maxLive":25,"loadsPerTick":4,"maxEntities":4096,"maxParked":32},"stamps":stamps});
    let cells = json!({"size":size,"origins":{"start":start},"focus":"hero",
        "terrain":{"segments":16,"seed":9,"relief":0.6,"ridges":6},"stream":stream});
    let prefabs = json!({
        "crate":{"Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}},
            "Visual":{"kind":"box","size":[1,1,1],"color":"#A07040"},"Transform":{"translation":[0,0.5,0]}},
        "cart":{"Driver":{},"Visual":{"kind":"box","size":[1,1,2],"color":"#3080C0"},"Transform":{"translation":[0,0.5,0]}}
    });
    serde_json::from_value(json!({
        "game":{"schema":1,"id":"atlas","name":"Atlas","scene":"atlas","seed":1,"tickLimit":4000,
            "rules":"main","terrain":{"form":"flat","water":"dry"},"environment":{},
            "play":{"state":{},"physics":{"gravity":[0,0,0]},
                "levels":{"version":1,"initial":"start","shared":["camera","hero"],"leadTicks":2,
                    "references":["hero","post"],
                    "scenes":{"start":{"state":{"opened":true}}},
                    "cells":cells}
            }},
        "scene":{"schema":1,"scene":"atlas","prefabs":prefabs,
            "entities":[
            {"id":"camera","name":"Eye","components":{"Transform":{"translation":[0,6,9]},"Camera":{"target":[0,0,0],"fov":55}}},
            {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,0]},
                "Body":{"velocity":velocity,"linearDamping":0,"shape":{"type":"sphere","radius":0.4}},"Driver":{}}},
            {"id":"post","name":"Post","components":{"Transform":{"translation":[40,1,8]},"Body":{"kind":"static"},"Visual":{"kind":"box","size":[1,2,1],"color":"#E0E0E0"}}}
        ]},
        "scripts":{"main":src},
    }))
    .unwrap()
}
pub(crate) fn run(p: &Project) -> Run {
    let code = cook_rules(&sdk::link(p, &p.scripts["main"]).unwrap()).unwrap();
    Run::new(p, &code, 17, 0).unwrap()
}
fn live(r: &Run) -> &Live {
    r.active_level().unwrap().stream.as_ref().unwrap()
}
const IDLE: &str = "return {step(f){return {}}}";

/// Every region that a run takes over from the one before equals one built from the catalogue.
fn follows_like_a_fresh_build(r: &Run) {
    let w = r.stream_world().unwrap();
    let followed = w.region_cache.lock().unwrap().take().unwrap();
    let (_, mut fresh) = Region::build_fresh(&w, live(r), None).unwrap();
    let shift = r.frame_shift();
    let made = w.region_cache.lock().unwrap().take().unwrap().frame;
    assert!(followed.frame.scene.entities == made.scene.entities, "tick {}", r.state.tick);
    assert_eq!(followed.frame.game.play, made.game.play);
    w.place_shared_discs(&mut fresh, shift);
    Arc::make_mut(fresh.stage.as_mut().unwrap()).follow_frame(shift);
    let shown = |nav: &crate::Navigation| {
        let mut stage = crate::Stage::clone(nav.stage.as_deref().unwrap());
        let bound = std::mem::take(&mut stage.timelines).bound();
        let level = stage.level.take().unwrap();
        let clearance = nav.ground.get().map(|g| [[0, 0], [900, -400], [-700, 650]].map(|[x, z]| g.distance(crate::Pos(x, z))));
        [format!("{stage:#?}"), bound, format!("{:?} {:?} {clearance:?}", nav.solids, nav.sensors),
            format!("{} {:?}", level.members, level.references)]
    };
    for (a, b) in shown(&r.nav).iter().zip(shown(&fresh)) {
        for (a, b) in a.lines().zip(b.lines()) {
            assert_eq!(a, b, "tick {}", r.state.tick);
        }
        assert_eq!(a.len(), b.len());
    }
    *w.region_cache.lock().unwrap() = Some(followed);
}

#[test]
fn live_set_rule_loads_near_cells_and_keeps_them_with_hysteresis() {
    let p = world(IDLE, [0, 0, 0], 20, 32, [0.; 3]);
    p.validate().unwrap();
    let w = World::new(Arc::new(p.clone())).unwrap();
    let at = |x: f32| Address::new([0; 3], [x, 0., 0.], 32).unwrap();
    // Centred: one cell size reaches every neighbour box.
    let first = rule(&w, [0; 3], &[at(0.)], &[]).into_iter().map(|v| v.0).collect::<Vec<_>>();
    assert_eq!(first.len(), 9);
    assert_eq!(first[0], [0, 0, 0]);
    // Past the +X seam the far cell qualifies and the near column drops.
    // Distance is Euclidean to the box, so the far corners stay out.
    let edge = rule(&w, [0; 3], &[at(17.)], &[]).into_iter().map(|v| v.0).collect::<Vec<_>>();
    assert!(edge.contains(&[2, 0, 0]) && !edge.contains(&[-1, 0, 0]) && edge.len() == 7, "{edge:?}");
    assert!(!edge.contains(&[2, 0, 1]));
    // Hysteresis: back across the seam, the column stays within release.
    let held = { let mut v = edge.clone(); v.sort(); v };
    let kept = rule(&w, [0; 3], &[at(14.)], &held);
    assert!(kept.iter().any(|v| v.0 == [2, 0, 0] && v.2 == "retained"));
    assert!(kept.iter().any(|v| v.0 == [-1, 0, 0] && v.2 == "near"));
    let gone = rule(&w, [0; 3], &[at(-4.)], &held);
    assert!(!gone.iter().any(|v| v.0 == [2, 0, 0]));
    // A cell outside the extent never becomes live.
    let corner = rule(&w, [9, 0, 9], &[Address::new([9, 0, 9], [15., 0., 15.], 32).unwrap()], &[]);
    assert!(corner.iter().all(|v| w.exists(v.0)));
    assert_eq!(parse(&name([-3, 0, 2147483647])), Some([-3, 0, 2147483647]));
    assert_eq!(parse("c1_2"), None);
    assert_eq!(parse(&name([i32::MIN, 0, 10])), Some([i32::MIN, 0, 10]));
    assert!(["c01_0_0", "c+1_0_0", "c-0_0_0", "c-01_0_0", "c1_0_0_0", "c1_0_", "c1_0_-", "1_0_0"].iter().all(|v| parse(v).is_none()));
}

#[test]
fn a_moving_hero_crosses_many_cells_without_a_scripted_transition() {
    let p = world(IDLE, [0, 0, 0], 64, 32, [40., 0., 7.]);
    let mut r = run(&p);
    let generation = r.level_view().unwrap()["refs"]["hero"]["handle"]["generation"].clone();
    let mut seen = Set::new();
    let mut last = r.state.play.as_ref().unwrap().poses["hero"].translation;
    let mut origin = live(&r).origin;
    for _ in 0..900 {
        r.step().unwrap();
        let g = r.state.play.as_ref().unwrap();
        let now = g.poses["hero"].translation;
        let o = live(&r).origin;
        // Each tick advances 40/60 m in X. A rebase subtracts whole cells.
        let shift = (i64::from(origin[0]) - i64::from(o[0])) as f32 * 32.;
        assert!((now[0] - (last[0] + shift) - 40. / 60.).abs() < 1e-3, "{now:?} {last:?} {shift}");
        last = now;
        origin = o;
        seen.insert(Address::new(o, now, 32).unwrap().cell);
        assert!(live(&r).contains(Address::new(o, now, 32).unwrap().cell));
        assert!(g.physics.len() < 200);
    }
    let l = live(&r);
    // 600 m is 18 cells. The origin follows two cells behind.
    assert!(seen.len() >= 18, "{}", seen.len());
    assert!(l.rebases >= 8 && l.changes >= 18, "{} {}", l.rebases, l.changes);
    assert!(r.events.iter().all(|e| e.kind != "level.loaded" && e.kind != "level.requested"));
    assert!(r.events.iter().filter(|e| e.kind == "level.cellLoaded").count() > 40);
    assert_eq!(r.level_view().unwrap()["refs"]["hero"]["handle"]["generation"], generation);
    let hero = r.state.play.as_ref().unwrap().physics.pose("hero").unwrap();
    assert_eq!(hero.velocity, [40., 0., 7.]);
    // The stage always matches the committed record.
    assert_eq!(r.stream_region().unwrap().key, l.key());
    // Every live crate exists exactly once and stands in a live cell.
    let g = r.state.play.as_ref().unwrap();
    for (id, pose) in &g.poses {
        if let Some(home) = r.stream_world().unwrap().home(id) {
            assert!(l.contains(home) || l.visitors.contains(id), "{id}");
            assert!(l.contains(Address::new(l.origin, pose.translation, 32).unwrap().cell));
        }
    }
}

/// The ground of a live region reaches as far as its cells: five of 256 m, as
/// a traveller has around it, go 640 m each way. Bodies land on it and rays hit it out to its edge.
#[test]
fn bodies_and_rays_meet_the_ground_of_large_cells() {
    for size in [128, 256, 1024] {
        let mut p = world(IDLE, [0, 0, 0], 9, size, [60., 0., 0.]);
        p.game.play.as_mut().unwrap().physics.gravity = [0., -10., 0.];
        let mut r = run(&p);
        r.advance(420).unwrap_or_else(|e| panic!("cells of {size} m: {e}"));
        let ground = &r.nav.stage.as_ref().unwrap().terrain;
        let field = ground.field.as_ref().unwrap();
        let edge = field.origin[0].abs() - 2. * field.spacing;
        let physics = &r.state.play.as_ref().unwrap().physics;
        let hero = physics.pose("hero").unwrap().translation;
        assert!((hero[1] - 0.4 - ground.height(hero[0], hero[2])).abs() < 0.5, "cells of {size} m: {hero:?}");
        let ray = crate::physics::PhysicsQuery::Ray { origin: [edge, 60., edge], direction: [0., -1., 0.], distance: 100., filter: Default::default() };
        let hits = physics.query(ground, &ray).unwrap();
        assert!((hits[0].point[1] - ground.height(edge, edge)).abs() < 0.01, "cells of {size} m: {hits:?}");
    }
}

#[test]
fn rebasing_keeps_millimetres_at_the_ends_of_the_address_range() {
    for start in [[i32::MAX - 40, 0, i32::MIN + 40], [i32::MIN + 40, -7, i32::MAX - 40]] {
        let p = world(IDLE, start, 64, 64, [-9.375, 0., 13.125]);
        let mut r = run(&p);
        let begin = Address::new(live(&r).origin, r.state.play.as_ref().unwrap().poses["hero"].translation, 64).unwrap();
        r.advance(2400).unwrap();
        let end = Address::new(live(&r).origin, r.state.play.as_ref().unwrap().poses["hero"].translation, 64).unwrap();
        assert!(live(&r).rebases >= 3);
        // Compare in integer cells plus local metres, never one global float.
        for (i, v) in [-9.375f64, 0., 13.125].into_iter().enumerate() {
            let travelled = (i64::from(end.cell[i]) - i64::from(begin.cell[i])) as f64 * 64. + f64::from(end.local[i]) - f64::from(begin.local[i]);
            assert!((travelled - v * 40.).abs() < 2e-3, "axis {i}: {travelled}");
        }
    }
}

const PUSH: &str = r#"return {step(f){
    const out={actors:{}}
    if(f.tick===2){
        const k=Object.keys(f.actors).find(k=>k.startsWith("cart."))
        if(k)out.state={cart:k}
    }
    const k=f.state.cart
    if(k&&f.tick<200&&f.actors[k])out.actors[k]={translation:[f.actors[k].translation[0]+0.05,f.actors[k].translation[1],f.actors[k].translation[2]]}
    if(k)out.state={...f.state,cart:k,seen:!!f.actors[k],status:f.level.refs.hero.status}
    return out
}}"#;

#[test]
fn a_moved_actor_parks_when_its_cell_leaves_and_returns_with_its_pose() {
    // Find a world where a cart is stamped near the start.
    let p = world(PUSH, [0, 0, 0], 40, 32, [0.; 3]);
    let w = World::new(Arc::new(p.clone())).unwrap();
    let near = (-1..=1).flat_map(|x| (-1..=1).map(move |z| [x, 0, z])).find(|&c| w.content(c).unwrap().actors.iter().any(|a| a.starts_with("cart.")));
    let Some(cell) = near else { panic!("no cart near the start") };
    let cart = w.content(cell).unwrap().actors.iter().find(|a| a.starts_with("cart.")).unwrap().clone();
    let mut r = run(&p);
    r.advance(220).unwrap();
    let g = r.state.play.as_ref().unwrap();
    let moved = Address::new(live(&r).origin, g.poses[&cart].translation, 32).unwrap();
    // Move the hero far away through a scripted placement, then back.
    let src = format!(r#"return {{step(f){{
        if(f.tick===2)return {{level:{{to:"c20_0_0",carry:{{entities:["hero"]}}}}}}
        if(f.tick===8)return {{level:{{to:"start",carry:{{entities:["hero"]}}}}}}
        if(f.tick===14)return {{state:{{back:!!f.actors["{cart}"]}}}}
        return {{}}
    }}}}"#);
    // Park through the residency rule: release the cart's cell by teleporting the hero.
    let mut q = p.clone();
    q.scripts.insert("main".into(), src);
    let mut s = run(&q);
    s.advance(20).unwrap();
    assert!(s.events.iter().any(|e| e.kind == "level.loaded"));
    assert_eq!(s.state.play.as_ref().unwrap().state["back"], true);
    // The pushed cart in the first run kept moving inside live cells.
    assert!(moved.local[0] != w.content(cell).unwrap().root(&cart).unwrap().components.transform.translation[0] || moved.cell != cell);
    // Release the cart's cell in the first run and bring it back.
    let mut walk = p.clone();
    walk.scripts.insert("main".into(), PUSH.replace("const out={actors:{}}", "const out={actors:{}};if(f.tick>220&&f.tick<400)out.actors.hero={velocity:[30,0,0]};if(f.tick>=400&&f.tick<580)out.actors.hero={velocity:[-30,0,0]};if(f.tick>=580)out.actors.hero={velocity:[0,0,0]}"));
    let mut t = run(&walk);
    let (mut key, mut away) = (live(&t).key(), 0);
    for _ in 0..700 {
        t.step().unwrap();
        if live(&t).key() != key {
            key = live(&t).key();
            away += usize::from(!live(&t).absent.is_empty() || !live(&t).visitors.is_empty());
            follows_like_a_fresh_build(&t);
        }
    }
    assert!(away > 0);
    assert!(t.events.iter().any(|e| e.kind == "level.parked" && e.detail.contains(&cart) && e.detail.contains("\"kept\":true")));
    let back = Address::new(live(&t).origin, t.state.play.as_ref().unwrap().poses[&cart].translation, 32).unwrap();
    assert_eq!(back.cell, moved.cell);
    assert!((0..3).all(|i| (back.local[i] - moved.local[i]).abs() < 1e-3), "{back:?} {moved:?}");
    // The region that a world keeps for the next one doesn't keep the world. Another thread may
    // still be preparing a cell.
    let world = Arc::downgrade(&t.stream_world().unwrap());
    drop(t);
    assert!((0..2000).any(|_| world.strong_count() == 0 || { std::thread::sleep(std::time::Duration::from_millis(10)); false }));
}

#[test]
fn a_camera_asks_for_the_layers_it_can_see_at_any_height() {
    // What a camera asked for before: the layer at the height of its eye.
    let level = |w: &World, focus: Cell, reach: i32| {
        let page = |v: i32| v.div_euclid(far::PAGE);
        let mut out = std::collections::BTreeSet::new();
        for z in page(focus[2] - reach)..=page(focus[2] + reach) {
            for x in page(focus[0] - reach)..=page(focus[0] + reach) {
                if (0..256).any(|k| w.exists([x * 16 + k % 16, focus[1], z * 16 + k / 16])) {
                    out.insert(([x, z], focus[1]));
                }
            }
        }
        out
    };
    let make = |low: i32, high: i32, islands: &[Cell]| {
        let mut p = world("return {step(){return {}}}", [0, 0, 0], 64, 32, [0.; 3]);
        let levels = p.game.play.as_mut().unwrap().levels.as_mut().unwrap();
        let c = levels.cells.as_mut().unwrap();
        let e = c.stream.as_mut().unwrap().extent.as_mut().unwrap();
        (e.min[1], e.max[1]) = (low, high);
        for (i, &at) in islands.iter().enumerate() {
            c.origins.insert(format!("island{i}"), at);
            levels.scenes.insert(format!("island{i}"), serde_json::from_value(json!({})).unwrap());
        }
        World::new(Arc::new(p)).unwrap()
    };
    let ask = |w: &World, at: [f32; 3]| {
        let layer = w.layer_under([0; 3], at);
        (layer, w.shown_pages(Address::new([0; 3], at, 32).unwrap().cell, 40, layer))
    };
    let one = make(0, 0, &[]);
    let three = make(0, 2, &[]);
    for x in [0., -700., 900., 1300.] {
        for y in [-0.5, 0.5, 2., 9.] {
            for (w, l) in [(&one, 0), (&three, 0), (&three, 1), (&three, 2)] {
                let ground = f32::from(w.lattice(x as i64 / 2, -x as i64 / 2, l)) * 0.01;
                let at = [x, l as f32 * 32. + ground + y, -x];
                let cell = Address::new([0; 3], at, 32).unwrap().cell;
                let (layer, pages) = ask(w, at);
                assert_eq!(pages, level(w, cell, 40), "{at:?}");
                assert_eq!(w.shown(0, 0, layer), Some(l), "{at:?}");
            }
        }
    }
    // One layer shows the same pages from any height, also below the ground.
    let ground = ask(&one, [0., 2., 0.]).1;
    assert_eq!(ground.len(), 16);
    for y in [-5000., -40., 17., 20., 45., 400., 8000.] {
        assert_eq!(ask(&one, [0., y, 0.]).1, ground, "{y}");
    }
    // The ground of a layer hides those below it, and not those above.
    for (y, l) in [(-300., 0), (17., 0), (28., 0), (34., 1), (60., 1), (66., 2), (900., 2)] {
        assert!(ask(&three, [0., y, 0.]).1.iter().all(|p| p.1 == l), "{y}");
    }
    // Around an island the camera sees past it to the ground below.
    let sky = make(0, 0, &[[5, 3, 5], [200, 3, 5]]);
    assert_eq!(ask(&sky, [0., 2., 0.]).1, ground);
    let (layer, over) = ask(&sky, [0., 150., 0.]);
    assert_eq!((layer, over.len()), (3, 17));
    assert!(over.is_superset(&ground) && over.contains(&([0, 0], 3)));
    assert_eq!((sky.shown(5, 5, 3), sky.shown(6, 5, 3), sky.shown(5, 5, 2)), (Some(3), Some(0), Some(0)));
    assert_eq!((sky.shown(200, 5, 0), sky.shown(201, 5, 0)), (Some(3), None));
}

#[test]
fn scripted_transitions_still_open_any_cell_with_carry() {
    let src = r#"return {step(f){
        if(f.tick===3)return {level:{to:"c25_0_-25",carry:{entities:["hero"],camera:true}}}
        if(f.tick===9)return {state:{at:f.level.id,entered:f.level.entered,live:f.level.stream.live.length,origin:f.level.stream.origin}}
        return {}
    }}"#;
    let p = world(src, [0, 0, 0], 64, 32, [0.; 3]);
    let mut r = run(&p);
    r.advance(10).unwrap();
    let s = &r.state.play.as_ref().unwrap().state;
    assert_eq!(s["entered"], 5);
    assert_eq!(s["origin"], json!([25, 0, -25]));
    assert_eq!(s["at"], "c25_0_-25");
    assert!(s["live"].as_u64().unwrap() >= 4);
    assert!(r.events.iter().any(|e| e.kind == "level.loaded"));
}

#[test]
fn a_named_cell_opens_with_its_own_state_and_streaming_keeps_the_run() {
    let src = r#"return {step(f){
        const s=f.state,to={5:"marsh",40:"c0_0_1",50:"start"}[f.tick]
        if(f.tick===10)return {state:{...s,ground:"drained"},actors:{hero:{velocity:[60,0,0]}}}
        return to?{level:{to}}:{}
    }}"#;
    let mut p = world(src, [0, 0, 0], 64, 32, [0.; 3]);
    let play = p.game.play.as_mut().unwrap();
    play.state = json!({"ground":"none","visits":0});
    let levels = play.levels.as_mut().unwrap();
    levels.scenes.get_mut("start").unwrap().state = serde_json::from_value(json!({"ground":"pine","opened":true})).unwrap();
    levels.scenes.insert("marsh".into(), serde_json::from_value(json!({"state":{"ground":"mud"}})).unwrap());
    levels.cells.as_mut().unwrap().origins.insert("marsh".into(), [-12, 0, 9]);
    p.validate().unwrap();
    let mut r = run(&p);
    let state = |r: &Run| r.state.play.as_ref().unwrap().state.clone();
    assert_eq!(state(&r), json!({"ground":"pine","visits":0,"opened":true}));
    // The named cell's state replaces the opening one. Nothing of the initial
    // level's remains.
    r.advance(8).unwrap();
    assert_eq!((r.active_level().unwrap().id.as_str(), live(&r).origin), ("marsh", [-12, 0, 9]));
    assert_eq!(state(&r), json!({"ground":"mud","visits":0}));
    // Walking into other cells keeps what the script changed.
    r.advance(30).unwrap();
    assert!(live(&r).changes > 0);
    assert_eq!(state(&r), json!({"ground":"drained","visits":0}));
    let middle = (r.state.tick, r.state.digest());
    // A cell without a scene opens with the project's state, and the initial
    // level with its own again.
    r.advance(7).unwrap();
    assert_eq!((r.active_level().unwrap().id.as_str(), state(&r).into_inner()), ("c0_0_1", json!({"ground":"none","visits":0})));
    r.advance(15).unwrap();
    assert_eq!((r.active_level().unwrap().id.as_str(), state(&r).into_inner()), ("start", json!({"ground":"pine","visits":0,"opened":true})));
    let end = (r.state.tick, r.state.digest());
    let saved = r.recording();
    r.seek(middle.0).unwrap();
    assert_eq!(r.state.digest(), middle.1);
    let mut again = run(&p);
    again.restore(&saved).unwrap();
    assert_eq!((again.state.tick, again.state.digest()), end);
}

const STEER: &str = r#"return {step(f){
    const c=f.input
    const v=[(c.east||0)*30-(c.west||0)*30,0,(c.south||0)*30-(c.north||0)*30]
    return {actors:{hero:{velocity:v}},state:{cells:f.level.stream.live.length,at:f.level.id}}
}}"#;
/// A recorded route of held controls: east, then south-east, then north.
fn drive(r: &mut Run, digests: &mut Vec<String>, wait: impl Fn(&Run)) {
    let legs = [(json!({"east":1}), 300), (json!({"east":0.7,"south":0.7}), 240), (json!({"north":1,"west":0.3}), 260)];
    for (held, ticks) in legs {
        r.control(held).unwrap();
        for _ in 0..ticks {
            r.step().unwrap();
            digests.push(r.state.digest());
            wait(r);
        }
    }
}

#[test]
fn delayed_and_cold_cell_loads_leave_every_tick_digest_unchanged() {
    let p = world(STEER, [3, 0, -2], 96, 32, [0.; 3]);
    // Baseline: the worker is free to finish between ticks.
    let mut a = run(&p);
    let mut base = vec![];
    drive(&mut a, &mut base, |r| {
        let w = r.stream_world().unwrap();
        for _ in 0..200 {
            if w.warming() == 0 { break }
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    });
    assert!(live(&a).changes > 20 && live(&a).rebases > 5, "{:?}", live(&a).changes);
    // The worker sleeps 40 ms per cell, so the tick path always derives
    // cells itself, and the cache is emptied every few ticks.
    let mut b = run(&p);
    b.stream_world().unwrap().delay.store(40, std::sync::atomic::Ordering::Relaxed);
    let mut slow = vec![];
    drive(&mut b, &mut slow, |r| {
        if r.state.tick % 7 == 0 {
            r.stream_world().unwrap().trim([i32::MIN, 0, 0], 0)
        }
    });
    assert_eq!(base.len(), slow.len());
    for (i, (x, y)) in base.iter().zip(&slow).enumerate() {
        assert_eq!(x, y, "tick {}", i + 1);
    }
    // Rewind to a snapshot and play forward again under the same delay.
    let end = b.state.digest();
    b.seek(130).unwrap();
    assert_eq!(b.state.digest(), base[129]);
    b.seek(800).unwrap();
    assert_eq!(b.state.digest(), end);
    // A recording restores to the same digest in a fresh run.
    let rec = a.recording();
    let mut c = run(&p);
    c.restore(&rec).unwrap();
    assert_eq!(c.state.digest(), *base.last().unwrap());
    assert_eq!(c.stream_region().unwrap().key, live(&a).key());
    // So does an open run that starts over for another seed and player.
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut d = Run::new(&p, &code, 1, crate::PLAYER_NONE).unwrap();
    d.reset(17, 0).unwrap();
    let fresh = run(&p);
    assert_eq!(serde_json::to_value(&d.state).unwrap(), serde_json::to_value(&fresh.state).unwrap());
    assert_eq!((d.simulation.as_str(), d.inspect()), (fresh.simulation.as_str(), fresh.inspect()));
    assert_eq!(serde_json::to_value(&d.events).unwrap(), serde_json::to_value(&fresh.events).unwrap());
    d.restore(&rec).unwrap();
    assert_eq!(d.state.digest(), *base.last().unwrap());
    // And so does one that has gone far, which kept the place where it began.
    a.reset(17, 0).unwrap();
    assert_eq!((a.state.digest(), a.inspect()), (fresh.state.digest(), fresh.inspect()));
    a.restore(&rec).unwrap();
    assert_eq!(a.state.digest(), *base.last().unwrap());
}

#[test]
fn packages_place_statics_and_let_moving_trees_follow_poses() {
    let p = world(IDLE, [0, 0, 0], 20, 32, [0.; 3]);
    let w = World::new(Arc::new(p)).unwrap();
    let cell = (-5..5).flat_map(|x| (-5..5).map(move |z| [x, 0, z])).filter(|&c| c != [0, 0, 0])
        .find(|&c| w.content(c).unwrap().actors.iter().any(|a| a.starts_with("cart."))).unwrap();
    let pack = far::package(&w, cell).unwrap();
    let ids = pack["actors"].as_array().unwrap();
    let rows = pack["proxies"].as_array().unwrap().chunks(far::STRIDE).zip(ids).collect::<Vec<_>>();
    // Static crates draw in place, with their exact colour.
    assert!(rows.iter().any(|(r, id)| *id == "" && r[11].as_f64() == Some(f64::from(0xA07040))));
    // Carts follow their live pose from an authored root.
    let roots = pack["roots"].as_object().unwrap();
    assert!(!roots.is_empty() && roots.keys().all(|k| k.starts_with("cart.")));
    assert!(rows.iter().all(|(_, id)| *id == "" || roots.contains_key(id.as_str().unwrap())));
    // A cooker packs one model for every look, whatever the number of cells.
    // Each has room for a full live set, and for actors away from home.
    let looks = Looks::new(&w);
    assert_eq!(looks.visuals.len(), 1, "{:?}", looks.visuals);
    assert_eq!(looks.visuals[0].geometry_key(), "box");
    let most = (-10..10).flat_map(|x| (-10..10).map(move |z| [x, 0, z])).filter(|&c| w.exists(c))
        .map(|c| w.content(c).unwrap().entities.iter().filter(|e| e.components.visual.is_some()).count()).max().unwrap();
    assert!(looks.places["box"] as usize >= most * 9 && looks.places["box"] < 4096 + 1024, "{:?} {most}", looks.places);
    let stamped = stamped_visuals(&w.project);
    assert_eq!(stamped.iter().map(|v| v.0).collect::<Vec<_>>(), ["cart", "crate"]);
    // Materials set by slot make another look of the same model.
    let mut dressed = Project::clone(&w.project);
    dressed.materials.insert("rust".into(), Default::default());
    let cart = dressed.scene.prefabs.get_mut("cart").unwrap().visual.as_mut().unwrap();
    cart.materials.insert("*".into(), "rust".into());
    let looks = Looks::new(&World::new(Arc::new(dressed)).unwrap());
    let mut slots = looks.visuals.iter().map(|v| v.materials.len()).collect::<Vec<_>>();
    slots.sort();
    assert_eq!((slots, looks.places.len()), (vec![0, 1], 1), "{:?}", looks.visuals);
    // The catalogue page carries the crates as stand-ins.
    let page = far::page(&w, far::page_of(cell).0, 0).unwrap();
    let row = page["cells"].as_array().unwrap().iter().find(|r| r["cell"] == json!(cell)).unwrap();
    let standins = row["proxies"].as_array().unwrap();
    assert!(!standins.is_empty() && standins.len() % far::STRIDE == 0);
    // Its ground keeps the game's color where no cell is.
    let mut painted = Project::clone(&w.project);
    let ground = painted.game.terrain.get_or_insert_default();
    (ground.turf, ground.beach) = ("#31312a".into(), "#31312a".into());
    let w = World::new(Arc::new(painted)).unwrap();
    let edge = (0..).map(|x| [x, 0, 0]).find(|&c| !w.exists(c)).unwrap();
    let page = far::page(&w, far::page_of(edge).0, 0).unwrap();
    assert!(page["colors"].as_array().unwrap().iter().all(|c| c == 0x31312a));
}

#[test]
fn extent_volume_saturates_instead_of_overflowing_or_wrapping() {
    // 2^22 * 2^22 * 2^20 = 2^64, which previously panicked in debug and wrapped to 0 in release.
    let wrap_zero = Extent {
        min: [0, 0, 0],
        max: [4_194_303, 4_194_303, 1_048_575],
    };
    assert_eq!(wrap_zero.volume(), u64::MAX);
    assert!(wrap_zero.volume() > MAX_CELLS);

    let full = Extent {
        min: [i32::MIN, i32::MIN, i32::MIN],
        max: [i32::MAX, i32::MAX, i32::MAX],
    };
    assert_eq!(full.volume(), u64::MAX);

    // Inverted axis still has zero volume even when other axes are huge.
    let inverted = Extent {
        min: [0, 1, 0],
        max: [i32::MAX, 0, i32::MAX],
    };
    assert_eq!(inverted.volume(), 0);
}

/// A model with a pose binding of two bones and the clip `nod`.
fn nodding_model() -> crate::Asset {
    use crate::visual::evaluator::{Channel, Clip, Curve, Key, Node, Path, Rig};
    let node = |name: &str, parent| Node { name: name.into(), parent, rest: Default::default(), matrix: None };
    let channel = Channel { node: 1, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 };
    let rig = Rig {
        nodes: vec![node("Hips", None), node("Head", Some(0))],
        clips: vec![Clip { name: "nod".into(), length: 1., channels: vec![channel] }],
        ..Default::default()
    };
    let keys = [Key { time: 0., value: [0., 0.6, 0., 0.] }, Key { time: 1., value: [0., 0.5, 0.1, 0.] }];
    let mut asset = crate::Asset {
        format: "model".into(),
        digest: crate::digest(b"guard"),
        license: "CC0".into(),
        author: "test".into(),
        distribute: true,
        bytes: 0,
        source: "test".into(),
        settings: json!({"motion": {"nod": {"seconds": 1.0}}}),
    };
    let binding = crate::visual::bones::asset::encode(&asset, &crate::digest(b"mesh"), &rig, &keys[..], None).unwrap();
    asset.settings[crate::visual::bones::asset::FIELD] = binding;
    asset
}

#[test]
fn play_sdk_and_scene_graph_work_in_streamed_worlds_across_load_rebase_release_and_seek() {
    let sdk_config = json!({
        "version": 1,
        "sceneGraph": true,
        "components": {
            "counter": {
                "type": "object",
                "properties": {
                    "ticks": {"type": "integer", "default": 0},
                    "pulses": {"type": "integer", "default": 0},
                    "pings": {"type": "integer", "default": 0}
                }
            }
        },
        "events": {
            "ping": {"type": "object", "properties": {"step": {"type": "integer"}}}
        },
        "behaviors": {
            "heroMod": {
                "script": "heroMod",
                "read": ["Transform", "Body", "counter"],
                "write": ["Body", "counter"],
                "publish": ["ping"],
                "state": {"type": "object", "properties": {"starts": {"type": "integer", "default": 0}, "pulses": {"type": "integer", "default": 0}, "ticks": {"type": "integer", "default": 0}}}
            },
            "packMod": {
                "script": "packMod",
                "read": ["Transform", "counter"],
                "write": ["counter"],
                "subscribe": ["ping"],
                "state": {"type": "object", "properties": {"parentId": {"type": "string", "default": ""}, "pings": {"type": "integer", "default": 0}}}
            },
            "beaconMod": {
                "script": "beaconMod",
                "read": ["Transform", "counter"],
                "write": ["counter"],
                "publish": ["ping"],
                "state": {"type": "object", "properties": {"starts": {"type": "integer", "default": 0}, "childCount": {"type": "integer", "default": 0}, "pulses": {"type": "integer", "default": 0}, "ticks": {"type": "integer", "default": 0}}}
            },
            "orbMod": {
                "script": "orbMod",
                "read": ["Transform", "counter"],
                "write": ["counter"],
                "subscribe": ["ping"],
                "state": {"type": "object", "properties": {"parentId": {"type": "string", "default": ""}, "pings": {"type": "integer", "default": 0}}}
            }
        }
    });

    let game_script = r#"return {step(f){
        f.state = { live: f.level.stream.live.length, rebases: f.level.stream.rebases };
        return {};
    }}"#;
    let hero_mod = r#"return {
        onStart(c) { c.state.starts++; c.schedule("pulse", 10, null, 10); },
        onTimer(c, t) {
            c.state.pulses++;
            c.sendDown("ping", { step: c.tick });
        },
        onTick(c) {
            c.state.ticks++;
            const vx = c.tick <= 180 ? 32 : (c.tick <= 360 ? -32 : 0);
            c.change(c.me, { velocity: [vx, 0, 0] });
            c.write(c.me, "counter", { ticks: c.state.ticks, pulses: c.state.pulses, pings: 0 });
        }
    }"#;
    let pack_mod = r#"return {
        onMessage(c, e) { c.state.pings++; },
        onTick(c) {
            const par = c.parent();
            c.state.parentId = par ? par.id : "";
            c.write(c.me, "counter", { ticks: 0, pulses: 0, pings: c.state.pings });
        }
    }"#;
    let beacon_mod = r#"return {
        onStart(c) {
            c.state.starts++;
            c.state.childCount = c.children().length;
            c.schedule("pulse", 2, null, 4);
        },
        onTimer(c, t) {
            c.state.pulses++;
            c.sendDown("ping", { step: c.tick });
        },
        onTick(c) {
            c.state.ticks++;
            c.write(c.me, "counter", { ticks: c.state.ticks, pulses: c.state.pulses, pings: 0 });
        }
    }"#;
    let orb_mod = r#"return {
        onMessage(c, e) { c.state.pings++; },
        onTick(c) {
            const par = c.parent();
            c.state.parentId = par ? par.id : "";
            c.write(c.me, "counter", { ticks: 0, pulses: 0, pings: c.state.pings });
        }
    }"#;

    let prefabs = json!({
        "totem": {
            "tree": {
                "components": {
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}},
                    "Driver": {"components": {"counter": {}}, "bindings": {"main": {"module": "beaconMod"}}},
                    "Visual": {"kind": "box", "size": [1, 1, 1], "color": "#C0A040"}
                },
                "children": {
                    "orb": {
                        "at": [0, 1.5, 0],
                        "components": {
                            "Driver": {"components": {"counter": {}}, "bindings": {"orb": {"module": "orbMod"}}},
                            "Visual": {"kind": "sphere", "size": [0.5, 0.5, 0.5], "color": "#40E0FF"}
                        }
                    }
                }
            }
        }
    });

    let cells = json!({
        "size": 16,
        "origins": {"start": [0, 0, 0]},
        "focus": "hero",
        "terrain": {"segments": 8, "seed": 5, "relief": 0.0, "ridges": 0},
        "stream": {
            "extent": {"min": [-4, 0, -4], "max": [8, 0, 4]},
            "assign": true,
            "load": 16,
            "release": 20,
            "recenter": 1,
            "stamps": [
                {"id": "totem", "prefab": "totem", "count": 1, "seed": 11, "margin": 3, "skipInitial": true}
            ],
            "budget": {"maxLive": 25, "loadsPerTick": 8, "maxEntities": 4096, "maxParked": 32}
        }
    });
    let entities = json!([
        {"id": "camera", "name": "Eye", "components": {"Transform": {"translation": [0, 8, 12]}, "Camera": {"target": [0, 0, 0], "fov": 55}}},
        {"id": "hero", "name": "Hero", "components": {
            "Transform": {"translation": [0, 3, 0]},
            "Body": {"kind": "dynamic", "linearDamping": 0, "shape": {"type": "sphere", "radius": 0.4}},
            "Driver": {"components": {"counter": {}}, "bindings": {"hero": {"module": "heroMod"}}}
        }},
        {"id": "hero--pack", "name": "Pack", "parent": "hero", "components": {
            "Transform": {"translation": [0, 1.2, -0.4]},
            "Driver": {"components": {"counter": {}}, "bindings": {"pack": {"module": "packMod"}}},
            "Visual": {"kind": "box", "size": [0.4, 0.5, 0.3], "color": "#4080C0"}
        }},
        {"id": "beacon", "name": "Beacon", "components": {
            "Transform": {"translation": [16, 0.5, 4]},
            "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}},
            "Driver": {"components": {"counter": {}}, "bindings": {"beacon": {"module": "beaconMod"}}},
            "Visual": {"kind": "box", "size": [1, 1, 1], "color": "#FFAA00"}
        }},
        {"id": "guard", "name": "Guard", "components": {
            "Transform": {"translation": [18, 0, -3]},
            "Driver": {},
            "Collider": {"radius": 0.4},
            "Visual": {"kind": "model", "asset": "guard_rig", "size": [1, 1.8, 1], "clip": "nod", "looping": true}
        }},
        {"id": "sentry", "name": "Sentry", "components": {
            "Transform": {"translation": [35, 0, 4]},
            "Driver": {},
            "Visual": {"kind": "model", "asset": "guard_rig", "size": [1, 1.8, 1]}
        }},
        {"id": "beacon--orb", "name": "BeaconOrb", "parent": "beacon", "components": {
            "Transform": {"translation": [0, 1.5, 0]},
            "Driver": {"components": {"counter": {}}, "bindings": {"orb": {"module": "orbMod"}}},
            "Visual": {"kind": "sphere", "size": [0.4, 0.4, 0.4], "color": "#00FFAA"}
        }}
    ]);
    let mut p: Project = serde_json::from_value(json!({
        "game": {
            "schema": 1, "id": "sdk_stream", "name": "SdkStream", "scene": "sdk_stream",
            "seed": 1, "tickLimit": 2000, "rules": "main",
            "terrain": {"form": "flat", "water": "dry"}, "environment": {},
            "play": {
                "state": {},
                "physics": {"gravity": [0, 0, 0], "hitRegions": [{"actor": "guard", "layer": 4, "regions": [
                    {"name": "head", "bone": "Head", "shape": {"type": "sphere", "radius": 0.14}}
                ]}]},
                "sdk": sdk_config,
                "levels": {
                    "version": 1, "initial": "start",
                    "shared": ["camera", "hero"],
                    "references": ["hero"],
                    "scenes": {"start": {}},
                    "cells": cells
                }
            }
        },
        "scene": {
            "schema": 1, "scene": "sdk_stream",
            "prefabs": prefabs,
            "entities": entities
        },
        "scripts": {
            "main": game_script,
            "heroMod": hero_mod,
            "packMod": pack_mod,
            "beaconMod": beacon_mod,
            "orbMod": orb_mod
        }
    })).unwrap();
    p.assets.insert("guard_rig".into(), nodding_model());
    p.validate().unwrap();

    let mut r = run(&p);
    // Initial live set covers cell [1, 0, 0], so authored `beacon` + `beacon--orb` AND stamped totems are active.
    r.advance(25).unwrap();
    let play1 = r.state.play.as_ref().unwrap();
    let sdk1 = play1.sdk.as_ref().expect("SDK storage should be active");
    assert_eq!(sdk1.members["hero"].handle.generation, 1);
    assert_eq!(sdk1.members["hero--pack"].bindings["pack"].state["parentId"], "hero");
    assert!(sdk1.members["hero"].components["counter"]["pulses"].as_u64().unwrap() >= 2);
    assert!(sdk1.members["hero--pack"].components["counter"]["pings"].as_u64().unwrap() >= 2);
    // Authored cell [1,0,0] Scene Graph subtree ran onStart, timers, and sendDown to child orb!
    let beacon_gen1 = sdk1.members["beacon"].handle.generation;
    let orb_gen1 = sdk1.members["beacon--orb"].handle.generation;
    assert_eq!(sdk1.members["beacon"].bindings["beacon"].state["childCount"], 1);
    assert!(sdk1.members["beacon"].components["counter"]["pulses"].as_u64().unwrap() >= 2);
    assert!(sdk1.members["beacon--orb"].components["counter"]["pings"].as_u64().unwrap() >= 2);
    assert_eq!(sdk1.members["beacon--orb"].bindings["orb"].state["parentId"], "beacon");
    // Stamped totem + child orb in neighbor cell also ran SDK hooks!
    let stamped_orb = sdk1.members.keys().find(|k| k.starts_with("totem.") && k.ends_with("--orb")).cloned().expect("stamped SG child in SDK");
    assert!(sdk1.members[&stamped_orb].components["counter"]["pings"].as_u64().unwrap() >= 1);

    // Walk far east to trigger rebases and release cell [1, 0, 0] (`beacon` + `beacon--orb`).
    r.advance(155).unwrap(); // tick 180
    assert!(live(&r).rebases >= 2, "expected multiple rebases: {}", live(&r).rebases);
    assert!(!live(&r).contains([1, 0, 0]), "cell [1,0,0] should have been released far behind hero");
    let play2 = r.state.play.as_ref().unwrap();
    let sdk2 = play2.sdk.as_ref().unwrap();
    // Shared hero + SG child survived rebases with intact generation, state, and parent-relative local pose!
    assert_eq!(sdk2.members["hero"].handle.generation, 1);
    assert_eq!(sdk2.members["hero"].components["counter"]["ticks"], 180);
    assert_eq!(play2.locals["hero--pack"].translation, [0., 1.2, -0.4]);
    let hero_pos = play2.poses["hero"].translation;
    let pack_pos = play2.poses["hero--pack"].translation;
    assert!((pack_pos[0] - hero_pos[0]).abs() < 1e-3 && (pack_pos[1] - (hero_pos[1] + 1.2)).abs() < 1e-3);
    // Released cell's beacon & orb retired cleanly from SDK members, timers, and poses!
    assert!(!sdk2.members.contains_key("beacon"), "released beacon should leave SDK members");
    assert!(!sdk2.members.contains_key("beacon--orb"), "released beacon--orb should leave SDK members");
    assert!(
        sdk2.timers.values().all(|t| !t.owner.starts_with("beacon/") && !t.owner.starts_with("beacon--orb/")),
        "released cell timers should be cleaned up"
    );
    assert!(!play2.locals.contains_key("beacon--orb"));

    // Walk back west to reload cell [1, 0, 0] and confirm strictly higher monotonic handle generations!
    r.advance(195).unwrap(); // tick 375
    assert!(live(&r).contains([1, 0, 0]), "cell [1,0,0] should reload on return");
    let play3 = r.state.play.as_ref().unwrap();
    let sdk3 = play3.sdk.as_ref().unwrap();
    let beacon_gen2 = sdk3.members["beacon"].handle.generation;
    let orb_gen2 = sdk3.members["beacon--orb"].handle.generation;
    assert!(beacon_gen2 > beacon_gen1, "reloaded beacon generation ({beacon_gen2}) must exceed {beacon_gen1}");
    assert!(orb_gen2 > orb_gen1, "reloaded orb generation ({orb_gen2}) must exceed {orb_gen1}");
    assert!(sdk3.members["beacon--orb"].components["counter"]["pings"].as_u64().unwrap() >= 1);

    // Determinism across seek and recording restore + cold cache!
    let end = r.state.digest();
    let rec = r.recording();
    r.seek(90).unwrap();
    // On the way again, each region is taken over from the last one, also when the guard with its
    // model, clip, hit region and collider comes or goes and when the origin moves.
    let (mut key, mut guards) = (live(&r).key(), Set::new());
    for _ in 0..285 {
        r.step().unwrap();
        if live(&r).key() != key {
            key = live(&r).key();
            assert_eq!(r.stream_region().unwrap().stats["incremental"], true);
            follows_like_a_fresh_build(&r);
            guards.insert(["guard", "sentry"].map(|id| r.state.play.as_ref().unwrap().poses.contains_key(id)));
        }
    }
    assert!(guards.len() >= 3, "{guards:?}");
    assert_eq!(r.state.digest(), end, "SDK streamed world must match bit-identically after seek");

    let mut fresh = run(&p);
    fresh.restore(&rec).unwrap();
    assert_eq!(fresh.state.digest(), end, "SDK streamed world must match bit-identically after restore");
}

#[test]
fn rich_cell_packages_emit_structured_visuals_assets_and_hlod_clusters() {
    let mut p = world(IDLE, [0, 0, 0], 6, 32, [0.; 3]);
    p.assets.insert(
        "tower_glb".into(),
        crate::Asset {
            digest: "sha256:tower123".into(),
            format: "glb".into(),
            source: "author".into(),
            license: "CC0".into(),
            author: "test".into(),
            distribute: true,
            bytes: 4096,
            settings: json!({}),
        },
    );
    p.assets.insert(
        "stone_mat".into(),
        crate::Asset {
            digest: "sha256:stone456".into(),
            format: "material".into(),
            source: "author".into(),
            license: "CC0".into(),
            author: "test".into(),
            distribute: true,
            bytes: 1024,
            settings: json!({}),
        },
    );
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": "watchtower",
            "name": "Watchtower",
            "components": {
                "Transform": {"translation": [4, 0, 3]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [1.5, 4.0, 1.5]}},
                "Visual": {
                    "kind": "model",
                    "asset": "tower_glb",
                    "material": "stone_mat",
                    "size": [3, 8, 3],
                    "color": "#B0A898",
                    "sectionMask": 5,
                    "clip": "idle",
                    "parts": [
                        {"kind": "box", "translation": [0, 4.5, 0], "size": [1, 1, 1], "color": "#FFCC66"}
                    ]
                }
            }
        }))
        .unwrap(),
    );
    p.scene.entities.push(
        serde_json::from_value(json!({
            "id": "signpost",
            "name": "Signpost",
            "components": {
                "Transform": {"translation": [-5, 0, -4]},
                "Prop": {"kind": "model", "asset": "tower_glb", "size": [1, 2, 1], "tint": "#805030"}
            }
        }))
        .unwrap(),
    );
    let w = World::new(Arc::new(p)).unwrap();
    let pack = far::package(&w, [0, 0, 0]).unwrap();
    // Backward-compatible keys remain intact.
    assert!(pack["proxies"].is_array() && pack["actors"].is_array() && pack["heights"].is_array());
    // Structured visuals include watchtower model, its nested child part, and signpost prop.
    let visuals = pack["visuals"].as_array().unwrap();
    let tower_v = visuals
        .iter()
        .find(|v| v["entity"] == "watchtower" && v["kind"] == "model")
        .expect("structured model visual for watchtower");
    assert_eq!(tower_v["asset"], "tower_glb");
    assert_eq!(tower_v["assetDigest"], "sha256:tower123");
    assert_eq!(tower_v["material"], "stone_mat");
    assert_eq!(tower_v["materialDigest"], "sha256:stone456");
    assert_eq!(tower_v["sectionMask"], 5);
    assert_eq!(tower_v["clip"], "idle");
    assert_eq!(tower_v["staticPlacement"], true);
    assert!(tower_v["lodRadius"].as_f64().unwrap() > 4.0);
    assert!(
        visuals.iter().any(|v| v["entity"] == "watchtower" && v["kind"] == "box"),
        "nested Visual.parts should be flattened into structured visuals"
    );
    assert!(
        visuals.iter().any(|v| v["entity"] == "signpost" && v["asset"] == "tower_glb"),
        "Prop asset reference should appear in structured visuals"
    );
    // Asset manifest summarizes unique assets and instance counts.
    let assets = pack["assets"].as_object().unwrap();
    assert_eq!(assets["tower_glb"]["format"], "glb");
    assert_eq!(assets["tower_glb"]["digest"], "sha256:tower123");
    assert_eq!(assets["tower_glb"]["instances"], 2);
    assert_eq!(assets["stone_mat"]["role"], "material");
    assert_eq!(assets["stone_mat"]["instances"], 1);
    // HLOD clusters group static visuals into spatial quadrants with model counts.
    let hlod = &pack["hlod"];
    assert!(hlod["modelVisuals"].as_u64().unwrap() >= 2);
    assert!(hlod["staticVisuals"].as_u64().unwrap() >= 3);
    assert!(hlod["radius"].as_f64().unwrap() > 4.0);
    let clusters = hlod["clusters"].as_array().unwrap();
    assert!(clusters.len() >= 2, "expected separate spatial clusters for (+4,+3) and (-5,-4)");
    assert!(clusters.iter().any(|c| c["assets"].as_array().unwrap().iter().any(|a| a == "tower_glb")));

    // Far page carries compact per-cell HLOD summary too.
    let page = far::page(&w, far::page_of([0, 0, 0]).0, 0).unwrap();
    let row = page["cells"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["cell"] == json!([0, 0, 0]))
        .unwrap();
    assert!(row["hlod"]["modelVisuals"].as_u64().unwrap() >= 2);
    assert!(row["hlod"]["radius"].as_f64().unwrap() > 4.0);

    // Only the tower shows more from afar than a box, on its ground.
    let content = w.glimpse([0, 0, 0]).unwrap();
    let stands = far::stands(&w, &content);
    assert_eq!(stands.len(), 1);
    assert_eq!(content.entities[stands[0].tree.0].id, "watchtower");
    assert_eq!([stands[0].at.x, stands[0].at.z], [4., 3.]);
    assert!((stands[0].at.y - content.ground.height(4., 3.)).abs() < 1e-4);
    // Its box, and nothing else, leaves the cell when it is shown.
    let rest = far::standins_of(&content, |i| i != stands[0].tree.0);
    assert_eq!(far::standins_of(&content, |_| true), far::standins(&content));
    assert_eq!(rest.len() + far::STRIDE, far::proxies(&content).0.len());
    // A part that only casts a shadow has no box either.
    drop(w);
    let mut unseen = Arc::into_inner(content).unwrap();
    unseen.entities[stands[0].tree.0].components.visual.as_mut().unwrap().shadow_only = true;
    assert_eq!(far::standins(&unseen), rest);
}

#[test]
fn failed_streamed_script_discards_only_the_staged_copy() {
    let p = world(r#"return {step(f){
        if(f.tick===3)return {state:{age:333},finish:{win:true,reason:""}}
        return {state:{age:f.tick}}
    }}"#, [0; 3], 8, 32, [1., 0., 0.]);
    let mut r = run(&p);
    r.advance(2).unwrap();
    let before = r.state.digest();
    let log = r.recording();
    let error = r.step().unwrap_err();
    assert!(error.contains("finish needs"), "{error}");
    assert_eq!(r.state.digest(), before);
    assert_eq!(r.recording(), log);
    assert!(r.state.play.is_some());
}

#[test]
fn a_room_follows_its_entity_through_cells_frame_shifts_and_seeks() {
    // Out past the post, on until its cell is gone, and back again.
    let go = r#"return {step(f){return {actors:{hero:{velocity:[f.tick<300?40:-40,0,0]}}}}}"#;
    let mut p = world(go, [0, 0, 0], 64, 32, [40., 0., 0.]);
    let zones = json!([{"id":"clinic","entity":"post","center":[0,1,0],"halfExtents":[4,2,3]}]);
    p.game.play.as_mut().unwrap().audio =
        json!({"graphs":{"clap":{"duration":0.05,"nodes":[{"id":"n","type":"noise"}]}},"graphMix":{"zones":zones}});
    p.validate().unwrap();
    let bank = crate::audio::Bank::compile(&p.game.play.as_ref().unwrap().audio).unwrap();
    let mut tracker = crate::audio::RoomTracker::new(bank.zones()).unwrap();
    let mut r = run(&p);
    let (mut last, mut origin, mut away, mut shifts) = (1f32, live(&r).origin, 0, 0);
    let mut entered = vec![];
    for tick in 0..=560 {
        if tick > 0 {
            r.step().unwrap()
        }
        let game = r.state.play.as_ref().unwrap();
        let rooms = tracker.tick(&r, tick);
        let now = live(&r).origin;
        let shifted = now != origin;
        origin = now;
        let level = rooms.first().map_or(0., |v| v.level);
        match game.poses.get("post") {
            Some(post) => {
                let room = &rooms[0];
                // Where the level opened, whatever the frame does, and so without any speed.
                let at = glam::Vec3::from(post.translation) - glam::Vec3::from(r.frame_shift());
                assert_eq!((glam::Vec3::from(room.at), room.velocity), (at, [0.; 3]), "{tick}");
                assert!(!tracker.shifted, "{tick}");
                let home = Address::new(now, post.translation, 32).unwrap();
                assert_eq!((home.cell, home.local[0], home.local[2]), ([1, 0, 0], 8., 8.), "{tick}");
                assert!(level == 1. || (level - last - 1. / 15.).abs() < 1e-5, "{tick}: {last} {level}");
                shifts += usize::from(shifted);
                if last == 0. {
                    entered.push(tick)
                }
            }
            None => {
                assert!(level == 0. || (last - level - 1. / 15.).abs() < 1e-5, "{tick}: {last} {level}");
                away += 1
            }
        }
        last = level;
    }
    assert!(away > 60 && shifts >= 2 && entered.len() == 1 && last == 1., "{away} {shifts} {entered:?} {last}");
    // A seek back lands in the room as it is there, with no fade.
    r.seek(20).unwrap();
    assert_eq!(tracker.tick(&r, 20)[0].level, 1.);
    // Scenery has no pose to follow, and the project says so.
    p.scene.entities.iter_mut().find(|e| e.id == "post").unwrap().components.body = None;
    let said = p.validate().unwrap_err();
    assert!(format!("{said:?}").contains("empty Driver"), "{said:?}");
}

/// The JSON of one state is all that a run and its rooms need to go on, through cells and shifts.
#[test]
fn a_run_resumes_from_the_state_that_a_digest_covered() {
    let go = r#"return {step(f){return {state:{n:(f.state.n||0)+(f.input.right||0)},
        actors:{hero:{velocity:[f.tick<300?40:-40,0,0]}},events:f.tick%40===0?[{kind:"mile",detail:{n:f.state.n}}]:[]}}}"#;
    let mut p = world(go, [0, 0, 0], 64, 32, [40., 0., 0.]);
    let zones = json!([{"id":"clinic","entity":"post","center":[0,1,0],"halfExtents":[4,2,3]}]);
    p.game.play.as_mut().unwrap().audio =
        json!({"graphs":{"clap":{"duration":0.05,"nodes":[{"id":"n","type":"noise"}]}},"graphMix":{"zones":zones}});
    let bank = crate::audio::Bank::compile(&p.game.play.as_ref().unwrap().audio).unwrap();
    let tracker = || crate::audio::RoomTracker::new(bank.zones()).unwrap();
    let start = || {
        let mut r = run(&p);
        for tick in [5, 210] {
            let input = json!({"right":tick as f32 / 210.});
            r.enqueue(crate::Command { id: format!("go{tick}"), tick, input, ..Default::default() }).unwrap();
        }
        r
    };
    let (mut whole, mut rooms) = (start(), tracker());
    let (mut rows, mut states) = (vec![], vec![]);
    for tick in 0..=560 {
        if tick > 0 {
            whole.step().unwrap()
        }
        states.push(whole.state.clone());
        rows.push((whole.saved().unwrap(), rooms.tick(&whole, tick), whole.frame_shift(), whole.events.len()));
    }
    // Bodies are formatted once and copied from then on, and neither a save nor a digest shows it.
    for ((state, digest), row) in states.iter().zip(crate::State::digests(&states)).zip(&rows) {
        let plain = serde_json::to_vec(state).unwrap();
        assert!(row.0.strip_prefix(&plain[..]).is_some_and(|rest| rest[0] == b'\n'), "{}", state.tick);
        assert_eq!((&digest, &state.digest()), (&crate::digest(&plain), &digest), "{}", state.tick);
    }
    let fades = (1..560).filter(|&t| rows[t].1.first().is_some_and(|r| r.level < 1.)).collect::<Vec<_>>();
    assert!(fades.len() > 10 && rows[100].2 != rows[300].2);
    // Forward, back, and in the middle of a fade.
    let mut r = start();
    for from in [200, 480, 40, fades[5]] {
        r.resume(&rows[from].0).unwrap();
        let mut rooms = tracker();
        rooms.resume(&r, &rows[from].1);
        for tick in from + 1..(from + 90).min(561) {
            r.step().unwrap();
            assert_eq!(r.saved().unwrap(), rows[tick].0, "{from} {tick}");
            assert_eq!((rooms.tick(&r, tick as u32), r.frame_shift()), (rows[tick].1.clone(), rows[tick].2), "{from} {tick}");
            assert_eq!(r.events.len(), rows[tick].3 - rows[from].3, "{from} {tick}");
        }
    }
    // Bytes that this engine would not write itself are refused.
    let mut spaced = rows[200].0.clone();
    let end = spaced.iter().position(|b| *b == b'\n').unwrap();
    spaced.insert(end, b' ');
    assert!(r.resume(&spaced).is_err());
    assert!(r.resume(&rows[200].0[..900]).is_err());
}

/// A sound that plays, waits or moves stays where it is in the world, and so does its listener.
#[test]
fn sounds_play_on_while_the_frame_origin_moves() {
    let script = r#"return {step(f){
        const x=f.actors.hero.translation[0],sounds=[]
        if(f.tick===2)sounds.push({cue:"hum",instance:"still",at:[x+50,2,0],range:60},
            {cue:"hum",instance:"along",at:[x+5,2,0],velocity:[40,0,0]},
            {cue:"clap",instance:"kept",at:[x+20,2,0],loop:true},{event:"late",at:[x+45,2,3],range:60})
        if(f.tick%25===0)sounds.push({move:"along",at:[x+5,2,1],velocity:[40,0,0]})
        if(f.tick===130)sounds.push({instance:"kept",action:"rate",rate:0.5})
        return {sounds,camera:{eye:[x,4,6],target:[x+3,3,0],fov:55,cut:f.tick===60}}
    }}"#;
    let tone = |hz: u32| json!([{"id":"n","type":"oscillator","hz":hz}]);
    let config = json!({"graphs":{"hum":{"continuous":true,"nodes":tone(220)},"clap":{"duration":0.4,"nodes":tone(550)}},
        "soundEvents":{"late":{"layers":[{"afterSamples":72000,"variants":[{"cue":"clap"}]}]}},
        "graphMix":{"spatial":{},"zones":[{"id":"hall","center":[90,2,0],"halfExtents":[20,5,20]}]}});
    let play = |recenter: u32| {
        let mut p = world(script, [0, 0, 0], 64, 32, [40., 0., 0.]);
        let play = p.game.play.as_mut().unwrap();
        play.audio = config.clone();
        play.levels.as_mut().unwrap().cells.as_mut().unwrap().stream.as_mut().unwrap().recenter = Some(recenter);
        p.validate().unwrap();
        run(&p)
    };
    let bank = crate::audio::Bank::compile(&config).unwrap();
    // What both players hand to their mixers, tick by tick.
    let take = |r: &mut Run| {
        let (mut rows, mut kept, mut seen) = (vec![], vec![], 0);
        for tick in 1..=240u32 {
            r.step().unwrap();
            let hud = r.hud()["play"].take();
            let frame = &hud["soundFrame"];
            assert_eq!(frame["cut"] == true, tick == 1, "{tick}");
            let place = |v: &Value| -> [f64; 3] {
                std::array::from_fn(|i| v[i].as_f64().unwrap() + frame["offset"][i].as_f64().unwrap_or(0.))
            };
            let camera = &hud["camera"];
            let cut = camera["cut"] == true && frame["carried"] != true;
            assert_eq!(cut, tick == 60, "{tick}");
            let sample = tick * crate::audio::TICK;
            rows.push(json!({"sample":sample,"listener":{"eye":place(&camera["eye"]),"target":place(&camera["target"]),"cut":cut}}));
            for e in r.events[seen..].iter().filter(|e| e.kind == "audio") {
                let mut row: Value = serde_json::from_str(&e.detail).unwrap();
                if row.get("cursor").is_some() {
                    kept.push(row["cursor"]["at"].take());
                    continue;
                }
                let late = row.as_object_mut().unwrap().remove("offsetSamples").map_or(0, |v| v.as_u64().unwrap());
                row["sample"] = json!(u64::from(sample) + late);
                rows.push(row)
            }
            seen = r.events.len();
            kept.extend(hud["soundCursors"].get("kept").map(|c| c["at"].clone()));
        }
        (rows, kept)
    };
    let near = |a: &Value, b: &Value| (0..3).all(|i| (a[i].as_f64().unwrap() - b[i].as_f64().unwrap()).abs() < 1e-3);
    let (mut moving, mut fixed) = (play(1), play(8));
    let ((rows, kept), (wanted, held)) = (take(&mut moving), take(&mut fixed));
    assert!(live(&moving).rebases == 2 && live(&fixed).rebases == 0);
    assert!(kept.len() > 240 && kept.len() == held.len() && kept.iter().zip(&held).all(|(a, b)| near(a, b) && near(a, &kept[0])));
    assert_eq!(rows.len(), wanted.len());
    for (a, b) in rows.iter().zip(&wanted) {
        assert_eq!(["cue", "instance", "sample", "move"].map(|k| &a[k]), ["cue", "instance", "sample", "move"].map(|k| &b[k]));
        assert!(a.get("at").is_none_or(|at| near(at, &b["at"])), "{a} {b}");
    }
    assert!(rows.iter().any(|v| v["cue"] == "clap" && v["sample"].as_u64().unwrap() > 72_000));
    let heard = |rows: &[Value]| {
        let mut stream = crate::audio::Stream::new(&bank);
        let mut out = vec![];
        for row in rows {
            let sample = row["sample"].as_u64().unwrap() as usize;
            stream.schedule(&[serde_json::from_value(row.clone()).unwrap()]).unwrap();
            if row.get("listener").is_some() {
                out.extend(stream.render(sample - out.len() / 2, false).unwrap());
            }
        }
        out
    };
    let (a, b) = (heard(&rows), heard(&wanted));
    let level = |v: &mut dyn Iterator<Item = f32>| (v.map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
    let (apart, all) = (level(&mut a.iter().zip(&b).map(|(a, b)| a - b)), level(&mut b.iter().copied()));
    assert!(all > 0.01 && apart < all * 2e-3, "{apart} of {all}");
    // A seek hands over the same.
    let (hud, events) = (moving.hud(), moving.events.iter().map(|e| e.detail.clone()).collect::<Vec<_>>());
    moving.seek(90).unwrap();
    moving.advance(150).unwrap();
    assert_eq!((moving.hud(), moving.events.iter().map(|e| e.detail.clone()).collect::<Vec<_>>()), (hud, events));
}

/// Scenery that no cell owns keeps its place in the world, with everything that hangs on it.
#[test]
fn shared_scenery_keeps_its_place_when_the_frame_origin_moves() {
    let still = json!([
        {"id":"board","name":"Board","components":{"Transform":{"translation":[8,2,-6]},"Visual":{"kind":"box","size":[4,4,1]},
            "Emitter":{"kind":"smoke","rate":20,"color":"#ffffff","simulation":{}}}},
        {"id":"nest","name":"Nest","components":{"Transform":{"translation":[-9,0,-6],"rotation":[0,0.70710677,0,0.70710677]}}},
        {"id":"lamp","name":"Lamp","parent":"nest","components":{"Transform":{"translation":[0,3,1]},
            "Light":{"color":"#ffffff","lumens":900,"radius":8},"Visual":{"kind":"sphere"}}},
        {"id":"cctv","name":"Monitor","components":{"Transform":{"translation":[2,5,3]},"RenderTarget":{"target":[8,2,-6]}}},
        {"id":"block","name":"Block","components":{"Transform":{"translation":[12,20,9]},
            "Body":{"kind":"static","shape":{"type":"box","halfExtents":[1,1,1]}}}},
        {"id":"rack","name":"Rack","components":{"Transform":{"translation":[4,20,9]}}},
        {"id":"shelf","name":"Shelf","parent":"rack","components":{"Transform":{"translation":[2,0,0]},
            "Body":{"kind":"static","shape":{"type":"box","halfExtents":[1,1,1]}}}},
        {"id":"bollard","name":"Bollard","components":{"Transform":{"translation":[12,0,-9]},"Collider":{"radius":1}}},
        {"id":"pivot","name":"Empty","components":{"Transform":{"translation":[5,0,5]}}}
    ]);
    let src = "return {step(f){return {state:{seen:Object.keys(f.actors).filter(k=>k!='hero'&&!k.includes('.')).join()}}}}";
    let mut p = world(src, [0, 0, 0], 40, 32, [40., 0., 7.]);
    for e in serde_json::from_value::<Vec<crate::Entity>>(still).unwrap() {
        if e.parent.is_none() {
            p.game.play.as_mut().unwrap().levels.as_mut().unwrap().shared.push(e.id.clone());
        }
        p.scene.entities.push(e);
    }
    p.validate().unwrap();
    let mut r = run(&p);
    // An empty root has nothing to show, and the script sees no more actors than before.
    let game = |r: &Run| r.state.play.clone().unwrap();
    assert!(!game(&r).poses.contains_key("pivot"));
    let place = |r: &Run, at: [f32; 3]| Address::new(live(r).origin, at, 32).unwrap();
    let (posts, eye) = (["board", "nest", "cctv"], |r: &Run| game(r).render_targets["cctv"].clone());
    let opened = posts.map(|id| place(&r, game(&r).poses[id].translation));
    let monitor = eye(&r);
    // Bodies without a model, on a root and on a child, and the disc of a Collider.
    let solid = ["block", "shelf"];
    let bodies = solid.map(|id| place(&r, game(&r).physics.pose(id).unwrap().translation));
    let blocked = |r: &Run| {
        let [x, _, z] = r.frame_shift();
        let at = |dx: f32| crate::Pos::metres(12. + x + dx, -9. + z);
        at(0.).inside().then(|| (r.nav.sight(at(-3.), at(3.), ""), r.nav.sight(at(4.), at(6.), "")))
    };
    assert_eq!(blocked(&r), Some((false, true)));
    let mut halfway = None;
    for tick in 1..=600 {
        r.step().unwrap();
        let g = game(&r);
        for (id, home) in posts.iter().zip(&opened) {
            assert_eq!(place(&r, g.poses[*id].translation), *home, "{id} at tick {tick}");
            assert_eq!(g.previous[*id].translation, g.poses[*id].translation, "{id} at tick {tick}");
        }
        for (id, home) in solid.iter().zip(&bodies) {
            assert_eq!(place(&r, g.physics.pose(id).unwrap().translation), *home, "{id} at tick {tick}");
        }
        assert!(blocked(&r).is_none_or(|v| v == (false, true)), "bollard at tick {tick}");
        let shift = glam::Vec3::from_array(r.frame_shift());
        let now = eye(&r);
        assert_eq!(glam::Vec3::from_array(now.eye), glam::Vec3::from_array(monitor.eye) + shift);
        assert_eq!(glam::Vec3::from_array(now.target), glam::Vec3::from_array(monitor.target) + shift);
        if tick == 300 {
            halfway = Some((r.state.digest(), live(&r).origin));
        }
    }
    let (digest, origin) = halfway.unwrap();
    assert!(live(&r).rebases >= 5 && origin != [0; 3] && live(&r).origin != origin);
    assert_eq!(r.state.play.as_ref().unwrap().state["seen"], "");
    let stage = r.nav.stage.clone().unwrap();
    assert_eq!(stage.emitters[0].mount_actor.as_deref(), Some("board"));
    // Models in a tree follow its root, in the frame it was authored in and in any other.
    let w = r.stream_world().unwrap();
    let shell = region::shell(&w, "start").unwrap();
    let anchor = |id: &str| crate::visual::placement::Anchor::new(&shell, shell.by_id(id).unwrap()).unwrap();
    assert_eq!(anchor("lamp").controller.as_deref(), Some("nest"));
    let nest = r.state.presentation("nest", 1.).unwrap();
    let lamp = crate::visual::placement::driven(&nest, anchor("lamp").relative).w_axis.truncate();
    let ground = w.ground([0; 3], 3).unwrap().height(-9., -6.);
    let wanted = glam::vec3(-8., 3. + ground, -6.) + glam::Vec3::from_array(r.frame_shift());
    assert!(lamp.abs_diff_eq(wanted, 1e-3), "{lamp} {wanted}");
    // A live edit that settles poses leaves scenery alone, and a seek returns to the same state.
    assert!(r.settled_pose_ops().iter().all(|op| !posts.contains(&op["entity"].as_str().unwrap())));
    r.seek(300).unwrap();
    assert_eq!((r.state.digest(), live(&r).origin), (digest, origin));
    // Still water keeps its height too, as a hero climbs through the layers.
    let gauge = "return {step(f){f.request('sea',{type:'terrain',point:[0,0]});return {state:{sea:f.results.sea?.water??null}}}}";
    let mut p = world(gauge, [0; 3], 4, 32, [0., 30., 0.]);
    p.game.environment.water_y = -1.5;
    // So do a bank of mist and the thin air of a height.
    p.game.environment.atmosphere = serde_json::from_value(json!({"optics":{},"volumes":[
        {"id":"bank","kind":"mist","center":[0,2,-2],"radii":[2,3,2],"density":0.5,"erosion":0}]})).unwrap();
    let play = p.game.play.as_mut().unwrap();
    play.sdk = Some(serde_json::from_value(json!({"version":1})).unwrap());
    let grid = play.levels.as_mut().unwrap().cells.as_mut().unwrap();
    grid.stream.as_mut().unwrap().extent.as_mut().unwrap().max[1] = 6;
    p.validate().unwrap();
    let mut r = run(&p);
    // A script reads its answer in the next tick, in the frame it asked in.
    let (mut asked, mut air_at_start) = (json!(null), None);
    for tick in 1..=240 {
        let up = r.frame_shift()[1];
        r.step().unwrap();
        assert_eq!(r.state.play.as_ref().unwrap().state["sea"], asked, "tick {tick}");
        asked = json!(-1.5 + up);
        let (shift, stage) = (r.frame_shift(), r.nav.stage.as_ref().unwrap());
        assert_eq!((stage.water_y, stage.frame_shift), (-1.5 + shift[1], shift), "tick {tick}");
        let [a, b] = [[0., 2., 3.], [0., 2., -7.]].map(|p: [f32; 3]| [p[0] + shift[0], p[1] + shift[1], p[2] + shift[2]]);
        let air = stage.sample_atmosphere(a, b, 1, &stage.weather);
        assert_eq!((&air["from"], &air["to"]), (&json!(a), &json!(b)));
        air_at_start.get_or_insert_with(|| air.clone());
        for key in ["altitudeM", "clearDepth", "transmittance", "solarDepth"] {
            assert_eq!(air[key], air_at_start.as_ref().unwrap()[key], "{key} at tick {tick}");
        }
        assert!(air["transmittance"].as_f64().unwrap() < 0.8);
    }
    assert!(r.frame_shift()[1] < -64., "{:?}", r.frame_shift());
}

/// Shared bodies lie on the ground of their own place, also where no cell is live and wherever the
/// origin is.
#[test]
fn ground_under_shared_bodies_does_not_follow_the_frame_origin() {
    let play = |recenter: u32| {
        let mut p = world(IDLE, [0; 3], 40, 32, [40., 0., 0.]);
        let shape = json!({"type":"box","halfExtents":[0.5,0.5,0.5]});
        for (id, x) in [("near", -9.), ("far", -90.)] {
            let e = json!({"id":id,"name":id,"components":{"Transform":{"translation":[x,8,-6]},"Body":{"shape":shape,"canSleep":false}}});
            p.scene.entities.push(serde_json::from_value(e).unwrap());
        }
        p.scene.entities[1].components.body.as_mut().unwrap().gravity_scale = 0.;
        let play = p.game.play.as_mut().unwrap();
        play.physics.gravity = [0., -20., 0.];
        let levels = play.levels.as_mut().unwrap();
        levels.shared.extend(["near".into(), "far".into()]);
        levels.cells.as_mut().unwrap().stream.as_mut().unwrap().recenter = Some(recenter);
        p.validate().unwrap();
        run(&p)
    };
    let (mut moving, mut fixed) = (play(1), play(8));
    let w = moving.stream_world().unwrap();
    let at = |r: &Run| ["near", "far"].map(|id| r.state.play.as_ref().unwrap().physics.pose(id).unwrap().translation[1]);
    let mut lie = [0.; 2];
    for tick in 1..=300 {
        moving.step().unwrap();
        fixed.step().unwrap();
        // Inside the patch, at its edge, and far from it.
        for (x, z) in [(-9., -6.), (-90., -6.), (-48.3, 47.9), (150., -45.5), (-300.3, 200.7)] {
            let cell = [x, z].map(|v: f32| (v / 32.).round());
            let own = w.ground([cell[0] as i32, 0, cell[1] as i32], 1).unwrap();
            let wanted = own.height(x - cell[0] * 32., z - cell[1] * 32.);
            for r in [&moving, &fixed] {
                let (terrain, shift) = (&r.nav.stage.as_ref().unwrap().terrain, r.frame_shift());
                assert!((terrain.height(x + shift[0], z + shift[2]) - wanted).abs() < 1e-3, "{x} {z} at tick {tick}");
            }
        }
        let now = at(&moving);
        assert!(now.iter().zip(at(&fixed)).all(|(a, b)| (a - b).abs() < 1e-3), "tick {tick}");
        if tick == 90 {
            lie = now;
        }
        assert!(tick < 90 || now.iter().zip(lie).all(|(a, b)| (a - b).abs() < 1e-3), "{now:?} {lie:?} at tick {tick}");
    }
    assert!(live(&moving).rebases >= 2 && live(&fixed).rebases == 0);
}

/// Plugins that keep places of their own hear of a new origin, in every way of reaching a tick.
#[test]
fn plugins_move_their_places_with_the_frame_origin() {
    use crate::plugin::{InitCtx, PluginRegistry, PluginState, SimPlugin, shift_place};
    #[derive(Clone)]
    struct Buoy {
        at: [f32; 3],
        shifts: u32,
        sink: bool,
    }
    impl PluginState for Buoy {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn clone_box(&self) -> Box<dyn PluginState> {
            Box::new(self.clone())
        }
        fn snapshot(&self) -> Vec<u8> {
            serde_json::to_vec(&json!([self.at, self.shifts, self.sink])).unwrap()
        }
        fn restore(&mut self, bytes: &[u8]) -> Result<()> {
            let (at, shifts, sink) = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            *self = Self { at, shifts, sink };
            Ok(())
        }
    }
    struct Harbour;
    impl SimPlugin for Harbour {
        fn id(&self) -> crate::plugin::PluginId {
            "test.harbour"
        }
        fn init(&self, ctx: &InitCtx<'_>) -> Result<Box<dyn PluginState>> {
            Ok(Box::new(Buoy { at: [8., 2., -6.], shifts: 0, sink: ctx.config["sink"] == true }))
        }
        fn shift_frame(&self, state: &mut dyn PluginState, delta: [f32; 3]) -> Result<()> {
            let buoy = state.as_any_mut().downcast_mut::<Buoy>().unwrap();
            shift_place(&mut buoy.at, delta);
            buoy.shifts += 1;
            if buoy.sink { Err("the buoy sank".into()) } else { Ok(()) }
        }
    }
    let mut registry = PluginRegistry::new();
    registry.register(Harbour).unwrap();
    let registry = Arc::new(registry);
    let open = |velocity: f32, sink: bool| {
        let mut p = world(IDLE, [0, 0, 0], 64, 32, [velocity, 0., 7.]);
        p.game.plugin_configs.insert("test.harbour".into(), json!({"sink": sink}));
        let code = cook_rules(&sdk::link(&p, IDLE).unwrap()).unwrap();
        Run::new_with_plugins(&p, &code, 17, 0, registry.clone()).unwrap()
    };
    let buoy = |r: &Run| r.plugin_state("test.harbour").unwrap().as_any().downcast_ref::<Buoy>().unwrap().clone();
    let mut r = open(40., false);
    let opened = r.state.play.as_ref().unwrap().native_states.clone();
    let mut digests = vec![r.state.digest()];
    let mut moved = vec![];
    for tick in 1..=600 {
        r.step().unwrap();
        let now = buoy(&r);
        let shift = r.frame_shift();
        assert_eq!(now.at, [8. + shift[0], 2. + shift[1], -6. + shift[2]], "tick {tick}");
        if now.shifts as usize > moved.len() {
            moved.push(tick)
        }
        digests.push(r.state.digest());
    }
    assert!(moved.len() >= 5 && moved.len() as u32 == live(&r).rebases as u32, "{moved:?}");
    // A saved state continues as if it had never been put away, just before and after a shift.
    let end = digests[600].clone();
    let shift = moved[3];
    let recording = r.recording();
    for tick in [shift - 1, shift, shift + 1] {
        r.seek(tick).unwrap();
        assert_eq!(r.state.digest(), digests[tick as usize], "seek to {tick}");
        let states = &mut r.state.play.as_mut().unwrap().native_states;
        let saved = states.snapshot_map();
        states.clone_from(&opened);
        states.restore_from_snapshots(&saved).unwrap();
        r.advance(600 - tick).unwrap();
        assert_eq!(r.state.digest(), end, "on from {tick}");
    }
    let mut again = open(40., false);
    again.restore(&recording).unwrap();
    assert_eq!((again.state.digest(), buoy(&again).at), (end, buoy(&r).at));
    // The renderer reads the settings of every plugin from the shell.
    let mut p = world(IDLE, [0, 0, 0], 4, 32, [0.; 3]);
    p.game.plugin_configs = ["test.harbour", "ocean"].map(|id| (id.to_string(), json!({}))).into();
    let w = Arc::new(World::new(Arc::new(p.clone())).unwrap());
    assert_eq!(region::shell(&w, "start").unwrap().game.plugin_configs, p.game.plugin_configs);
    // Nothing is called in a world that stays where it is.
    let mut still = open(0., false);
    still.advance(120).unwrap();
    assert_eq!((live(&still).rebases, buoy(&still).shifts), (0, 0));
    // An error leaves the tick uncommitted.
    let mut sinking = open(40., true);
    sinking.advance(moved[0] - 1).unwrap();
    let before = sinking.state.digest();
    let said = sinking.step().unwrap_err();
    assert!(said.contains("test.harbour.shift_frame") && said.contains("the buoy sank"), "{said}");
    assert_eq!((sinking.state.digest(), buoy(&sinking).at, live(&sinking).rebases), (before, [8., 2., -6.], 0));
}
