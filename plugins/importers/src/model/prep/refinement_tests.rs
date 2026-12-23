use super::refinement::configure;
use super::*;

fn fresh() -> (Workspace, Project, Value) {
    let root = Workspace::new();
    let mut p = engine::project::template("blank").unwrap();
    let mut arg = args("panel", block([2., 1., 0.2], [0., 0., 0.]), json!({}));
    arg["distribute"] = json!(false);
    prepare(&root.0, &mut p, &arg).unwrap();
    let settings = json!({"leafTriangles":128,"pageKiB":64,"pixelError":0.35,"contourSupport":true,"nearSupportKiB":20,"canopySupportKiB":8});
    let req =
        json!({"id":"panel","digest":p.assets["panel"].digest,"mode":"on","settings":settings});
    (root, p, req)
}
#[test]
fn streaming_only_change_preserves_every_other_field_and_resets_exactly() {
    let (root, mut p, request) = fresh();
    let before = serde_json::to_value(&p).unwrap();
    let expected = before.clone();
    let row = configure(&root.0, &mut p, &request).unwrap();
    assert_eq!(row["changed"], true);
    assert_eq!(row["resolved"]["contourSupport"], true);
    assert_eq!(row["resolved"]["pageKiB"], 64);
    assert_eq!(row["resolved"]["nearSupportKiB"], 20);
    assert_eq!(row["resolved"]["canopySupportKiB"], 8);
    let mut original = serde_json::to_value(&p.assets["panel"]).unwrap();
    assert_eq!(original["distribute"], false);
    assert_eq!(
        original["settings"]
            .as_object_mut()
            .unwrap()
            .remove("clustered"),
        Some(request["settings"].clone())
    );
    assert_eq!(original, expected["assets"]["panel"]);
    assert_eq!(
        configure(&root.0, &mut p, &request).unwrap()["changed"],
        false
    );
    let disable = json!({"id":"panel","digest":request["digest"],"mode":"off"});
    assert_eq!(
        configure(&root.0, &mut p, &disable).unwrap()["configured"],
        false
    );
    let clear = json!({"id":"panel","digest":request["digest"],"mode":"auto"});
    assert!(configure(&root.0, &mut p, &clear).unwrap()["configured"].is_null());
    assert_eq!(serde_json::to_value(&p).unwrap(), before);
}
#[test]
fn invalid_or_stale_layout_does_not_mutate_the_project() {
    let (root, mut p, request) = fresh();
    let before = serde_json::to_value(&p).unwrap();
    for (key, wrong) in [
        ("digest", json!("0".repeat(64))),
        ("mode", json!("auto")),
        ("mode", json!("off")),
        ("mode", json!("sometimes")),
        ("settings", json!({"provenance":null})),
        ("settings", json!({"contourSupport":2})),
        ("settings", json!({"nearSupportKiB":33})),
        ("settings", json!({"nearSupportKiB":0.5})),
        ("settings", json!({"canopySupportKiB":9})),
        ("settings", json!({"canopySupportKiB":-1})),
        ("settings", json!({"canopySupportKiB":0.25})),
        ("settings", json!({"leafTriangles":4})),
        ("settings", json!({"pageKiB":65536})),
        ("settings", json!({"pixelError":-0.5})),
        ("settings", json!(true)),
    ] {
        let mut invalid = request.clone();
        invalid[key] = wrong;
        assert!(configure(&root.0, &mut p, &invalid).is_err(), "{invalid}");
        assert_eq!(serde_json::to_value(&p).unwrap(), before);
    }
    p.assets.get_mut("panel").unwrap().bytes += 1;
    let damaged = serde_json::to_value(&p).unwrap();
    assert!(configure(&root.0, &mut p, &request).is_err());
    assert_eq!(serde_json::to_value(&p).unwrap(), damaged);
}
#[test]
fn cutout_support_preserves_tiles_and_falls_back_to_the_authoring_recipe() {
    let root = Workspace::new();
    let mut project = engine::project::template("blank").unwrap();
    for (key, flags) in [("oak", 3), ("plain", 0), ("alpha", 1), ("opaque", 2)] {
        paint(
            &root.0,
            &mut project,
            key,
            flags + 2,
            [4, 170, 58, 188],
            flags,
        );
        let asset = project.assets.get_mut(key).unwrap();
        asset.settings["recipe"] = json!({"clustered":{"nearSupportKiB":5}});
        let stored = asset.clone();
        let mut req =
            json!({"id":key,"mode":"on","digest":asset.digest,"settings":{"nearSupportKiB":4}});
        if flags != 3 {
            assert!(configure(&root.0, &mut project, &req).is_err());
            assert_eq!(
                serde_json::to_value(&project.assets[key]).unwrap(),
                json!(stored)
            );
            continue;
        }
        for wrong in [
            json!(null),
            json!({}),
            json!({"nearSupportKiB":34}),
            json!({"nearSupportKiB":8,"contourSupport":true}),
            json!({"nearSupportKiB":4,"canopySupportKiB":4}),
        ] {
            let mut invalid = req.clone();
            invalid["settings"] = wrong;
            assert!(configure(&root.0, &mut project, &invalid).is_err());
        }
        let applied = configure(&root.0, &mut project, &req).unwrap();
        assert_eq!(applied["resolved"]["nearSupportKiB"], 4);
        req.as_object_mut().unwrap().remove("settings");
        req["mode"] = json!("off");
        let off = configure(&root.0, &mut project, &req).unwrap();
        assert_eq!(off["resolved"]["nearSupportKiB"], 0);
        req["mode"] = json!("auto");
        let reset = configure(&root.0, &mut project, &req).unwrap();
        assert_eq!(reset["resolved"]["nearSupportKiB"], 5);
        assert_eq!(reset["sha256"], applied["sha256"]);
        assert_eq!(
            serde_json::to_value(&project.assets[key]).unwrap(),
            json!(stored)
        );
        project.assets.get_mut(key).unwrap().settings["slot"] = json!(48);
        assert!(configure(&root.0, &mut project, &req).is_err());
    }
}
