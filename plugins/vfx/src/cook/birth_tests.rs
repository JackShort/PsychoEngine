use super::*;

fn example() -> Value {
    json!({"schema":1,"id":"ink","modules":[
        {"id":"setup","version":1,"stage":"particleSpawn",
         "attributes":{"heat":{"type":"number","slot":0,"initial":0,"min":0,"max":1}},
         "inputs":{"radius":{"param":"width"}},
         "source":"function setup(p,inputs,dt){const heat=p.birthRandom.x;return {position:p.position+vec3(inputs.radius,heat,p.id),size:p.size*2,life:p.life*2,heat}}",
         "writes":["position","heat","size","life"]},
        {"id":"shade","version":1,"stage":"particleSpawn",
         "attributes":{"heat":{"type":"number","slot":0,"initial":0,"min":0,"max":1}},
         "source":"function shade(p,inputs,dt){return {tint:vec4(p.heat,p.birthRandom.y,0,1)}}","writes":["tint"]},
        {"id":"cool","version":1,
         "attributes":{"heat":{"type":"number","slot":0,"initial":0,"min":0,"max":1}},
         "source":"function cool(p,inputs,dt){return {heat:p.heat*0.5}}","writes":["heat"]}],
        "params":{"width":{"type":"number","min":0,"max":3,"default":1,"affects":"new"}},
        "emitters":[{"id":"strokes","capacity":5,"spawn":{"rate":60,"modules":[
            {"id":"start","module":"setup"},{"id":"paint","module":"shade"}]},
            "init":{"life":1,"width":0.5},
            "update":[{"id":"chill","type":"custom","module":"cool"}],
            "render":[{"type":"sprite"}]}]})
}

fn preview(src: &Value, ordinal: u32, seed: u32) -> Check<Value> {
    let (report, _) = execute(
        "previewBirth",
        &json!({"effect":src,"emitter":"strokes","seed":seed,"ordinal":ordinal}),
        &Files::new(),
    )?;
    Ok(report["birthSample"].clone())
}

#[test]
fn runtime_matches_trace_and_does_not_repeat_initialization() -> Check<()> {
    let doc = example();
    let sys = lower::compile(&doc)?;
    let s = sys.report(&doc);
    assert_eq!(s["parameters"][0]["changes"]["affects"], "new");
    assert_eq!(s["emitters"][0]["lastWriter"]["heat"], "chill");
    assert!(s["emitters"][0]["lifetimeCapacityEstimate"].is_null());
    assert!(
        s["modules"][0]["wgsl"]
            .as_str()
            .unwrap()
            .contains("birthRandom: vec4f")
    );
    let trace = preview(&doc, 0, 914)?;
    assert_eq!(trace["trace"][0]["after"], trace["trace"][1]["before"]);
    assert_ne!(
        trace["trace"][0]["birthRandom"],
        trace["trace"][1]["birthRandom"]
    );
    let p = &sys.plan;
    let mut state = Box::new(sim::State::EMPTY);
    let h = state.play(p, 1, 914, [0.; 3], 0).handle;
    state.step(p, 1, &mut sim::Empty);
    let first = *state.particle(p, 0, 0).unwrap();
    assert_eq!(trace["result"]["position"], json!(first.body.position));
    assert_eq!(first.body.position, first.body.previous);
    assert_eq!(first.body.position, first.origin);
    assert_eq!(first.body.attrs[0], first.tint[0]);
    assert_eq!(first.width, 1.);
    assert_eq!(first.body.life, 2.);
    assert_eq!(
        state.set(p, h, key("width"), [2., 0., 0., 0.]).status,
        sim::ACCEPTED
    );
    state.step(p, 2, &mut sim::Empty);
    state.step(p, 2, &mut sim::Empty);
    let older = state.particle(p, 0, 0).unwrap();
    assert_eq!(older.body.position, first.body.position);
    assert_eq!(older.body.attrs[0], first.body.attrs[0] * 0.5);
    let next = state.particle(p, 0, 1).unwrap();
    assert_eq!(next.body.position, [2., next.body.attrs[0], 1.]);
    assert_ne!(next.tint, first.tint);
    assert_eq!(state.stats(0).custom_errors, 0);
    Ok(())
}

