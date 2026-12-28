//! Streamed-world navigation tile, seam assembly, incremental update, cache, and
//! long-range follower tests (migrated from `world::levels::stream::tests`).
use super::super::{Agents, Config, Mesh, tiles, unwrap_mesh, unwrap_tile};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet as Set};
use std::sync::{Arc, Mutex};
use world::levels::cells::{Address, Cell as StreamCell};
use world::levels::stream::{Live, Region, Shelf, World, cooked};
use world::{Navigation, Project, Result, Run, cook_rules, sdk};

const IDLE: &str = "return {step(f){return {}}}";

const TRAVEL: &str = r#"return {step(f){
    const nav=f.actors.hero.navigation
    return {actors:{hero:{navigate:{to:[3,0,-4],cell:[9,0,-2],speed:12,acceptance:0.3}}},
        state:{status:nav?nav.status:"none",nav:nav||null,cell:f.level.stream.focus,long:nav&&nav.longRange?nav.longRange.status:"none",
            live:f.level.stream.live.length}}
}}"#;

fn world(src: &str, start: StreamCell, w: i32, size: u32, velocity: [f32; 3]) -> Project {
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

fn walker(src: &str, w: i32) -> Project {
    let mut p = world(src, [0, 0, 0], w, 32, [0.; 3]);
    let hero = p.scene.entities.iter_mut().find(|e| e.id == "hero").unwrap();
    hero.components.body = Some(
        serde_json::from_value(
            json!({"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}),
        )
        .unwrap(),
    );
    hero.components.transform.translation = [0., 0.9, 0.];
    let play = p.game.play.as_mut().unwrap();
    play.navigation = Some(
        serde_json::from_value(json!({"bounds":[-16,-16,16,16],"cell":1,"expansionsPerTick":4096}))
            .unwrap(),
    );
    play.physics = serde_json::from_value(json!({"gravity":[0,-9.81,0]})).unwrap();
    p
}

fn run(p: &Project) -> Run {
    crate::register_sim();
    let code = cook_rules(&sdk::link(p, &p.scripts["main"]).unwrap()).unwrap();
    Run::new(p, &code, 17, 0).unwrap()
}

fn live(r: &Run) -> &Live {
    r.active_level().unwrap().stream.as_ref().unwrap()
}

fn assemble(w: &Arc<World>, live: &Live, config: &Config) -> Result<Mesh> {
    let mut list = Vec::with_capacity(live.cells.len());
    for c in live.cells() {
        let wt = w.tile(c)?.ok_or("missing navigation tile")?;
        list.push((c, unwrap_tile(&wt)?.clone()));
    }
    let world = w.clone();
    let exists: Arc<dyn Fn(StreamCell) -> bool + Send + Sync> = Arc::new(move |c| world.exists(c));
    tiles::assemble_in(
        config,
        w.size(),
        live.origin,
        w.initial,
        w.project.game.environment.water_y,
        None,
        &list,
        exists,
    )
}

fn update(prev: &Mesh, w: &Arc<World>, live: &Live, config: &Config) -> Result<Mesh> {
    let mut list = Vec::with_capacity(live.cells.len());
    for c in live.cells() {
        let wt = w.tile(c)?.ok_or("missing navigation tile")?;
        list.push((c, unwrap_tile(&wt)?.clone()));
    }
    let world = w.clone();
    let exists: Arc<dyn Fn(StreamCell) -> bool + Send + Sync> = Arc::new(move |c| world.exists(c));
    tiles::update_in(
        prev,
        config,
        w.size(),
        live.origin,
        w.initial,
        w.project.game.environment.water_y,
        None,
        &list,
        exists,
    )
}

/// Two regions that hold the same, bit by bit.
fn assert_same(a: &Mesh, b: &Mesh, what: &str) {
    assert_eq!(a.revision, b.revision, "{what}");
    let (s, t) = (a.tiled.as_ref().unwrap(), b.tiled.as_ref().unwrap());
    assert_eq!((s.origin, &s.cells, &s.ranges), (t.origin, &t.cells, &t.ranges), "{what}");
    assert_eq!((&s.joined, &s.once), (&t.joined, &t.once), "{what}");
    assert!(a.layers.keys().eq(b.layers.keys()), "{what}");
    for (a, b) in a.layers.values().zip(b.layers.values()) {
        assert_eq!(a.len(), b.len(), "{what}");
        assert_eq!(json!([a.stats, a.links]), json!([b.stats, b.links]), "{what}");
        for n in 0..a.len() as u32 {
            let (v, w) = (a.span(n), b.span(n));
            assert_eq!((v.column, v.support), (w.column, w.support), "{what} span {n}");
            let bits = |p: [f32; 3]| p.map(f32::to_bits);
            assert_eq!((bits(v.at), bits(v.normal)), (bits(w.at), bits(w.normal)), "{what} span {n}");
            assert!(a.edges(n).eq(b.edges(n)), "{what} span {n}");
        }
        assert!((0..a.grid.count()).all(|c| a.column(c) == b.column(c)), "{what}");
    }
}

#[test]
fn restart_reuses_only_the_matching_catalog_and_reopens_the_original_region() {
    crate::register_sim();
    let p = walker(
        r#"return {step(f){
        if(f.tick===3)return {level:{to:"c1_0_0",carry:{entities:["hero"],camera:true}}}
        return {state:{visited:f.tick}}
    }}"#,
        12,
    );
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
    other
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap()
        .terrain
        .as_mut()
        .unwrap()
        .seed += 1;
    let new_run = Run::new(&other, &code, 45, 0).unwrap();
    assert!(!Arc::ptr_eq(&original, &new_run.stream_world().unwrap()));
    assert_ne!(
        original.tile([0; 3]).unwrap().unwrap().digest(),
        new_run
            .stream_world()
            .unwrap()
            .tile([0; 3])
            .unwrap()
            .unwrap()
            .digest()
    );

    // Nothing keeps a world after its last run but the cell that another thread may be preparing.
    let world = Arc::downgrade(&original);
    drop((r, copy, original, warm));
    assert!((0..2000).any(|_| world.strong_count() == 0 || { std::thread::sleep(std::time::Duration::from_millis(10)); false }));
}

#[test]
fn tiles_join_at_seams_into_one_region_mesh() {
    crate::register_sim();
    let p = walker(IDLE, 12);
    p.validate().unwrap();
    let w = Arc::new(World::new(Arc::new(p.clone())).unwrap());
    let a = w.tile([0, 0, 0]).unwrap().unwrap();
    let b = w.tile([1, 0, 0]).unwrap().unwrap();
    assert_eq!(a.side(), 32);
    assert!(
        a.spans() > 600 && a.seams() > 40,
        "{} {}",
        a.spans(),
        a.seams()
    );
    // The same tile from a cold world is identical.
    let again = Arc::new(World::new(Arc::new(p.clone())).unwrap());
    assert_eq!(again.tile([1, 0, 0]).unwrap().unwrap().digest(), b.digest());
    let live_set = Live::open(
        &w,
        [0, 0, 0],
        &[Address::new([0; 3], [0., 0., 0.], 32).unwrap()],
    );
    let config = p.game.play.as_ref().unwrap().navigation.clone().unwrap();
    let mesh = assemble(&w, &live_set, &config).unwrap();
    let t = mesh.tiled.as_ref().unwrap();
    assert_eq!(t.cells.len(), 9);
    // Every pair of horizontally adjacent live cells shares a seam.
    // Diagonal neighbours join through corner edges too.
    let adjacent = t
        .cells
        .iter()
        .flat_map(|a| t.cells.iter().map(move |b| (*a, *b)))
        .filter(|(a, b)| a < b && (a[0].abs_diff(b[0]) + a[2].abs_diff(b[2])) == 1)
        .collect::<Vec<_>>();
    assert_eq!(adjacent.len(), 12);
    assert!(
        adjacent.iter().all(|p| t.joined.contains(p)) && t.joined.len() == 20,
        "{}",
        t.joined.len()
    );
    // Shifting the origin moves the mesh but not its topology.
    let moved = Live::open(
        &w,
        [1, 0, 0],
        &[Address::new([1, 0, 0], [-32., 0., 0.], 32).unwrap()],
    );
    let other = assemble(&w, &moved, &config).unwrap();
    assert_eq!(other.tiled.as_ref().unwrap().joined, t.joined);
}

#[test]
fn a_follower_routes_to_a_cell_that_was_unloaded_when_asked() {
    crate::register_sim();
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
    assert_eq!(
        s["status"], "arrived",
        "{s} after {ticks} ticks, saw {statuses:?}"
    );
    assert!(
        statuses.contains("seam") && statuses.contains("local"),
        "{statuses:?}"
    );
    let l = live(&r);
    let hero = Address::new(
        l.origin,
        r.state.play.as_ref().unwrap().poses["hero"].translation,
        32,
    )
    .unwrap();
    assert_eq!(hero.cell, [9, 0, -2]);
    // The destination snaps to the nearest 1 m walk column.
    assert!(
        (hero.local[0] - 3.).abs() <= 0.75 && (hero.local[2] + 4.).abs() <= 0.75,
        "{hero:?}"
    );
    assert!(l.rebases >= 3);
    assert!(r.events.iter().all(|e| e.kind != "level.loaded"));
    // The same route under delayed, cold loads ends in the same state.
    let mut q = run(&p);
    q.stream_world()
        .unwrap()
        .delay
        .store(25, std::sync::atomic::Ordering::Relaxed);
    for _ in 0..ticks {
        q.step().unwrap();
        if q.state.tick % 11 == 0 {
            q.stream_world().unwrap().trim([i32::MIN, 0, 0], 0)
        }
    }
    assert_eq!(q.state.digest(), r.state.digest());
}

/// Cells leave with their distance to the focus in height too, whether or not
/// the frame origin follows it.
#[test]
fn a_focus_that_flies_out_of_reach_of_every_cell_can_come_back() {
    let source = r#"return {step(f){
        const s=f.level.stream,t=f.tick,up=t<130?t-20:239-t,nav=f.actors.hero.navigation
        // The first ticks settle the hero on the ground.
        const base=t<20?f.actors.hero.translation[1]:f.state.base
        const hero=t>=20&&t<240?{translation:[0,base+up-s.origin[1]*32,0]}:{navigate:{to:t<20?[0,0,0]:[3,0,-4],cell:t<20?[0,0,0]:[1,0,0],speed:12,acceptance:0.3}}
        return {actors:{hero,guide:{navigate:{to:[3,0,-4],cell:[2,0,0],speed:6,acceptance:0.3}}},
            state:{base,live:s.live.length,layer:s.origin[1],status:nav?nav.status:"none"}}
    }}"#;
    for recenter in [1, 8] {
        let mut p = walker(source, 12);
        let mut guide = p.scene.entities.iter().find(|e| e.id == "hero").unwrap().clone();
        guide.id = "guide".into();
        guide.components.transform.translation = [4., 0.9, 0.];
        p.scene.entities.push(guide);
        let levels = p.game.play.as_mut().unwrap().levels.as_mut().unwrap();
        levels.shared.push("guide".into());
        levels.cells.as_mut().unwrap().stream.as_mut().unwrap().recenter = Some(recenter);
        let mut r = run(&p);
        let (mut least, mut top) = (usize::MAX, 0);
        for _ in 0..600 {
            r.step().unwrap();
            least = least.min(live(&r).cells.len());
            top = top.max(live(&r).origin[1]);
        }
        assert_eq!((least, top > 0), (0, recenter == 1));
        assert!(live(&r).cells.len() >= 6 && live(&r).origin[1] == 0);
        let state = &r.state.play.as_ref().unwrap().state;
        assert_eq!(state["status"], "arrived", "{state:?}");
        // The mesh that grew back is the one a fresh start would build.
        let (w, config) = (r.stream_world().unwrap(), p.game.play.as_ref().unwrap().navigation.clone().unwrap());
        let empty = Live { cells: vec![], ..live(&r).clone() };
        let none = assemble(&w, &empty, &config).unwrap();
        assert!(none.layers.values().all(|l| l.len() == 0));
        assert_eq!(update(&none, &w, live(&r), &config).unwrap().revision, assemble(&w, live(&r), &config).unwrap().revision);
        let recording = r.recording();
        let mut again = run(&p);
        again.restore(&recording).unwrap();
        assert_eq!(again.recording(), recording);
    }
}

