//! The example of docs/cutscenes.md runs and does what it says, and an export takes its sequence along.
use super::*;
use super::qa_tests::QaLab;

#[test]
fn the_cutscene_example_ends_the_same_after_a_skip() -> Result<()> {
    let lab = QaLab::new()?;
    let source = include_str!("../../../../examples/programs/cutscene.psy");
    let done = lab.put("script.run", json!({"source": source}))?;
    let result = &done["result"];
    assert_eq!(result["same"], true, "{done}");
    assert_eq!(result["watched"]["end"]["state"], json!({"seen": true, "last": "open"}));
    assert_eq!(result["watched"]["during"]["shot"], "approach");
    assert_eq!(result["watched"]["message"], "Space skips");
    assert_eq!(result["watched"]["during"]["subtitle"], json!({"en": "It still works?", "de": "Das geht noch?"}));
    assert_eq!(result["watched"]["won"], "You are through the gate.");
    let kinds = |run: &str| -> Vec<String> {
        let rows = result[run]["events"].as_array().unwrap().iter();
        rows.map(|e| e["kind"].as_str().unwrap().trim_start_matches("sequence.").to_string()).collect()
    };
    assert_eq!(kinds("watched"), ["start", "marker", "marker", "end"]);
    assert_eq!(kinds("skipped"), ["start", "skip", "marker", "marker", "end"]);

    let report = lab.call("qa.check", json!({"revision": result["revision"]}))?;
    assert_eq!(report["issues"], json!([]), "{report}");

    let (db, _) = lab.service.connect(&lab.session)?;
    let p = store::read(&db.sql, result["revision"].as_str().unwrap())?;
    let shipped = crate::project::strip_world(&p, &lab.root.join("game"))?;
    let sequences = |p: &world::Project| p.game.play.as_ref().unwrap().sequences.clone();
    assert!(sequences(&p).contains_key("gate"));
    assert_eq!(sequences(&shipped), sequences(&p));

    // Of a prepared model the players get the roles that a sequence names, and nothing else.
    let mut p = p;
    let gate = p.game.play.as_mut().unwrap().sequences.get_mut("gate").unwrap();
    gate["bindings"] = json!({"face": {"entity": "player", "rig": {"role": "head"}}, "all": {"entity": "player"}});
    let named = world::cutscene::roles(&p);
    let settings = json!({"character": {"notes": 1, "skeleton": {"roles": {"head": 5, "hand.L": 7}}}});
    let kept = crate::project::named_roles(&settings, &named);
    assert_eq!(kept, Some(json!({"skeleton": {"roles": {"head": 5}}})));
    assert_eq!(crate::project::named_roles(&settings, &world::cutscene::roles(&shipped)), None);
    Ok(())
}
