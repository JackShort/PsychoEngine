//! Full authoring and fixed-tick CPU tests. Run by the cook crate.
use super::*;

fn example() -> Value {
    json!({
      "id":"hotDust","schema":1,
      "params":{"rate":{"type":"number","min":0,"max":2,"default":0.5}},
      "modules":[{"id":"cool","version":1,
        "source":"function cool(p, inputs, dt) { const heat = max(0, p.heat - inputs.coolingPerSecond * dt); return { heat, tint: sampleGradient(inputs.palette, heat) } }",
        "attributes":{"heat":{"type":"number","slot":0,"min":0,"max":1,"initial":1},
                      "cache":{"type":"vec3","slot":1,"initial":[0.25,0.5,0.75],"writable":false}},
        "inputs":{"coolingPerSecond":{"param":"rate"},"palette":{"type":"gradient","keys":[[0,[0,0,0,1]],[1,[1,0.5,0,1]]]}},
        "writes":["heat","tint"]}],
      "emitters":[{"id":"sparks","capacity":8,
          "spawn":{"bursts":[{"time":0,"count":1}]},"init":{"life":3},
          "update":[{"id":"coolNow","type":"custom","module":"cool"}],
          "render":[{"type":"sprite"}]}]
    })
}

#[test]
fn cook_links_authoring_slots_and_the_same_runtime_applies_live_updates() {
    let effect = example();
    let report = run("validate", json!({"effect":effect})).unwrap();
    let active = lower::compile(&effect).unwrap();
    assert_eq!(report["emitters"][0]["lastWriter"]["tint"], "coolNow");
    assert_eq!(report["emitters"][0]["lastWriter"]["heat"], "coolNow");
    assert_eq!(report["modules"][0]["sourceMap"][0]["line"], 1);
    let p = &active.plan;
    assert_eq!(p.emitters[0].attributes, [1., 0.25, 0.5, 0.75]);

    assert_eq!(p.program_count, 1);
    assert!(sim::valid(p));
    let mut state = Box::new(sim::State::EMPTY);
    let h = state.play(p, 1, 7, [0.; 3], 0).handle;
    assert_ne!(h, 0);
    for t in 1..=31 {
        state.step(p, t, &mut sim::Empty)
    }
    let mid = state.particle(p, 0, 0).unwrap().body;
    assert!((mid.attrs[0] - 0.75).abs() < 0.01, "heat={}", mid.attrs[0]);
    assert!((mid.tint[0] - mid.attrs[0]).abs() < 1e-6);
    assert_eq!(&mid.attrs[1..], &[0.25, 0.5, 0.75]);
    assert_eq!(
        state.set(p, h, p.params[0].key, [1., 0., 0., 0.]).status,
        sim::ACCEPTED
    );
    for t in 32..=61 {
        state.step(p, t, &mut sim::Empty)
    }
    let end = state.particle(p, 0, 0).unwrap().body;
    assert!((mid.attrs[0] - end.attrs[0] - 0.5).abs() < 1e-5);
    assert_eq!(state.stats(0).custom_errors, 0);
}

#[test]
fn conflicting_modules_and_failed_patches_preserve_the_previous_plan() {
    let original = example();
    let plan = lower::compile(&original).unwrap();
    let sealed = plan.data();
    let mut effect = original.clone();
    let mut second = effect["modules"][0].clone();
    second["id"] = json!("again");
    effect["modules"].as_array_mut().unwrap().push(second);
    effect["emitters"][0]["update"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"last","type":"custom","module":"again"}));
    let good = run("validate", json!({"effect":effect})).unwrap();
    assert_eq!(good["emitters"][0]["lastWriter"]["heat"], "last");

    for (path, value, error) in [
        (
            "attributes/cache/initial",
            json!([0.25, 0.5, 0.8]),
            "conflicting initializer",
        ),
        ("attributes/heat/initial", json!(null), "number"),
        (
            "inputs/coolingPerSecond/param",
            json!("unbound"),
            "unknown parameter",
        ),
        (
            "source",
            json!("function f(p,inputs,dt){const a=b; const b=a; return {heat:b}}"),
            "cycles",
        ),
        (
            "source",
            json!("function f(p,inputs,dt){ return {life:0} }"),
            "undeclared",
        ),
    ] {
        let args = json!({"effect":effect,"expected":good["digest"],"changes":[{
           "path":format!("modules/again/{path}"),"value":value
        }]});
        let message = run("patch", args).unwrap_err();
        assert!(message.contains(error), "{message}");
    }
    assert_eq!(lower::compile(&original).unwrap().data(), sealed);
}
