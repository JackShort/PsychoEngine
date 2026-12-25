use super::*;
use crate::{Run, cook_rules, sdk};

#[path = "cells_tests.rs"]
mod cells_tests;

fn fixture(src: &str) -> Project {
    serde_json::from_value(json!({
        "game":{"schema":1,"id":"travel","name":"Travel","scene":"catalog","seed":1,"tickLimit":520,
            "rules":"main","terrain":{},"environment":{},
            "play":{"state":{"base":5},"physics":{"gravity":[0,0,0]},
                "levels":{"version":1,"initial":"dock","shared":["camera","hero"],
                    "leadTicks":2,"cancelInput":"back",
                    "references":["hero","beacon","inside","door","marker"],
                    "scenes":{"dock":{"state":{"location":"outside"}},"hall":{
                        "tags":["indoors"],"camera":"alt","state":{"location":"inside"},
                        "terrain":{"elevation":2},"environment":{"fog":1.2,"waterY":-2}
                    }}
                }
            }},
        "scene":{"schema":1,"scene":"catalog","entities":[
            {"id":"camera","name":"Default","components":{"Transform":{"translation":[0,4,8]},"Camera":{"target":[0,0,0],"fov":50}}},
            {"id":"hero","name":"Shared actor","components":{"Transform":{"translation":[1,4,0]},"Body":{"velocity":[3,0,0],"linearDamping":0},"Driver":{}}},
            {"id":"beacon","name":"Outdoor","components":{"Transform":{"translation":[-5,2,0]},"Driver":{},"Collider":{"radius":1}}},
            {"id":"marker","name":"Beacon child","parent":"beacon","components":{}},
            {"id":"door","name":"Indoor body","tags":["indoors"],"components":{"Transform":{"translation":[5,2,0]},"Body":{"kind":"static"},"Collider":{"radius":1}}},
            {"id":"inside","name":"Indoor actor","tags":["indoors"],"components":{"Driver":{}}},
            {"id":"alt","name":"Interior","tags":["indoors"],"components":{"Transform":{"translation":[0,7,10]},"Camera":{"target":[0,2,0],"fov":62}}}
        ]},
        "scripts":{"main":src},
    })).unwrap()
}

fn run(p: &Project) -> Run {
    let code = cook_rules(&sdk::link(p, &p.scripts["main"]).unwrap()).unwrap();
    Run::new(p, &code, 17, 0).unwrap()
}
fn game(r: &Run) -> &Arcade {
    r.state.play.as_ref().unwrap()
}
fn status(r: &Run) -> &Active {
    r.active_level().unwrap()
}

const TOUR: &str = r#"return {step(f){
    if(f.tick===1)return {state:{token:4,omitted:true,base:19,ref:f.actors.beacon.handle},
        actors:{hero:{tint:[2,1,0]}},
        level:{to:"hall",carry:{entities:["hero"],state:["token","ref"]},place:{hero:{translation:[0,6,0]}}}}
    if(f.tick===2)return {state:{...f.state,token:17}}
    if(f.tick===3)return {state:{...f.state,
        observed:f.level.refs.beacon.status,arrived:f.level.entered,
        sawHero:f.actors.hero.handle.generation,local:f.actors.inside.handle.generation}}
    if(f.tick===4)return {level:{to:"dock",carry:{entities:["hero"],state:["ref"]}}}
    if(f.tick===7)return {level:{to:f.level.id,leadTicks:1}}
    return {}
}}"#;

