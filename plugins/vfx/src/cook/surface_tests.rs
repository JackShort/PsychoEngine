use super::*;
fn chalk(mode: &str, ids: Value) -> Value {
    json!({"schema":1,"id":"chalk","emitters":[{"id":"mark","capacity":128,
        "spawn":{"bursts":[{"time":0,"count":128}]},"init":{"life":1},
        "render":[{"type":"decal","materialFilter":{"version":1,"mode":mode,"ids":ids}}]}]})
}
#[test]
fn require_explicit_receiver_policies_before_cooking() {
    let mut effect = chalk("allow", json!([2]));
    for rule in [
        json!(null),
        json!(false),
        json!({}),
        json!({"mode":"allow","ids":[1]}),
        json!({"version":1,"ids":[1]}),
        json!({"version":1,"mode":"deny"}),
        json!({"version":2,"mode":"deny","ids":[1]}),
        json!({"version":1,"mode":"ignore","ids":[1]}),
        json!({"version":1,"mode":"allow","ids":[1],"allow":true}),
    ] {
        effect["emitters"][0]["render"][0]["materialFilter"] = rule;
        let msg = execute("create", &json!({"effect":effect}), &Files::new())
            .err()
            .unwrap();
        assert!(
            msg.contains("emitters.mark.render.decal.materialFilter"),
            "{msg}"
        );
    }
    let too_many: Vec<u32> = (1..=(surfaces::LIMIT as u32 + 1)).collect();
    for list in [
        json!([]),
        json!([1, 1]),
        json!([1, 1.0]),
        json!([4294967294.5]),
        json!([0]),
        json!(too_many),
        json!([-1]),
        json!([1.5]),
        json!([true]),
        json!(["2"]),
        json!([null]),
        json!([4294967296u64]),
    ] {
        assert!(lower::compile(&chalk("deny", list)).is_err())
    }
    let full_limit: Vec<u32> = (1..=(surfaces::LIMIT as u32)).collect();
    assert!(lower::compile(&chalk("deny", json!(full_limit))).is_ok());
    let mut doc = chalk("allow", json!([2]));
    let direct =
        surfaces::parse(&json!({"version":1,"mode":"allow","ids":[4294967295.0,16777217.0,2.0]}))
            .expect("view.buffer kindPlusOne values");
    assert_eq!(
        direct.describe(1)["ids"],
        json!([2, 16777217, 4294967295u32])
    );
    for kind in ["sprite", "mesh", "light", "distortion", "ribbon"] {
        doc["emitters"][0]["render"][0]["type"] = json!(kind);
        assert!(lower::compile(&doc).is_err())
    }
}
#[test]
fn variant_eligibility_follows_cooked_products_even_before_birth() -> Check<()> {
    let mut effect = chalk("allow", json!([2,7]));
    effect["emitters"][0]["spawn"]["bursts"][0]["time"] = json!(6);
    let mut plain = effect.clone();
    plain["emitters"][0]["render"][0]
        .as_object_mut().unwrap().remove("materialFilter");
    for (doc, bound) in [(&plain,false), (&effect,true)] {
        let args = json!({"effect":doc});
        let (report,files) = execute("validate",&args,&Files::new())?;
        let graph = &report["budget"]["graph"];
        assert_eq!(graph["selection"]["product"],"surfaces");
        assert_eq!(graph["selection"]["bound"],bound);
        assert_eq!(graph["selection"]["materialIdBytesPerPixelIfSpecialized"],if bound {4} else {0});
        assert_eq!(graph["resources"]["surfaces"]["bytes"],surfaces::BYTES);
        assert_eq!(graph["reservations"]["bytes"],1_692_224);
        assert_eq!(graph["productVariant"]["version"],1);
        assert_eq!(graph["productVariant"]["product"],"surfaces");
        assert_eq!(graph["productVariant"]["absent"]["sprite"]["shader"],"sheets");
        assert_eq!(report["graphics"].get("surfaces").is_some(),bound);
        assert_eq!(files.iter().any(|f| f.id=="surfaces"),bound);
    }
    let mut other = plain.clone();
    other["emitters"][0]["presentation"] = json!({"version":1,"stage":"presentation",
        "id":"unchanged","inputs":{},"writes":["size"],
        "source":"function unchanged(p, inputs, dt) { return {size:p.size} }"});
    let (edited,products) = execute("validate",&json!({"effect":other}),&Files::new())?;
    assert_eq!(edited["budget"]["graph"]["selection"]["bound"],false);
    assert!(edited["graphics"].get("looks").is_some());
    assert!(!products.iter().any(|p| p.id=="surfaces"));
    let args = json!({"id":"group","members":[{"id":"now","effect":plain},{"id":"later","effect":effect}]});
    let (report,products) = execute("compose",&args,&Files::new())?;
    assert_eq!(report["graphics"]["surfaces"]["emitters"],json!(["later.mark"]));
    let doc: Value = serde_json::from_slice(&products[0].data).unwrap();
    let (preview,_) = execute("sheet",&json!({"effect":doc,"member":"now"}),&Files::new())?;
    assert_eq!(preview["budget"]["graph"]["selection"]["bound"],true);
    assert_eq!(preview["graphics"],report["graphics"]);
    Ok(())
}

