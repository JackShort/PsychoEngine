use super::*;

fn wave() -> Value {
    json!({
        "schema":1,"id":"surf",
        "params":{"gain":{"min":0,"max":4,"default":1}},
        "emitters":[{"id":"line","capacity":16,
            "spawn":{"bursts":[{"time":0,"count":1}]},"init":{"life":1},
            "render":[{"type":"sprite"}],
            "presentation":{"version":1,"stage":"presentation","id":"warp",
                "source":"function warp(p,inputs,dt){return {position:p.position+p.field.xyz}}",
                "writes":["position"],
                "grid":{"version":1,"stage":"grid","id":"tide","plane":"xz",
                    "origin":[1,3,-2],"extent":[7,14],"iterations":1,
                    "inputs":{"a":{"param":"gain"}},
                    "source":"function tide(p,inputs,dt){return {field:vec4(p.position.x,p.position.z,p.age*inputs.a,p.id)}}",
                    "writes":["field"]}}
        }]
    })
}

fn evaluate(doc: &Value, pos: Vec3) -> Check<Value> {
    let args = json!({"effect":doc,"emitter":"line","particle":{"position":pos},"params":{"gain":2},"instanceTick":30});
    execute("previewDisplay", &args, &Files::new()).map(|x| x.0)
}

#[test]
fn cells_use_world_plane_time_and_clamped_neighbors() {
    let effect = wave();
    let r = evaluate(&effect, [4.5, 100., 5.]).unwrap();
    let p = &r["displaySample"];
    let grid = &p["grid"];
    assert_eq!(grid["coordinate"], json!([3.5, 3.5]));
    assert_eq!(grid["initial"][0], json!([1., -2., 1., 0.]));
    assert_eq!(grid["initial"][63], json!([8., 12., 1., 63.]));
    assert_eq!(grid["cells"][0], json!([1.125, -1.75, 1., 1.125]));
    assert_eq!(grid["sample"], json!([4.5, 5., 1., 31.5]));
    assert_eq!(p["position"], json!([9., 105., 6.]));
    assert_eq!(r["graphics"]["looks"]["bytes"], 13632);
    let stage = &r["emitters"][0]["presentation"]["grid"];
    assert_eq!(stage["sourceMap"][0]["productOffset"], 12832);
    assert_eq!(stage["storage"]["tileBytes"], 1056);
    assert_eq!(
        r["parameters"][0]["changes"]["live"][0],
        "emitters.line.presentation.grid"
    );
    let edge = evaluate(&effect, [-100., 0., 200.]).unwrap();
    assert_eq!(edge["displaySample"]["grid"]["sample"], grid["cells"][56]);
    let mut alt = wave();
    let spec = &mut alt["emitters"][0]["presentation"]["grid"];
    spec["plane"] = json!("yz");
    spec["iterations"] = json!(0);
    spec["source"] = json!(
        "function tide(p,inputs,dt){return {field:vec4(p.position.y,p.position.z,12000,-11000)}}"
    );
    let side = evaluate(&alt, [99., 3., -2.]).unwrap();
    assert_eq!(
        side["displaySample"]["grid"]["cells"][63],
        json!([10., 12., 10000., -10000.])
    );
}

#[test]
fn bounded_inputs_and_feedback_are_checked_before_apply() {
    for (k, v, why) in [
        ("plane", json!("zx"), "plane"),
        ("version", json!(2), "version"),
        ("iterations", json!(5), "iterations"),
        ("extent", json!([0, 1]), "extent"),
        (
            "source",
            json!("function tide(p,inputs,dt){return {field:p.field}}"),
            "read only",
        ),
        (
            "source",
            json!("function tide(p,inputs,dt){return {field:p.tint}}"),
            "read only",
        ),
        ("writes", json!(["position"]), "field"),
        ("inputs", json!({"a":{"slot":0}}), "symbolic"),
        ("wgsl", json!("text"), "wgsl"),
    ] {
        let mut doc = wave();
        doc["emitters"][0]["presentation"]["grid"][k] = v;
        let err = evaluate(&doc, [0.; 3]).unwrap_err();
        assert!(
            err.contains(why) && err.contains("presentation") && err.contains("grid"),
            "{err}"
        );
    }
    let mut doc = wave();
    doc["emitters"][0]["presentation"]["source"] =
        json!("function warp(p,inputs,dt){return {position:p.position}}");
    assert!(evaluate(&doc, [0.; 3]).unwrap_err().contains("p.field"));
    let mut args = json!({"effect":wave(),"emitter":"line","particle":{}});
    assert!(
        execute("previewDisplay", &args, &Files::new())
            .err()
            .unwrap()
            .contains("instanceTick")
    );
    args["particle"]["reducedFlash"] = json!(true);
    let (bypass, _) = execute("previewDisplay", &args, &Files::new()).unwrap();
    assert_eq!(bypass["displaySample"]["grid"]["applied"], false);
    let mut doc = wave();
    let array = doc["emitters"].as_array_mut().unwrap();
    for i in 1..=4 {
        let mut e = array[0].clone();
        e["id"] = json!(format!("e{i}"));
        array.push(e);
    }
    assert!(
        evaluate(&doc, [0.; 3])
            .unwrap_err()
            .contains("up to 4 grids")
    );
    doc["emitters"].as_array_mut().unwrap().pop();
    let full = evaluate(&doc, [0.; 3]).unwrap();
    assert_eq!(full["graphics"]["looks"]["bytes"], 16128);
}

#[test]
fn linked_slots_route_only_matching_instances_and_pause() {
    let effect = library::compose(
        &json!({"id":"pair","members":[{"id":"a","effect":wave()},
        {"id":"b","effect":wave()}]}),
        &Files::new(),
    )
    .unwrap();
    let args = json!({"effect":effect,"emitter":"b.line","particle":{},"params":{"a.gain":2,"b.gain":3},"instanceTick":60});
    let (info, products) = execute("previewDisplay", &args, &Files::new()).unwrap();
    assert_eq!(info["displaySample"]["grid"]["sample"][2], 3.);
    let product = products.iter().find(|x| x.id == "presentation").unwrap();
    let words = product
        .data
        .chunks_exact(4)
        .map(|x| u32::from_le_bytes(x.try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(
        [words[6], words[206], words[3407], words[3615]],
        [1, 2, 1, 2]
    );
    let sys = lower::compile(&effect).unwrap();
    let plan = &sys.plan;
    let mut s = Box::new(sim::State::EMPTY);
    let a = s.start(plan, plan.members[0], 1, 2, [0.; 3], 0).handle;
    let b = s.start(plan, plan.members[1], 2, 2, [0.; 3], 0).handle;
    assert!(a != 0 && b != 0);
    s.step(plan, 1, &mut sim::Empty);
    s.pause(a);
    s.step(plan, 2, &mut sim::Empty);
    let mut data = vec![[[0.; 4]; 17]; sim::INSTANCES];
    assert_eq!(s.display(plan, &mut data), 2);
    assert_eq!(data[0][0], [0., 1., sim::DT, 1.]);
    assert_eq!(data[1][0], [0., 1., 2. * sim::DT, 2.]);
}
