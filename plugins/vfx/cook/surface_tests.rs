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
    for list in [
        json!([]),
        json!([1, 1]),
        json!([1, 1.0]),
        json!([4294967294.5]),
        json!([0]),
        json!([1, 2, 3, 4, 5, 6, 7, 8, 9]),
        json!([-1]),
        json!([1.5]),
        json!([true]),
        json!(["2"]),
        json!([null]),
        json!([4294967296u64]),
    ] {
        assert!(lower::compile(&chalk("deny", list)).is_err())
    }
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
        let args = json!({"effect":doc,"surfaces":true});
        let (report,files) = execute("inspect",&args,&Files::new())?;
        let graph = &report["budget"]["graph"];
        assert_eq!(graph["selection"]["product"],"surfaces");
        assert_eq!(graph["selection"]["bound"],bound);
        assert_eq!(graph["selection"]["materialIdBytesPerPixelIfSpecialized"],if bound {4} else {0});
        assert_eq!(graph["resources"]["surfaces"]["bytes"],surfaces::BYTES);
        assert_eq!(graph["reservations"]["bytes"],1_692_736);
        assert_eq!(graph["productVariant"]["version"],1);
        assert_eq!(graph["productVariant"]["product"],"surfaces");
        for pass in ["sprite","spriteHits","spriteRaw"] {
            assert_eq!(graph["productVariant"]["absent"][pass]["shader"],"sheets");
        }
        assert_eq!(report["graphics"].get("surfaces").is_some(),bound);
        assert_eq!(files.iter().any(|f| f.id=="surfaces"),bound);
        // Requesting a readback never creates an immutable product.
        assert_eq!(report["query"]["gpuRanges"][1]["width"],surfaces::BYTES);
    }
    let mut other = plain.clone();
    other["emitters"][0]["presentation"] = json!({"version":1,"stage":"presentation",
        "id":"unchanged","inputs":{},"writes":["size"],
        "source":"function unchanged(p, inputs, dt) { return {size:p.size} }"});
    let (edited,products) = execute("inspect",&json!({"effect":other}),&Files::new())?;
    assert_eq!(edited["budget"]["graph"]["selection"]["bound"],false);
    assert!(edited["graphics"].get("looks").is_some());
    assert!(!products.iter().any(|p| p.id=="surfaces"));
    let args = json!({"id":"group","members":[{"id":"now","effect":plain},{"id":"later","effect":effect}]});
    let (report,products) = execute("compose",&args,&Files::new())?;
    assert_eq!(report["graphics"]["surfaces"]["emitters"],json!(["later.mark"]));
    let doc: Value = serde_json::from_slice(&products[0].data).unwrap();
    let (preview,_) = execute("visibility",&json!({"effect":doc,"member":"now",
        "probe":{"version":1,"emitter":"now.mark","draw":"sprite"}}),&Files::new())?;
    assert_eq!(preview["budget"]["graph"]["selection"]["bound"],true);
    assert_eq!(preview["graphics"],report["graphics"]);
    Ok(())
}

#[test]
fn observed_shader_selection_is_distinct_from_the_cook() -> Check<()> {
    let mut policy = chalk("deny", json!([2]));
    let with = lower::compile(&policy)?;
    policy["emitters"][0]["render"][0].as_object_mut().unwrap().remove("materialFilter");
    let without = lower::compile(&policy)?;
    for (bound,system) in [(false,&without),(true,&with)] {
        for mode in ["absent","bound","conservative","unknown"] {
            let branch = json!({"version":1,"product":"surfaces","resource":"surfaces","mode":mode});
            let package = json!({"id":"vfx","passes":[],"productVariant":branch});
            for frame in [json!({"tick":8,"frame":7,"passes":[package]}),
                json!({"stamp":{"tick":8,"gpuFrame":7},"renderer":{"extensions":{"packages":[package]}}})] {
                let result=profile::read(system,&json!({"observation":frame}));
                if mode=="conservative" || (mode=="bound" && bound) || (mode=="absent" && !bound) {
                    assert_eq!(result?["graph"]["productVariant"],branch);
                } else {
                    assert!(result.unwrap_err().contains("productVariant"));
                }
            }
        }
    }
    let historical = json!({"observation":{"tick":8,"frame":7,"passes":[{"id":"vfx","passes":[]}]}});
    assert!(profile::read(&without,&historical)?["graph"].get("productVariant").is_none());
    Ok(())
}