#[test]
fn to_level_names_a_streamed_cell_like_a_cell_goal() {
    crate::register_sim();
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
fn streamed_cells_stamp_nested_scene_graph_prefabs_and_bake_child_colliders() {
    crate::register_sim();
    let stamps = json!([
        {"id":"tower","prefab":"watchtower","count":1,"seed":7,"margin":4,"spacing":4,"yaw":true,"skipInitial":false}
    ]);
    let stream = json!({
        "extent":{"min":[-4,0,-4],"max":[6,0,4]},
        "assign":true,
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
    }))
    .unwrap();
    p.validate().unwrap();
    let w = World::new(Arc::new(p.clone())).unwrap();
    let c0 = w.content([0, 0, 0]).unwrap();
    // Stamped nested prefab expanded into root + pillar + lantern, all grouped under one tree.
    assert_eq!(c0.trees.len(), 1);
    assert_eq!(c0.trees[0].1 - c0.trees[0].0, 3);
    let root_e = c0
        .entities
        .iter()
        .find(|e| e.parent.is_none())
        .expect("tower root");
    let pillar_e = c0
        .entities
        .iter()
        .find(|e| e.id.ends_with("--pillar"))
        .expect("tower pillar child");
    let lantern_e = c0
        .entities
        .iter()
        .find(|e| e.id.ends_with("--lantern"))
        .expect("tower lantern child");
    assert_eq!(pillar_e.parent.as_deref(), Some(root_e.id.as_str()));
    assert_eq!(lantern_e.parent.as_deref(), Some(root_e.id.as_str()));
    // Per-cell navigation tile bakes without error and reflects the composed static child body.
    let tile = w.tile([0, 0, 0]).unwrap().expect("baked streamed nav tile");
    assert!(tile.spans() > 0);
    // Run across multiple cell borders and rebases smoothly without level.to cuts, with exact seek replay.
    let mut r = run(&p);
    assert!(
        r.state
            .play
            .as_ref()
            .unwrap()
            .physics
            .body(&pillar_e.id)
            .is_some(),
        "initial stamped nested child static collider should be live in physics"
    );
    for _ in 0..240 {
        r.step().unwrap();
    }
    assert!(
        live(&r).rebases >= 2,
        "expected seamless rebases across cell borders"
    );
    assert!(
        r.events
            .iter()
            .all(|e| e.kind != "level.loaded" && e.kind != "level.requested")
    );
    // Initial cell [0,0,0] was released far behind hero; newly streamed neighbor cells have live child pillars.
    let play = r.state.play.as_ref().unwrap();
    assert!(
        play.physics.body(&pillar_e.id).is_none(),
        "released cell child collider should be unloaded"
    );
    assert!(
        play.poses
            .keys()
            .any(|k| k.ends_with("--pillar") && play.physics.body(k).is_some()),
        "newly streamed cells should have live nested child static colliders"
    );
    let end = r.state.digest();
    r.seek(60).unwrap();
    r.advance(180).unwrap();
    assert_eq!(r.state.digest(), end);
}

