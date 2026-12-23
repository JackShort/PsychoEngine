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
    t.advance(700).unwrap();
    assert!(t.events.iter().any(|e| e.kind == "level.parked" && e.detail.contains(&cart) && e.detail.contains("\"kept\":true")));
    let back = Address::new(live(&t).origin, t.state.play.as_ref().unwrap().poses[&cart].translation, 32).unwrap();
    assert_eq!(back.cell, moved.cell);
    assert!((0..3).all(|i| (back.local[i] - moved.local[i]).abs() < 1e-3), "{back:?} {moved:?}");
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
    assert_eq!((r.active_level().unwrap().id.as_str(), state(&r)), ("c0_0_1", json!({"ground":"none","visits":0})));
    r.advance(15).unwrap();
    assert_eq!((r.active_level().unwrap().id.as_str(), state(&r)), ("start", json!({"ground":"pine","visits":0,"opened":true})));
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
}

/// The generated world with a walking hero and tiled navigation.
fn walker(src: &str, w: i32) -> Project {
    let mut p = world(src, [0, 0, 0], w, 32, [0.; 3]);
    let hero = p.scene.entities.iter_mut().find(|e| e.id == "hero").unwrap();
    hero.components.body = Some(serde_json::from_value(json!({"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}})).unwrap());
    hero.components.transform.translation = [0., 0.9, 0.];
    let play = p.game.play.as_mut().unwrap();
    play.navigation = Some(serde_json::from_value(json!({"bounds":[-16,-16,16,16],"cell":1,"expansionsPerTick":4096})).unwrap());
    play.physics = serde_json::from_value(json!({"gravity":[0,-9.81,0]})).unwrap();
    p
}

#[test]
fn restart_reuses_only_the_matching_catalog_and_reopens_the_original_region() {
    let p = walker(r#"return {step(f){
        if(f.tick===3)return {level:{to:"c1_0_0",carry:{entities:["hero"],camera:true}}}
        return {state:{visited:f.tick}}
    }}"#, 12);
    let mut r = run(&p);
    let original = r.stream_world().unwrap();
    let tile = original.tile([0; 3]).unwrap().unwrap();
    let opening = live(&r).key();
    r.advance(9).unwrap();
    assert_ne!(live(&r).key(), opening);
    assert!(Arc::ptr_eq(&original, &r.stream_world().unwrap()));
    let recording = r.recording();

    let mut copy = r.navigation_copy().unwrap();
    assert!(copy.restart(45, 200).is_err());
    assert_eq!(copy.recording(), recording);
    copy.restart(45, 0).unwrap();
    let warm = copy.stream_world().unwrap();
    assert!(Arc::ptr_eq(&original, &warm));
    assert!(Arc::ptr_eq(&tile, &warm.tile([0; 3]).unwrap().unwrap()));
    assert_eq!(live(&copy).key(), opening);
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut cold = Run::new(&p, &code, 45, 0).unwrap();
    assert_eq!(copy.recording(), cold.recording());
    copy.advance(9).unwrap();
    cold.advance(9).unwrap();
    assert_eq!(copy.recording(), cold.recording());
    copy.restore(&recording).unwrap();
    assert_eq!(copy.recording(), r.recording());
    assert!(Arc::ptr_eq(&original, &copy.stream_world().unwrap()));

    // A different edition may share every name, yet have different authored data.
    let mut other = p.clone();
    other.game.play.as_mut().unwrap().levels.as_mut().unwrap()
        .cells.as_mut().unwrap().terrain.as_mut().unwrap().seed += 1;
    let other = Arc::new(other);
    let (state, nav) = crate::levels::start(&other, 45, 0, Some(original.clone())).unwrap();
    let new_run = Run::new(&other, &code, 45, 0).unwrap();
    assert_eq!(state.digest(), new_run.state.digest());
    let context = nav.stage.as_ref().unwrap().level.as_ref().unwrap();
    assert!(Arc::ptr_eq(&context.stream.as_ref().unwrap().world.project, &other));
}

#[test]
fn tiles_join_at_seams_into_one_region_mesh() {
    let p = walker(IDLE, 12);
    p.validate().unwrap();
    let w = Arc::new(World::new(Arc::new(p.clone())).unwrap());
    let a = w.tile([0, 0, 0]).unwrap().unwrap();
    let b = w.tile([1, 0, 0]).unwrap().unwrap();
    assert_eq!(a.side, 32);
    assert!(a.spans() > 600 && a.seams() > 40, "{} {}", a.spans(), a.seams());
    // The same tile from a cold world is identical.
    let again = Arc::new(World::new(Arc::new(p.clone())).unwrap());
    assert_eq!(again.tile([1, 0, 0]).unwrap().unwrap().digest, b.digest);
    let live = Live::open(&w, [0, 0, 0], &[Address::new([0; 3], [0., 0., 0.], 32).unwrap()]);
    let config = p.game.play.as_ref().unwrap().navigation.clone().unwrap();
    let mesh = content::assemble(&w, &live, &config).unwrap().unwrap();
    let t = mesh.tiled.as_ref().unwrap();
    assert_eq!(t.cells.len(), 9);
    // Every pair of horizontally adjacent live cells shares a seam.
    // Diagonal neighbours join through corner edges too.
    let adjacent = t.cells.iter().flat_map(|a| t.cells.iter().map(move |b| (*a, *b))).filter(|(a, b)| a < b && (a[0].abs_diff(b[0]) + a[2].abs_diff(b[2])) == 1).collect::<Vec<_>>();
    assert_eq!(adjacent.len(), 12);
    assert!(adjacent.iter().all(|p| t.joined.contains(p)) && t.joined.len() == 20, "{}", t.joined.len());
    // Shifting the origin moves the mesh but not its topology.
    let moved = Live::open(&w, [1, 0, 0], &[Address::new([1, 0, 0], [-32., 0., 0.], 32).unwrap()]);
    let other = content::assemble(&w, &moved, &config).unwrap().unwrap();
    assert_eq!(other.tiled.as_ref().unwrap().joined, t.joined);
}

const TRAVEL: &str = r#"return {step(f){
    const nav=f.actors.hero.navigation
    return {actors:{hero:{navigate:{to:[3,0,-4],cell:[9,0,-2],speed:12,acceptance:0.3}}},
        state:{status:nav?nav.status:"none",nav:nav||null,cell:f.level.stream.focus,long:nav&&nav.longRange?nav.longRange.status:"none",
            live:f.level.stream.live.length}}
}}"#;

#[test]
fn a_follower_routes_to_a_cell_that_was_unloaded_when_asked() {
    let p = walker(TRAVEL, 40);
    let mut r = run(&p);
    let w = r.stream_world().unwrap();
    assert!(!live(&r).contains([9, 0, -2]) && !w.cached([9, 0, -2]));
    let mut statuses = Set::new();
    let mut ticks = 0;
    while ticks < 3600 {
        r.step().unwrap();
        ticks += 1;
        let s = &r.state.play.as_ref().unwrap().state;
        statuses.insert(s["long"].as_str().unwrap().to_string());
        if s["status"] == "arrived" {
            break;
        }
    }
    let s = r.state.play.as_ref().unwrap().state.clone();
    assert_eq!(s["status"], "arrived", "{s} after {ticks} ticks, saw {statuses:?}");
    assert!(statuses.contains("seam") && statuses.contains("local"), "{statuses:?}");
    let l = live(&r);
    let hero = Address::new(l.origin, r.state.play.as_ref().unwrap().poses["hero"].translation, 32).unwrap();
    assert_eq!(hero.cell, [9, 0, -2]);
    // The destination snaps to the nearest 1 m walk column.
    assert!((hero.local[0] - 3.).abs() <= 0.75 && (hero.local[2] + 4.).abs() <= 0.75, "{hero:?}");
    assert!(l.rebases >= 3);
    assert!(r.events.iter().all(|e| e.kind != "level.loaded"));
    // The same route under delayed, cold loads ends in the same state.
    let mut q = run(&p);
    q.stream_world().unwrap().delay.store(25, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..ticks {
        q.step().unwrap();
        if q.state.tick % 11 == 0 {
            q.stream_world().unwrap().trim([i32::MIN, 0, 0], 0)
        }
    }
    assert_eq!(q.state.digest(), r.state.digest());
}

#[test]
fn to_level_names_a_streamed_cell_like_a_cell_goal() {
    // The same far goal by cell coordinates and by implicit cell name.
    let by_cell = run(&walker(TRAVEL, 40));
    let named = TRAVEL.replace("cell:[9,0,-2]", "toLevel:\"c9_0_-2\"");
    let by_name = run(&walker(&named, 40));
    let mut pair = [by_cell, by_name];
    for r in &mut pair {
        for _ in 0..240 {
            r.step().unwrap();
        }
    }
    let [a, b] = &pair;
    let pose = |r: &Run| r.state.play.as_ref().unwrap().poses["hero"].translation;
    assert_eq!(pose(a), pose(b));
    assert_eq!(a.state.play.as_ref().unwrap().state["long"], "seam");
    assert_eq!(b.state.play.as_ref().unwrap().state["long"], "seam");
    // An exit belongs to swapped levels. An unknown cell is refused.
    for bad in ["toLevel:\"c9_0_-2\",exit:[1,0,1]", "toLevel:\"nowhere\""] {
        let mut r = run(&walker(&TRAVEL.replace("cell:[9,0,-2]", bad), 40));
        let e = r.step().unwrap_err();
        assert!(e.contains("streamed"), "{e}");
    }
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
}

#[test]
fn streamed_cells_stamp_nested_scene_graph_prefabs_and_bake_child_colliders() {
    let min = [-6, 0, -6];
    let max = [5, 0, 5];
    let stamps = json!([
        {"id":"tower","prefab":"watchtower","count":1,"seed":13,"margin":5,"spacing":4,"yaw":true,"skipInitial":false}
    ]);
    let stream = json!({
        "extent":{"min":min,"max":max},"assign":true,
        "budget":{"maxLive":25,"loadsPerTick":4,"maxEntities":4096,"maxParked":32},
        "stamps":stamps
    });
    let cells = json!({
        "size":32,"origins":{"start":[0,0,0]},"focus":"hero",
        "terrain":{"segments":16,"seed":9,"relief":0.2,"ridges":0},
        "stream":stream
    });
    let prefabs = json!({
        "watchtower":{
            "tree":{
                "tags":["tower"],
                "components":{
                    "Visual":{"kind":"box","size":[2.0,0.4,2.0],"color":"#807060"}
                },
                "children":{
                    "pillar":{
                        "at":[0,1.2,0.8],
                        "tags":["pillar"],
                        "components":{
                            "Visual":{"kind":"box","size":[1.2,2.4,1.2],"color":"#505050"},
                            "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.6,1.2,0.6]}}
                        }
                    },
                    "lantern":{
                        "at":[0,2.6,0.8],
                        "tags":["lantern"],
                        "components":{
                            "Light":{"color":"#ffdd99","lumens":150,"radius":8}
                        }
                    }
                }
            }
        }
    });
    let nav = json!({
        "bounds":[-16,-16,16,16],
        "cell":0.5,
        "profiles":{"walk":{"radius":0.4,"height":1.8,"stepHeight":0.4,"maxSlopeDegrees":45}}
    });
    let p: Project = serde_json::from_value(json!({
        "game":{"schema":1,"id":"atlas_sg","name":"Atlas SG","scene":"atlas_sg","seed":1,"tickLimit":4000,
            "rules":"main","terrain":{"form":"flat","water":"dry"},"environment":{},
            "play":{"state":{},"physics":{"gravity":[0,0,0]},
                "navigation":nav,
                "levels":{"version":1,"initial":"start","shared":["camera","hero"],"leadTicks":2,
                    "references":["hero"],
                    "scenes":{"start":{"state":{"opened":true}}},
                    "cells":cells}
            }},
        "scene":{"schema":1,"scene":"atlas_sg","prefabs":prefabs,
            "entities":[
                {"id":"camera","name":"Eye","components":{"Transform":{"translation":[0,6,9]},"Camera":{"target":[0,0,0],"fov":55}}},
                {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,3,0]},
                    "Body":{"velocity":[36,0,0],"linearDamping":0,"shape":{"type":"sphere","radius":0.4}},"Driver":{}}}
            ]},
        "scripts":{"main":IDLE}
    })).unwrap();
    p.validate().unwrap();
    let w = World::new(Arc::new(p.clone())).unwrap();
    let c0 = w.content([0, 0, 0]).unwrap();
    // Stamped nested prefab expanded into root + pillar + lantern, all grouped under one tree.
    assert_eq!(c0.trees.len(), 1);
    assert_eq!(c0.trees[0].1 - c0.trees[0].0, 3);
    let root_e = c0.entities.iter().find(|e| e.parent.is_none()).expect("tower root");
    let pillar_e = c0.entities.iter().find(|e| e.id.ends_with("--pillar")).expect("tower pillar child");
    let lantern_e = c0.entities.iter().find(|e| e.id.ends_with("--lantern")).expect("tower lantern child");
    assert_eq!(pillar_e.parent.as_deref(), Some(root_e.id.as_str()));
    assert_eq!(lantern_e.parent.as_deref(), Some(root_e.id.as_str()));
    // Per-cell navigation tile bakes without error and reflects the composed static child body.
    let tile = w.tile([0, 0, 0]).unwrap().expect("baked streamed nav tile");
    assert!(tile.spans() > 0);
    // Run across multiple cell borders and rebases smoothly without level.to cuts, with exact seek replay.
    let mut r = run(&p);
    assert!(
        r.state.play.as_ref().unwrap().physics.body(&pillar_e.id).is_some(),
        "initial stamped nested child static collider should be live in physics"
    );
    for _ in 0..240 {
        r.step().unwrap();
    }
    assert!(live(&r).rebases >= 2, "expected seamless rebases across cell borders");
    assert!(r.events.iter().all(|e| e.kind != "level.loaded" && e.kind != "level.requested"));
    // Initial cell [0,0,0] was released far behind hero; newly streamed neighbor cells have live child pillars.
    let play = r.state.play.as_ref().unwrap();
    assert!(play.physics.body(&pillar_e.id).is_none(), "released cell child collider should be unloaded");
    assert!(
        play.poses.keys().any(|k| k.ends_with("--pillar") && play.physics.body(k).is_some()),
        "newly streamed cells should have live nested child static colliders"
    );
    let end = r.state.digest();
    r.seek(60).unwrap();
    r.advance(180).unwrap();
    assert_eq!(r.state.digest(), end);
}

