use super::*;

// The first triangle deliberately starts at vertex 8. Vertices 0 and 9
// have the same solver position but are different authored UV records.
fn panel() -> Value {
    let positions = (0..10).map(|i| [i % 3, i % 9 / 3, 0]).collect::<Vec<_>>();
    let uv = (0..10).map(|i| [i as f32 / 16., 0.]).collect::<Vec<_>>();
    json!({"kind":"mesh","positions":positions,"uv":uv,
        "indices":[8,7,4,8,4,5, 7,6,3,7,3,4, 5,4,1,5,1,2, 4,3,0,4,9,1]})
}

fn request(id: &str) -> Value {
    args(
        id,
        panel(),
        json!({"rig":{"type":"custom","smooth":3,"softness":0.38,
        "joints":[{"name":"base","position":[1,0,0],"radius":0.38},
                  {"name":"link","parent":"base","position":[1,1,0],"tip":[1,2,0],"radius":0.38}]},
        "triangles":64,"coarseTriangles":64,"animations":[{"name":"slide",
          "channels":[{"node":"link","path":"translation","times":[0,1],
           "values":[[0,1,0],[0.25,1,0]]}]}]}),
    )
}

fn stats(result: &Value) -> &Value {
    &result["report"]["preparation"]["rigging"]["weights"]
}

fn address(v: &ModelVertex) -> usize {
    (v.uv[0] * 16.).round() as usize
}

#[test]
fn copies_match_only_selected_quantized_records_after_smoothing() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let baseline = prepare(&root.0, &mut p, &request("original")).unwrap();
    assert!(stats(&baseline).get("weightCopies").is_none());
    let mut expected = load(&root.0, &p.assets["original"]).unwrap();
    let stream = &mut expected.imported.stream;
    assert!(!stream.keys.is_empty());
    assert_eq!(stream.vertices.len(), 10);
    let find = |id| *stream.vertices.iter().find(|v| address(v) == id).unwrap();
    let anchor = find(4);
    assert_eq!(anchor.weights.into_iter().filter(|&x| x > 0).count(), 2);
    assert_eq!(find(0).weights, find(9).weights);
    assert_ne!(
        (find(0).joints, find(0).weights),
        (anchor.joints, anchor.weights)
    );

    // Compute the expected encoded package independently from the ordinary
    // automatic solve. Leave the second seam record alone.
    let mut changed = 0;
    let mut before = 0;
    for v in &mut stream.vertices {
        if matches!(address(v), 4 | 9) {
            continue;
        }
        if (v.joints, v.weights) != (anchor.joints, anchor.weights) {
            changed += 1;
        }
        before += v.weights.into_iter().filter(|&x| x > 0).count();
        v.joints = anchor.joints;
        v.weights = anchor.weights;
    }
    let mut copied = request("copied");
    copied["settings"]["rig"]["weightCopies"] =
        json!([{"piece":0,"from":4,"to":[0,1,2,3,5,6,7,8]}]);
    let result = prepare(&root.0, &mut p, &copied).unwrap();
    assert_eq!(
        expected.encode().unwrap(),
        assets::bytes(&root.0, &p.assets["copied"]).unwrap()
    );
    assert_ne!(result["digest"], baseline["digest"]);
    let w = stats(&result);
    assert_eq!(w["positions"], 9);
    assert_eq!(w["vertices"], 10);
    assert_eq!(w["quantizedSum"], 255);
    assert_eq!(w["unweighted"], 0);
    assert_eq!(
        w["weightCopies"],
        json!({"groups":1,"destinations":8,"changed":changed,
        "nonzeroBefore":before,"nonzeroAfter":16,"quantizedSum":255,"unweighted":0})
    );

    // Partitioning and ordering the writers cannot change the payload.
    copied["id"] = json!("split");
    copied["settings"]["rig"]["weightCopies"] = json!([
        {"piece":0,"from":4,"to":[8,7,6,5]}, {"piece":0,"from":4,"to":[3,2,1,0]}]);
    let split = prepare(&root.0, &mut p, &copied).unwrap();
    assert_eq!(split["digest"], result["digest"]);
    assert_eq!(stats(&split)["weightCopies"]["groups"], 2);
    copied["id"] = json!("same");
    copied["settings"]["rig"]["weightCopies"] = json!([{"piece":0,"from":0,"to":[9]}]);
    let same = prepare(&root.0, &mut p, &copied).unwrap();
    assert_eq!(same["digest"], baseline["digest"]);
    assert_eq!(stats(&same)["weightCopies"]["changed"], 0);
}

