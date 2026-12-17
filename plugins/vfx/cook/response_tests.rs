use super::*;

fn example() -> Value {
    json!({"schema":1,"id":"spatter","quality":"fixed","modules":[
        {"id":"offset","version":1,"stage":"particleSpawn",
        "source":"function offset(p,inputs,dt){return {size:p.size*2}}","writes":["size"]},
        {"id":"response","version":1,"stage":"particleEvent",
        "attributes":{"tags":{"type":"vec4","slot":0,"initial":[0,0,0,0]}},
        "source":"function response(p,inputs,dt){return {position:p.eventPosition+p.eventNormal*p.size,velocity:p.velocity+p.eventVelocity,tags:vec4(p.eventKind,p.eventIndex,p.eventCount,p.eventTick),tint:p.eventTint}}",
        "writes":["position","velocity","tags","tint"]}],
        "emitters":[
            {"id":"drop","capacity":1,"shape":{"type":"point","at":[0,0.05,0]},
             "spawn":{"bursts":[{"time":0,"count":1}]},
             "init":{"life":2,"velocity":[0,-6,0],"tint":[1,0.75,0.25,1]},
             "update":[{"id":"floor","type":"collide","surface":"plane","response":"expire"}],
             "events":[{"on":"firstContact","emit":"foam","count":5,"inherit":0.5,"tint":true}],
             "render":[{"type":"sprite"}]},
            {"id":"foam","capacity":3,"overflow":"replaceOldest",
             "spawn":{"eventOnly":true,"modules":[{"id":"inflate","module":"offset"},{"id":"wave","module":"response"}]},
             "init":{"life":1,"width":0.125,"velocity":[1,0,0],"tint":[0.5,1,1,1]},
             "render":[{"type":"sprite"}]}]})
}

fn sample(doc: &Value, expected: &str, event: &Value, index: u32, ordinal: u32) -> Check<Value> {
    let (report, _) = execute(
        "previewBirth",
        &json!({"effect":doc,"expected":expected,"event":event,
        "seed":21,"emitter":"foam","eventIndex":index,"ordinal":ordinal}),
        &Files::new(),
    )?;
    Ok(report["birthSample"].clone())
}

#[test]
fn paused_delivery_keeps_snapshot_and_original_sibling_indices() -> Check<()> {
    let doc = example();
    let sys = lower::compile(&doc)?;
    let p = &sys.plan;
    let mut state = Box::new(sim::State::EMPTY);
    let h = state.play(p, 1, 21, [0.; 3], 0).handle;
    assert_eq!(state.burst(p, h, 2, key("foam"), 1).status, sim::REJECTED);
    state.step(p, 1, &mut sim::Empty);
    let parent = state.particle(p, 0, 0).unwrap().id;
    state.step(p, 2, &mut sim::Empty);
    assert_eq!(state.stats(0).live, 0);
    assert_eq!(state.queued(), 1);
    assert_eq!(state.pause(h).status, sim::ACCEPTED);
    for t in 3..10 {
        state.step(p, t, &mut sim::Empty);
        assert_eq!(state.event(p, 0).unwrap().parent, parent);
        assert_eq!(state.event(p, 0).unwrap().emitted, 2);
        assert_eq!(state.stats(1).live, 0);
    }
    assert_eq!(state.resume(h).status, sim::ACCEPTED);
    state.step(p, 10, &mut sim::Empty);
    assert_eq!(state.stats(1).last_child_tick, 10);
    assert_eq!(state.stats(1).live, 3);
    assert_eq!(state.stats(1).dropped, 2);
    let report = observe::measure(&sys, &json!({"seconds":0.1,"seed":21}))?;
    let event = &report["events"]["samples"][0];
    assert_eq!(event["parent"], parent);
    assert!(report.get("moduleEvents").is_none());
    for j in 0..3 {
        let index = j + 2;
        let particle = state.particle(p, 1, j as usize).unwrap();
        assert_eq!(particle.ordinal, index);
        assert_eq!(particle.body.attrs, [0., index as f32, 5., 2.]);
        assert_eq!(particle.body.position, [0., 0.25, 0.]);
        assert_eq!(particle.body.velocity, [1., -9., 0.]);
        assert_eq!(particle.body.tint, [1., 0.75, 0.25, 1.]);
        let result = sample(&doc, &digest(&doc), event, index, index)?;
        assert_eq!(result["result"]["lanes"], json!(particle.body.attrs));
        assert_eq!(result["result"]["position"], json!(particle.body.position));
        assert_eq!(result["result"]["velocity"], json!(particle.body.velocity));
        assert_eq!(result["eventData"][4][3], json!(parent as f32));
        assert_eq!(
            result["trace"][0]["before"]["tint"],
            json!([0.5, 0.75, 0.25, 1.])
        );
        assert_eq!(result["trace"][1]["before"], result["trace"][0]["after"]);
    }
    Ok(())
}