/// Figures for docs/streaming.md. Run in release:
/// cargo test --release -p world --features compiler --lib levels::stream::tests::measure -- --ignored --nocapture
#[test]
#[ignore]
fn measure_a_long_streamed_route() {
    use std::time::Instant;
    let mut p = walker(&TRAVEL.replace("[9,0,-2]", "[24,0,9]").replace("speed:12", "speed:14"), 64);
    p.game.tick_limit = 20000;
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.;
    let mut r = run(&p);
    let w = r.stream_world().unwrap();
    let t = Instant::now();
    let c = w.content([20, 0, 20]).unwrap();
    let derive = ms(t);
    let t = Instant::now();
    let tile = w.tile([20, 0, 20]).unwrap().unwrap();
    let bake = ms(t);
    let mut steps = vec![];
    let mut builds = vec![];
    let mut region = r.stream_region().unwrap();
    let mut most = 0;
    let mut sizes = vec![];
    while steps.len() < 6000 {
        let t = Instant::now();
        r.step().unwrap();
        steps.push(ms(t));
        let now = r.stream_region().unwrap();
        if !Arc::ptr_eq(&now, &region) {
            builds.push(now.stats["buildMs"].as_f64().unwrap());
            region = now;
        }
        most = most.max(live(&r).cells().len());
        if steps.len() % 1000 == 1 {
            let v = serde_json::to_value(&r.state).unwrap();
            let mut parts = v["play"].as_object().unwrap().iter().map(|(k, x)| (serde_json::to_vec(x).unwrap().len(), k.clone())).collect::<Vec<_>>();
            parts.sort();
            parts.reverse();
            parts.truncate(5);
            let window = &steps[steps.len().saturating_sub(1000)..];
            sizes.push(json!({"tick":steps.len(),"stateBytes":serde_json::to_vec(&v).unwrap().len(),"largest":parts,
                "windowMs":window.iter().sum::<f64>()/window.len() as f64}));
        }
        if r.state.play.as_ref().unwrap().state["status"] == "arrived" {
            break;
        }
    }
    let s = &r.state.play.as_ref().unwrap().state;
    assert_eq!(s["status"], "arrived", "{s}");
    let at = live(&r).origin;
    let near = (-6..=6).flat_map(|z| (-6..=6).map(move |x| [at[0] + x, 0, at[2] + z])).filter(|c| w.cached(*c)).collect::<Vec<_>>();
    let entities: usize = near.iter().map(|c| serde_json::to_vec(&w.content(*c).unwrap().entities).unwrap().len()).sum();
    let tiles: usize = near.iter().filter_map(|c| w.tile(*c).unwrap()).map(|t| t.bytes()).sum();
    let mut sorted = steps.clone();
    sorted.sort_by(f64::total_cmp);
    let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
    let report = json!({"ticks":steps.len(),"liveMax":most,"rebases":live(&r).rebases,"changes":live(&r).changes,
        "tickMs":{"mean":steps.iter().sum::<f64>()/steps.len() as f64,"p50":pct(0.5),"p99":pct(0.99),"max":pct(1.)},
        "regionBuilds":builds.len(),"buildMs":{"mean":builds.iter().sum::<f64>()/builds.len().max(1) as f64,"max":builds.iter().cloned().fold(0.,f64::max)},
        "coldCell":{"deriveMs":derive,"bakeMs":bake,"entities":c.entities.len(),"spans":tile.spans(),"tileBytes":tile.bytes()},
        "cache":{"cells":near.len(),"entityJsonBytes":entities,"tileBytes":tiles},
        "regionStats":region.stats,"state":sizes});
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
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

#[test]
fn incremental_region_update_matches_fresh_rebuild_and_unpacks_only_new_cells() {
    use crate::navigation::walk::tiles::UNPACKED;
    let p = walker(TRAVEL, 40);
    let mut warm = run(&p);
    let mut cold = run(&p);
    let mut incremental_builds = 0usize;
    let mut compared_meshes = 0usize;
    let mut prev_region = warm.stream_region().unwrap();

    for tick in 1u32..=650 {
        warm.step().unwrap();
        cold.step().unwrap();
        // Force cold to discard region_cache on every live-set change so it always runs build_fresh.
        let cw = cold.stream_world().unwrap();
        let live_changed =
            live(&cold).last.as_ref().and_then(|v| v["tick"].as_u64()) == Some(u64::from(tick));
        if live_changed {
            cw.trim([i32::MIN, 0, 0], 0);
        }
        assert_eq!(
            warm.state.digest(),
            cold.state.digest(),
            "incremental vs fresh digest mismatch at tick {tick}"
        );
        let now_region = warm.stream_region().unwrap();
        if !Arc::ptr_eq(&now_region, &prev_region) {
            assert_eq!(
                now_region.stats["incremental"], true,
                "expected incremental region update at tick {tick}: {}",
                now_region.stats
            );
            incremental_builds += 1;
            // Compare incremental walk mesh bit-for-bit against a fresh Region::build_fresh.
            if compared_meshes < 12 {
                let w = warm.stream_world().unwrap();
                let (_, fresh_nav) = Region::build_fresh(&w, live(&warm), None).unwrap();
                let inc_mesh = warm
                    .nav
                    .stage
                    .as_ref()
                    .unwrap()
                    .walk
                    .as_ref()
                    .unwrap()
                    .as_deref()
                    .unwrap();
                let fresh_mesh = fresh_nav
                    .stage
                    .as_ref()
                    .unwrap()
                    .walk
                    .as_ref()
                    .unwrap()
                    .as_deref()
                    .unwrap();
                assert_eq!(inc_mesh.revision, fresh_mesh.revision, "mesh revision mismatch at tick {tick}");
                assert_eq!(inc_mesh.config.bounds, fresh_mesh.config.bounds);
                assert_eq!(
                    inc_mesh.tiled.as_ref().unwrap().cells,
                    fresh_mesh.tiled.as_ref().unwrap().cells
                );
                assert_eq!(
                    inc_mesh.tiled.as_ref().unwrap().joined,
                    fresh_mesh.tiled.as_ref().unwrap().joined
                );
                // Inspect JSON checks lazy polygons, portals, stats, and span counts.
                let play = warm.state.play.as_ref().unwrap();
                let terrain = &warm.nav.stage.as_ref().unwrap().terrain;
                for p_name in inc_mesh.config.profiles.keys() {
                    let inc_info = inc_mesh.inspect(terrain, &play.physics, p_name, None, true).unwrap();
                    let fresh_info = fresh_mesh.inspect(terrain, &play.physics, p_name, None, true).unwrap();
                    assert_eq!(inc_info, fresh_info, "mesh inspect mismatch at tick {tick}");
                    // Sample multiple pages across the span table (including cell interiors and seams).
                    let total = inc_info["stats"]["accepted"].as_u64().unwrap() as usize;
                    for offset in [0usize, total / 2, total.saturating_sub(256)] {
                        let a = inc_mesh
                            .page(terrain, &play.physics, p_name, None, "cells", (offset, 256))
                            .unwrap();
                        let b = fresh_mesh
                            .page(terrain, &play.physics, p_name, None, "cells", (offset, 256))
                            .unwrap();
                        assert_eq!(a["total"], b["total"], "span count mismatch at tick {tick}");
                        assert_eq!(a["rows"], b["rows"], "span rows mismatch at tick {tick} offset {offset}");
                    }
                    let pa = inc_mesh.page(terrain, &play.physics, p_name, None, "polygons", (0, 256)).unwrap();
                    let pb = fresh_mesh.page(terrain, &play.physics, p_name, None, "polygons", (0, 256)).unwrap();
                    assert_eq!(pa, pb, "polygon merge mismatch at tick {tick}");
                }
                compared_meshes += 1;
            }
            prev_region = now_region;
        }
    }
    assert!(incremental_builds >= 8, "expected >=8 incremental updates, got {incremental_builds}");
    assert!(live(&warm).rebases >= 1, "expected at least one rebase during parity walk");

    // Verify seek and recording restore match warm incremental state bit-for-bit.
    let end = warm.state.digest();
    let rec = warm.recording();
    warm.seek(120).unwrap();
    warm.advance(530).unwrap();
    assert_eq!(warm.state.digest(), end);
    let mut restored = run(&p);
    restored.restore(&rec).unwrap();
    assert_eq!(restored.state.digest(), end);

    // The update from a region without its last cell unpacks that cell alone.
    // A fresh build unpacks every cell. Counted, since a busy machine can make
    // either one the slower.
    let w = warm.stream_world().unwrap();
    let cur = live(&warm).clone();
    let mut alt = cur.clone();
    let added = alt.cells.pop().unwrap().cell;
    let spans = |c| w.tile(c).unwrap().unwrap().spans();
    let all: usize = cur.cells().into_iter().map(spans).sum();
    let unpacked = |build: &dyn Fn() -> (Project, crate::Navigation)| {
        let before = UNPACKED.get();
        let (_, nav) = build();
        (UNPACKED.get() - before, nav.stage.unwrap().level.as_ref().unwrap().stream.as_ref().unwrap().stats["incremental"].clone())
    };
    Region::build_fresh(&w, &alt, None).unwrap();
    assert_eq!(unpacked(&|| Region::build(&w, &cur, None).unwrap()), (spans(added), json!(true)));
    assert_eq!(unpacked(&|| Region::build_fresh(&w, &cur, None).unwrap()), (all, json!(false)));
    assert!(spans(added) > 0 && spans(added) < all / 4, "{} of {all}", spans(added));
}

#[test]
fn packed_tiles_shrink_memory_and_support_multistratum_nav_links_and_blockers() {
    // 1) Packed tile memory reduction: 32x32 1m tile should be well under 60 KB (down from ~512 KB).
    let base_walk = walker(IDLE, 12);
    let w_base = Arc::new(World::new(Arc::new(base_walk)).unwrap());
    let tile = w_base.tile([0, 0, 0]).unwrap().unwrap();
    assert!(tile.spans() >= 900, "expected >=900 spans, got {}", tile.spans());
    assert!(
        tile.bytes() < 60_000,
        "packed tile bytes ({}) should be dramatically below the ~512 KB unpacked baseline",
        tile.bytes()
    );

    // 2) Multi-stratum streamed world (y = 0 and y = 1) with an authored vertical ladder link
    //    connecting stratum 0 ground to stratum 1 deck, a live blocker body guarding the ladder,
    //    and a door link on stratum 1.
    let nav_script = r#"return {step(f){
        const openDoor = f.tick >= 60;
        const nav = f.actors.hero.navigation;
        return {
            actors: {
                gate: { enabled: !openDoor },
                upper_door: { enabled: !openDoor },
                hero: { navigate: { to: [2.5, 0.0, 0.5], cell: [0, 1, 0], speed: 8, acceptance: 0.5 } }
            },
            state: {
                status: nav ? nav.status : "none",
                y: f.actors.hero.translation[1],
                live: f.level.stream.live.length
            }
        };
    }}"#;
    let p: Project = serde_json::from_value(json!({
        "game": {
            "schema": 1, "id": "multi_stratum", "name": "MultiStratum", "scene": "multi_stratum",
            "seed": 1, "tickLimit": 2000, "rules": "main",
            "terrain": {"form": "flat", "water": "dry"}, "environment": {},
            "play": {
                "state": {},
                "physics": {"gravity": [0, -9.81, 0]},
                "navigation": {
                    "bounds": [-8, -8, 8, 8],
                    "cell": 1.0,
                    "expansionsPerTick": 4096,
                    "blockers": ["gate"],
                    "links": [
                        {
                            "id": "lift_ladder",
                            "kind": "ladder",
                            "from": [-0.5, 0.0, 0.5],
                            "to": [0.5, 8.0, 0.5],
                            "bidirectional": true
                        },
                        {
                            "id": "upper_gate",
                            "kind": "door",
                            "from": [0.5, 8.0, 0.5],
                            "to": [2.5, 8.0, 0.5],
                            "bidirectional": true,
                            "body": "upper_door"
                        }
                    ]
                },
                "levels": {
                    "version": 1, "initial": "start",
                    "shared": ["camera", "hero", "gate", "upper_door"],
                    "references": ["hero"],
                    "scenes": {"start": {}},
                    "cells": {
                        "size": 8,
                        "origins": {"start": [0, 0, 0]},
                        "focus": "hero",
                        "terrain": {"segments": 8, "seed": 3, "relief": 0.0, "ridges": 0},
                        "stream": {
                            "extent": {"min": [-1, 0, -1], "max": [1, 1, 1]},
                            "assign": true,
                            "load": 10,
                            "release": 14,
                            "budget": {"maxLive": 25, "loadsPerTick": 18, "maxEntities": 4096, "maxParked": 16}
                        }
                    }
                }
            }
        },
        "scene": {
            "schema": 1, "scene": "multi_stratum",
            "entities": [
                {"id": "camera", "name": "Eye", "components": {"Transform": {"translation": [0, 6, 12]}, "Camera": {"target": [0, 2, 0], "fov": 55}}},
                {"id": "hero", "name": "Hero", "components": {
                    "Transform": {"translation": [-2.5, 0.9, 0.5]},
                    "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}},
                    "Driver": {}
                }},
                {"id": "gate", "name": "Gate", "components": {
                    "Transform": {"translation": [-0.5, 1.0, 0.5]},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.8, 1.0, 0.8]}}
                }},
                {"id": "upper_door", "name": "UpperDoor", "components": {
                    "Transform": {"translation": [1.5, 9.0, 0.5]},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.2, 1.0, 3.0]}}
                }},
                {"id": "upper_deck", "name": "UpperDeck", "components": {
                    "Transform": {"translation": [2.0, 7.9, 0.5]},
                    "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [2.0, 0.1, 3.0]}}
                }}
            ]
        },
        "scripts": {"main": nav_script}
    })).unwrap();
    p.validate().unwrap();

    let mut r = run(&p);
    // Verify multi-stratum cells (both y=0 and y=1) are live in the assembled mesh and joined via the link.
    let mesh = r.nav.stage.as_ref().unwrap().walk.as_ref().unwrap().as_deref().unwrap();
    let tiled = mesh.tiled.as_ref().unwrap();
    assert!(
        tiled.cells.iter().any(|c| c[1] == 0) && tiled.cells.iter().any(|c| c[1] == 1),
        "expected both stratum 0 and stratum 1 live in nav mesh: {:?}",
        tiled.cells
    );
    assert!(
        tiled.joined.contains(&([0, 0, 0], [0, 1, 0])),
        "expected vertical link to join stratum [0,0,0] and [0,1,0]: {:?}",
        tiled.joined
    );

    // While gate is closed (ticks 1..59), hero cannot climb to stratum 1.
    r.advance(40).unwrap();
    let y_closed = r.state.play.as_ref().unwrap().poses["hero"].translation[1];
    assert!(y_closed < 3.0, "hero should remain on lower stratum while gate blocks link, y={y_closed}");

    // After tick 60, gate disables (without rebake) and hero climbs the ladder to stratum 1 and arrives!
    let mut arrived = false;
    for _ in 0..500 {
        r.step().unwrap();
        if r.state.play.as_ref().unwrap().state["status"] == "arrived" {
            arrived = true;
            break;
        }
    }
    assert!(
        arrived,
        "hero should arrive on upper stratum once gate opens: {}",
        r.state.play.as_ref().unwrap().state
    );
    let hero_addr = Address::new(
        live(&r).origin,
        r.state.play.as_ref().unwrap().poses["hero"].translation,
        8,
    )
    .unwrap();
    assert_eq!(hero_addr.cell, [0, 1, 0], "hero should stand in upper stratum cell [0,1,0]");
    let final_tick = r.state.tick;
    let end = r.state.digest();
    r.seek(30).unwrap();
    r.advance(final_tick - 30).unwrap();
    assert_eq!(r.state.digest(), end);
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
        {"id": "beacon--orb", "name": "BeaconOrb", "parent": "beacon", "components": {
            "Transform": {"translation": [0, 1.5, 0]},
            "Driver": {"components": {"counter": {}}, "bindings": {"orb": {"module": "orbMod"}}},
            "Visual": {"kind": "sphere", "size": [0.4, 0.4, 0.4], "color": "#00FFAA"}
        }}
    ]);
    let p: Project = serde_json::from_value(json!({
        "game": {
            "schema": 1, "id": "sdk_stream", "name": "SdkStream", "scene": "sdk_stream",
            "seed": 1, "tickLimit": 2000, "rules": "main",
            "terrain": {"form": "flat", "water": "dry"}, "environment": {},
            "play": {
                "state": {},
                "physics": {"gravity": [0, 0, 0]},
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
    r.advance(285).unwrap();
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
}

#[test]
fn package_walk_cache_is_optional_deterministic_and_preserves_replays() {
    let mut p = walker(r#"return {step(f){
        if(f.tick===3)return {level:{to:"c1_0_0",carry:{entities:["hero"],camera:true}}}
        return {state:{visited:f.tick}}
    }}"#, 12);
    assert!(cooked::bake(&p).unwrap().is_none());
    let mut cold = run(&p);
    let budget = &mut p.game.play.as_mut().unwrap().levels.as_mut().unwrap()
        .cells.as_mut().unwrap().stream.as_mut().unwrap().budget;
    budget.navigation_cache_kib = 1;
    assert!(cooked::bake(&p).unwrap().is_none());
    p.game.play.as_mut().unwrap().levels.as_mut().unwrap()
        .cells.as_mut().unwrap().stream.as_mut().unwrap().budget.navigation_cache_kib = 1024;
    let bytes = cooked::bake(&p).unwrap().unwrap();
    assert!(bytes.len() <= cooked::budget(&p));
    assert_eq!(bytes, cooked::bake(&p).unwrap().unwrap());
    let mut w = World::new(Arc::new(p.clone())).unwrap();
    assert_eq!(w.install_navigation(&bytes), 1);
    let expected = cold.stream_world().unwrap().tile([0; 3]).unwrap().unwrap();
    for _ in 0..2 {
        assert_eq!(w.tile([0; 3]).unwrap().unwrap().digest, expected.digest);
        assert_eq!(w.memo.lock().unwrap().baked, 0);
        w.trim([7, 0, 0], 0);
    }
    // Adjacent implicit cells remain available via the demand path.
    w.tile([1, 0, 0]).unwrap().unwrap();
    assert_eq!(w.memo.lock().unwrap().baked, 1);
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut cached = Run::new_with_navigation(&p, &code, 17, 0, &bytes).unwrap();
    for _ in 0..2 {
        assert_eq!(cached.recording(), cold.recording());
        cached.advance(9).unwrap();
        cold.advance(9).unwrap();
        assert_eq!(cached.recording(), cold.recording());
        cached.restart(45, 0).unwrap();
        cold.restart(45, 0).unwrap();
    }
    assert_eq!(w.install_navigation(&bytes[..bytes.len()-1]), 0);
    let mut broken = bytes.clone();
    *broken.last_mut().unwrap() ^= 1;
    assert_eq!(w.install_navigation(&broken), 0);
    assert_eq!(w.tile([0; 3]).unwrap().unwrap().digest, expected.digest);
    assert_eq!(w.memo.lock().unwrap().baked, 2);
    p.game.play.as_mut().unwrap().levels.as_mut().unwrap()
        .cells.as_mut().unwrap().terrain.as_mut().unwrap().seed += 1;
    let mut changed = World::new(Arc::new(p)).unwrap();
    assert_eq!(changed.install_navigation(&bytes), 0);
}

#[test]
fn warming_cached_neighbours_still_prepares_their_walk_tiles_within_budget() {
    let w = Arc::new(World::new(Arc::new(walker(IDLE, 12))).unwrap());
    w.tile([0; 3]).unwrap().unwrap();
    let neighbours = vec![[1, 0, 0], [-1, 0, 0]];
    for &c in &neighbours {
        assert!(w.cached(c));
        assert!(w.needs_warm(c));
    }
    // Reserve the queue so the test, like a WASM host, controls its drain.
    w.queue.lock().unwrap().running = true;
    w.warm(neighbours);
    assert_eq!(w.warm_now(1), 1);
    assert_eq!(w.warming(), 1);
    assert!(!w.needs_warm([1, 0, 0]));
    assert_eq!(w.warm_now(4), 1);
    assert_eq!(w.memo.lock().unwrap().baked, 3);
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
fn a_stream_change_restarts_a_pending_walk_even_when_the_origin_cell_stays() {
    use crate::navigation::walk::Agents;

    let mut p = walker(IDLE, 12);
    let play = p.game.play.as_mut().unwrap();
    play.navigation.as_mut().unwrap().expansions_per_tick = 2;
    play.levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap()
        .stream
        .as_mut()
        .unwrap()
        .stamps
        .clear();
    let cfg = p.game.play.as_ref().unwrap().navigation.as_ref().unwrap();
    let r = run(&p);
    let w = r.stream_world().unwrap();
    let physics = &r.state.play.as_ref().unwrap().physics;
    let terrain = &r.nav.stage.as_ref().unwrap().terrain;
    let goals =
        serde_json::from_value(json!({"hero":{"to":[3.,0.,-4.],"cell":[1,0,0],"speed":2.}}))
            .unwrap();
    // Joined spans are numbered in tile order. Dropping the middle tile
    // changes the target's number without moving either endpoint.
    let mut cells = live(&r).clone();
    cells
        .cells
        .retain(|e| [[0, 0, 0], [0, 0, 1], [1, 0, 0]].contains(&e.cell));
    assert_eq!(cells.cells.len(), 3);
    let a = content::assemble(&w, &cells, cfg).unwrap().unwrap();
    cells.cells.retain(|e| e.cell != [0, 0, 1]);
    let b = content::update_with_terrain(&a, &w, &cells, cfg, None)
        .unwrap()
        .unwrap();
    let mut nav = Agents::default();
    for tick in 1..=4 {
        nav.moves(&a, terrain, physics, tick, &goals).unwrap();
    }
    let prior = nav.report("hero").unwrap();
    assert_eq!(prior["status"], "planning", "{prior}");
    assert_eq!(prior["plans"], 1);
    let mut other: Agents = serde_json::from_value(json!(nav)).unwrap();
    // The restart keeps the count of a search budget. When the rest of it
    // does not reach the target, a whole budget follows after the wait.
    let limited = |nav: &mut Agents, mesh, ticks: std::ops::RangeInclusive<u32>, budget: usize| {
        let goals = serde_json::from_value(
            json!({"hero":{"to":[3.,0.,-4.],"cell":[1,0,0],"speed":2.,"budget":budget}}),
        )
        .unwrap();
        let mut seen = vec![];
        for tick in ticks {
            nav.moves(mesh, terrain, physics, tick, &goals).unwrap();
            let state = nav.report("hero").unwrap();
            seen.push((state["status"].as_str().unwrap().to_string(), state["blocked"]["reason"].clone()));
            if state["status"] == "moving" {
                break;
            }
        }
        (seen, nav.report("hero").unwrap()["totalExpansions"].as_u64().unwrap() as usize)
    };
    let whole = limited(&mut Agents::default(), &b, 5..=1200, 100_000).1;
    let mut tight = Agents::default();
    limited(&mut tight, &a, 1..=4, whole + 4);
    let (seen, total) = limited(&mut tight, &b, 5..=1200, whole + 4);
    assert_eq!(seen.last().unwrap().0, "moving", "{whole} {total} {:?}", seen.last());
    assert!(seen.iter().any(|s| s.1 == "expansionLimit"));
    assert_eq!(total, 2 * whole + 4);
    for tick in 5..=1200 {
        let first = nav.moves(&b, terrain, physics, tick, &goals).unwrap();
        assert_eq!(
            first,
            other.moves(&b, terrain, physics, tick, &goals).unwrap()
        );
        assert_eq!(nav, other);
        let state = nav.report("hero").unwrap();
        assert_eq!(state["plans"], 2);
        assert_eq!(state["invalidated"]["reason"], "meshChanged");
        assert!(state["expansions"].as_u64().unwrap() <= 2);
        if state["status"] == "moving" {
            return;
        }
    }
    panic!("did not resume the walk: {:?}", nav.report("hero"));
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
        let rooms = tracker.tick(game, tick);
        let now = live(&r).origin;
        let shifted = now != origin;
        origin = now;
        let level = rooms.first().map_or(0., |v| v.level);
        match game.poses.get("post") {
            Some(post) => {
                let room = &rooms[0];
                // In this tick's frame, with no speed made of a frame shift.
                assert_eq!((room.at, room.velocity), (post.translation, [0.; 3]), "{tick}");
                let home = Address::new(now, room.at, 32).unwrap();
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
    assert_eq!(tracker.tick(r.state.play.as_ref().unwrap(), 20)[0].level, 1.);
    // Scenery has no pose to follow, and the project says so.
    p.scene.entities.iter_mut().find(|e| e.id == "post").unwrap().components.body = None;
    let said = p.validate().unwrap_err();
    assert!(format!("{said:?}").contains("empty Driver"), "{said:?}");
}
