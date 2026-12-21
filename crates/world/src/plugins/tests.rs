use super::*;
use crate::{Project, Run, cook_rules, sdk};
use serde_json::{Value, json};

const ADD: &str = r#"(module
    (import "psy_v1" "tick" (func $tick (result i32)))
    (import "psy_v1" "seed" (func $seed (result i32)))
    (import "psy_v1" "arg" (func $arg (param i32)(result i32)))
    (import "psy_v1" "emit" (func $emit (param i32)))
    (global $counter (mut i32) (i32.const 5))
    (memory 1 1)
    (func (export "run") (param i32)(result i32)
        global.get $counter call $emit
        i32.const 9 global.set $counter
        local.get 0 call $emit
        i32.const 0 i32.load call $emit
        i32.const 0 i32.const 9 i32.store
        i32.const 0 call $arg call $tick i32.add call $seed i32.add))"#;
fn module(text: &str) -> Plugin {
    let mut imports = Set::new();
    let mut grants = Set::new();
    for (import, cap, _) in IMPORTS {
        if text.contains(&format!("\"{}\"", import.split_once('.').unwrap().1)) {
            imports.insert(import.to_string());
            grants.insert(cap.to_string());
        }
    }
    let manifest = Manifest {
        version: "1.2.3".into(),
        abi: 1,
        simulation: None,
        gpu: None,
        dsp: None,
        profile: PROFILE.into(),
        targets: Set::from(["headless".into(), "web".into()]),
        imports,
        capabilities: grants.clone(),
        limits: Limits {
            fuel: 50_000,
            memory_pages: 1,
            host_calls: 32,
            outputs: 8,
        },
    };
    let bytes = wat::parse_str(text).unwrap();
    Plugin {
        digest: digest(&bytes),
        wasm: STANDARD.encode(&bytes),
        manifest,
        grants,
    }
}
fn rejects(p: &Plugin, why: &str) {
    match Kernel::compile(p) {
        Ok(_) => panic!("accepted invalid module {why}"),
        Err(e) => assert!(e.contains(why), "{why} absent in {e}"),
    }
}

