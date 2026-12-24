use super::*;
use crate::levels::cells::{Address, Grid};

fn base() -> Value {
    json!({
        "size":32,
        "origins":{"dock":[2000000000,0,-1900000000],"hall":[2000000001,0,-1900000000]},
        "focus":"hero",
        "prefetch":{"distance":3,"release":6,"lingerTicks":4},
        "rates":{"neighborTicks":5,"distantTicks":40},
        "tracks":{
            "mill":{"entity":"inside","from":0,"to":9,"everyTicks":3,"scope":"unloaded"},
            "bells":{"entity":"marker","from":100,"to":87,"step":-3,"everyTicks":2},
            "desk":{"entity":"inside","to":100,"everyTicks":1,"scope":"resident"}
        }
    })
}
fn scene(src: &str, cfg: Value) -> Project {
    let mut p = fixture(src);
    p.scene
        .entities
        .iter_mut()
        .find(|e| e.id == "hero")
        .unwrap()
        .components
        .transform
        .translation[0] = 14.125;
    p.game.play.as_mut().unwrap().levels.as_mut().unwrap().cells =
        Some(serde_json::from_value(cfg).unwrap());
    p
}

#[test]
fn cell_address_preserves_sub_meter_offsets_at_global_extremes() {
    let grid: Grid = serde_json::from_value(base()).unwrap();
    let a = Address::new([2_000_000_000, 0, -1_900_000_000], [16., -16., -16.125], 32).unwrap();
    assert_eq!(a.cell, [2_000_000_001, 0, -1_900_000_001]);
    assert_eq!(a.local, [-16., -16., 15.875]);
    let p = [15.96875, -0.015625, 0.75];
    let q = grid.rebase("dock", "hall", p).unwrap();
    assert_eq!(q, [-16.03125, -0.015625, 0.75]);
    assert_eq!(grid.rebase("hall", "dock", q), Ok(p));
    assert_eq!(grid.neighbors("dock"), vec!["hall"]);
    assert!(Address::new([i32::MAX, 0, 0], [17., 0., 0.], 32).is_err());
    assert!(Address::new([0; 3], [f32::INFINITY, 0., 0.], 32).is_err());
    assert!(a.relative([i32::MIN, 0, i32::MAX], 32).is_err());
    assert!(a.relative([0; 3], 0).is_err());
}

const CROSSING: &str = r#"return {step(f){
    const d=f.level.distant
    if(f.tick===5)return {level:{to:"hall",carry:{entities:["hero"],camera:true,rebase:true}}}
    if(f.tick===7)return {state:{atEntry:d.mill.value,visible:f.level.refs.inside.status,
         position:f.actors.hero.translation[0],clock:f.level.cell.tick}}
    if(f.tick===10)return {level:{to:"dock",carry:{entities:["hero"],camera:true,rebase:true}}}
    return {}
}}"#;

#[test]
fn handoff_flushes_batches_and_keeps_world_space_motion() {
    let p = scene(CROSSING, base());
    p.validate().unwrap();
    preflight(&p).unwrap();
    let mut r = run(&p);
    assert_eq!(
        r.level_view().unwrap()["cell"]["origin"],
        base()["origins"]["dock"]
    );
    r.advance(2).unwrap();
    let view = r.level_view().unwrap();
    assert_eq!(view["cell"]["warm"], "hall");
    assert_eq!(view["refs"]["inside"]["status"], "unloaded");
    assert_eq!(view["distant"]["mill"]["updates"], 0);
    assert!(!game(&r).poses.contains_key("inside"));
    r.prepare_level();
    r.advance(4).unwrap();
    assert_eq!(r.level_view().unwrap()["distant"]["mill"]["value"], 1);
    let x = game(&r).poses["hero"].translation[0];
    r.step().unwrap();
    assert_eq!(status(&r).id, "hall");
    let g = game(&r);
    assert_eq!(g.state["clock"], 6);
    assert_eq!(g.state["atEntry"], 2);
    assert_eq!(g.state["visible"], "loaded");
    assert!((g.state["position"].as_f64().unwrap() - (x - 32.) as f64).abs() < 1e-5);
    assert!((g.poses["hero"].translation[0] - (x - 32. + 0.05)).abs() < 1e-4);
    assert_eq!(g.camera.eye, [-32., 4., 8.]);
    assert_eq!(g.camera.target, [-32., 0., 0.]);
    assert_eq!(r.level_view().unwrap()["distant"]["mill"]["running"], false);
    r.advance(5).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(game(&r).camera.eye, [0., 4., 8.]);
    assert_eq!(r.level_view().unwrap()["distant"]["desk"]["value"], 5);
    r.advance(40).unwrap();
    let view = r.level_view().unwrap();
    assert_eq!(view["distant"]["mill"]["completedAt"], 32);
    assert_eq!(view["distant"]["bells"]["value"], 87);
    assert_eq!(view["distant"]["bells"]["completedAt"], 10);
    assert_eq!(view["distant"]["desk"]["value"], 5);
    assert_eq!(
        r.events
            .iter()
            .filter(|e| e.kind == "level.trackCompleted")
            .count(),
        2
    );
    let ledger = r.recording();
    r.seek(4).unwrap();
    assert_eq!(r.level_view().unwrap()["cell"]["warm"], "hall");
    r.advance(48).unwrap();
    assert_eq!(r.recording(), ledger);
    r.restore(&ledger).unwrap();
    assert_eq!(r.level_view().unwrap(), view);
}