#[test]
fn incremental_region_update_matches_fresh_rebuild_and_works_only_around_new_cells() {
    crate::register_sim();
    use tiles::RIMS;
    let p = walker(TRAVEL, 40);
    let mut warm = run(&p);
    let mut cold = run(&p);
    let mut incremental_builds = 0usize;
    let mut compared_meshes = 0usize;
    let mut routes = 0usize;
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
                let inc_mesh = unwrap_mesh(
                    warm.nav
                        .stage
                        .as_ref()
                        .unwrap()
                        .walk
                        .as_ref()
                        .unwrap()
                        .as_deref()
                        .unwrap(),
                )
                .unwrap();
                let fresh_mesh = unwrap_mesh(
                    fresh_nav
                        .stage
                        .as_ref()
                        .unwrap()
                        .walk
                        .as_ref()
                        .unwrap()
                        .as_deref()
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    inc_mesh.revision, fresh_mesh.revision,
                    "mesh revision mismatch at tick {tick}"
                );
                assert_eq!(inc_mesh.config.bounds, fresh_mesh.config.bounds);
                assert_same(inc_mesh, fresh_mesh, &format!("tick {tick}"));
                assert_eq!(
                    inc_mesh.tiled.as_ref().unwrap().cells,
                    fresh_mesh.tiled.as_ref().unwrap().cells
                );
                assert_eq!(
                    inc_mesh.tiled.as_ref().unwrap().joined,
                    fresh_mesh.tiled.as_ref().unwrap().joined
                );
                let play = warm.state.play.as_ref().unwrap();
                let terrain = &warm.nav.stage.as_ref().unwrap().terrain;
                // A plain route doesn't merge the polygons of the whole region.
                let [x, _, z] = play.physics.pose("hero").unwrap().translation;
                let to = [x, terrain.height(x, z - 3.), z - 3.];
                let ask = serde_json::from_value(json!({"actor":"hero","to":to})).unwrap();
                let route = inc_mesh.route(terrain, &play.physics, &ask, usize::MAX).unwrap();
                routes += (route["reachable"] == true) as usize;
                assert!(inc_mesh.layers.values().all(|l| l.lazy.0.get().is_none()));
                // Inspect JSON checks lazy polygons, portals, stats, and span counts.
                for p_name in inc_mesh.config.profiles.keys() {
                    let inc_info = inc_mesh
                        .inspect(terrain, &play.physics, p_name, None, true)
                        .unwrap();
                    let fresh_info = fresh_mesh
                        .inspect(terrain, &play.physics, p_name, None, true)
                        .unwrap();
                    assert_eq!(
                        inc_info, fresh_info,
                        "mesh inspect mismatch at tick {tick}"
                    );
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
                        assert_eq!(
                            a["rows"], b["rows"],
                            "span rows mismatch at tick {tick} offset {offset}"
                        );
                    }
                    let pa = inc_mesh
                        .page(terrain, &play.physics, p_name, None, "polygons", (0, 256))
                        .unwrap();
                    let pb = fresh_mesh
                        .page(terrain, &play.physics, p_name, None, "polygons", (0, 256))
                        .unwrap();
                    assert_eq!(pa, pb, "polygon merge mismatch at tick {tick}");
                }
                compared_meshes += 1;
            }
            prev_region = now_region;
        }
    }
    assert!(
        incremental_builds >= 8,
        "expected >=8 incremental updates, got {incremental_builds}"
    );
    assert!(routes > 0, "no route was found");
    assert!(
        live(&warm).rebases >= 1,
        "expected at least one rebase during parity walk"
    );

    // Verify seek and recording restore match warm incremental state bit-for-bit.
    let end = warm.state.digest();
    let rec = warm.recording();
    warm.seek(120).unwrap();
    warm.advance(530).unwrap();
    assert_eq!(warm.state.digest(), end);
    let mut restored = run(&p);
    restored.restore(&rec).unwrap();
    assert_eq!(restored.state.digest(), end);

    // The update from a region without its last cell joins that cell and those
    // beside it. A fresh build joins every cell. Counted, since a busy machine
    // can make either one the slower.
    let w = warm.stream_world().unwrap();
    let cur = live(&warm).clone();
    let mut alt = cur.clone();
    let added = alt.cells.pop().unwrap().cell;
    let all = cur.cells.len();
    let beside = |c: &StreamCell| c[0].abs_diff(added[0]) <= 1 && c[2].abs_diff(added[2]) <= 1;
    let near = cur.cells().iter().filter(|c| beside(c)).count();
    let joined = |build: &dyn Fn() -> Navigation| {
        let before = RIMS.get();
        let nav = build();
        (
            RIMS.get() - before,
            nav.stage
                .unwrap()
                .level
                .as_ref()
                .unwrap()
                .stream
                .as_ref()
                .unwrap()
                .stats["incremental"]
                .clone(),
        )
    };
    Region::build_fresh(&w, &alt, None).unwrap();
    assert_eq!(
        joined(&|| Region::navigation(&w, &cur).unwrap()),
        (near, json!(true))
    );
    assert_eq!(
        joined(&|| Region::build_fresh(&w, &cur, None).unwrap().1),
        (all, json!(false))
    );
    assert!(near > 1 && near < all / 2 + 1, "{near} of {all}");
}