#[test]
fn level_switches_only_at_boundary_and_rebuilds_all_systems() {
    let p = fixture(TOUR);
    p.validate().unwrap();
    preflight(&p).unwrap();
    let mut r = run(&p);
    assert_eq!(status(&r).id, "dock");
    assert_eq!(
        r.level_view().unwrap()["refs"]["inside"]["status"],
        "unloaded"
    );
    assert_eq!(
        r.level_view().unwrap()["refs"]["marker"]["status"],
        "loaded"
    );
    assert_eq!(r.nav.solids[0].id, "beacon");
    assert_eq!(game(&r).physics.len(), 1);
    r.step().unwrap();
    assert_eq!(status(&r).pending.as_ref().unwrap().at, 3);
    let d = r.recording();
    r.prepare_level();
    assert_eq!(r.recording(), d, "readiness cannot affect the ledger");
    r.step().unwrap();
    assert_eq!(status(&r).id, "dock");
    assert!(game(&r).poses.contains_key("beacon"));
    r.step().unwrap();
    assert_eq!(status(&r).id, "hall");
    assert_eq!(game(&r).camera.fov, 62.);
    assert_eq!(
        game(&r).state,
        json!({"base":5,"location":"inside","token":17,"arrived":3,"local":1,
        "observed":"unloaded","sawHero":1,"ref":{"id":"beacon","generation":1,"world":"travel"}})
    );
    assert_eq!(r.nav.solids[0].id, "door");
    assert!(game(&r).poses.contains_key("inside"));
    assert!(!game(&r).poses.contains_key("beacon"));
    assert_eq!(game(&r).physics.len(), 2);
    assert_eq!(game(&r).poses["door"].translation, [5., 4., 0.]);
    assert_eq!(game(&r).poses["hero"].tint, [2., 1., 0.]);
    let pose = game(&r).physics.pose("hero").unwrap();
    assert!((pose.translation[0] - 0.05).abs() < 0.0001);
    assert_eq!(pose.velocity, [3., 0., 0.]);
    let stage = r.nav.stage.as_ref().unwrap();
    assert_eq!(stage.terrain.height(0., 0.), 2.);
    assert_eq!(stage.water_y, -2.);
    assert_eq!(r.level_project("hall").unwrap().by_id("marker"), None);
    assert_eq!(
        r.level_view().unwrap()["refs"]["marker"]["status"],
        "unloaded"
    );
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(
        r.level_view().unwrap()["refs"]["beacon"]["handle"]["generation"],
        2
    );
    assert_eq!(
        r.level_view().unwrap()["refs"]["hero"]["handle"]["generation"],
        1
    );
    assert_eq!(game(&r).state["ref"]["generation"], 1);
    assert_eq!(game(&r).state.get("token"), None);
    r.advance(2).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(status(&r).serial, 4);
    assert_eq!(
        r.level_view().unwrap()["refs"]["hero"]["handle"]["generation"],
        2
    );
    assert_eq!(game(&r).poses["hero"].tint, [1.; 3]);
    assert_eq!(game(&r).state, json!({"base":5,"location":"outside"}));
    let kinds = r
        .events
        .iter()
        .filter(|e| e.tick == 3 && e.kind.starts_with("level."))
        .map(|e| e.kind.as_str())
        .collect::<Vec<_>>();
    assert_eq!(kinds, vec!["level.unloaded", "level.loaded"]);
    let end = r.recording();
    r.restore(&d).unwrap();
    r.advance(7).unwrap();
    assert_eq!(r.recording(), end);
    r.reset(17, 0).unwrap();
    assert_eq!(r.nav.solids[0].id, "beacon");
    assert_eq!(status(&r).serial, 1);
    starts_again_at_once(&mut r, &p, 7);
}
/// A run that has not left the place where it began starts there again without
/// opening it anew, and goes on as a new run does. After `ticks` it has left.
pub(super) fn starts_again_at_once(r: &mut Run, p: &Project, ticks: u32) {
    let stage = |r: &Run| r.nav.stage.clone().unwrap();
    let open = stage(r);
    r.reset(18, 0).unwrap();
    assert!(Arc::ptr_eq(&open, &stage(r)));
    r.advance(ticks).unwrap();
    let went = r.recording();
    r.reset(18, 0).unwrap();
    assert!(!Arc::ptr_eq(&open, &stage(r)), "it is not kept while the run is elsewhere");
    let mut fresh = run(p);
    fresh.reset(18, 0).unwrap();
    assert_eq!(r.state.digest(), fresh.state.digest());
    for run in [r, &mut fresh] {
        run.advance(ticks).unwrap();
        assert_eq!(run.recording(), went);
    }
}

#[test]
fn inactive_transfer_rolls_back_and_emits_recoverable_failure() {
    let mut r = run(&fixture(
        r#"return {step(f){
        if(f.tick===1)return {state:{retained:7},level:{to:"hall",carry:{entities:["hero"],state:["undefinedField"]}}}
        if(f.tick===3)return {state:{...f.state,recovered:f.level.last.status==="failed"&&f.actors.beacon!==undefined}}
        if(f.tick===4)return {level:{to:"absent"}}
        if(f.tick===5)return {level:{to:"hall",carry:{entities:["beacon"]}}}
        if(f.tick===6)return {level:{to:"hall"}}
        return {}
    }}"#,
    ));
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(status(&r).serial, 1);
    assert_eq!(game(&r).state, json!({"retained":7,"recovered":true}));
    assert_eq!(r.nav.solids[0].id, "beacon");
    assert!(game(&r).physics.pose("door").is_none());
    assert_eq!(
        r.events.iter().filter(|v| v.kind == "level.loaded").count(),
        0
    );
    assert!(r.events.last().unwrap().detail.contains("undefinedField"));
    r.advance(2).unwrap();
    assert_eq!(
        r.events.iter().filter(|v| v.kind == "level.failed").count(),
        3
    );
    assert_eq!(status(&r).id, "dock");
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "hall");
}