#[test]
fn a_distant_track_settles_at_its_exact_deadline_and_can_pause() {
    let mut cfg = base();
    cfg["origins"]["hall"] = json!([-2000000000, 0, 1800000000]);
    let src = r#"return {step(f){
        if(f.tick===8)return {distant:{mill:"pause"}}
        if(f.tick===28)return {distant:{mill:"resume"}}
        if(f.tick===48)return {state:{reward:f.level.distant.mill.completedAt,loaded:f.level.refs.inside.status}}
        if(f.tick===52)return {distant:{mill:"restart"}}
        return {}
    }}"#;
    let mut r = run(&scene(src, cfg));
    r.advance(7).unwrap();
    let first = r.level_view().unwrap();
    assert!(first["cell"]["warm"].is_null());
    assert_eq!(first["distant"]["mill"]["mode"], "distant");
    assert_eq!(first["distant"]["mill"]["due"], 27);
    assert_eq!(first["distant"]["mill"]["updates"], 0);
    r.advance(20).unwrap();
    let paused = r.level_view().unwrap();
    assert_eq!(paused["distant"]["mill"]["value"], 2);
    assert_eq!(paused["distant"]["mill"]["phase"], 2);
    assert_eq!(paused["distant"]["mill"]["running"], false);
    r.step().unwrap();
    assert_eq!(r.level_view().unwrap()["distant"]["mill"]["due"], 47);
    r.advance(20).unwrap();
    assert_eq!(game(&r).state["reward"], 47);
    assert_eq!(game(&r).state["loaded"], "unloaded");
    assert!(!game(&r).poses.contains_key("inside"));
    assert_eq!(r.level_view().unwrap()["distant"]["mill"]["updates"], 2);
    r.advance(5).unwrap();
    assert_eq!(r.level_view().unwrap()["distant"]["mill"]["due"], 79);
    r.advance(300).unwrap();
    let save = r.recording();
    assert_eq!(
        r.level_view().unwrap()["distant"]["mill"]["completedAt"],
        79
    );
    r.seek(9).unwrap();
    r.advance(344).unwrap();
    assert_eq!(r.recording(), save);
}

#[test]
fn cell_hysteresis_holds_a_near_edge_then_releases_far_behind() {
    let mut cfg = base();
    cfg["focus"] = Value::Null;
    let src = r#"return {step(f){
        const x=f.tick===1?14:f.tick<6?13:f.tick<9?14:f.tick===9?15:3
        return {camera:{eye:[x,5,0],target:[0,0,0],fov:45}}
    }}"#;
    let mut r = run(&scene(src, cfg));
    r.advance(1).unwrap();
    assert_eq!(r.level_view().unwrap()["cell"]["warm"], "hall");
    r.advance(4).unwrap();
    assert_eq!(r.level_view().unwrap()["cell"]["since"], 1);
    r.advance(5).unwrap();
    assert!(r.level_view().unwrap()["cell"]["warm"].is_null());
}

#[test]
fn distant_commands_and_rebase_fail_without_partial_mutation() {
    let mut r = run(&scene(
        r#"return {step(f){
        if(f.tick===2)return {distant:{mill:"pause",unknown:"resume"}}
        return {}
    }}"#,
        base(),
    ));
    r.step().unwrap();
    let state = r.recording();
    assert!(r.step().unwrap_err().contains("unknown distant track"));
    assert_eq!(r.recording(), state);
    let mut cfg = base();
    cfg["origins"]["hall"] = json!([0, 0, 0]);
    let mut r = run(&scene(
        r#"return {step(f){
        if(f.tick===1)return {level:{to:"hall",carry:{entities:["hero"],rebase:true}}}
        if(f.tick===4)return {level:{to:"hall",carry:{entities:["hero"],rebase:true},
             place:{hero:{translation:[3,5,2]}}}}
        return {}
    }}"#,
        cfg,
    ));
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(status(&r).last.as_ref().unwrap().status, "failed");
    assert_eq!(r.level_view().unwrap()["distant"]["bells"]["value"], 97);
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "hall");
    assert!((game(&r).poses["hero"].translation[0] - 3.05).abs() < 1e-4);
}

#[test]
fn bad_addresses_schedules_and_track_ownership_are_rejected_before_packaging() {
    for (path, v) in [
        ("/size", json!(0)),
        ("/origins/hall", base()["origins"]["dock"].clone()),
        ("/focus", json!("inside")),
        ("/tracks/mill/entity", json!("hero")),
        ("/tracks/mill/everyTicks", json!(0)),
        ("/tracks/mill/to", json!(-5)),
        ("/rates/distantTicks", json!(1)),
        ("/prefetch/release", json!(0)),
    ] {
        let mut cfg = base();
        *cfg.pointer_mut(path).unwrap() = v;
        let p = scene("return {step(){return {}}}", cfg);
        assert!(p.validate().is_err(), "accepted {path}");
    }

    // Prefetch maxBytes allows up to 512 MiB and rejects values past 512 MiB.
    for ok_bytes in [128u32 << 20, 512u32 << 20] {
        let mut cfg = base();
        cfg["prefetch"]["maxBytes"] = json!(ok_bytes);
        let p = scene("return {step(){return {}}}", cfg);
        assert!(p.validate().is_ok(), "rejected maxBytes={ok_bytes}: {:?}", p.issues());
    }
    let mut cfg = base();
    cfg["prefetch"]["maxBytes"] = json!((512u32 << 20) + 1);
    let p = scene("return {step(){return {}}}", cfg);
    let err = p.validate().unwrap_err();
    assert!(err.contains("1 KiB–512 MiB"), "{err}");
}

#[path = "window_tests.rs"]
mod window_tests;

#[path = "collision_tests.rs"]
mod collision_tests;