#[test]
fn packed_tiles_shrink_memory_and_support_multistratum_nav_links_and_blockers() {
    crate::register_sim();
    // 1) Packed tile memory reduction: 32x32 1m tile should be well under 60 KB (down from ~512 KB).
    let base_walk = walker(IDLE, 12);
    let w_base = Arc::new(World::new(Arc::new(base_walk)).unwrap());
    let tile = w_base.tile([0, 0, 0]).unwrap().unwrap();
    assert!(
        tile.spans() >= 900,
        "expected >=900 spans, got {}",
        tile.spans()
    );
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
    }))
    .unwrap();
    p.validate().unwrap();

    let mut r = run(&p);
    // Verify multi-stratum cells (both y=0 and y=1) are live in the assembled mesh and joined via the link.
    let mesh = unwrap_mesh(
        r.nav
            .stage
            .as_ref()
            .unwrap()
            .walk
            .as_ref()
            .unwrap()
            .as_deref()
            .unwrap(),
    )
    .unwrap();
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

    // Whichever cells come and go, and wherever the frame moves, an update gives what a fresh build
    // does. Some seams are known on one side only, as after bakes that round differently.
    let w = r.stream_world().unwrap();
    let config = p.game.play.as_ref().unwrap().navigation.clone().unwrap();
    let every = (-1..=1).flat_map(|x| (0..=1).flat_map(move |y| (-1..=1).map(move |z| [x, y, z])));
    let every = every
        .map(|c| {
            let mut v: serde_json::Value =
                serde_json::from_slice(&w.tile(c).unwrap().unwrap().to_json_bytes().unwrap()).unwrap();
            for kind in ["seams_ortho", "seams_diag"] {
                let mut k = c[0] + 3 * c[2];
                v["layers"]["walk"][kind].as_array_mut().unwrap().retain(|_| {
                    k += 1;
                    k % 7 != 0
                });
            }
            (c, Arc::new(serde_json::from_value::<tiles::Tile>(v).unwrap()))
        })
        .collect::<Vec<_>>();
    let exists: Arc<dyn Fn(StreamCell) -> bool + Send + Sync> = Arc::new(|_| true);
    let mut seed = 5u32;
    let mut roll = |n: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) % n
    };
    let mut on = vec![false; every.len()];
    let mut origin = [0; 3];
    let mut prev = None::<Mesh>;
    let mut linked = 0;
    for round in 0..60 {
        for _ in 0..=roll(6) {
            let k = roll(on.len() as u32) as usize;
            on[k] = !on[k];
        }
        if roll(3) == 0 {
            origin = [roll(3) as i32 - 1, roll(9) as i32 - 4, roll(3) as i32 - 1];
        }
        let list = every.iter().zip(&on).filter(|(_, on)| **on).map(|(t, _)| t.clone()).collect::<Vec<_>>();
        let fresh = tiles::assemble_in(&config, 8, origin, [0; 3], -10., None, &list, exists.clone()).unwrap();
        if let Some(prev) = &prev {
            let next =
                tiles::update_in(prev, &config, 8, origin, [0; 3], -10., None, &list, exists.clone()).unwrap();
            assert_same(&next, &fresh, &format!("round {round}"));
        }
        let l = &fresh.layers["walk"];
        // A seam that only one side knows still joins both ways.
        let back = |n: u32, e: &super::super::graph::Edge| l.edges(e.to).any(|b| b.to == n && b.link == e.link);
        assert!((0..l.len() as u32).all(|n| l.edges(n).all(|e| back(n, &e))), "round {round}");
        linked += usize::from((0..l.len() as u32).any(|n| l.edges(n).any(|e| e.link.is_some())));
        prev = Some(fresh);
    }
    assert!((10..50).contains(&linked), "{linked}");

    // While gate is closed (ticks 1..59), hero cannot climb to stratum 1.
    r.advance(40).unwrap();
    let y_closed = r.state.play.as_ref().unwrap().poses["hero"].translation[1];
    assert!(
        y_closed < 3.0,
        "hero should remain on lower stratum while gate blocks link, y={y_closed}"
    );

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
    assert_eq!(
        hero_addr.cell,
        [0, 1, 0],
        "hero should stand in upper stratum cell [0,1,0]"
    );
    let final_tick = r.state.tick;
    let end = r.state.digest();
    r.seek(30).unwrap();
    r.advance(final_tick - 30).unwrap();
    assert_eq!(r.state.digest(), end);
}

