use super::*;

fn row() -> Value {
    json!({
        "schema":1,"id":"pulse",
        "params":{"amount":{"min":0,"max":1,"default":0.25}},
        "emitters":[{"id":"glow","capacity":16,
            "spawn":{"bursts":[{"time":0,"count":1}]},"init":{"life":1},
            "render":[{"type":"sprite"}],
            "presentation":{"version":1,"stage":"presentation","id":"display",
                "inputs":{"strength":{"param":"amount"}},
                "source":"function display(p,inputs,dt){return {position:p.position+vec3(inputs.strength,0,0),tint:vec4(3,0,0,1)}}",
                "writes":["position","tint"]}
        }]
    })
}

fn report(method: &str, args: Value) -> Check<Value> {
    execute(method, &args, &Files::new()).map(|x| x.0)
}

#[test]
fn commit_and_overlay_are_distinct() {
    let on = row();
    let mut off = row();
    off["emitters"][0]
        .as_object_mut()
        .unwrap()
        .remove("presentation");
    let old = lower::compile(&off).unwrap();
    let mut active = lower::compile(&on).unwrap();
    assert_eq!(old.plan.flags & PRESENTATION, 0);
    assert_ne!(active.plan.flags & PRESENTATION, 0);
    assert_eq!(active.plan.program_count, 0);
    active.plan.flags &= !PRESENTATION;
    assert_eq!(old.data(), active.data());

    let (_, disabled) = execute("create", &json!({"effect":off}), &Files::new()).unwrap();
    assert!(disabled.iter().all(|p| p.id != "presentation"));
    let sample = json!({"position":[1,0,0],"previous":[0,0,0],"tint":[1,0,0,0.35],"id":13});
    let mut args = json!({"effect":on,"emitter":"glow","particle":sample,"params":{"amount":0.75}});
    let result = report("previewDisplay", args.clone()).unwrap();
    let display = &result["displaySample"];
    assert_eq!(display["position"], json!([1.75, 0., 0.]));
    assert_eq!(display["previous"], json!([0.75, 0., 0.]));
    assert_eq!(display["tint"][0], 3.);
    assert!((display["tint"][3].as_f64().unwrap() - 0.35).abs() < 1e-6);
    assert_eq!(
        result["parameters"][0]["changes"]["live"][0],
        "emitters.glow.presentation"
    );
    args["particle"]["reducedFlash"] = json!(true);
    let bypass = report("previewDisplay", args.clone()).unwrap();
    assert_eq!(bypass["displaySample"]["applied"], false);
    assert_eq!(bypass["displaySample"]["position"][0], 1.);
    args["params"]["amount"] = json!(2);
    assert!(
        report("previewDisplay", args)
            .unwrap_err()
            .contains("amount")
    );
}

#[test]
fn links_member_parameters_and_keeps_programs_independent() {
    let linked = library::compose(
        &json!({"id":"pair","members":[
        {"id":"red","effect":row()},{"id":"blue","effect":row()}]}),
        &Files::new(),
    )
    .unwrap();
    let args = json!({"effect":linked,"emitter":"red.glow","particle":{},
                    "params":{"blue.amount":0.9,"red.amount":0.5}});
    let result = report("previewDisplay", args).unwrap();
    assert_eq!(result["displaySample"]["position"][0], 0.5);
    assert_eq!(result["graphics"]["looks"]["bytes"], 1600);
    assert_eq!(
        result["emitters"][1]["presentation"]["sourceMap"][0]["productOffset"],
        832
    );
    assert_eq!(
        result["emitters"][0]["presentation"]["sourceMap"][0]["line"],
        1
    );
}

#[test]
fn rejects_unsupported_inputs_before_publication() {
    for (k, v, why) in [
        ("stage", json!("particleUpdate"), "stage presentation"),
        ("attributes", json!({}), "persistent"),
        ("inputs", json!({"strength":{"slot":0}}), "symbolic"),
        (
            "inputs",
            json!({"strength":{"param":"unknown"}}),
            "unknown parameter",
        ),
    ] {
        let mut effect = row();
        effect["emitters"][0]["presentation"][k] = v;
        let error = report("validate", json!({"effect":effect})).unwrap_err();
        assert!(
            error.contains("emitters.glow.presentation") && error.contains(why),
            "{error}"
        );
    }
    let mut lamp = row();
    lamp["emitters"][0]["render"] =
        json!([{"type":"light","transport":"native","lumens":200,"radius":1}]);
    assert!(
        report("validate", json!({"effect":lamp}))
            .unwrap_err()
            .contains("native lights")
    );
    for (value, field, why) in [
        ("p.life", "life", "lifetime"),
        ("sampleCurve(inputs.gain,p.age)", "size", "table sampling"),
        (
            "p.size+1+2+3+4+5+6+7+8+9+10+11+12+13",
            "size",
            "24 instructions",
        ),
    ] {
        let mut effect = row();
        let op = &mut effect["emitters"][0]["presentation"];
        op["inputs"] = json!({"gain":{"type":"curve","keys":[[0,1],[1,2]]}});
        op["source"] = json!(format!(
            "function display(p,inputs,dt){{return {{{field}:{value}}}}}"
        ));
        op["writes"] = json!([field]);
        let error = report("validate", json!({"effect":effect})).unwrap_err();
        assert!(
            error.contains("source:1:") && error.contains(why),
            "{error}"
        );
    }
}

#[test]
fn sparse_slots_and_full_controls_stay_in_bounds() {
    let mut effect = row();
    let emitters = effect["emitters"].as_array_mut().unwrap();
    let mut empty = emitters[0].clone();
    empty.as_object_mut().unwrap().remove("presentation");
    for i in 0..15 {
        empty["id"] = json!(format!("off{i}"));
        emitters.insert(0, empty.clone());
    }
    let (info, products) = execute("create", &json!({"effect":effect}), &Files::new()).unwrap();
    let product = products.iter().find(|p| p.id == "presentation").unwrap();
    assert_eq!(product.data.len(), 12800);
    assert!(product.data[..12000].iter().all(|&x| x == 0));
    let count = info["emitters"][15]["presentation"]["instructions"]
        .as_u64()
        .unwrap();
    assert_eq!(product.data[12000], count as u8);
    assert_eq!(
        info["graphics"]["looks"]["sha256"],
        format!("{:x}", Sha256::digest(&product.data))
    );

    let system = lower::compile(&row()).unwrap();
    let plan = &system.plan;
    let mut s = Box::new(sim::State::EMPTY);
    let handles = (1..=16)
        .map(|i| s.play(plan, i, i, [0.; 3], 0).handle)
        .collect::<Vec<_>>();
    assert!(handles.iter().all(|&h| h != 0));
    s.stop(plan, handles[1], sim::CLEAR, 0);
    s.comfort(handles[15], true);
    s.set(plan, handles[15], plan.params[0].key, [0.5, 0., 0., 0.]);
    s.step(plan, 1, &mut sim::Empty);
    let mut out = [[[0.; 4]; 17]; sim::INSTANCES];
    assert_eq!(s.display(plan,&mut out), 16);
    assert_eq!(out[1], [[0.; 4]; 17]);
    assert_eq!(out[15][0], [1., 1., 0., 0.]);
    assert_eq!(out[15][1][0], 0.5);
}