#[test]
fn script_failure_on_entry_keeps_the_prior_tick_and_navigation() {
    let mut r = run(&fixture(
        r#"return {step(f){
        if(f.tick===1)return {level:{to:"hall"}}
        if(f.level.id==="hall")return {actors:{beacon:{visible:false}}}
        return {}
    }}"#,
    ));
    r.advance(2).unwrap();
    let before = r.recording();
    assert!(r.step().unwrap_err().contains("beacon"));
    assert_eq!(r.recording(), before);
    assert_eq!(status(&r).id, "dock");
    assert_eq!(r.nav.solids[0].id, "beacon");
    assert_eq!(
        r.events.iter().filter(|v| v.kind == "level.loaded").count(),
        0
    );
}
#[test]
fn cancellation_is_explicit_recorded_input() {
    let mut r = run(&fixture(
        r#"return {step(f){
        if(f.tick===1||f.tick===4)return {level:{to:"hall"}}
        if(f.tick===5)return {level:{cancel:true}}
        return {}
    }}"#,
    ));
    r.advance(2).unwrap();
    r.prepare_level();
    r.control(json!({"back":1})).unwrap();
    assert!(r.level_cancellation());
    r.step().unwrap();
    r.control(json!({})).unwrap();
    r.advance(4).unwrap();
    assert_eq!(status(&r).id, "dock");
    assert_eq!(
        r.events
            .iter()
            .filter(|e| e.kind == "level.cancelled")
            .count(),
        2
    );
    let save = r.recording();
    r.restore(&save).unwrap();
    assert_eq!(r.recording(), save);
    r.seek(2).unwrap();
    r.control(json!({"up":1})).unwrap();
    r.step().unwrap();
    assert_eq!(status(&r).id, "hall");
}

#[test]
fn navigation_follows_checkpoint_seek_branch_and_save() {
    let mut r = run(&fixture(
        r#"return {step(f){
        if(f.tick===10||f.tick===115||f.tick===119||f.tick===238)
            return {level:{to:f.level.id==="dock"?"hall":"dock",carry:{entities:["hero"]}}}
        return {}
    }}"#,
    ));
    r.advance(300).unwrap();
    let save = r.recording();
    r.seek(123).unwrap();
    assert_eq!(status(&r).id, "hall");
    assert_eq!(r.nav.solids[0].id, "door");
    let branch = r.branch(125).unwrap();
    assert_eq!(branch.nav.solids[0].id, "door");
    r.seek(120).unwrap();
    assert_eq!(r.nav.solids[0].id, "beacon");
    assert!(status(&r).pending.is_some());
    r.advance(180).unwrap();
    assert_eq!(save, r.recording());
    r.restore(&save).unwrap();
    assert_eq!(save, r.recording());
    let loaded: State = serde_json::from_value(json!(&r.state)).unwrap();
    assert_eq!(loaded, r.state);
}

#[test]
fn authored_partitions_validate_even_before_visiting() {
    let base = fixture("return {step(f){return {}}}");
    for (path, bad) in [
        ("/initial", json!("missing")),
        ("/leadTicks", json!(0)),
        ("/shared", json!(["camera", "hero", "inside"])),
        ("/references", json!(["missing"])),
        ("/scenes/hall/roots", json!(["marker"])),
        ("/scenes/hall/camera", json!("beacon")),
        ("/scenes/hall/terrain/elevation", json!(20000)),
        ("/scenes/hall/environment/fog", json!(-1)),
    ] {
        let mut cfg = json!(config(&base));
        *cfg.pointer_mut(path).unwrap() = bad;
        let mut p = base.clone();
        p.game.play.as_mut().unwrap().levels = Some(serde_json::from_value(cfg).unwrap());
        assert!(p.validate().is_err(), "accepted invalid {path}");
    }
}