#[test]
fn package_walk_cache_is_optional_deterministic_and_preserves_replays() {
    crate::register_sim();
    let mut p = walker(
        r#"return {step(f){
        if(f.tick===3)return {level:{to:"c1_0_0",carry:{entities:["hero"],camera:true}}}
        return {state:{visited:f.tick}}
    }}"#,
        12,
    );
    assert!(cooked::bake(&p).unwrap().is_none());
    let mut cold = run(&p);
    let budget = &mut p
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap()
        .stream
        .as_mut()
        .unwrap()
        .budget;
    budget.navigation_cache_kib = 1;
    assert!(cooked::bake(&p).unwrap().is_none());
    p.game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap()
        .stream
        .as_mut()
        .unwrap()
        .budget
        .navigation_cache_kib = 1024;
    let bytes = cooked::bake(&p).unwrap().unwrap();
    assert!(bytes.len() <= cooked::budget(&p));
    assert_eq!(bytes, cooked::bake(&p).unwrap().unwrap());

    // Verify tile JSON serialization roundtrip and cache validation directly.
    let expected = cold.stream_world().unwrap().tile([0; 3]).unwrap().unwrap();
    let raw_tile = expected.to_json_bytes().unwrap();
    let decoded = world::navigation::walk::tiles::Tile::from_json_bytes(&raw_tile).unwrap();
    let cfg = p.game.play.as_ref().unwrap().navigation.as_ref().unwrap();
    assert!(decoded.valid_cache(cfg, 32));
    assert_eq!(decoded.digest(), expected.digest());
    // A damaged tile is refused as it is read, before it takes the memory that it asks for.
    let whole: serde_json::Value = serde_json::from_slice(&raw_tile).unwrap();
    for (path, bad) in [
        ("/side", json!(4_000_000_000u32)),
        ("/margin", json!(4_000_000_000u32)),
        ("/layers/walk/columns/0", json!(40_000)),
        ("/layers/walk/mask/0", json!(255)),
    ] {
        let mut v = whole.clone();
        *v.pointer_mut(path).unwrap() = bad;
        let bytes = serde_json::to_vec(&v).unwrap();
        assert!(world::navigation::walk::tiles::Tile::from_json_bytes(&bytes).is_err(), "{path}");
    }

    // Run::new_with_navigation installs the archive, matches cold replays, and rejects corrupt/mismatched archives safely.
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut cached = Run::new_with_navigation(&p, &code, 17, 0, &bytes).unwrap();
    assert_eq!(
        cached.stream_world().unwrap().tile([0; 3]).unwrap().unwrap().digest(),
        expected.digest()
    );
    for _ in 0..2 {
        assert_eq!(cached.recording(), cold.recording());
        cached.advance(9).unwrap();
        cold.advance(9).unwrap();
        assert_eq!(cached.recording(), cold.recording());
        cached.restart(45, 0).unwrap();
        cold.restart(45, 0).unwrap();
    }

    // Truncated or bit-flipped navigation cache falls back cleanly to cold baking with identical results.
    let truncated = Run::new_with_navigation(&p, &code, 17, 0, &bytes[..bytes.len() - 1]).unwrap();
    assert_eq!(
        truncated.stream_world().unwrap().tile([0; 3]).unwrap().unwrap().digest(),
        expected.digest()
    );
    let mut broken = bytes.clone();
    *broken.last_mut().unwrap() ^= 1;
    let mut fallback = Run::new_with_navigation(&p, &code, 17, 0, &broken).unwrap();
    fallback.advance(9).unwrap();
    let mut fresh = Run::new(&p, &code, 17, 0).unwrap();
    fresh.advance(9).unwrap();
    assert_eq!(fallback.recording(), fresh.recording());

    // Changed terrain seed rejects the stale archive and falls back to cold baking for the new seed.
    let mut changed = p.clone();
    changed
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .cells
        .as_mut()
        .unwrap()
        .terrain
        .as_mut()
        .unwrap()
        .seed += 1;
    let changed_run = Run::new_with_navigation(&changed, &code, 17, 0, &bytes).unwrap();
    let changed_cold = Run::new(&changed, &code, 17, 0).unwrap();
    assert_eq!(
        changed_run
            .stream_world()
            .unwrap()
            .tile([0; 3])
            .unwrap()
            .unwrap()
            .digest(),
        changed_cold
            .stream_world()
            .unwrap()
            .tile([0; 3])
            .unwrap()
            .unwrap()
            .digest()
    );
    assert_ne!(
        changed_run
            .stream_world()
            .unwrap()
            .tile([0; 3])
            .unwrap()
            .unwrap()
            .digest(),
        expected.digest()
    );
}

