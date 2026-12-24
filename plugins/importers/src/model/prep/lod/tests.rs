use super::*;

fn fixture() -> (Workspace, Project, Value) {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let geometry = json!({"parts":[
        {"kind":"sphere","segments":32,"translation":[-0.4,0.0,0.0],"color":"#208040"},
        {"kind":"box","translation":[0.6,0.0,0.0],"color":"#403020"}
    ]});
    let mut request = args(
        "original",
        geometry,
        json!({"coarseTriangles":2000,"triangles":2000}),
    );
    request["distribute"] = json!(false);
    prepare(&root.0, &mut p, &request).unwrap();
    // The effective, authored cluster policy must survive the derivative.
    p.assets.get_mut("original").unwrap().settings["clustered"] = json!(false);
    let preview = json!({"id":"optimized","source":"original","dryRun":true,"settings":{
        "coarseTriangles":240,"threshold":83,
        "lodAdvice":{"maxStreamBytes":64000,"maxAddedStretch":0.01,"maxSilhouetteError":0.20,
                     "minMaterialContinuity":0.95,"maxDepthRmsMetres":0.5}
    }});
    (root, p, preview)
}

#[test]
fn measured_recommendation_replays_exact_payload_and_retains_grants() {
    let (root, mut project, mut request) = fixture();
    let original = project.assets["original"].clone();
    let mut preview = project.clone();
    let first = prepare(&root.0, &mut preview, &request).unwrap();
    let plan = &first["lodAdvice"];
    assert_eq!(plan["status"], "recommended", "{plan}");
    assert_eq!(
        first,
        prepare(&root.0, &mut project.clone(), &request).unwrap()
    );
    assert!(assets::bytes(&root.0, &preview.assets["optimized"]).is_err());
    let recommended = &plan["recommendation"];
    assert_eq!(recommended["digest"], first["digest"]);
    let index = recommended["index"].as_u64().unwrap() as usize;
    let choice = &plan["candidates"][index];
    assert_eq!(choice["violations"], json!([]));
    let bytes = choice["metrics"]["streamBytes"].as_u64().unwrap();
    assert!(bytes <= 64_000);
    for row in plan["candidates"].as_array().unwrap() {
        if row["violations"] == json!([]) {
            assert!(row["metrics"]["streamBytes"].as_u64().unwrap() >= bytes);
        }
    }
    request["settings"] = recommended["settings"].clone();
    request["dryRun"] = json!(false);
    let next = prepare(&root.0, &mut project, &request).unwrap();
    assert_eq!(first["digest"], next["digest"]);
    assert_eq!(first["report"], next["report"]);
    let cooked = &project.assets["optimized"];
    assert_eq!(cooked.settings["inputs"][0]["digest"], original.digest);
    assert_eq!(cooked.settings["clustered"], false);
    assert!(!cooked.distribute);
    assert_eq!(cooked.author, original.author);
    assert_eq!(cooked.license, original.license);
    assert_eq!(project.assets["original"], original);
    let a = load(&root.0, &original).unwrap();
    let b = load(&root.0, cooked).unwrap();
    assert_eq!(b.imported.model.detail.as_ref().unwrap().threshold, 83.);
    assert_eq!(bytes as usize, b.imported.stream.byte_len());
    assert!(b.imported.stream.indices.len() / 3 <= 240);
    let mut x = vec![];
    let mut y = vec![];
    assert!(a.imported.model.detail.is_none());
    a.imported.stream.write(&mut x);
    b.imported.detail.write(&mut y);
    assert_eq!(x, y);
    assert_eq!(a.maps, b.maps);
    assert_eq!(b.imported.model.pieces.len(), a.imported.model.pieces.len());
    // A repeated request on the now healthy model should recommend no new asset.
    let again = json!({"dryRun":true,"id":"another","source":"optimized","settings":{
        "coarseTriangles":240,"lodAdvice":{"maxStreamBytes":64000,"maxAddedStretch":0.01,"maxSilhouetteError":0.20}}});
    let fit = prepare(&root.0, &mut project, &again).unwrap();
    assert_eq!(fit["lodAdvice"]["status"], "alreadyFits");
    assert!(!project.assets.contains_key("another"));
}