#[test]
fn address_space_matches_zones_and_both_simplified_levels() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let mut a = request("grouped");
    a["geometry"] = json!({"parts":[{"kind":"box","visible":false}, {"kind":"box"},
        {"parts":[panel(),panel()]}]});
    let s = &mut a["settings"];
    s["triangles"] = json!(22);
    s["coarseTriangles"] = json!(7);
    s["rig"]["zones"] = json!([
        {"pieces":[1],"joints":["#0","#1"]}, {"pieces":[2],"joints":["base"]}]);
    s["rig"]["smooth"] = json!(0);
    s["rig"]["weightCopies"] = json!([
        {"piece":1,"from":4,"to":[0,1,2,3,5,6,7,8,9]},
        {"piece":2,"from":4,"to":[0,1,2,3,5,6,7,8,9]}]);
    let result = prepare(&root.0, &mut p, &a).unwrap();
    let w = stats(&result);
    let copies = &w["weightCopies"];
    assert_eq!(copies["groups"], 2);
    assert_eq!(copies["destinations"], 18);
    assert!(copies["nonzeroBefore"].as_u64().unwrap() < 27);
    assert_eq!(copies["nonzeroAfter"], 27);
    assert_eq!(w["zones"][1]["rigid"], true);
    let data = load(&root.0, &p.assets["grouped"]).unwrap().imported;
    assert!(data.model.detail.is_some());
    let mut counts = [0; 4];
    for part in [1, 2] {
        for fine in [false, true] {
            let (g, indices) = geometry(&data, fine, part);
            assert!(!indices.is_empty());
            for &index in indices {
                let v = g.vertices[index as usize];
                assert_eq!(v.weights.iter().map(|&w| w as usize).sum::<usize>(), 255);
                let n = v.weights.iter().filter(|&&w| w > 0).count();
                assert_eq!(n, 3 - part);
                if part == 2 {
                    assert_eq!(v.joints[0], 0);
                }
            }
            if fine {
                counts[2 - part] += 10;
            }
        }
    }
    for i in 0..4 {
        assert!(w["byInfluenceCount"][i].as_u64().unwrap() >= counts[i]);
    }
}

#[test]
fn malformed_writers_and_unstable_sources_cannot_publish() {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let valid = json!({"piece":0,"from":4,"to":[1,2]});
    let mut a = request("invalid");
    for bad in [
        json!(null),
        json!([]),
        valid.clone(),
        json!([{}]),
        json!([[0, 4, [1, 2]]]),
        json!([{"piece":0,"from":8,"to":[]}]),
        json!([{"piece":0,"from":-1,"to":[0]}]),
        json!([{"piece":0,"from":1.5,"to":[0]}]),
        json!([{"piece":1,"from":4,"to":[0]}]),
        json!([{"piece":0,"from":10,"to":[0]}]),
        json!([{"piece":0,"from":4,"to":[1,10]}]),
        json!([{"piece":0,"from":4,"to":[1,4]}]),
        json!([{"piece":0,"from":4,"to":[1,1]}]),
        json!([valid, {"piece":0,"from":3,"to":[2]}]),
        json!([valid, {"piece":0,"from":2,"to":[3]}]),
        json!([{"piece":0,"from":2,"to":[3]},valid]),
        json!([valid, {"piece":0,"from":1,"to":[4]}]),
        json!([{"piece":0,"from":4,"to":[{"piece":1,"index":2}]}]),
        json!([{"piece":0,"from":4,"to":[2],"skin":1}]),
        json!([{"piece":0,"from":4,"to":[2],"toPiece":1}]),
    ] {
        a["settings"]["rig"]["weightCopies"] = bad;
        let error = prepare(&root.0, &mut p, &a).unwrap_err();
        assert!(error.to_string().contains("weightCopies"), "{error:#}");
    }
    a["settings"]["rig"]["weightCopies"] = json!([valid]);
    for setting in ["topology", "uv"] {
        let mut bad = a.clone();
        bad["settings"][setting] = json!("rebuild");
        assert!(prepare(&root.0, &mut p, &bad).is_err());
    }
    for v in [
        json!({"kind":"box"}),
        json!({"kind":"drape"}),
        json!({"kind":"mesh","positions":[[0,0,0],[0,1,0],[1,0,0]]}),
    ] {
        a["geometry"] = v;
        assert!(prepare(&root.0, &mut p, &a).is_err());
    }
    assert!(p.assets.is_empty());
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 0);
    prepare(&root.0, &mut p, &request("skinned")).unwrap();
    a.as_object_mut().unwrap().remove("geometry");
    a["source"] = json!("skinned");
    a["settings"]["rig"]["replace"] = json!(true);
    assert!(prepare(&root.0, &mut p, &a).is_err());
    assert_eq!(p.assets.len(), 1);
}

#[test]
fn schema_publishes_addressing_and_limits() {
    let mut input = json!({"type": "object", "properties": {"settings": {"type": "object"}}});
    super::guide::schema("models.prepare", &mut input);
    let schema = &input["properties"]["settings"]["properties"]["rig"]["properties"]
        ["weightCopies"];
    assert_eq!(schema["minItems"], 1);
    assert_eq!(schema["maxItems"], 8192);
    assert_eq!(schema["items"]["additionalProperties"], false);
    assert_eq!(schema["items"]["required"], json!(["piece", "from", "to"]));
    assert_eq!(schema["items"]["properties"]["to"]["maxItems"], 65536);
}