#[derive(Default)]
struct Kept(Mutex<BTreeMap<String, Vec<u8>>>);
impl Shelf for Kept {
    fn find(&self, name: &str) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(name).cloned()
    }
    fn keep(&self, name: &str, tile: &[u8]) {
        self.0.lock().unwrap().insert(name.into(), tile.into());
    }
}

#[test]
fn an_edit_bakes_only_the_tiles_that_it_reaches() {
    crate::register_sim();
    let shelf = Arc::new(Kept::default());
    // Opens a world, compares its 5 x 5 tiles with those of one that keeps none, and
    // returns how many it had to bake.
    let bakes = |p: &Project| {
        let open = || World::new(Arc::new(p.clone())).unwrap();
        let (kept, alone) = (open().shelved(shelf.clone()), open());
        for c in (-2..=2).flat_map(|x| (-2..=2).map(move |z| [x, 0, z])) {
            let [a, b] = [&kept, &alone].map(|w| w.tile(c).unwrap().unwrap().to_json_bytes().unwrap());
            assert!(a == b, "{c:?}");
        }
        assert_eq!(alone.baked(), 25);
        kept.baked()
    };
    let mut p = walker(IDLE, 12);
    assert_eq!((bakes(&p), bakes(&p)), (25, 0));
    p.scripts.insert("main".into(), TRAVEL.into());
    p.game.play.as_mut().unwrap().navigation.as_mut().unwrap().bounds = [-9., -9., 9., 9.];
    assert_eq!(bakes(&p), 0, "neither goes into a tile");

    // A wall in a corner cell reaches the margin of the cells beside it.
    let mut wall = p.scene.entities[0].clone();
    wall.id = "wall".into();
    wall.components = serde_json::from_value(json!({"Transform":{"translation":[64,1,64]},
        "Body":{"kind":"static","shape":{"type":"box","halfExtents":[4,1,0.5]}}}))
    .unwrap();
    p.scene.entities.push(wall);
    assert_eq!((bakes(&p), bakes(&p)), (4, 0));
    p.scene.entities.last_mut().unwrap().components.transform.translation[0] += 0.5;
    assert_eq!(bakes(&p), 4);

    let edits: [fn(&mut Project); 4] = [
        |p| p.game.environment.water_y -= 1.,
        |p| p.game.terrain.as_mut().unwrap().elevation += 0.5,
        |p| p.game.play.as_mut().unwrap().levels.as_mut().unwrap().cells.as_mut().unwrap().terrain.as_mut().unwrap().seed += 1,
        |p| p.game.play.as_mut().unwrap().navigation.as_mut().unwrap().profiles.values_mut().for_each(|v| v.radius += 0.1),
    ];
    for edit in edits {
        let mut p = p.clone();
        edit(&mut p);
        assert_eq!((bakes(&p), bakes(&p)), (25, 0));
    }
    for tile in shelf.0.lock().unwrap().values_mut() {
        tile.truncate(tile.len() / 2);
    }
    assert_eq!((bakes(&p), bakes(&p)), (25, 0), "damaged");
}

