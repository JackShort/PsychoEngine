use super::*;

fn args() -> Value {
    json!({"preset":"waterfall","probe":{"version":1,"emitter":"spray","draw":"sprite"}})
}

#[test]
fn private_probe_changes_only_selector_flags() {
    let mut a = args();
    a["probe"]["particle"] = json!(2);
    let (report, selection) = execute("visibility", &a, &Files::new()).unwrap();
    let (plain, source) = execute("sheet", &json!({"preset":"waterfall"}), &Files::new()).unwrap();
    assert_eq!(report["digest"], plain["digest"]);
    assert_eq!(report["preview"], plain["preview"]);
    assert_eq!(report["probe"]["passes"]["tested"], "spriteHits");
    assert_eq!(report["probe"]["passes"]["withoutDepth"], "spriteRaw");
    assert_eq!(report["probe"]["particle"], 2);
    assert_eq!(source.len(), selection.len());
    for (a, b) in source.iter().zip(selection.iter()) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.data.len(), b.data.len());
        if a.id == "config" {
            let changes = a
                .data
                .chunks_exact(4)
                .zip(b.data.chunks_exact(4))
                .filter_map(|(a, b)| {
                    if a == b {
                        None
                    } else {
                        Some(
                            u32::from_le_bytes(a.try_into().unwrap())
                                ^ u32::from_le_bytes(b.try_into().unwrap()),
                        )
                    }
                })
                .collect::<Vec<_>>();
            assert_eq!(
                changes,
                vec![
                    ((report["probe"]["index"].as_u64().unwrap() as u32 + 1) << METER_EMITTER)
                        | (3 << METER_ROW)
                ]
            );
        } else {
            assert_eq!(a.data, b.data);
        }
    }
}

#[test]
fn bounded_probes_require_explicit_ownership_and_supported_draw() {
    for (key, value) in [
        ("version", json!(2)),
        ("emitter", json!("missing")),
        ("draw", json!("mesh")),
        ("particle", json!(384)),
        ("particle", json!(-1)),
        ("particle", json!(1.5)),
        ("userShader", json!("fn foo(){}")),
    ] {
        let mut a = args();
        a["probe"][key] = value;
        let result = execute("visibility", &a, &Files::new());
        assert!(result.is_err(), "{key} was accepted");
    }
    let mut a = args();
    a["probe"]["particle"] = json!(383);
    assert!(execute("visibility", &a, &Files::new()).is_ok());
}

#[test]
fn indices_follow_dense_packet_order_and_empty_selection_is_clipped() {
    let mut plan = Box::new(Plan::default());
    let mut slots = [0; SLOTS];
    let mut rows = vec![[0u32; 16]; SLOTS];
    for record in &mut rows[0..27] {
        record[14] = (3 << 24) | (1 << 28);
    }
    for record in &mut rows[27..] {
        record[14] = (15 << 16) | (2 << 24) | (1 << 29);
    }
    assert_eq!(sim::output::sight(&plan, &rows, &mut slots), 0);
    plan.flags = 16 << METER_EMITTER;
    assert_eq!(sim::output::sight(&plan, &rows, &mut slots), SLOTS - 27);
    assert_eq!(slots[0], 28);
    assert_eq!(slots[SLOTS - 28], SLOTS as u32);
    plan.flags |= 2 << METER_ROW;
    assert_eq!(sim::output::sight(&plan, &rows, &mut slots), 1);
    assert_eq!(slots[0], 29);
    plan.flags = 16 << METER_EMITTER | 2048 << METER_ROW;
    assert_eq!(sim::output::sight(&plan, &rows, &mut slots), 1);
    assert_eq!(slots[0], u32::MAX);
    assert_eq!(sim::output::sight(&plan, &[], &mut slots), 1);
    assert_eq!(slots[0], u32::MAX);
}

#[test]
fn draw_attachment_is_not_a_live_counter_or_a_final_color_attribution() {
    let stage =
        json!({"pixels":8,"fragments":12,"peak":2,"overlap":4,"saturated":0,"lowerBound":false});
    let mut observation = json!({"tick":5,"frame":10,"coverage":{
        "plugin":"vfx","tick":5,"frame":10,"pass":"spriteHits","size":[4,3],"bytes":48,
        "positiveWeight":stage,"depthPassed":stage}});
    let signed = visibility::coverage(&observation, 5, 10).unwrap();
    assert_eq!(signed["positiveWeight"]["pixels"], 8);
    assert_eq!(signed["ageFrames"], 0);
    assert!(visibility::coverage(&observation, 5, 11).is_err());
    assert!(visibility::coverage(&observation, 6, 10).is_err());
    observation["coverage"]["positiveWeight"]["fragments"] = json!(24);
    assert!(visibility::coverage(&observation, 5, 10).is_err());
    observation["coverage"]["plugin"] = json!("other");
    assert!(visibility::coverage(&observation, 5, 10).unwrap()["unavailable"].is_string());
    assert!(visibility::coverage(&json!({}), 5, 10).unwrap()["unavailable"].is_string());
}