#[test]
fn imports_require_declaration_and_project_grant() {
    let mut p = module(ADD);
    p.manifest.capabilities.remove("world.seed");
    rejects(&p, "undeclared capability world.seed");
    let mut p = module(ADD);
    p.grants.remove("time.tick");
    rejects(&p, "capability denied: time.tick");
    let mut p = module(ADD);
    p.manifest.imports.remove("psy_v1.arg");
    p.manifest.capabilities.remove("request.read");
    p.grants.remove("request.read");
    rejects(&p, "undeclared or incompatible import psy_v1.arg");
    rejects(
        &module(r#"(module (import "wasi_snapshot_preview1" "random_get" (func)))"#),
        "wasi_snapshot_preview1",
    );
    rejects(
        &module(r#"(module (import "psy_v1" "tick" (memory 1)))"#),
        "incompatible import",
    );
    rejects(
        &module(r#"(module (import "psy_v1" "tick" (func (param i32))))"#),
        "WebAssembly",
    );
}
#[test]
fn targets_version_digest_profile_and_signature_are_bound() {
    let mut p = module(ADD);
    p.manifest.abi += 1;
    rejects(&p, "unsupported ABI");
    let mut p = module(ADD);
    p.manifest.targets.remove("web");
    rejects(&p, "target mismatch");
    let mut p = module(ADD);
    p.manifest.version = "latest".into();
    rejects(&p, "major.minor.patch");
    let mut p = module(ADD);
    p.digest = "changed".into();
    rejects(&p, "digest");
    let mut p = module(ADD);
    p.manifest.limits.fuel = 0;
    rejects(&p, "fuel");
    rejects(
        &module(
            r#"(module (func (export "run")(param i32)(result i32) f32.const 0 i32.reinterpret_f32))"#,
        ),
        "WebAssembly",
    );
    rejects(
        &module(r#"(module (func (export "run")(param i32)))"#),
        "WebAssembly",
    );
    rejects(&module(r#"(module (func $start)(start $start))"#), "start");
    rejects(&module(r#"(module (memory 2))"#), "memoryPages");
    rejects(&module(r#"(module (table 64 funcref))"#), "tables");
    rejects(
        &module(r#"(module (memory 1)(data (i32.const 65536) "x"))"#),
        "WebAssembly",
    );
}
#[test]
fn metered_calls_reset_mutable_guest_state() {
    let kernel = Kernel::compile(&module(ADD)).unwrap();
    let a = kernel.call("cost", 12, 8, &[30, 40]).unwrap();
    assert_eq!(a.result.value, 50);
    assert_eq!(a.result.output, [5, 2, 0]);
    assert_eq!(a.host_calls, 6);
    assert!((1..50000).contains(&a.fuel));
    assert_eq!(a, kernel.call("cost", 12, 8, &[30, 40]).unwrap());
    assert!(
        kernel
            .call("cost", 12, 8, &[])
            .unwrap_err()
            .contains("argument index")
    );
    // Arguments beyond legacy 256 cap succeed cleanly; exceeding MAX_ARGS still fails.
    assert!(kernel.call("cost", 12, 8, &[0; 257]).is_ok());
    assert!(kernel.call("cost", 12, 8, &vec![0; MAX_ARGS + 1]).is_err());
}
#[test]
fn execution_and_result_budgets_trap() {
    let fail = |p: &Plugin| p.call("bounded", 12, 9, &[1]).unwrap_err();
    let mut p = module(ADD);
    p.manifest.limits.host_calls = 2;
    assert!(fail(&p).contains("host call budget"));
    let mut p = module(ADD);
    p.manifest.limits.outputs = 2;
    assert!(fail(&p).contains("output budget"));
    let looped =
        module(r#"(module (func (export "run")(param i32)(result i32) (loop br 0) i32.const 0))"#);
    assert!(fail(&looped).contains("fuel"));
    let recur = module(
        r#"(module (func $run (export "run")(param i32)(result i32) local.get 0 call $run))"#,
    );
    assert!(fail(&recur).contains("stack"));
    let grow = module(
        r#"(module (memory 1)(func (export "run")(param i32)(result i32) i32.const 1 memory.grow))"#,
    );
    assert!(fail(&grow).contains("WebAssembly"));
}

fn game(src: &str, sdk: Value, behavior: &str) -> Project {
    let mut p:Project=serde_json::from_value(json!({
        "game":{"schema":1,"id":"extensions","name":"Scheduler","scene":"main","seed":7,
            "tickLimit":600,"armies":[],"rules":"main","environment":{},"terrain":{},
            "play":{"plugins":{"cost":module(ADD)},"sdk":sdk}},
        "scene":{"schema":1,"scene":"main","entities":[
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,3,8]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"sample","name":"Sample","components":{"Driver":{}}}
        ]},
        "scripts":{"main":src,"budget":behavior},
    })).unwrap();
    if !sdk.is_null() {
        let d = p.scene.entities[1].components.driver.as_mut().unwrap();
        d.bindings.insert(
            "price".into(),
            sdk::Binding {
                module: "quote".into(),
                ..Default::default()
            },
        );
    }
    p
}
fn run(p: &Project) -> Run {
    let code = cook_rules(&sdk::link(p, &p.scripts["main"]).unwrap()).unwrap();
    Run::new(p, &code, 7, 0).unwrap()
}
#[test]
fn plugin_result_enters_next_frame_and_replays() {
    let p = game(
        r#"return {step(f){
         const prior=f.plugins.store
         return {state:{amount:prior?prior.value:0},plugins:{store:{plugin:"cost",args:[3]}}}
    }}"#,
        Value::Null,
        "",
    );
    let mut r = run(&p);
    r.advance(131).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["amount"], 140);
    let before = r.recording();
    r.seek(122).unwrap();
    r.advance(9).unwrap();
    assert_eq!(before, r.recording());
    r.restore(&before).unwrap();
    assert_eq!(before, r.recording());
}
#[test]
fn guest_trap_rolls_back_host_and_tick() {
    let p = game(
        r#"return {step(f){
       return {state:{cost:5},actors:{sample:{translation:[9,0,0]}},events:[{kind:"advance"}],
               plugins:{a:{plugin:"cost",args:[7]},b:{plugin:"cost",args:[]}}}
    }}"#,
        Value::Null,
        "",
    );
    let mut r = run(&p);
    let before = r.recording();
    assert!(r.step().unwrap_err().contains("argument index"));
    assert_eq!(r.recording(), before);
    assert_eq!(r.events.len(), 1);
}
#[test]
fn sdk_owners_have_private_results_and_grants() {
    let behavior = r#"return {onTick(c){
        if(c.results.score)c.state.value=c.results.score.value
        c.request("score",{type:"plugin",plugin:"cost",args:[11]})
    }}"#;
    let sdk = json!({"version":1,"behaviors":{"quote":{"script":"budget",
        "state":{"type":"object","properties":{"value":{"type":"integer","default":0}}}}}});
    let mut p = game(
        "return {step(f){f.state.private=!f.results.score}}",
        sdk,
        behavior,
    );
    let mut r = run(&p);
    assert!(r.step().unwrap_err().contains("undeclared plugin cost"));
    assert_eq!(r.state.tick, 0);
    let behavior = p
        .game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("quote")
        .unwrap();
    behavior.plugins.insert("cost".into());
    let mut r = run(&p);
    r.advance(3).unwrap();
    let game = r.state.play.as_ref().unwrap();
    assert_eq!(game.state["private"], true);
    assert_eq!(
        game.sdk.as_ref().unwrap().members["sample"].bindings["price"].state["value"],
        20
    );
}
#[test]
fn full_batch_cap_is_reserved_before_work() {
    let mut p = game(
        r#"return {step(f){
        const plugins={}
        for(let i=0;i<6;i++)plugins["p"+i]={plugin:"cost",args:[i]}
        return {plugins}
    }}"#,
        Value::Null,
        "",
    );
    let plugin = p
        .game
        .play
        .as_mut()
        .unwrap()
        .plugins
        .get_mut("cost")
        .unwrap();
    plugin.manifest.limits.fuel = MAX_FUEL;
    let mut r = run(&p);
    let before = r.recording();
    assert!(r.step().unwrap_err().contains("reserved fuel"));
    assert_eq!(before, r.recording());
}