#[test]
fn warming_cached_neighbours_still_prepares_their_walk_tiles_within_budget() {
    crate::register_sim();
    let w = Arc::new(World::new(Arc::new(walker(IDLE, 12))).unwrap());
    let origin = w.tile([0; 3]).unwrap().unwrap();
    assert!(origin.spans() > 0);
    let neighbours = vec![[1, 0, 0], [-1, 0, 0]];
    for &c in &neighbours {
        assert!(w.cached(c));
    }
    w.warm(neighbours.clone());
    while w.warming() > 0 {
        w.warm_now(1);
    }
    // Both neighbours have valid deterministic walk tiles after warming.
    let cold = Arc::new(World::new(Arc::new(walker(IDLE, 12))).unwrap());
    for c in neighbours {
        let a = w.tile(c).unwrap().unwrap();
        let b = cold.tile(c).unwrap().unwrap();
        assert_eq!(a.digest(), b.digest());
        assert!(a.spans() > 0);
    }
}

#[test]
fn a_stream_change_restarts_a_pending_walk_even_when_the_origin_cell_stays() {
    crate::register_sim();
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
    let a = assemble(&w, &cells, cfg).unwrap();
    cells.cells.retain(|e| e.cell != [0, 0, 1]);
    let b = update(&a, &w, &cells, cfg).unwrap();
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
            seen.push((
                state["status"].as_str().unwrap().to_string(),
                state["blocked"]["reason"].clone(),
            ));
            if state["status"] == "moving" {
                break;
            }
        }
        (
            seen,
            nav.report("hero").unwrap()["totalExpansions"]
                .as_u64()
                .unwrap() as usize,
        )
    };
    let whole = limited(&mut Agents::default(), &b, 5..=1200, 100_000).1;
    let mut tight = Agents::default();
    limited(&mut tight, &a, 1..=4, whole + 4);
    let (seen, total) = limited(&mut tight, &b, 5..=1200, whole + 4);
    assert_eq!(
        seen.last().unwrap().0,
        "moving",
        "{whole} {total} {:?}",
        seen.last()
    );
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
fn cached_walk_floors_follow_referenced_stamp_bodies() {
    crate::register_sim();
    let mut data = serde_json::to_value(walker("return {step(f){return {}}}", 5)).unwrap();
    let stream = &mut data["game"]["play"]["levels"]["cells"]["stream"];
    stream["budget"]["navigationCacheKib"] = json!(512);
    stream["stamps"][0]["skipInitial"] = json!(false);
    let source: Project = serde_json::from_value(data.clone()).unwrap();
    let bytes = cooked::bake(&source).unwrap().unwrap();
    let tile = |r: &Run| r.stream_world().unwrap().tile([0; 3]).unwrap().unwrap().digest().to_owned();
    let before = tile(&run(&source));

    data["scene"]["prefabs"]["unused"] = json!({"Body":{"kind":"static"}});
    data["scene"]["prefabs"]["crate"]["Visual"]["color"] = json!("#ff00ff");
    let painted: Project = serde_json::from_value(data.clone()).unwrap();
    assert_eq!(painted.simulation_id(), source.simulation_id());

    data["scene"]["prefabs"]["crate"]["Body"]["shape"]["halfExtents"][0] = json!(1.6);
    let changed: Project = serde_json::from_value(data).unwrap();
    let after = tile(&run(&changed));
    assert_ne!(before, after);
    let code = cook_rules(&sdk::link(&changed, &changed.scripts["main"]).unwrap()).unwrap();
    let loaded = Run::new_with_navigation(&changed, &code, 17, 0, &bytes).unwrap();
    assert_eq!(tile(&loaded), after);
    assert_ne!(changed.simulation_id(), source.simulation_id());
}