#[test]
fn projection_is_not_a_guest_mutation() -> Check<()> {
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
    let (report, files) = execute("inspect", &json!({"effect":effect}), &Files::new())?;
    assert_eq!(report["slots"], SLOTS);
    assert_eq!(
        report["budget"]["graph"]["sharedScene"]["materialIds"]["bytesPerInternalPixel"],
        4
    );
    assert_eq!(report["query"]["gpuRanges"][1]["width"], 576);
    assert_eq!(report["emitters"][15]["materialFilter"]["idsOffset"], 544);
    let bytes = &files.iter().find(|p| p.id == "surfaces").unwrap().data;
    assert_eq!(bytes.len(), 576);
    let vals: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .collect();
    assert_eq!(&vals[0..4], &[1, 2, 1, 2]);
    assert_eq!(&vals[136..144], &[1, 2, 3, 4, 5, 6, 7, u32::MAX]);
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
    let (report, files) = execute("inspect", &json!({"effect":effect}), &Files::new())?;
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
fn linked_and_private_passes_keep_per_emitter_ownership() -> Check<()> {
    let args = json!({"id":"pack","members":[{"id":"wet","effect":chalk("allow",json!([25,7,2]))},
        {"id":"dry","effect":chalk("deny",json!([2]))}]});
    let (report, products) = execute("compose", &args, &Files::new())?;
    assert_eq!(
        report["graphics"]["surfaces"]["emitters"],
        json!(["wet.mark", "dry.mark"])
    );
    let doc: Value = serde_json::from_slice(&products[0].data).unwrap();
    let (view, _) = execute(
        "visibility",
        &json!({"effect":doc,"member":"dry",
        "probe":{"version":1,"emitter":"dry.mark","draw":"sprite"}}),
        &Files::new(),
    )?;
    assert_eq!(view["probe"]["materialFilter"]["mode"], "deny");
    assert_eq!(view["probe"]["materialFilter"]["markerOffset"], 4);
    assert_eq!(view["preview"]["gpuRanges"][1]["resource"], "surfaces");
    assert_eq!(view["preview"]["gpuRanges"][1]["bytes"], surfaces::BYTES);
    assert_eq!(report["graphics"], view["graphics"]);
    assert_eq!(
        report["emitters"][0]["materialFilter"]["ids"],
        json!([2, 7, 25])
    );
    Ok(())
}

#[test]
fn validate_observations_and_dormant_markers() -> Check<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let doc = chalk("allow", json!([42, 7]));
    let s = lower::compile(&doc)?;
    let (receipt, files) = execute("inspect", &json!({"effect":doc}), &Files::new())?;
    let bytes = &files.iter().find(|p| p.id == "surfaces").unwrap().data;
    let mut range = receipt["query"]["gpuRanges"][1].clone();
    for (k, v) in
        json!({"tick":24,"gpuFrame":58,"byteOrder":"little","encoding":"base64","bytes":576,
        "data":STANDARD.encode(bytes)})
        .as_object()
        .unwrap()
    {
        range[k] = v.clone()
    }
    let view = surfaces::observe(&s, &range, 24, 58, true)?;
    assert_eq!(view["markers"][0], 1);
    assert!(surfaces::observe(&s, &range, 25, 58, true).is_err());
    assert!(surfaces::observe(&s, &range, 24, 57, true).is_err());
    let mut values: Vec<u32> = bytes
        .chunks_exact(4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .collect();
    let sample = |words: &[u32]| json!({"tick":24,"frame":58,"offset":0,"words":words});
    assert_eq!(
        surfaces::observe(&s, &sample(&values), 24, 58, false)?,
        view
    );
    for i in [0, 15, 16, 17, 143] {
        values[i] ^= 2;
        assert!(surfaces::observe(&s, &sample(&values), 24, 58, false).is_err());
        values[i] ^= 2;
    }
    assert!(surfaces::observe(&s, &sample(&values[..143]), 24, 58, false).is_err());
    let bare = lower::compile(&assets::preset("waterfall")?)?;
    assert!(surfaces::observe(&bare, &sample(&values), 24, 58, false).is_err());
    let empty = surfaces::observe(&bare, &sample(&[0; 144]), 24, 58, false)?;
    assert!(empty["filters"].as_object().unwrap().is_empty());
    Ok(())
}

#[test]
fn mixed_layers_and_legacy_unfiltered_inspection() -> Check<()> {
    let mut effect = chalk("allow", json!([2]));
    let decal = effect["emitters"][0]["render"][0].clone();
    effect["emitters"][0]["render"] = json!([{"type":"sprite","blend":"add"}, decal]);
    let (report, _) = execute(
        "visibility",
        &json!({"effect":effect,"probe":{"version":1,"emitter":"mark","draw":"glow"}}),
        &Files::new(),
    )?;
    assert!(report["probe"].get("materialFilter").is_none());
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
    let unfiltered = lower::compile(&effect)?;
    let normal = profile::request(&unfiltered, &json!({}))?;
    assert_eq!(normal["gpuRanges"].as_array().unwrap().len(), 1);
    let forced = profile::request(&unfiltered, &json!({"surfaces":true}))?;
    assert_eq!(forced["gpuRanges"][1], surfaces::request());
    let filtered = lower::compile(&chalk("deny", json!([5, 7])))?;
    let missing = profile::read(
        &filtered,
        &json!({"observation":{"tick":8,"frame":15,"checks":[]}}),
    )?;
    assert!(missing["surfaces"]["unavailable"].is_string());
    Ok(())
}
