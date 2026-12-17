use super::*;
use contract::IMPORTS;
fn manifest(code: &str, spec: Value) -> Manifest {
    let mut imports = Set::new();
    let mut capabilities = Set::new();
    for &(name, cap, _, _) in IMPORTS {
        if code.contains(&format!("\"{}\"", name.strip_prefix("psy_v2.").unwrap())) {
            imports.insert(name.to_owned());
            capabilities.insert(cap.to_owned());
        }
    }
    Manifest {
        version: "1.0.0".into(),
        abi: ABI,
        profile: PROFILE.into(),
        targets: Set::from(["web".into(), "headless".into()]),
        imports,
        capabilities,
        limits: Limits {
            fuel: 50000,
            memory_pages: 2,
            host_calls: 512,
            outputs: 64,
        },
        simulation: Some(serde_json::from_value(spec).unwrap()),
        gpu: None,
        dsp: None,
    }
}
fn guest(code: &str, spec: Value) -> Plugin {
    let m = manifest(code, spec);
    Plugin::from_wat(m.clone(), m.capabilities, code).unwrap()
}
fn accumulator() -> Plugin {
    let code = format!(
        r#"(module
        (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "state_ptr") (result i32) i32.const 128)
        (func (export "step") (param i32) (result i32)
            i32.const 128 i32.const 128 i32.load local.get 0 i32.add i32.store
            i32.const {} i32.const 128 i32.const 4 i32.const 0 i32.const 0 call $pub drop
            i32.const 0))"#,
        wire::key("points")
    );
    guest(
        &code,
        json!({"systems":["prePhysics","postPhysics"],"stateBytes":4,"channels":{"points":{"maxBytes":4}}}),
    )
}

#[test]
fn state_and_channels_commit_only_at_named_phases() {
    let plugin = accumulator();
    let report = plugin
        .test_simulation("meter", &json!({"ticks":7}))
        .unwrap();
    assert_eq!(
        report["channels"]["points"]["preview"],
        json!([21, 0, 0, 0])
    );
    assert_eq!(
        report["stateDigest"],
        report["channels"]["points"]["digest"]
    );
    assert_eq!(report["hooks"][0]["prePhysics"]["hostCalls"], 1);
    assert_eq!(
        plugin
            .test_simulation("meter", &json!({"ticks":7}))
            .unwrap(),
        report
    );
}