#[test]
fn projection_leaves_the_simulation_alone() -> Check<()> {
    let mut effect = chalk("deny", json!([2]));
    let base = effect["emitters"][0].clone();
    let mut emitters = Vec::new();
    for i in 0..EMITTERS {
        let mut row = base.clone();
        row["id"] = json!(format!("m{i}"));
        row["render"][0]["materialFilter"]["mode"] =
            json!(if i % 2 == 0 { "allow" } else { "deny" });
        row["render"][0]["materialFilter"]["ids"] = json!([4294967295u32, 7, 4, 2, 3, 6, 1, 5]);
        emitters.push(row)
    }
    effect["emitters"] = json!(emitters);
    let (report, files) = execute("validate", &json!({"effect":effect}), &Files::new())?;
    assert_eq!(report["slots"], SLOTS);
    assert_eq!(
        report["budget"]["graph"]["sharedScene"]["materialIds"]["bytesPerInternalPixel"],
        4
    );
    assert_eq!(
        report["emitters"][15]["materialFilter"]["idsOffset"],
        4 * (EMITTERS + 15 * surfaces::LIMIT)
    );
    let bytes = &files.iter().find(|p| p.id == "surfaces").unwrap().data;
    assert_eq!(bytes.len(), surfaces::BYTES);
    let vals: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .collect();
    assert_eq!(&vals[0..4], &[1, 2, 1, 2]);
    let base15 = EMITTERS + 15 * surfaces::LIMIT;
    assert_eq!(&vals[base15..base15 + 8], &[1, 2, 3, 4, 5, 6, 7, u32::MAX]);
    assert!(vals[base15 + 8..base15 + surfaces::LIMIT].iter().all(|&v| v == 0));
    let enabled = lower::compile(&effect)?;
    for row in &mut emitters {
        row["render"][0]
            .as_object_mut()
            .unwrap()
            .remove("materialFilter");
    }
    effect["emitters"] = json!(emitters);
    let plain = lower::compile(&effect)?;
    assert_eq!(enabled.data(), plain.data());
    let (report, files) = execute("validate", &json!({"effect":effect}), &Files::new())?;
    assert!(files.iter().all(|p| p.id != "surfaces"));
    assert!(report["graphics"].as_object().unwrap().is_empty());
    let rows = |p: &Plan| {
        let mut s = Box::new(sim::State::EMPTY);
        s.play(p, 1, 7, [0.; 3], 0);
        s.step(p, 1, &mut sim::Empty);
        let mut out = vec![[0u32; 16]; SLOTS];
        let n = s.rows(p, &mut out);
        assert!(n > 0);
        assert!(out[..n].iter().all(|r| r[14] & 8 != 0 && r[14] >> 30 == 0));
        out
    };
    assert_eq!(rows(&enabled.plan), rows(&plain.plan));
    Ok(())
}
#[test]
fn linked_effects_keep_the_filter_of_each_emitter() -> Check<()> {
    let args = json!({"id":"pack","members":[{"id":"wet","effect":chalk("allow",json!([25,7,2]))},
        {"id":"dry","effect":chalk("deny",json!([2]))}]});
    let (report, _) = execute("compose", &args, &Files::new())?;
    assert_eq!(
        report["graphics"]["surfaces"]["emitters"],
        json!(["wet.mark", "dry.mark"])
    );
    assert_eq!(report["emitters"][1]["materialFilter"]["mode"], "deny");
    assert_eq!(report["emitters"][1]["materialFilter"]["markerOffset"], 4);
    assert_eq!(
        report["emitters"][0]["materialFilter"]["ids"],
        json!([2, 7, 25])
    );
    Ok(())
}

#[test]
fn mixed_layers_and_unfiltered_decals() -> Check<()> {
    let mut effect = chalk("allow", json!([2]));
    let decal = effect["emitters"][0]["render"][0].clone();
    effect["emitters"][0]["render"] = json!([{"type":"sprite","blend":"add"}, decal]);
    let (report, _) = execute("validate", &json!({"effect":effect}), &Files::new())?;
    assert_eq!(report["emitters"][0]["materialFilter"]["ids"], json!([2]));
    effect["emitters"][0]["fallback"] = json!({"through":1,"render":[decal]});
    assert!(lower::compile(&effect).is_err());
    effect["emitters"][0]
        .as_object_mut()
        .unwrap()
        .remove("fallback");
    effect["emitters"][0]["render"] = json!([decal, decal]);
    assert!(lower::compile(&effect).is_err());
    effect["emitters"][0]["render"] = json!([{"type":"decal"}]);
    assert!(lower::compile(&effect)?.surfaces.is_empty());
    Ok(())
}
