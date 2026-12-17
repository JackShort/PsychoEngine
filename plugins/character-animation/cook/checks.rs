use super::*;
fn run(method: &str, args: Value) -> (Value, BTreeMap<String, Value>) {
    let (report, files) =
        handle(method, &args, &Files::new()).unwrap_or_else(|e| panic!("{method}: {e}"));
    let docs = files
        .into_iter()
        .map(|f| (f.id, serde_json::from_slice(&f.data).unwrap()))
        .collect();
    (report, docs)
}
#[test]
fn presets_are_executable() {
    for name in ["guide", "limb", "dialogue", "cycles", "attention"] {
        let (r, d) = run("create", json!({"preset":name}));
        let (v, files) = run("validate", json!({"source":d["source"]}));
        assert!(files.is_empty());
        assert_eq!(v["sourceSha256"], r["sourceSha256"]);
        let (_, c) = run("compile", json!({"source":d["source"]}));
        assert_eq!(d["source"], c["source"]);
        assert!(!c.contains_key("config"));
        let (_, p) = run("probe", json!({"source":d["source"]}));
        if name == "attention" {
            assert_eq!(p["request"]["apply"], false)
        } else {
            assert!(p["case"]["calls"].is_array())
        }
    }
}
#[test]
fn pairs_use_actor_slots() {
    let mut v = preset("attention").unwrap();
    v["plan"]["pairs"] = json!([["lead", "peer"]]);
    v["plan"]["radius"] = json!(3);
    v["plan"]["headingHistory"] = json!(true);
    assert!(handle("validate", &json!({"source":v}), &Files::new()).is_err());
    v["plan"]["changes"] = json!(2);
    let (report, d) = run("compile", json!({"source":v}));
    assert_eq!(report["pairs"], 1);
    assert_eq!(report["reserved"], 2);
    assert_eq!(report["fadeUpperBound"], 2);
    assert_eq!(d["request"]["apply"], false);
    v["plan"]["keep"] = json!(["lead", "peer"]);
    for invalid in [
        json!([["lead"]]),
        json!([["lead", "absent"]]),
        json!([["peer", "extra"]]),
        json!([["lead", "lead"]]),
        json!([["lead", "peer"], ["lead", "extra"]]),
    ] {
        v["plan"]["pairs"] = invalid;
        assert!(handle("compile", &json!({"source":v}), &Files::new()).is_err());
    }
}
#[test]
fn coherent_rig() {
    let (v, p) = run("compile", json!({"source":preset("guide").unwrap()}));
    assert_eq!(v["jointCount"], 16);
    assert_eq!(v["plantMask"], 3);
    assert_eq!(v["skipped"], json!(["eyes"]));
    assert_eq!(p["profile"]["rig"], p["entities"][0]["components"]["Rig"]);
    let mut broken = preset("limb").unwrap();
    broken["joints"][0]["parent"] = json!("tip");
    let r = handle("validate", &json!({"source":broken}), &Files::new());
    assert!(r.err().unwrap().contains("cyclic"));
}
#[test]
fn closure_survives_coarticulation() {
    let v = json!({"version":1,"kind":"speech","id":"test","fps":60,"duration":2,
        "cues":[[0.9,"EE",0.32],[1,"MBP",0.18],[1.1,"AA",0.32]]});
    let (p, _) = run("probe", json!({"source":v,"time":1}));
    assert_eq!(p["preview"]["cue"], 2);
    assert_eq!(p["preview"]["mouth"], json!([0., 0., 0., 1.]));
    assert_eq!(p["frames"], 121);
}
#[test]
fn reject_stale_edits_and_large_documents() {
    let (r, v) = run("create", json!({"preset":"limb"}));
    let (s, _) = run(
        "edit",
        json!({"source":v["source"],"expectedSha256":r["sourceSha256"],
        "replace":[{"path":["joints",1,"position",1],"value":1.12}]}),
    );
    assert_ne!(r["sourceSha256"], s["sourceSha256"]);
    assert!(
        handle(
            "edit",
            &json!({"source":v["source"],"expectedSha256":"stale","patch":{"scale":2}}),
            &Files::new()
        )
        .is_err()
    );
    let bytes = vec![b' '; MAX_DOC + 1];
    let files = Files::from([("source".into(), bytes.as_slice())]);
    assert!(handle("validate", &json!({}), &files).is_err());
}
#[test]
fn trajectory_and_contacts() {
    let (r, c) = run("compile", json!({"source":preset("cycles").unwrap()}));
    assert_eq!(r["samples"], 32);
    assert_eq!(r["pages"], 2);
    let rows = &c["entities"][2]["components"]["MotionPage"]["samples"];
    assert_eq!(rows[0][2], 3.);
    assert_eq!(rows[1][1], 1.25);
    assert!((rows[3][1].as_f64().unwrap() - 0.875).abs() < 1e-12);
}

#[test]
fn compact_contact_index_is_optional_and_bounded() {
    let (_, docs) = run("create", json!({"preset":"cycles"}));
    let mut src = docs["source"].clone();
    let (before, ordinary) = run("compile", json!({"source":src}));
    assert!(
        ordinary["entities"][0]["components"]
            .get("ContactIndex")
            .is_none()
    );
    src["contactBounds"] = json!(true);
    let (result, mut proposed) = run("compile", json!({"source":src}));
    let node = proposed.get_mut("entities").unwrap()[0]["components"]
        .as_object_mut()
        .unwrap();
    let held = node.remove("ContactIndex").unwrap();
    assert_eq!(held["common"].as_array().unwrap().len(), 128);
    assert_eq!(held["common"][0], 3);
    assert_eq!(held["common"][1], 0);
    assert_eq!(ordinary["entities"], proposed["entities"]);
    assert_eq!(result["contactIndexBytes"], 512);
    assert_eq!(
        result["componentBytes"].as_u64().unwrap(),
        before["componentBytes"].as_u64().unwrap() + 512
    );
    src["contactBounds"] = json!(1);
    assert!(handle("compile", &json!({"source":src}), &Files::new()).is_err());
}