#[test]
fn named_copy_arrives_before_response_and_works_in_composed_library() -> Check<()> {
    let mut doc = assets::preset("cooling-sparks")?;
    doc["modules"][1]["stage"] = json!("particleEvent");
    doc["modules"][1]["source"] =
        json!("function ignite(p,inputs,dt){return {size:p.glow+0.01*p.eventKind}}");
    doc["emitters"][1]["spawn"]["modules"] = json!([{"id":"react","module":"ignite"}]);
    doc["emitters"][1]["update"] = json!([]);
    let linked = library::compose(
        &json!({"id":"book","members":[
        {"id":"left","effect":doc},{"id":"right","effect":doc}]}),
        &Files::new(),
    )?;
    let sys = lower::compile(&linked)?;
    let snapshot = observe::measure(&sys, &json!({"member":"right","seed":21,"seconds":0.30}))?;
    assert_eq!(
        snapshot["events"]["samples"],
        snapshot["moduleEvents"]["samples"]
    );
    let event = &snapshot["events"]["samples"][0];
    assert_eq!(event["kind"], MODULE_EVENT);
    assert_eq!(event["name"], key("cooled"));
    assert_eq!(event["emitter"], key("right.embers"));
    assert_eq!(event["target"], key("right.sparks"));
    let args = json!({"expected":digest(&linked),"event":event,
        "emitter":"right.sparks","seed":21,"eventIndex":0,"ordinal":0});
    let probe = birth::sample(&sys, &args)?;
    assert_eq!(
        probe["trace"][0]["before"]["lanes"][2],
        event["attributes"][0]
    );
    let p = &sys.plan;
    let mut state = Box::new(sim::State::EMPTY);
    state.start(p, key("right"), 1, 21, [0.; 3], 0);
    for tick in 1..=event["emittedTick"].as_u64().unwrap() as u32 + 1 {
        state.step(p, tick, &mut sim::Empty)
    }
    let row = state.particle(p, 3, 0).unwrap();
    assert_eq!(probe["result"]["position"], json!(row.body.position));
    assert_eq!(probe["result"]["velocity"], json!(row.body.velocity));
    assert_eq!(probe["appearance"]["size"], json!(row.width));
    assert!((row.width - 0.54).abs() < 1e-6);
    Ok(())
}