fn sdk_game() -> Project {
    let mut p = fixture(
        r#"return {step(f){
       if(f.tick===1){
         f.state.passenger=f.ref("hero")
         f.state.old=f.ref("beacon")
         f.schedule("owned",3,null,0)
       }
       if(f.tick===3){
          f.state.held=f.valid(f.state.passenger)
          f.state.gone=!f.valid(f.state.old)
          f.state.status=f.level.refs.beacon.status
       }
       if(f.tick===5){
          f.state.stale=!f.valid(f.state.old)
          f.state.fresh=f.ref("beacon").generation
       }
       return {}
    },onTimer(c,t){c.state.rootTimer=t.key}}"#,
    );
    p.scripts.insert(
        "guide".into(),
        r#"return {
        onStart(c){
           c.state.visits++
           c.schedule("arrival",2)
        },
        onTimer(c){c.state.arrival=c.level.id},
        onTick(c){
           if(c.tick===1||c.tick===3)c.request("cross",{type:"transition",value:{
              to:c.level.id==="dock"?"hall":"dock",
              carry:{entities:["hero"],state:["passenger","old"],worldTimers:true}}})
        }
    }"#
        .into(),
    );
    p.game.play.as_mut().unwrap().sdk = Some(
        serde_json::from_value(json!({
            "version":1,"behaviors":{"trip":{"script":"guide","read":["Level"],"write":["Level"],
              "state":{"type":"object","properties":{"visits":{"type":"integer","default":0},
                "arrival":{"type":"string","default":""}}}}}
        }))
        .unwrap(),
    );
    let actor = p
        .scene
        .entities
        .iter_mut()
        .find(|e| e.id == "hero")
        .unwrap();
    actor.components.driver.as_mut().unwrap().bindings.insert(
        "guide".into(),
        sdk::Binding {
            module: "trip".into(),
            ..Default::default()
        },
    );
    p
}
#[test]
fn typed_handles_timers_and_behavior_state_cross_only_when_selected() {
    let mut r = run(&sdk_game());
    r.advance(3).unwrap();
    assert_eq!(status(&r).id, "hall");
    assert_eq!(game(&r).state["held"], true);
    assert_eq!(game(&r).state["gone"], true);
    assert_eq!(game(&r).state["status"], "unloaded");
    let passenger: Handle = serde_json::from_value(game(&r).state["passenger"].clone()).unwrap();
    let old: Handle = serde_json::from_value(game(&r).state["old"].clone()).unwrap();
    r.step().unwrap();
    assert_eq!(game(&r).state["rootTimer"], "owned");
    r.step().unwrap();
    assert_eq!(status(&r).id, "dock");
    let sdk = game(&r).sdk.as_ref().unwrap();
    assert!(sdk.resolve(&old).is_err());
    let member = sdk.resolve(&passenger).unwrap();
    assert_eq!(
        member.bindings["guide"].state,
        json!({"visits":1,"arrival":"hall"})
    );
    assert_eq!(game(&r).state["stale"], true);
    assert_eq!(game(&r).state["fresh"], 2);
    assert!(game(&r).state.get("held").is_none());
    let save = r.recording();
    r.restore(&save).unwrap();
    assert_eq!(save, r.recording());
}
#[test]
fn transition_intents_check_sdk_capability() {
    let mut p = sdk_game();
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("trip")
        .unwrap()
        .write
        .clear();
    let mut r = run(&p);
    let error = r.step().unwrap_err();
    assert!(
        error.contains("missing write capability for Level"),
        "{error}"
    );
    assert_eq!(r.state.tick, 0);
}
#[test]
fn reload_on_second_level_dispatches_against_its_stage() {
    let mut p = sdk_game();
    let mut r = run(&p);
    r.advance(3).unwrap();
    assert_eq!(r.active_level().unwrap().id, "hall");
    p.scripts.insert(
        "main".into(),
        r#"return {
        onReload(f){f.state.updated=f.read("inside").handle.id},
        step(f){return {}}
    }"#
        .into(),
    );
    r.reload(&run(&p), "first", "second").unwrap();
    assert_eq!(game(&r).state["updated"], "inside");
    assert_eq!(r.nav.solids[0].id, "door");
    r.advance(4).unwrap();
    let save = r.recording();
    r.seek(1).unwrap();
    r.advance(6).unwrap();
    assert_eq!(save, r.recording());
}

#[test]
fn levels_allow_more_than_1024_local_lights_and_large_opening_state_when_unconstrained() {
    let make = |count: usize| {
        let mut p = fixture("return {step(){return {}}}");
        for i in 0..count {
            p.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("lamp_{i}"),
                    "name": format!("Lamp {i}"),
                    "tags": ["indoors"],
                    "components": {
                        "Transform": {"translation": [i as f32, 3.0, 0.0]},
                        "Light": {"color": "#ffffff", "lumens": 80, "radius": 6}
                    }
                }))
                .unwrap(),
            );
        }
        p
    };
    assert!(make(256).validate().is_ok());
    assert!(make(1024).validate().is_ok());
    assert!(make(1200).validate().is_ok());

    let mut big_state = fixture("return {step(){return {}}}");
    big_state
        .game
        .play
        .as_mut()
        .unwrap()
        .levels
        .as_mut()
        .unwrap()
        .scenes
        .get_mut("dock")
        .unwrap()
        .state
        .insert("blob".into(), json!("x".repeat(48 * 1024)));
    assert!(big_state.validate().is_ok());
    big_state.game.budgets = Some(serde_json::from_value(json!({"profile": "web"})).unwrap());
    assert!(big_state.validate().is_err());
}