fn scenario(plug: Plugin, fields: Value, src: &str) -> crate::Project {
    serde_json::from_value(json!({
        "game":{"schema":1,"id":"dynamics","name":"SDK guest","scene":"main","seed":7,
            "tickLimit":600,"armies":[],"rules":"main","environment":{},"terrain":{"form":"flat","water":"dry"},
            "play":{"plugins":{"meter":plug},"sdk":{"version":1}}},
        "scene":{"schema":1,"scene":"main","entities":[
            {"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,3,8]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"sample","name":"Sample","components":{"Driver":{},"Extensions":fields}}
        ]},
        "scripts":{"main":src},
    })).unwrap()
}
fn run(p: &crate::Project) -> crate::Run {
    p.validate().unwrap();
    let code = crate::cook_rules(&crate::sdk::link(p, &p.scripts["main"]).unwrap()).unwrap();
    crate::Run::new(p, &code, 7, 0).unwrap()
}
fn counter() -> Plugin {
    let code = format!(
        r#"(module
        (import "psy_v2" "param" (func $arg (param i32 i32 i32 i32 i32) (result i32)))
        (import "psy_v2" "result" (func $set (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "state_ptr") (result i32) i32.const 128)
        (func (export "step") (param i32) (result i32)
            i32.const {} i32.const 160 i32.const 1 i32.const 0 i32.const 0 call $arg drop
            i32.const 128 i32.const 128 i32.load i32.const 160 i32.load i32.add i32.store
            i32.const {} i32.const 128 i32.const 1 i32.const 0 i32.const 0 call $set drop
            i32.const 0))"#,
        wire::key("delta"),
        wire::key("value")
    );
    let mut method = json!({"params":{"delta":{"type":"u32"}},"results":{"value":{"type":"u32"}}});
    let peek = method.clone();
    method["mode"] = json!("command");
    guest(
        &code,
        json!({"stateBytes":4,
        "methods":{"peek":peek,"add":method},
        "components":{"Slot":{"fields":{
            "depth":{"type":"f32","min":1,"max":1024},
            "tag":{"type":"entity"},"ports":{"type":"vec3","count":2}
        }}}}),
    )
}
#[test]
fn query_command_and_patch_share_the_read_barrier_and_replay() {
    let p = scenario(
        counter(),
        json!({"meter":{"Slot":{"depth":3,"tag":"sample"}}}),
        r#"
        return {step(f) {
            const m=f.extension("meter"), id=m.members("Slot")[0], x=m.read(id,"Slot")
            const a=m.methods.peek({delta:700}), b=m.query("peek")
            if(a.value!==b.value+700)throw new Error("leaked query memory")
            m.write("sample","Slot",{depth:x.depth+1})
            m.methods.add("answer",{delta:4})
            return {state:{probe:b.value,prior:f.results.answer?.value??0,depth:m.read(id,"Slot").depth,tag:x.tag,ports:x.ports}}
        }}"#,
    );
    let mut r = run(&p);
    r.advance(127).unwrap();
    let game = r.state.play.as_ref().unwrap();
    assert_eq!(game.state["prior"], 504);
    assert_eq!(game.state["probe"], 504);
    assert_eq!(game.state["depth"].as_f64(), Some(129.));
    assert_eq!(game.state["tag"], "sample");
    assert_eq!(game.state["ports"].as_array().unwrap().len(), 2);
    assert_eq!(
        game.extensions
            .component("meter", "sample", "Slot")
            .unwrap()["depth"]
            .as_f64(),
        Some(130.)
    );

    let proof = r.recording();
    r.seek(120).unwrap();
    r.advance(7).unwrap();
    assert_eq!(proof, r.recording());
    r.restore(&proof).unwrap();
    assert_eq!(proof, r.recording());
}
#[test]
fn rejected_component_patch_discards_command_state() {
    let p = scenario(
        counter(),
        json!({"meter":{"Slot":{"depth":3}}}),
        r#"
        return {step(f) {
            const m=f.extension("meter")
            m.methods.add("answer",{delta:45})
            m.write("sample","Slot",{depth:0})
        }}"#,
    );
    let mut r = run(&p);
    let before = r.recording();
    let err = r.advance(1).unwrap_err();
    assert!(err.contains("outside finite field bounds"), "{err}");
    assert_eq!(before, r.recording());
}
#[test]
fn query_denies_command_even_if_caught() {
    let p = scenario(
        counter(),
        json!({}),
        r#"
        return {step(f) {
            try{f.extension("meter").query("add",{delta:1})}catch(e){}
        }}"#,
    );
    let mut r = run(&p);
    let err = r.advance(1).unwrap_err();
    assert!(err.contains("is a command"), "{err}");
}

#[test]
fn data_only_entities_have_poses_and_script_handles() {
    let mut m = manifest(
        "",
        json!({"components":{"Note":{"fields":{
            "weight":{"type":"f32","min":1,"max":20}
        }}}}),
    );
    m.limits = Limits {
        fuel: 0,
        memory_pages: 0,
        host_calls: 0,
        outputs: 0,
    };
    let p = Plugin::from_bytes(m, Set::new(), &[]).unwrap();
    let mut q = scenario(
        p,
        json!({"meter":{"Note":{"weight":5}}}),
        r#"
        return {step(f) {
            const e=f.extension("meter")
            e.write(f.ref("sample"),"Note",{weight:6})
            return {state:e.read("sample","Note")}
        }}"#,
    );
    q.scene.entities[1].components.driver = None;
    let mut r = run(&q);
    r.advance(2).unwrap();
    assert_eq!(
        r.state.play.as_ref().unwrap().state["weight"].as_f64(),
        Some(6.)
    );
}
#[test]
fn level_transfer_distinguishes_carried_entities_from_private_state() {
    let mut p = scenario(
        counter(),
        json!({"meter":{"Slot":{"depth":2}}}),
        r#"
        return {step(f) {
            const ext=f.extension("meter")
            const state={v:ext.methods.peek().value,d:ext.read("sample","Slot").depth}
            if(f.tick===1){
                ext.methods.add("added",{delta:17})
                ext.write("sample","Slot",{depth:29})
                return {level:{to:"other",carry:{entities:["sample"],extensions:["meter"]}}}
            }
            if(f.tick===4)return {level:{to:"entry",carry:{entities:["sample"]}}}
            return {state}
        }}"#,
    );
    p.game.play.as_mut().unwrap().levels = Some(
        serde_json::from_value(json!({
            "version":1,"initial":"entry","shared":["camera","sample"],"leadTicks":2,
            "scenes":{"entry":{},"other":{}}
        }))
        .unwrap(),
    );
    let mut r = run(&p);
    r.advance(3).unwrap();
    let g = r.state.play.as_ref().unwrap();
    assert_eq!(g.level.as_ref().unwrap().id, "other");
    assert_eq!(g.state["v"], 17);
    assert_eq!(g.state["d"].as_f64(), Some(29.));
    r.advance(3).unwrap();
    let g = r.state.play.as_ref().unwrap();
    assert_eq!(g.level.as_ref().unwrap().id, "entry");
    assert_eq!(g.state["v"], 0);
    assert_eq!(g.state["d"].as_f64(), Some(29.));
}

#[test]
fn malformed_programs_fail_before_any_tick() {
    let spec = json!({"systems":["prePhysics"]});
    let err = Plugin::from_bytes(manifest("", spec.clone()), Set::new(), &[]).unwrap_err();
    assert!(err.contains("require WebAssembly code"), "{err}");
    for (body, why) in [
        (
            r#"(memory (export "memory") 1) (func (export "state_ptr")(result i32) i32.const 65535)"#,
            "outside guest memory",
        ),
        (
            r#"(memory (export "memory") 1)(table 513 funcref)"#,
            "512 elements",
        ),
        (r#"(memory (export "memory") 3)"#, "memoryPages"),
        (
            r#"(memory (export "memory") 1)(func $s)(start $s)"#,
            "start",
        ),
        (r#"(memory 1)"#, "export memory"),
    ] {
        let code =
            format!(r#"(module {body} (func(export "step")(param i32)(result i32)i32.const 0))"#);
        let mut m = manifest(&code, spec.clone());
        m.simulation.as_mut().unwrap().state_bytes = 4;
        let err = Plugin::from_wat(m, Set::new(), &code).unwrap_err();
        assert!(err.contains(why), "expected {why}, got {err}");
    }
}

#[test]
fn barrier_stages_physics_and_channels_until_post_hook_succeeds() {
    let code = format!(
        r#"(module
        (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "step") (param i32) (result i32)
            i32.const {}
            i32.const 0 i32.const 65535 local.get 0 i32.const 1 i32.eq select
            i32.const 4 i32.const 0 i32.const 0 call $pub drop
            i32.const 0))"#,
        wire::key("points")
    );
    let p = guest(
        &code,
        json!({"systems":["prePhysics","postPhysics"],"channels":{"points":{"maxBytes":4}}}),
    );
    let mut q = scenario(p, json!({}), "return {step(f){f.state.proposed=true}}");
    q.scene.entities[1].components.body = Some(crate::Body::default());
    let mut r = run(&q);
    let before = r.recording();
    let err = r.step().unwrap_err();
    assert!(
        err.contains("PostPhysics") && err.contains("outside linear memory"),
        "{err}"
    );
    assert_eq!(r.recording(), before);
    assert_eq!(r.extension_channel("meter", "points"), None);
    assert_eq!(r.extension_publication_tick("meter", "points"), None);
}
#[test]
fn effect_targets_require_an_attachment_and_legal_phase() {
    let key = wire::key("sample");
    let code = format!(
        r#"(module
        (import "psy_v2" "apply" (func $a (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "step") (param i32) (result i32)
            i32.const {key} i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $a drop
            i32.const 0))"#
    );
    let p = guest(
        &code,
        json!({"systems":["postPhysics"],"components":{"Mounted":{"fields":{}}}}),
    );
    let mut case = json!({"entities":[{"id":"sample","body":{"kind":"dynamic"}}]});
    let err = p.test_simulation("meter", &case).unwrap_err();
    assert!(err.contains("no component binding"), "{err}");
    case["entities"][0]["components"] = json!({"Mounted":{}});
    let err = p.test_simulation("meter", &case).unwrap_err();
    assert!(err.contains("require prePhysics"), "{err}");
}
#[test]
fn simulation_fuel_and_output_budgets_are_enforced() {
    let mut p = accumulator();
    p.manifest.limits.outputs = 0;
    let err = p.test_simulation("meter", &json!({})).unwrap_err();
    assert!(err.contains("output budget"), "{err}");
    p.manifest.limits.outputs = 2;
    p.manifest.limits.host_calls = 0;
    let err = p.test_simulation("meter", &json!({})).unwrap_err();
    assert!(err.contains("host call budget"), "{err}");
    let spin = guest(
        r#"(module
        (memory (export "memory") 1)
        (func(export "step")(param i32)(result i32)
         (loop br 0) i32.const 0))"#,
        json!({"systems":["prePhysics"]}),
    );
    let err = spin.test_simulation("meter", &json!({})).unwrap_err();
    assert!(err.contains("fuel"), "{err}");
}

#[test]
fn behavior_authority_is_checked_for_immediate_reads_and_queued_effects() {
    for call in [
        r#"e.read(c.me, "Slot")"#,
        r#"e.methods.peek()"#,
        r#"e.methods.add("out",{delta:1})"#,
        r#"e.write(c.me,"Slot",{depth:1})"#,
    ] {
        let mut p = scenario(
            counter(),
            json!({"meter":{"Slot":{"depth":2}}}),
            "return {step(){}}",
        );
        p.scripts.insert(
            "probe".into(),
            format!(r#"return {{onTick(c){{ const e=c.extension("meter"); {call} }}}}"#),
        );
        p.scene.entities[1]
            .components
            .driver
            .as_mut()
            .unwrap()
            .bindings
            .insert(
                "test".into(),
                crate::sdk::Binding {
                    module: "probe".into(),
                    ..Default::default()
                },
            );
        let sdk = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
        sdk.behaviors.insert(
            "probe".into(),
            crate::sdk::Behavior {
                script: "probe".into(),
                ..Default::default()
            },
        );
        let mut r = run(&p);
        let before = r.recording();
        let err = r.step().unwrap_err();
        assert!(
            err.contains("undeclared plugin meter"),
            "unexpected {call}: {err}"
        );
        assert_eq!(r.recording(), before);
        p.game
            .play
            .as_mut()
            .unwrap()
            .sdk
            .as_mut()
            .unwrap()
            .behaviors
            .get_mut("probe")
            .unwrap()
            .plugins
            .insert("meter".into());
        run(&p).step().unwrap();
    }
}
// A deliberately constant query exercises only the typed host contract.
fn surface_slot(extra: &str) -> Plugin {
    let wat = format!(
        r#"(module
    (import "psy_v2" "param" (func $read (param i32 i32 i32 i32 i32) (result i32)))
    (import "psy_v2" "result" (func $out (param i32 i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)
    (func (export "step") (param i32) (result i32)
        i32.const {point} i32.const 64 i32.const 3 i32.const 0 i32.const 0 call $read drop
        i32.const 0 f32.const 1 f32.store
        i32.const 8 f32.const 1 f32.store
        i32.const 36 i32.const 1 i32.store
        {extra}
        i32.const {height} i32.const 0 i32.const 1 i32.const 0 i32.const 0 call $out drop
        i32.const {normal} i32.const 4 i32.const 3 i32.const 0 i32.const 0 call $out drop
        i32.const {velocity} i32.const 16 i32.const 3 i32.const 0 i32.const 0 call $out drop
        i32.const {foam} i32.const 32 i32.const 1 i32.const 0 i32.const 0 call $out drop
        i32.const {wet} i32.const 36 i32.const 1 i32.const 0 i32.const 0 call $out drop
        i32.const 0))"#,
        point = wire::key("point"),
        height = wire::key("height"),
        normal = wire::key("normal"),
        velocity = wire::key("velocity"),
        foam = wire::key("foam"),
        wet = wire::key("wet")
    );
    let mut m = manifest(
        &wat,
        json!({
            "providers":{"water.surface":{"method":"lookup","version":1,"outside":"dry"}},
            "methods":{"lookup":{"params":{"point":{"type":"vec3"}},"results":{
                "height":{"type":"f32"},"normal":{"type":"vec3"},"velocity":{"type":"vec3"},
                "foam":{"type":"f32"},"wet":{"type":"bool"}
            }}}
        }),
    );
    m.capabilities.insert("water.surface".into());
    Plugin::from_wat(m.clone(), m.capabilities, &wat).unwrap()
}

#[test]
fn query_provider_requires_matching_signature_version_permissions_and_unique_slot() {
    let plugin = surface_slot("");
    let mut p = Portfolio::default();
    p.install("one", &plugin, None).unwrap();
    assert!(
        p.install("two", &plugin, None)
            .unwrap_err()
            .contains("water.surface provider conflict")
    );
    let mut other = plugin.clone();
    other.grants.remove("water.surface");
    assert!(other.validate_code().is_err());
    let mut other = plugin.clone();
    other
        .manifest
        .simulation
        .as_mut()
        .unwrap()
        .providers
        .surface
        .as_mut()
        .unwrap()
        .version = 2;
    assert!(other.validate_code().is_err());
    let mut other = plugin.clone();
    other
        .manifest
        .simulation
        .as_mut()
        .unwrap()
        .methods
        .get_mut("lookup")
        .unwrap()
        .mode = Mode::Command;
    assert!(other.validate_code().is_err());
    let mut other = plugin;
    other
        .manifest
        .simulation
        .as_mut()
        .unwrap()
        .methods
        .get_mut("lookup")
        .unwrap()
        .results
        .get_mut("wet")
        .unwrap()
        .kind = Kind::U32;
    assert!(other.validate_code().is_err());
    assert!(serde_json::from_value::<providers::Providers>(json!({"unknown":{}})).is_err());
}
fn float_case() -> Value {
    json!({"ticks":3,"terrain":{"form":"flat","water":"dry","elevation":-2},
        "entities":[{"id":"marker","at":[1,2,1],"body":{"kind":"dynamic","buoyancy":2.0,
            "shape":{"type":"sphere","radius":0.25}}}]})
}
#[test]
fn builtin_buoyancy_consumes_a_pure_query_and_replays() {
    let plugin = surface_slot("");
    let a = plugin.test_simulation("source", &float_case()).unwrap();
    let b = plugin.test_simulation("source", &float_case()).unwrap();
    assert_eq!(a, b);
    assert!(a["hooks"][0]["providers"]["queries"].as_u64().unwrap() > 0);
    assert!(
        a["entities"]["marker"]["body"]["velocity"][1]
            .as_f64()
            .unwrap()
            > 0.
    );
    let dry = surface_slot("i32.const 36 i32.const 0 i32.store")
        .test_simulation("source", &float_case())
        .unwrap();
    assert!(
        dry["entities"]["marker"]["body"]["velocity"][1]
            .as_f64()
            .unwrap()
            < 0.
    );
    let mut off = float_case();
    off["entities"][0]["body"]["buoyancy"] = json!(0.);
    let none = plugin.test_simulation("source", &off).unwrap();
    assert_eq!(none["hooks"][0]["providers"]["queries"], 0);
}
#[test]
fn invalid_surface_data_stops_solver_without_falling_back() {
    for (code, reason) in [
        ("i32.const 8 f32.const -1 f32.store", "upward normal"),
        ("i32.const 32 f32.const 1.5 f32.store", "foam"),
        ("i32.const 0 return", "must write"),
        ("unreachable", "water.surface"),
    ] {
        let message = surface_slot(code)
            .test_simulation("source", &float_case())
            .unwrap_err();
        assert!(message.contains(reason), "{message}");
    }
}
#[path = "budget_mass_tests.rs"]
mod budget_mass_tests;
#[path = "mass_frame_tests.rs"]
mod mass_frame_tests;
#[test]
fn prepared_imports_keep_wasm_order_and_fresh_stores() {
    // The import section reverses the manifest sort order. Globals and
    // writes outside declared persistence must disappear on each call.
    let source = r#"(module
        (import "psy_v2" "seed" (func $a (param i32 i32 i32 i32 i32) (result i32)))
        (import "psy_v2" "frame" (func $f (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (global $flag (mut i32) (i32.const 0))
        (func (export "step") (param i32) (result i32)
            (if (global.get $flag) (then (return (i32.const 3))))
            (global.set $flag (i32.const 1))
            (if (i32.load (i32.const 1024)) (then (return (i32.const 4))))
            (i32.store (i32.const 1024) (i32.const 17))
            i32.const 0 i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $a drop
            i32.const 128 i32.const 0 i32.const 0 i32.const 0 i32.const 0 call $f drop
            i32.const 132 i32.load i32.eqz))"#;
    let spec = json!({"systems":["prePhysics","postPhysics"]});
    let plugin = guest(source, spec.clone());
    let report = plugin
        .test_simulation("measure", &json!({"ticks":4}))
        .unwrap();
    assert_eq!(report["hooks"][3]["postPhysics"]["hostCalls"], 2);
    let other = source.replace("\"psy_v2\" \"seed\"", "\"wrong\" \"seed\"");
    let auth = manifest(source, spec.clone());
    assert!(Plugin::from_wat(auth.clone(), auth.capabilities.clone(), &other).is_err());
    let duplicated = source.replace("\"frame\"", "\"seed\"");
    assert!(Plugin::from_wat(auth.clone(), auth.capabilities.clone(), &duplicated).is_err());
    let wrong_type = source.replace(
        "(func $f (param i32 i32 i32 i32 i32)",
        "(func $f (param i32)",
    );
    assert!(Plugin::from_wat(auth.clone(), auth.capabilities, &wrong_type).is_err());
}
#[test]
fn actor_view_filters_preserve_validated_extension_targets() {
    for view in [json!("none"), json!({"ids":["future"],"fields":["translation"]}), json!({"ids":[]})]{
    let mut p = scenario(
        counter(),
        json!({"meter":{"Slot":{"depth":3,"tag":"sample"}}}),
        r#"return {step(f){
            const e=f.extension("meter")
            if(Object.keys(f.actors).length||f.extensionRefs)throw Error("snapshot leaked")
            const x=e.read("sample","Slot").depth
            e.write("sample","Slot",{depth:x+1})
            return {state:{value:x},actors:{sample:{translation:[0,0,x]}}}
        }}"#,
    );
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .actor_view = Some(serde_json::from_value(view).unwrap());
    let mut r = run(&p);
    r.advance(4).unwrap();
    let game = r.state.play.as_ref().unwrap();
    assert_eq!(game.state["value"].as_f64(), Some(6.));
    assert_eq!(game.poses["sample"].translation, [0., 0., 6.]);
    }
}
#[test]
fn hook_timing_is_opt_in_exclusive_and_not_authoritative() {
    fn clock() -> f64 {
        use std::sync::atomic::{AtomicU32, Ordering};
        static TIME: AtomicU32 = AtomicU32::new(0);
        f64::from(TIME.fetch_add(1, Ordering::Relaxed))
    }
    let p = scenario(
        accumulator(),
        json!({}),
        "return {step(f){return {state:{t:f.tick}}}}",
    );
    let mut plain = run(&p);
    let mut probe = run(&p);
    probe.capture_profiles(clock);
    plain.advance(4).unwrap();
    probe.advance(4).unwrap();
    assert_eq!(plain.recording(), probe.recording());
    assert_eq!(plain.profiles().markers().len(), 0);
    let samples: Vec<_> = probe
        .profiles()
        .markers()
        .filter(|r| r["kind"] == "extension")
        .collect();
    assert_eq!(samples.len(), 8);
    for (index, row) in samples.into_iter().enumerate() {
        assert_eq!(row["name"], ["prePhysics", "postPhysics"][index % 2]);
        assert_eq!(row["module"], "meter");
        assert_eq!(row["tick"], index / 2 + 1);
        let costs = &row["costs"];
        assert_eq!(costs["hostCalls"], 1);
        assert_eq!(costs["stateOutBytes"], 4);
        let time = &costs["time"];
        assert_eq!(time["exchangeMs"].as_f64(), Some(1.));
        assert_eq!(time["hostMs"], time["exchangeMs"]);
        assert_eq!(
            time["stepMs"].as_f64().unwrap(),
            time["hostMs"].as_f64().unwrap() + time["guestMs"].as_f64().unwrap()
        );
        let parts =
            ["bindMs", "prepareMs", "stepMs", "finishMs"].map(|k| time[k].as_f64().unwrap());
        assert!(parts.iter().all(|&x| x > 0.));
        assert_eq!(parts.iter().sum::<f64>(), row["value"].as_f64().unwrap());
    }
    let mut streamed = run(&p);
    streamed.observe(Some(clock));
    streamed.instrument(true);
    streamed.advance(4).unwrap();
    assert_eq!(streamed.recording(), plain.recording());
    let output = streamed.drain_metrics();
    assert_eq!(output["dropped"], 0);
    assert_eq!(
        output["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| v["kind"] == "extension")
            .count(),
        8
    );
    assert_eq!(streamed.drain_metrics()["stored"], 0);
}
#[test]
fn gameplay_dependencies_survive_removal_proposals() {
    let mut play=Play::default();
    play.extension_requirements.insert("meter".into(),
        serde_json::from_value(json!({"abi":2,"methods":{"peek":"query","add":"command"},"components":["Slot"]})).unwrap());
    assert!(Plan::compile(&play).unwrap_err().contains("required extension is missing"));
    play.plugins.insert("meter".into(),counter());
    Plan::compile(&play).unwrap();
    let mut broken=play.clone();
    broken.extension_requirements.get_mut("meter").unwrap().methods.insert("add".into(),Mode::Query);
    assert!(Plan::compile(&broken).unwrap_err().contains("changed mode"));
    let mut off=play.clone();
    off.extension_requirements.get_mut("meter").unwrap().input=true;
    assert!(Plan::compile(&off).unwrap_err().contains("compiled input"));
    let mut stale=play.clone();
    stale.extension_requirements.get_mut("meter").unwrap().passes.insert("missing".into());
    assert!(Plan::compile(&stale).unwrap_err().contains("required GPU pass"));
    play.plugins.clear();
    assert!(Plan::compile(&play).is_err());
    play.extension_requirements.clear();
    Plan::compile(&play).unwrap();
}
#[test]
fn preserve_f32_keeps_plugin_samples_across_steps_and_restore() {
    let mut p = scenario(
        counter(),
        json!({"meter":{"Slot":{"depth":3,"tag":"sample"}}}),
        r#"return {step(f){
            const e=f.extension("meter"), prior=e.read("sample","Slot").ports[0]
            const v=[-0.01158689334988594,1e-10,0.00000000093]
            e.write("sample","Slot",{ports:[v,prior]})
            return {state:{values:v,prior}}
        }}"#,
    );
    let pristine = serde_json::to_value(&p.game.play.as_ref().unwrap().sdk).unwrap();
    assert!(pristine.get("preserveF32").is_none());
    for enabled in [true,false,true] {
        p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().preserve_f32=enabled;
        let mut r=run(&p);
        r.advance(2).unwrap();
        let game=r.state.play.as_ref().unwrap();
        let fields=game.extensions.component("meter","sample","Slot").unwrap();
        let want=if enabled {[-0.01158689334988594_f32,1e-10,9.3e-10]} else {[-0.01158689_f32,0.,0.]};
        for (i,value) in want.into_iter().enumerate(){
            for row in [&fields["ports"][0], &fields["ports"][1], &game.state["values"], &game.state["prior"]]{
                assert_eq!((row[i].as_f64().unwrap() as f32).to_bits(), value.to_bits(),"{enabled} {row}");
            }
        }
        let record=r.recording();
        r.seek(1).unwrap();
        r.advance(1).unwrap();
        assert_eq!(r.recording(),record);
        r.restore(&record).unwrap();
        assert_eq!(r.recording(),record);
    }
}
#[test]
fn light_channel_requires_authority_and_validates_before_commit() {
    let code = format!(r#"(module
      (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func (export "step") (param i32) (result i32)
        i32.const 0 i32.const 1 i32.store
        i32.const 28 f32.const 3 f32.store
        i32.const 60 f32.const 80 f32.store
        ;; A bad second row in postPhysics must abort the whole tick.
        i32.const {key} i32.const 0 i32.const 64 i32.const 128 local.get 0 i32.const 1 i32.eq select
        i32.const 0 i32.const 0 call $pub drop i32.const 0))"#,key=key("lamps"));
    let spec=json!({"systems":["prePhysics","postPhysics"],"channels":{"lamps":{"maxBytes":128}},
        "lights":{"version":1,"channel":"lamps","capacity":2}});
    let mut m=manifest(&code,spec);
    let error=Plugin::from_wat(m.clone(),m.capabilities.clone(),&code).unwrap_err();
    assert!(error.contains("lights.write"),"{error}");
    let prior=m.capabilities.clone();
    m.capabilities.insert(lights::GRANT.into());
    assert!(Plugin::from_wat(m.clone(),prior,&code).unwrap_err().contains("denied"));
    let mut bad=m.clone();
    bad.simulation.as_mut().unwrap().lights.as_mut().unwrap().capacity=1;
    assert!(Plugin::from_wat(bad,m.capabilities.clone(),&code).unwrap_err().contains("maxBytes"));
    let plugin=Plugin::from_wat(m.clone(),m.capabilities.clone(),&code).unwrap();
    let mut r=run(&scenario(plugin,json!({}),"return {step(f){f.state.lightAttempt=true}}"));
    let initial=r.recording();
    let error=r.step().unwrap_err();
    assert!(error.contains("PostPhysics")&&error.contains("simulation.lights row 1"),"{error}");
    assert_eq!(initial,r.recording());
    assert!(r.extension_channel("meter","lamps").is_none());
    m.simulation.as_mut().unwrap().systems.remove(&Phase::PostPhysics);
    let ok=Plugin::from_wat(m.clone(),m.capabilities.clone(),&code).unwrap();
    let mut r=run(&scenario(ok,json!({}),"return {step(){}}"));
    r.step().unwrap();
    assert_eq!(r.extension_publication_tick("meter","lamps"),Some(1));
    let lamp=m.simulation.unwrap().lights.unwrap().decode(r.extension_channel("meter","lamps").unwrap()).unwrap();
    assert_eq!(lamp[0].lumens,80.);
}

fn window_probe(tag: u32, start: u32, count: u32, ptr: u32) -> Result<Value> {
    let src = format!(
        r#"(module
      (import "psy_v2" "set" (func $set (param i32 i32 i32 i32 i32)(result i32)))
      (import "psy_v2" "get_range" (func $read (param i32 i32 i32 i32 i32)(result i32)))
      (memory (export "memory") 1)
      (func (export "step") (param i32)(result i32)
        (f32.store (i32.const 12) (f32.const 7))
        (f32.store (i32.const 16) (f32.const 11))
        (f32.store (i32.const 20) (f32.const 3))
        i32.const {owner} i32.const {slot} i32.const {field} i32.const 0 i32.const 1008 call $set drop
        i32.const {owner} i32.const {slot} i32.const {field} i32.const {ptr} i32.const {range} call $read
        i32.const 1 i32.ne if unreachable end
        i32.const {owner} i32.const {slot} i32.const {result} i32.const 4096 i32.const 3 call $set drop
        i32.const 0))"#,
        owner = wire::key("sample"),
        slot = wire::key("Table"),
        field = wire::key("hits"),
        result = wire::key("result"),
        range = (tag << 24) | (start << 12) | count
    );
    let plug = guest(
        &src,
        json!({"systems":["prePhysics"],"components":{"Table":{"fields":{
            "hits":{"type":"vec3","count":336},"result":{"type":"vec3"}
        }}}}),
    );
    plug.test_simulation(
        "meter",
        &json!({"entities":[{"id":"sample","components":{"Table":{}}}]}),
    )
}

#[test]
fn component_window_charges_only_copied_words_and_reads_staged_writes() {
    let report = window_probe(wire::RANGE_VEC3, 1, 1, 4096).unwrap();
    let value = &report["entities"]["sample"]["components"]["Table"]["result"];
    assert_eq!(value, &json!([7., 11., 3.]));
    let counts = &report["hooks"][0]["prePhysics"];
    assert_eq!(counts["transferBytes"], (1008 + 3 + 3) * 4);
    let empty = window_probe(wire::RANGE_VEC3, 336, 0, u32::MAX).unwrap();
    assert_eq!(
        empty["hooks"][0]["prePhysics"]["transferBytes"],
        (1008 + 3) * 4
    );
    for (tag, start, count, ptr, error) in [
        (wire::RANGE_VEC3, 336, 1, 4096, "outside 336"),
        (wire::RANGE_VEC3, 4095, 4095, 4096, "outside 336"),
        (wire::RANGE_VEC3, 337, 0, 4096, "outside 336"),
        (wire::RANGE_VEC2, 1, 1, 4096, "element type"),
        (wire::RANGE_VEC3, 0, 1, 65532, "outside linear memory"),
    ] {
        let msg = window_probe(tag, start, count, ptr).unwrap_err();
        assert!(msg.contains(error), "{msg}");
    }
}
#[test]
fn component_window_types_keep_whole_elements() {
    let ids = schema::Symbols::from([(wire::key("sample"), "sample".to_string())]);
    for (tag, kind, item) in [
        (wire::RANGE_F32, "f32", json!(-3.25)),
        (wire::RANGE_I32, "i32", json!(-5)),
        (wire::RANGE_U32, "u32", json!(u32::MAX)),
        (wire::RANGE_BOOL, "bool", json!(true)),
        (wire::RANGE_VEC2, "vec2", json!([1., 2.])),
        (wire::RANGE_VEC3, "vec3", json!([1., 2., 3.])),
        (wire::RANGE_VEC4, "vec4", json!([1., 2., 3., 4.])),
        (wire::RANGE_QUAT, "quat", json!([1., 0., 0., 0.])),
        (wire::RANGE_ENTITY, "entity", json!("sample")),
    ] {
        let mut field: Field = serde_json::from_value(json!({"type":kind,"count":3})).unwrap();
        let span = field.range((tag << 24) | (1 << 12) | 1).unwrap();
        let words = field
            .encode_span(&json!([null, item, null]), Some(&ids), Some(span))
            .unwrap();
        field.count = None;
        assert_eq!(words, field.encode(&item, Some(&ids)).unwrap());
        assert!(
            field
                .range((tag << 24) | 1)
                .unwrap_err()
                .contains("array field")
        );
    }
}
mod input;

mod batch;
mod prefix;
#[test]
fn fuel_peaks_cover_unsampled_ticks_and_keep_the_earliest_tie() {
    let plug = guest(
        r#"(module
            (memory (export "memory") 1)
            (func (export "state_ptr") (result i32) i32.const 128)
            (func (export "step") (param i32) (result i32) (local $tick i32) (local $i i32)
                (local.set $tick (i32.add (i32.load (i32.const 128)) (i32.const 1)))
                (i32.store (i32.const 128) (local.get $tick))
                (if (i32.or (i32.eq (local.get $tick) (i32.const 6))
                            (i32.eq (local.get $tick) (i32.const 9)))
                  (then (loop $more
                    (local.set $i (i32.add (local.get $i) (i32.const 1)))
                    (br_if $more (i32.lt_u (local.get $i) (i32.const 64))))))
                i32.const 0))"#,
        json!({"systems":["postPhysics"],"stateBytes":4}),
    );
    let run = |ticks: u32| plug.test_simulation("meter", &json!({"ticks":ticks})).unwrap();
    let report = run(13);
    let trace = report["hooks"].as_array().unwrap();
    assert_eq!(trace.len(), 5);
    assert_eq!(trace[4]["tick"], 13);
    let peak = &report["hookPeaks"]["postPhysics"];
    assert_eq!(peak["samples"], 13);
    assert_eq!(peak["tick"], 6);
    assert_eq!(peak["totalFuel"], report["fuel"]);
    assert!(trace.iter().all(|v| v["postPhysics"]["fuel"].as_u64().unwrap() < peak["fuel"].as_u64().unwrap()));
    for tick in [6, 9] {
        assert_eq!(run(tick)["hooks"][4]["postPhysics"], peak["cost"]);
    }
    for name in ["prePhysics", "animation", "providers"] {
        assert!(report["hookPeaks"][name].is_null());
    }
    let always = accumulator().test_simulation("meter", &json!({"ticks":600})).unwrap();
    for name in ["prePhysics", "postPhysics"] {
        assert_eq!(always["hookPeaks"][name]["samples"], 600);
        assert_eq!(always["hookPeaks"][name]["tick"], 1);
    }
}
#[cfg(feature = "compiler")]
#[test]
fn moving_terrain_rejects_bad_publish_before_tick_commits() {
    for (post, size) in [("nan",8),("0.5",8),("-2000001",8),("0",4),("-4",8),("0",0)] {
        let code=format!(r#"(module
          (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32) (result i32)))
          (memory (export "memory") 1)
          (func (export "step") (param i32) (result i32)
            i32.const 4 f32.const 3 f32.const {post} local.get 0 i32.const 1 i32.eq select f32.store
            i32.const {key} i32.const 0 i32.const 8 i32.const {size} local.get 0 i32.const 1 i32.eq select
            i32.const 0 i32.const 0 call $pub drop i32.const 0))"#,key=key("grid"));
        let mut m=manifest(&code,json!({"systems":["prePhysics","postPhysics"],"channels":{"grid":{"maxBytes":8}}}));
        m.capabilities.extend(["gpu.frame","gpu.channels","gpu.compute","gpu.terrain","gpu.storage"].map(String::from));
        m.gpu=Some(serde_json::from_value(json!({"abi":1,"budget":{"bytes":1024,"invocations":1,"vertices":0},
            "resources":{"surface":{"kind":"terrain","origin":[0,0],"extent":[2,2],"spacingMm":500,
                    "originChannel":{"id":"grid","format":"f32"}},
                "out":{"kind":"buffer","format":"f32","bytes":4}},
            "passes":[{"id":"probe","stage":"compute","groups":[1,1,1],"workgroup":[1,1,1],
             "bindings":[{"resource":"surface","name":"heights"},{"resource":"out","name":"result","access":"readWrite"}],
             "source":"@compute @workgroup_size(1) fn cs_main(){ result[0] = heights[0]; }"}]
        })).unwrap());
        let plugin=Plugin::from_wat(m.clone(),m.capabilities,&code).unwrap();
        let mut r=run(&scenario(plugin,json!({}),"return {step(f){f.state.attempt=true}}"));
        let initial=r.recording();
        if post=="-4" || size==0 {
            r.step().unwrap();
            assert_eq!(r.extension_publication_tick("meter","grid"),Some(1));
            assert_eq!(r.extension_channel("meter","grid").unwrap().len(),size);
            let recording=r.recording();
            r.seek(0).unwrap();
            r.step().unwrap();
            assert_eq!(r.recording(),recording);
        }else{
            let err=r.step().unwrap_err();
            assert!(err.contains("PostPhysics")&&err.contains("terrain surface")&&err.contains("originChannel"),"{err}");
            assert_eq!(initial,r.recording());
            assert!(r.extension_channel("meter","grid").is_none());
        }
    }
}