#[test]
fn response_routes_reject_ambiguous_or_unreachable_inputs() -> Check<()> {
    let mut source = example();
    let mut duplicate = source["emitters"][0]["events"][0].clone();
    duplicate["inherit"] = json!(0.25);
    source["emitters"][0]["events"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(
        lower::compile(&source)
            .err()
            .unwrap()
            .contains("indistinguishable")
    );
    source["emitters"][0]["events"][1]["count"] = json!(3);
    assert!(lower::compile(&source).is_ok());
    source["emitters"][0]["events"] = json!([]);
    assert!(
        lower::compile(&source)
            .err()
            .unwrap()
            .contains("incoming event")
    );
    source["emitters"][1]["spawn"]["eventOnly"] = json!(false);
    assert!(
        lower::compile(&source)
            .err()
            .unwrap()
            .contains("spawn.eventOnly")
    );
    let mut sys = lower::compile(&example())?;
    let p = &mut sys.plan;
    p.emitters[0].event_count = 0;
    assert!(!sim::valid(p));
    p.emitters[0].event_count = 1;
    p.emitters[1].rate = 1.;
    assert!(!sim::valid(p));
    p.emitters[1].rate = 0.;
    assert!(sim::valid(p));
    p.emitters[1].modules[1].op = op::BIRTH;
    assert!(!sim::valid(p));
    Ok(())
}

#[test]
fn replay_rejects_malformed_snapshots_and_preserves_large_counters() -> Check<()> {
    let doc = example();
    let sys = lower::compile(&doc)?;
    let event =
        observe::measure(&sys, &json!({"seed":21,"seconds":0.1}))?["events"]["samples"][0].clone();
    let args = json!({"expected":digest(&doc),"event":event,"emitter":"foam","seed":21,"eventIndex":0,"ordinal":0});
    for field in ["event", "expected", "ordinal", "eventIndex"] {
        let mut bad = args.clone();
        bad.as_object_mut().unwrap().remove(field);
        assert!(birth::sample(&sys, &bad).is_err(), "{field}");
    }
    for (field, value) in [
        ("version", json!(2)),
        ("status", json!(5)),
        ("tick", json!(1)),
        ("normal", json!([0, 0, 0])),
        ("position", json!([2, 3])),
        ("tint", json!(null)),
        ("kind", json!(1)),
        ("emitter", json!(3)),
        ("target", json!(8)),
        ("count", json!(10)),
        ("parent", json!(0)),
        ("ordinal", json!(1.5)),
    ] {
        let mut bad = args.clone();
        bad["event"][field] = value;
        assert!(birth::sample(&sys, &bad).is_err(), "{field}");
    }
    let mut big = event;
    big["emittedTick"] = json!(0x100_0001u32);
    big["ordinal"] = json!(0xf000_0021u32);
    let trace = sample(&doc, &digest(&doc), &big, 0, 0)?;
    assert_eq!(trace["eventData"][5], json!([1., 33., 0., 0.]));
    assert_eq!(trace["event"], big);
    assert!(sample(&doc, "wrong", &big, 0, 0).is_err());
    Ok(())
}

#[test]
fn measured_events_are_bounded_and_diagnostics_name_the_program() -> Check<()> {
    let mut doc = example();
    doc["emitters"][0]["spawn"] = json!({"rate":60});
    doc["emitters"][0]["events"][0]["on"] = json!("birth");
    doc["emitters"][1]["spawn"]["modules"] = json!([{"id":"hide","module":"response"}]);
    doc["emitters"][1]["update"] = json!([
        {"id":"fade","type":"opacityOverLife","keys":[[0,1],[1,0]]},
        {"id":"grow","type":"sizeOverLife","keys":[[0,1],[1,3]]}
    ]);
    doc["modules"][1]["source"] =
        json!("function hide(p,inputs,dt){return {size:0,tint:vec4(0,0,0,0)}}");
    doc["modules"][1]["writes"] = json!(["size", "tint"]);
    let sys = lower::compile(&doc)?;
    let report = observe::measure(&sys, &json!({"seconds":0.5}))?;
    assert_eq!(report["events"]["admittedGroups"], 30);
    assert_eq!(report["events"]["samples"].as_array().unwrap().len(), 16);
    assert_eq!(report["events"]["truncated"], true);
    for rule in ["projection.subpixel", "opacity.zero"] {
        assert!(
            report["causes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["rule"] == rule && x["path"] == "emitters.foam.spawn.modules.hide"),
            "{rule}"
        );
    }
    Ok(())
}