#[test]
fn streams_follow_ordinal_and_local_step_instead_of_declaration_order() -> Check<()> {
    let mut doc = example();
    let a = preview(&doc, 7, 65)?;
    let random = &a["trace"][0]["birthRandom"];
    assert_ne!(*random, preview(&doc, 8, 65)?["trace"][0]["birthRandom"]);
    assert_ne!(*random, preview(&doc, 7, 66)?["trace"][0]["birthRandom"]);
    doc["modules"].as_array_mut().unwrap().reverse();
    assert_eq!(a, preview(&doc, 7, 65)?);
    doc["emitters"][0]["spawn"]["modules"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert_eq!(*random, preview(&doc, 7, 65)?["trace"][1]["birthRandom"]);
    let mut linked = library::compose(
        &json!({"id":"shelf","members":[{"id":"left","effect":doc},{"id":"right","effect":doc}]}),
        &Files::new(),
    )?;
    let sys = lower::compile(&linked)?;
    let sample = birth::sample(
        &sys,
        &json!({"emitter":"right.strokes","ordinal":7,"seed":65}),
    )?;
    assert_eq!(*random, sample["trace"][1]["birthRandom"]);
    assert!(
        birth::sample(
            &sys,
            &json!({"emitter":"right.strokes","params":{"left.width":2}})
        )
        .is_err()
    );
    linked["members"][1]["source"]["seedPolicy"] = json!("fixed");
    let sys = lower::compile(&linked)?;
    let get = |seed| {
        birth::sample(
            &sys,
            &json!({"emitter":"right.strokes","ordinal":7,"seed":seed}),
        )
    };
    assert_eq!(get(41)?["result"], get(42)?["result"]);
    Ok(())
}

#[test]
fn credits_bound_bursts_and_the_next_birth_preserves_its_ordinal() -> Check<()> {
    let mut doc = example();
    // Add enough spawn steps so charge exceeds SPAWN_CREDITS / burst on a single tick.
    let mods = doc["emitters"][0]["spawn"]["modules"]
        .as_array_mut()
        .unwrap();
    for k in 2..=7 {
        mods.push(json!({"id":format!("paint{k}"),"module":"shade"}));
    }
    let burst = 1900u32;
    doc["emitters"][0]["capacity"] = json!(2000);
    doc["emitters"][0]["spawn"]["bursts"] = json!([{"time":0,"count":burst}]);
    doc["emitters"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"static","capacity":5,
        "spawn":{"bursts":[{"time":0,"count":5}]},"init":{"life":1},"render":[{"type":"sprite"}]}));
    let sys = lower::compile(&doc)?;
    let p = &sys.plan;
    let limit = sys.info[0]["spawnPrograms"]["maxBirthsIfAlone"]
        .as_u64()
        .unwrap() as u32;
    assert!(limit > 0 && limit < burst, "limit={limit} burst={burst}");
    let mut state = Box::new(sim::State::EMPTY);
    state.play(p, 1, 8, [0.; 3], 0);
    state.step(p, 1, &mut sim::Empty);
    let q = state.stats(0);
    assert_eq!(q.live, limit);
    assert_eq!(q.birth_limited, burst + 1 - limit);
    assert_eq!(q.dropped, 0);
    assert_eq!(state.stats(1).live, 5);
    state.step(p, 2, &mut sim::Empty);
    let next = state.particle(p, 0, limit as usize).unwrap();
    assert_eq!(next.ordinal, burst + 1);
    assert_eq!(
        json!(next.body.position),
        preview(&doc, burst + 1, 8)?["result"]["position"]
    );
    Ok(())
}

#[test]
fn phase_types_missing_attributes_and_unsafe_bodies_are_rejected_before_commit() {
    for (path, value, part) in [
        ("/modules/0/stage", json!("particleUpdate"), "birthRandom"),
        (
            "/emitters/0/spawn/modules/0/module",
            json!("cool"),
            "particleSpawn",
        ),
        (
            "/emitters/0/update/0/module",
            json!("shade"),
            "spawn.modules",
        ),
        (
            "/emitters/0/spawn/modules/1/id",
            json!("start"),
            "duplicate",
        ),
        (
            "/modules/1/attributes/heat/slot",
            json!(1),
            "conflicting type",
        ),
        (
            "/modules/1/attributes/heat/initial",
            json!(0.5),
            "conflicting initializer",
        ),
        (
            "/modules/0/source",
            json!("function setup(p,inputs,dt){return {heat:call('run')}}"),
            "source:1:",
        ),
        (
            "/modules/0/source",
            json!("function setup(p,inputs,dt){while(true){}}"),
            "source:1:",
        ),
        ("/modules/0/writes", json!(["birthRandom"]), "read-only"),
        ("/params/width/affects", json!("live"), "actual new"),
    ] {
        let mut doc = example();
        *doc.pointer_mut(path).unwrap() = value;
        let e = lower::compile(&doc).err().expect("invalid stage allowed");
        assert!(e.contains(part), "{path}: {e}");
    }
    let mut doc = example();
    doc["emitters"][0]["spawn"]["modules"] = json!(
        (0..16)
            .map(|i| json!({"id":format!("s{i}"),"module":"shade"}))
            .collect::<Vec<_>>()
    );
    assert!(lower::compile(&doc).err().unwrap().contains("combined"));
}

#[test]
fn malformed_birth_packets_and_duplicate_streams_fail_activation() -> Check<()> {
    let mut sys = lower::compile(&example())?;
    let plan = &mut sys.plan;
    let step = plan.emitters[0].modules[1];
    plan.emitters[0].modules[1].param = 0;
    assert!(!sim::valid(plan));
    plan.emitters[0].modules[1] = step;
    plan.emitters[0].modules[1].mode = plan.program_count;
    assert!(!sim::valid(plan));
    plan.emitters[0].modules[1] = step;
    plan.emitters[0].modules[2].param = step.param;
    assert!(!sim::valid(plan));
    plan.emitters[0].modules.swap(0, 1);
    assert!(!sim::valid(plan));
    Ok(())
}
