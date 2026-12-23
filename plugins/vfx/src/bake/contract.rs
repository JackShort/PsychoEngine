use super::*;

fn call(method: &str, v: Value) -> Check<Value> {
    crate::cook::execute(method, &v, &Files::new()).map(|(res, _)| res[method].clone())
}

#[test]
fn matched_clip_centers_and_physical_shutters() {
    for fps in [24, 60] {
        let clip = call(
            "clip",
            json!({"preset":"waterfall","clip":{
                "fps":fps,"shots":[
                    {"id":"front","firstCenter":121,"frames":fps},
                    {"id":"side","firstCenter":121,"eye":[3,2,3],"frames":fps}
                ]
            }}),
        )
        .unwrap();
        let film = &clip["filmPlan"];
        assert_eq!(film["sequence"]["shutter"], 3. * fps as f64);
        assert_eq!(clip["intervals"][0]["firstCenter"], 121.);
        assert_eq!(clip["intervals"][1]["firstCenter"], 121.);
        assert_eq!(clip["minimumTakeTicks"], if fps == 24 { 180 } else { 181 });
        let phase = clip["shutterOffsetsTicks"][2].as_f64().unwrap();
        assert!((phase - 1. / 6.).abs() < 1e-10);
        assert_eq!(clip["frameCount"], fps * 2);
        assert_eq!(clip["durationSeconds"], 2.);
    }
    for opts in [
        json!({"width":255}),
        json!({"spatial":32,"temporal":32}),
        json!({"fps":24,"exposureMs":50}),
        json!({"fps":121}),
        json!({"shots":[{"id":"a","firstCenter":0}]}),
        json!({"shots":[{"id":"a"},{"id":"a"}]}),
        json!({"shots":[{"id":"a","eye":[0,1,0],"target":[0,1,0]}]}),
    ] {
        assert!(call("clip", json!({"preset":"waterfall","clip":opts})).is_err())
    }
}

#[test]
fn pages_replay_the_same_particle_times_and_pin_dependencies() {
    let mut args = json!({"preset":"waterfall","params":{"flow":2},"seconds":4,
        "cache":{"tickOffset":1},"dependencies":{"environment":"a".repeat(64)}});
    let first = call("bake", args.clone()).unwrap();
    assert_eq!(first["count"], 60);
    assert_eq!(
        first["next"],
        json!({"count":60,"startStep":61,"tickOffset":1})
    );
    args["cache"] = first["next"].clone();
    let page = call("bake", args.clone()).unwrap();
    assert_eq!(page["rows"][0]["tick"], 62);
    assert_eq!(page["rows"][59]["tick"], 121);
    assert_eq!(page["rows"][59]["count"], 398);
    assert_eq!(page["stride"], 80);
    assert_eq!(page["cameraDependent"], false);
    args["cache"]["count"] = json!(1);
    args["cache"]["startStep"] = json!(120);
    let single = call("bake", args.clone()).unwrap();
    assert_eq!(single["rows"][0]["count"], 398);
    assert_eq!(single["bytes"], 398 * 80);
    args["expectedBake"] = single["digest"].clone();
    assert_eq!(call("bake", args.clone()).unwrap(), single);
    args["dependencies"]["environment"] = json!("b".repeat(64));
    assert!(call("bake", args.clone()).unwrap_err().contains("stale"));
    args["cache"]["startStep"] = json!(241);
    assert!(call("bake", args).unwrap_err().contains("nonempty"));
}

#[test]
fn atlas_preserves_straight_alpha_and_extrudes_exact_gutters() {
    let pixels = [
        200, 1, 13, 255, 15, 40, 212, 123, 3, 190, 52, 12, 80, 32, 94, 0,
    ];
    let mut file = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut file, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    let files = Files::from([("tile".into(), file.clone())]);
    let mut request = json!({"preset":"waterfall","atlas":{
        "width":2,"height":2,"images":["tile","tile"],"camera":{},
        "alpha":"straight","columns":2,"padding":1,"loop":[1,2]
    }});
    let (result, out) = crate::cook::execute("bake", &request, &files).unwrap();
    let atlas = &out.iter().find(|file| file.id == "atlas").unwrap().data;
    let info = &result["bake"];
    assert_eq!(info["sha256"], sha(atlas));
    assert_eq!(info["size"], json!([8, 4]));
    assert_eq!(info["frames"][1]["rect"], json!([5, 1, 2, 2]));
    let mut decoder = png::Decoder::new(std::io::Cursor::new(atlas.as_slice())).read_info().unwrap();
    let mut data = vec![0; decoder.output_buffer_size().unwrap()];
    decoder.next_frame(&mut data).unwrap();
    for y in 0..4 {
        for x in 0..8 {
            let dst = (8 * y + x) * 4;
            let src = (y / 2 * 2 + (x % 4) / 2) * 4;
            assert_eq!(data[dst..dst + 4], pixels[src..src + 4]);
        }
    }
    request["atlas"]["alpha"] = json!("opaque");
    assert!(crate::cook::execute("bake", &request, &files).is_err());
    request["atlas"]["alpha"] = json!("straight");
    request["expectedBake"] = info["digest"].clone();
    request["atlas"]["camera"]["eye"] = json!([2, 1, 4]);
    assert!(crate::cook::execute("bake", &request, &files).is_err());
}

#[test]
fn invalid_inputs_never_silently_resize_or_choose_another_mode() {
    for opts in [
        json!({"loop":[2,1]}),
        json!({"images":["missing"],"camera":{}}),
        json!({"alpha":"unassociated?"}),
        json!({"height":4096,"columns":1}),
        json!({"bounds":[1,0,0,1]}),
        json!({"anchor":[-1,0]}),
        json!({"frameCount":0}),
        json!({"padding":500}),
    ] {
        assert!(call("bake", json!({"preset":"waterfall","atlas":opts})).is_err())
    }
    assert!(call("bake", json!({"preset":"waterfall","cache":{},"atlas":{}})).is_err());
    assert!(call("bake", json!({"preset":"waterfall","cache":{"count":-1}})).is_err());
    let plan = call("bake", json!({"preset":"waterfall","atlas":{}})).unwrap();
    assert_eq!(plan["status"], "planned");
    assert!(plan.get("sha256").is_none());
}
