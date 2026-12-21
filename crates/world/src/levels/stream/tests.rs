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
            "armies":[],"rules":"main","terrain":{"form":"flat","water":"dry"},"environment":{},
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
            "armies":[],"rules":"main","terrain":{"form":"flat","water":"dry"},"environment":{},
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