#[test]
fn invalid_controls_or_stale_pins_cannot_publish() {
    let (root, p, q) = fixture();
    let plan = prepare(&root.0, &mut p.clone(), &q).unwrap();
    let mut adopt = q.clone();
    adopt["dryRun"] = json!(false);
    adopt["settings"] = plan["lodAdvice"]["recommendation"]["settings"].clone();
    let mut bad = vec![];
    for (path, value) in [
        ("/dryRun", json!(false)),
        ("/settings/coarseTriangles", json!(0)),
        ("/settings/threshold", json!(1_048_577)),
        ("/settings/lodAdvice/maxStreamBytes", json!(1_073_741_825)),
        ("/settings/lodAdvice/maxAddedStretch", json!(-1)),
        ("/settings/lodAdvice/maxSilhouetteError", json!(1.1)),
        ("/settings/lodAdvice/minMaterialContinuity", json!(1.2)),
        ("/settings/lodAdvice/maxDepthRmsMetres", json!(-1)),
    ] {
        let mut invalid = q.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        bad.push(invalid);
    }
    let mut conflicting = adopt.clone();
    conflicting["dryRun"] = json!(true);
    conflicting["settings"]["lodAdvice"] = q["settings"]["lodAdvice"].clone();
    bad.push(conflicting);
    let mut unknown = q.clone();
    unknown["settings"]["rig"] = json!("auto");
    bad.push(unknown);
    for (k, v) in [
        ("sourceDigest", json!("stale")),
        ("sourceRecord", json!("changed")),
        ("targets", json!([1])),
        ("targets", json!([1, 0])),
        ("targets", json!([1, 100_000_001])),
        ("targets", json!([100, 100000])),
        ("maxStreamBytes", json!(1)),
        ("expectedDigest", json!("wrong")),
    ] {
        let mut invalid = adopt.clone();
        invalid["settings"]["coarseAllocation"][k] = v;
        bad.push(invalid);
    }
    for invalid in bad {
        let mut copy = p.clone();
        assert!(prepare(&root.0, &mut copy, &invalid).is_err(), "{invalid}");
        assert_eq!(copy.assets, p.assets);
    }
    let mut changed = p.clone();
    changed.assets.get_mut("original").unwrap().license = "changed".into();
    let failure = prepare(&root.0, &mut changed, &adopt)
        .unwrap_err()
        .to_string();
    assert!(failure.contains("sourceRecord"), "{failure}");
    assert!(!changed.assets.contains_key("optimized"));
    assert!(
        assets::bytes(&root.0, &{
            let mut copy = p.clone();
            prepare(&root.0, &mut copy, &q).unwrap();
            copy.assets["optimized"].clone()
        })
        .is_err()
    );
}

#[test]
fn infeasible_limits_and_animated_sources_fail_closed() {
    let (root, mut p, mut q) = fixture();
    q["settings"]["lodAdvice"]["maxStreamBytes"] = json!(1);
    let result = prepare(&root.0, &mut p, &q).unwrap();
    assert_eq!(result["lodAdvice"]["status"], "noFit");
    assert!(result["lodAdvice"]["recommendation"].is_null());
    assert!(result.get("digest").is_none());
    assert!(!p.assets.contains_key("optimized"));
    let rig = args(
        "skin",
        json!({"kind":"capsule","size":[0.4,2,0.4]}),
        json!({"rig":{"type":"chain","segments":4,"testPose":true}}),
    );
    prepare(&root.0, &mut p, &rig).unwrap();
    q["source"] = json!("skin");
    let err = prepare(&root.0, &mut p, &q).unwrap_err().to_string();
    assert!(err.contains("rigid source"), "{err}");
    assert!(!p.assets.contains_key("optimized"));
}

#[test]
fn cli_schema_explains_analysis_and_adoption() {
    let mut schema = json!({"type": "object", "properties": {"settings": {"type": "object"}}});
    super::super::guide::schema("models.prepare", &mut schema);
    let settings = &schema["properties"]["settings"]["properties"];
    assert!(settings["lodAdvice"]["properties"]["maxAddedStretch"].is_object());
    assert!(settings["coarseAllocation"]["properties"]["expectedDigest"].is_object());
}
