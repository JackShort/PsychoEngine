//! Two agents on two branches of one project, through the real commands.
use super::tests::{Lab, code};
use super::*;
use engine::error::message;

/// A small cabinet with parts that depend on shared numbers, hang on each
/// other, and come out of one loop.
const CABINET: &str = r##"
const p = params({ width: { value: 0.6, min: 0.3, max: 1.2 } })
const oak = material("oak", "wood", { color: "#8a5a2b" })
const brass = material("brass")

const top = box(p.width, 0.02, 0.4).at([0, 0.8, 0])
part("top", top, { material: oak })

const back = box(p.width, 0.78, 0.02).at([0, 0.4, 0.19])
part("back", back, { material: oak, parent: "top" })

const leaf = box(p.width - 0.01, 0.76, 0.02).at([0, 0.4, -0.2])
const door = part("door", leaf, { parent: "top", material: oak,
  joint: hinge({ axis: "y", at: [-p.width / 2, 0.4, -0.19], limits: [0, 100] }) })

part("knob", sphere(0.015).at([p.width / 2 - 0.06, 0.4, -0.22]), { parent: door, material: brass })

for (const [name, x] of [["foot_a", -0.2], ["foot_b", 0.2]]) part(name, cylinder(0.02, 0.05).at([x, -0.015, 0]), { parent: "back" })
"##;

struct Pair {
    ours: Lab,
    theirs: Lab,
}
impl Pair {
    fn new(source: &str) -> Self {
        let ours = Lab::new();
        ours.build(json!({"id":"cabinet","quality":"draft","source":source,"views":[]})).unwrap();
        Self { theirs: ours.peer(), ours }
    }
    /// Each side replaces text in the recipe.
    fn edit(&self, ours: &[(&str, &str)], theirs: &[(&str, &str)]) {
        for (lab, edits) in [(&self.ours, ours), (&self.theirs, theirs)] {
            let mut text = source(lab);
            for (a, b) in edits {
                assert!(text.contains(a), "{a}");
                text = text.replacen(a, b, 1);
            }
            lab.build(json!({"id":"cabinet","quality":"draft","source":text,"views":[]})).unwrap();
        }
    }
    fn merge(&self, choose: Value) -> Result<Value> {
        let mut a = json!({"base":self.ours.head(),"from":self.theirs.branch()});
        if !choose.is_null() {
            a["choose"] = choose;
        }
        let out = self.ours.put("branch.merge", a)?;
        // What is stored builds the same model again, from nothing else.
        let record = record(&self.ours);
        let books = shelf::kept(&record.libraries);
        let root = self.ours.project_root();
        let mut images = Images::new(&root, Some(&record), false);
        let made = make(&record.source, &record.params, &record.kept, &books, &[], record.quality == "draft", &Kitchen::default(), &mut images).unwrap();
        assert_eq!(Record::describe(&made.model).unwrap().digest, record.digest);
        let bytes = self.ours.build(json!({"id":"cabinet","views":[]})).unwrap();
        assert_eq!(bytes["unchanged"], true, "a rebuild changes nothing: {bytes}");
        Ok(out["details"]["models"]["cabinet"].clone())
    }
}
fn record(lab: &Lab) -> Record {
    stored(&lab.project(), "cabinet", "head").unwrap()
}
fn source(lab: &Lab) -> String {
    record(lab).source
}
fn size(lab: &Lab, part: &str) -> [f64; 3] {
    record(lab).find(part).unwrap().size()
}
fn center(lab: &Lab, part: &str) -> [f64; 3] {
    record(lab).find(part).unwrap().center()
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}
fn conflict(e: &anyhow::Error) -> Vec<String> {
    let shown = message("branch.merge", e);
    assert_eq!(shown["code"], "model_conflict", "{shown}");
    println!("{shown:#}");
    shown["conflicts"]["cabinet"].as_array().unwrap().iter().map(|c| c["item"].as_str().unwrap().into()).collect()
}

#[test]
fn changes_to_different_parts_are_both_kept() {
    let pair = Pair::new(CABINET);
    pair.edit(
        &[("sphere(0.015)", "sphere(0.02)")],
        &[("box(p.width, 0.78, 0.02)", "box(p.width, 0.78, 0.03)"), ("\nfor (", "\npart(\"shelf\", box(p.width - 0.02, 0.02, 0.3).at([0, 0.5, 0]), { parent: \"back\", material: oak })\n\nfor (")],
    );
    let told = pair.merge(Value::Null).unwrap();
    assert_eq!((&told["ours"], &told["theirs"]), (&json!(["knob"]), &json!(["back", "shelf"])));
    assert!(told.get("kept").is_none(), "{told}");
    let lab = &pair.ours;
    assert!(near(size(lab, "knob")[0], 0.04) && near(size(lab, "back")[2], 0.03) && record(lab).find("shelf").is_some());
    // The recipe has both changes, so the next edit starts from all of it.
    let text = source(lab);
    assert!(text.contains("sphere(0.02)") && text.contains("0.78, 0.03") && text.contains("\"shelf\""));
}

#[test]
fn two_new_parts_in_one_place_and_two_changes_on_one_line() {
    let pair = Pair::new(CABINET);
    pair.edit(
        &[("[\"foot_a\", -0.2]", "[\"foot_a\", -0.25]"), ("\nfor (", "\npart(\"left\", box(0.02, 0.78, 0.4).at([-0.31, 0.4, 0]), { parent: \"top\" })\nfor (")],
        &[("[\"foot_b\", 0.2]", "[\"foot_b\", 0.25]"), ("\nfor (", "\npart(\"right\", box(0.02, 0.78, 0.4).at([0.31, 0.4, 0]), { parent: \"top\" })\nfor (")],
    );
    let told = pair.merge(Value::Null).unwrap();
    assert!(told.get("kept").is_none(), "{told}");
    let lab = &pair.ours;
    assert!(near(center(lab, "foot_a")[0], -0.25) && near(center(lab, "foot_b")[0], 0.25));
    assert!(record(lab).find("left").is_some() && record(lab).find("right").is_some());
}

#[test]
fn a_part_that_both_changed_needs_a_choice() {
    let pair = Pair::new(CABINET);
    pair.edit(&[("sphere(0.015)", "sphere(0.02)"), ("0.02, 0.4).at([0, 0.8", "0.03, 0.4).at([0, 0.8")], &[("sphere(0.015)", "sphere(0.01)")]);
    let before = pair.ours.head();
    let e = pair.merge(Value::Null).unwrap_err();
    assert_eq!(conflict(&e), ["knob"]);
    assert!(message("m", &e)["conflicts"]["cabinet"][0]["theirs"].as_str().unwrap().contains("0.02 × 0.02 × 0.02"));
    assert_eq!(pair.ours.head(), before, "a conflict changes nothing");
    assert_eq!(code(&pair.merge(json!({"cabinet":{"nob":"ours"}})).unwrap_err()), "unknown_item");
    assert_eq!(code(&pair.merge(json!({"cupboard":"ours"})).unwrap_err()), "unknown_merged model");
    assert_eq!(code(&pair.merge(json!({"cabinet":{"knob":"mine"}})).unwrap_err()), "bad_choice");
    let told = pair.merge(json!({"cabinet":{"knob":"theirs"}})).unwrap();
    assert_eq!(told["theirs"], json!(["knob"]));
    assert!(near(size(&pair.ours, "knob")[0], 0.02) && near(size(&pair.ours, "top")[1], 0.03));
    assert!(source(&pair.ours).contains("sphere(0.01)"));
}

#[test]
fn different_changes_to_one_part_combine() {
    let pair = Pair::new(CABINET);
    // One side moves the door's stop. The other makes the leaf thicker.
    pair.edit(&[("limits: [0, 100]", "limits: [0, 80]")], &[("0.76, 0.02)", "0.76, 0.03)")]);
    let told = pair.merge(Value::Null).unwrap();
    assert_eq!(told["combined"], json!(["door"]));
    let door = record(&pair.ours).find("door").unwrap().clone();
    assert!(near(door.size()[2], 0.03) && near(door.joint.unwrap().range().unwrap()[1], 80.));
}

#[test]
fn a_shared_parameter_reaches_the_other_sides_parts() {
    let pair = Pair::new(CABINET);
    pair.edit(&[("value: 0.6", "value: 0.8")], &[("\nfor (", "\npart(\"shelf\", box(p.width - 0.02, 0.02, 0.3).at([0, 0.5, 0]), { parent: \"back\" })\nfor (")]);
    let told = pair.merge(Value::Null).unwrap();
    assert_eq!(told["combined"], json!(["shelf"]), "{told}");
    assert!(near(size(&pair.ours, "shelf")[0], 0.78) && near(size(&pair.ours, "top")[0], 0.8));

    // Now both change it, and one also moves the knob.
    let pair = Pair::new(CABINET);
    pair.edit(&[("value: 0.6", "value: 0.8")], &[("value: 0.6", "value: 1"), ("0.4, -0.22]", "0.5, -0.22]")]);
    let e = pair.merge(Value::Null).unwrap_err();
    assert_eq!(conflict(&e), ["back", "door", "knob", "param:width", "top"]);
    assert_eq!(message("m", &e)["conflicts"]["cabinet"][3]["ours"], "0.6 → 0.8");
    // Choosing the parameter settles what follows from it, and the other
    // change to the knob survives.
    pair.merge(json!({"cabinet":{"param:width":"ours"}})).unwrap();
    assert!(near(size(&pair.ours, "top")[0], 0.8));
    let knob = center(&pair.ours, "knob");
    assert!(near(knob[0], 0.34) && near(knob[1], 0.5), "{knob:?}");
}

#[test]
fn values_given_to_a_build_merge_too() {
    let pair = Pair::new(CABINET);
    pair.ours.build(json!({"id":"cabinet","params":{"width":0.9},"views":[]})).unwrap();
    pair.theirs.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace("sphere(0.015)", "sphere(0.02)"),"views":[]})).unwrap();
    pair.merge(Value::Null).unwrap();
    let lab = &pair.ours;
    assert!(near(size(lab, "top")[0], 0.9) && near(size(lab, "knob")[0], 0.04) && near(center(lab, "knob")[0], 0.39));
}

#[test]
fn a_parent_and_its_child() {
    let pair = Pair::new(CABINET);
    pair.edit(&[("at: [-p.width / 2, 0.4, -0.19]", "at: [p.width / 2, 0.4, -0.19]"), ("limits: [0, 100]", "limits: [-100, 0]")], &[("sphere(0.015)", "cylinder(0.01, 0.03, { axis: \"z\" })")]);
    let told = pair.merge(Value::Null).unwrap();
    assert_eq!((&told["ours"], &told["theirs"]), (&json!(["door"]), &json!(["knob"])));
    let r = record(&pair.ours);
    assert_eq!(r.find("knob").unwrap().parent.as_deref(), Some("door"));
    assert!(near(r.find("door").unwrap().origin[0], 0.3) && near(r.find("knob").unwrap().size()[2], 0.03));
}

#[test]
fn each_side_may_bring_its_own_picture() {
    let pair = Pair::new(CABINET);
    let paint = |shade: u8| crate::kernel::preview::Picture { width: 8, height: 8, rgba: [shade, 40, 40, 255].repeat(64) }.png().unwrap();
    let file = pair.ours.project_root().join("badge.png");
    // One path with other content for each side, one after the other.
    for (lab, part, shade) in [(&pair.ours, "back", 200), (&pair.theirs, "top", 90)] {
        std::fs::write(&file, paint(shade)).unwrap();
        let from = if part == "top" { "const top = box(p.width, 0.02, 0.4).at([0, 0.8, 0])\npart(\"top\", top, { material: oak" } else { "part(\"back\", back, { material: oak" };
        let to = format!("{from}, decals: [{{ image: \"badge.png\", at: \"{}\", size: 0.1 }}]", if part == "top" { "top" } else { "front" });
        assert!(CABINET.contains(from));
        lab.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace(from, &to),"views":[]})).unwrap();
    }
    std::fs::remove_file(&file).unwrap();
    let told = pair.merge(Value::Null).unwrap();
    let r = record(&pair.ours);
    let seen: BTreeSet<&String> = r.images.values().chain(r.kept.values().flat_map(|k| k.images.values())).collect();
    assert_eq!(seen.len(), 2, "{told}");
}

const KNOB: &str = "part(\"knob\", sphere(0.015).at([p.width / 2 - 0.06, 0.4, -0.22]), { parent: door, material: brass })\n";

#[test]
fn a_deleted_part_stays_deleted_unless_the_other_side_worked_on_it() {
    let pair = Pair::new(CABINET);
    pair.edit(&[(KNOB, "")], &[("0.78, 0.02)", "0.78, 0.03)")]);
    pair.merge(Value::Null).unwrap();
    assert!(record(&pair.ours).find("knob").is_none() && near(size(&pair.ours, "back")[2], 0.03));

    let pair = Pair::new(CABINET);
    pair.edit(&[(KNOB, "")], &[("sphere(0.015)", "sphere(0.02)")]);
    let e = pair.merge(Value::Null).unwrap_err();
    assert_eq!(conflict(&e), ["knob"]);
    assert_eq!(message("m", &e)["conflicts"]["cabinet"][0]["ours"], "deleted");
    pair.merge(json!({"cabinet":{"knob":"theirs"}})).unwrap();
    assert!(near(size(&pair.ours, "knob")[0], 0.04));
}

#[test]
fn a_new_part_on_a_deleted_one_is_a_question() {
    let latch = [(KNOB, "part(\"knob\", sphere(0.015).at([p.width / 2 - 0.06, 0.4, -0.22]), { parent: door, material: brass })\npart(\"latch\", box(0.02, 0.05, 0.01).at([0.2, 0.6, -0.215]), { parent: door })\n")];
    let door = CABINET.lines().skip(11).take(5).collect::<Vec<_>>().join("\n");
    assert!(door.starts_with("const leaf") && door.ends_with("material: brass })"));
    for (choice, kept) in [("theirs", true), ("ours", false)] {
        let pair = Pair::new(CABINET);
        pair.edit(&[(&door, "")], &latch);
        let e = pair.merge(Value::Null).unwrap_err();
        assert_eq!(conflict(&e), ["door"]);
        assert!(message("m", &e)["conflicts"]["cabinet"][0]["theirs"].as_str().unwrap().contains("`latch`"));
        let told = pair.merge(json!({"cabinet":{"door":choice}})).unwrap();
        let r = record(&pair.ours);
        assert_eq!((r.find("door").is_some(), r.find("latch").is_some()), (kept, kept), "{told}");
        if !kept {
            assert_eq!(told["dropped"], json!(["latch"]));
        }
    }
}

#[test]
fn recipes_that_cannot_be_joined_still_give_both_changes() {
    let pair = Pair::new(CABINET);
    // The whole recipe written again, with a different knob.
    let again = r##"
const w = 0.6
const oak = material("oak", "wood", { color: "#8a5a2b" })
const slab = (x, y, z) => box(x, y, z)
part("top", slab(w, 0.02, 0.4).at([0, 0.8, 0]), { material: oak })
part("back", slab(w, 0.78, 0.02).at([0, 0.4, 0.19]), { material: oak, parent: "top" })
part("door", slab(w - 0.01, 0.76, 0.02).at([0, 0.4, -0.2]), { parent: "top", material: oak, joint: hinge({ axis: "y", at: [-w / 2, 0.4, -0.19], limits: [0, 100] }) })
part("knob", sphere(0.02).at([w / 2 - 0.06, 0.4, -0.22]), { parent: "door", material: material("brass") })
part("foot_a", cylinder(0.02, 0.05).at([-0.2, -0.015, 0]), { parent: "back" })
part("foot_b", cylinder(0.02, 0.05).at([0.2, -0.015, 0]), { parent: "back" })
"##;
    pair.ours.build(json!({"id":"cabinet","quality":"draft","source":again,"views":[]})).unwrap();
    pair.theirs.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace("0.78, 0.02)", "0.78, 0.03)").replace("#8a5a2b", "#222222").replace("\nfor (", "\npart(\"rail\", box(0.3, 0.02, 0.02).at([0, 0.7, -0.22]), { parent: door })\nfor ("),"views":[]})).unwrap();
    let theirs = pair.theirs.head();
    let told = pair.merge(Value::Null).unwrap();
    println!("{told:#}");
    let r = record(&pair.ours);
    assert!(near(r.find("knob").unwrap().size()[0], 0.04) && near(r.find("back").unwrap().size()[2], 0.03));
    assert_eq!(r.find("rail").unwrap().parent.as_deref(), Some("door"));
    let shown = pair.ours.look(json!({"id":"cabinet","what":"recipe"}));
    // Whatever is not in the recipe is named with where it comes from.
    for (item, side) in told["kept"].as_object().unwrap() {
        assert!(!shown["restored"][item].is_null());
        if side == "theirs" {
            assert_eq!(shown["restored"][item], json!(theirs));
        }
    }
    assert!(shown["note"].is_string());
    // Writing such a part into the recipe takes over from the kept one.
    let text = source(&pair.ours);
    if told["kept"].get("back").is_some() {
        pair.ours.build(json!({"id":"cabinet","quality":"draft","source":text.replace("0.78, 0.02)", "0.78, 0.05)"),"views":[]})).unwrap();
        assert!(near(size(&pair.ours, "back")[2], 0.05));
    }
}

#[test]
fn both_sides_may_use_the_same_library() {
    let pair = Pair::new(&CABINET.replace("const brass = material(\"brass\")\n", "const brass = material(\"brass\")\nconst stock = use(\"stock@1\")\n"));
    pair.edit(
        &[("sphere(0.015).at(", "stock.knob().at(")],
        &[("\nfor (", "\npart(\"bolt\", stock.bolt().at([0, 0.82, 0]), { parent: \"top\", touches: [\"top\"] })\nfor (")],
    );
    let told = pair.merge(Value::Null).unwrap();
    assert!(told.get("kept").is_none(), "{told}");
    let kept = &record(&pair.ours).libraries["stock"].source;
    assert!(kept.contains("entry(\"knob\"") && kept.contains("entry(\"bolt\"") && !kept.contains("entry(\"door\""));
}

#[test]
fn a_placed_model_gets_bodies_for_the_merged_shape() {
    let ours = Lab::new();
    ours.build(json!({"id":"cabinet","quality":"draft","source":CABINET,"views":[],"place":{"as":"cab","at":[0, 0.1, 2]}})).unwrap();
    let pair = Pair { theirs: ours.peer(), ours };
    for (lab, from, to) in [(&pair.ours, "sphere(0.015)", "sphere(0.03)"), (&pair.theirs, "limits: [0, 100]", "limits: [0, 60]")] {
        lab.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace(from, to),"views":[],"place":{"as":"cab"}})).unwrap();
    }
    let told = pair.merge(Value::Null).unwrap();
    assert_eq!(told["placed"], "cab");
    let p = pair.ours.project();
    let joint = joints_of(&p).into_iter().find(|j| j["id"] == "cab.door").unwrap();
    assert!((joint["kind"]["limits"][1].as_f64().unwrap() - 60f64.to_radians()).abs() < 1e-3, "{joint}");
    let one = Lab::new();
    let source = CABINET.replace("sphere(0.015)", "sphere(0.03)").replace("limits: [0, 100]", "limits: [0, 60]");
    one.build(json!({"id":"cabinet","quality":"draft","source":source,"views":[],"place":{"as":"cab","at":[0, 0.1, 2]}})).unwrap();
    let body = |p: &world::Project| p.by_id("cab.door").unwrap().components.body.clone();
    assert_eq!(body(&p), body(&one.project()), "as if one agent had made both changes");
}
#[test]
fn a_dry_merge_of_a_placed_model_says_what_a_real_one_does() {
    let ours = Lab::new();
    ours.build(json!({"id":"cabinet","quality":"draft","source":CABINET,"views":[],"place":{"as":"cab","at":[0, 0.1, 2]}})).unwrap();
    let theirs = ours.peer();
    // Both change a mesh, so the merged file is one that neither side has.
    for (lab, from, to) in [(&ours, "sphere(0.015)", "sphere(0.03)"), (&theirs, "0.76, 0.02)", "0.76, 0.03)")] {
        lab.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace(from, to),"views":[],"place":{"as":"cab"}})).unwrap();
    }
    let before = ours.head();
    let a = json!({"base":before,"from":theirs.branch()});
    let mut dry = a.clone();
    dry["dryRun"] = json!(true);
    let dry = ours.put("branch.merge", dry).unwrap();
    assert_eq!(ours.head(), before);
    let real = ours.put("branch.merge", a).unwrap();
    assert_eq!(dry["details"]["models"], real["details"]["models"]);
    assert_eq!(real["details"]["models"]["cabinet"]["placed"], "cab");
}
#[test]
fn a_change_that_the_joined_text_leaves_out_is_kept_beside_it() {
    // Both fill the same empty braces, so only one side's words can stay.
    let pair = Pair::new(&CABINET.replace("const oak", "const extra = {}\nconst oak").replace("0.78, 0.02)", "0.78, extra.back ?? 0.02)").replace("sphere(0.015).at([p.width / 2 - 0.06, 0.4", "sphere(extra.knob ?? 0.015).at([p.width / 2 - 0.06, lift").replace("const top", "const lift = 0.4\nconst top"));
    pair.edit(&[("extra = {}", "extra = { back: 0.05 }")], &[("extra = {}", "extra = { knob: 0.04 }"), ("lift = 0.4", "lift = 0.5")]);
    let told = pair.merge(Value::Null).unwrap();
    let lab = &pair.ours;
    assert!(near(size(lab, "back")[2], 0.05), "{told}");
    assert!(near(size(lab, "knob")[0], 0.08) && near(center(lab, "knob")[1], 0.5), "{told}");
    assert!(told.get("combined").is_none(), "{told}");
}
#[test]
fn a_merge_keeps_the_stricter_rights() {
    let asset = |lab: &Lab| lab.project().assets["cabinet"].clone();
    let change = |lab: &Lab, from: &str, to: &str, more: Value| {
        let mut a = json!({"id":"cabinet","quality":"draft","source":CABINET.replace(from, to),"views":[]});
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        lab.build(a).unwrap();
    };
    let closed = json!({"license":"Proprietary","distribute":false});
    for swap in [false, true] {
        let pair = Pair::new(CABINET);
        let (left, right) = if swap { (closed.clone(), json!({})) } else { (json!({}), closed.clone()) };
        change(&pair.ours, "sphere(0.015)", "sphere(0.03)", left);
        change(&pair.theirs, "0.78, 0.02)", "0.78, 0.03)", right);
        let told = pair.merge(Value::Null).unwrap();
        let made = asset(&pair.ours);
        assert_eq!((made.license.as_str(), made.distribute), ("Proprietary", false));
        let side = if swap { "ours" } else { "theirs" };
        assert!(told[side].as_array().unwrap().contains(&json!("asset:distribute")), "{told}");
    }
    // Two licences are for the caller to decide.
    let pair = Pair::new(CABINET);
    change(&pair.ours, "sphere(0.015)", "sphere(0.03)", json!({"license":"CC0-1.0"}));
    change(&pair.theirs, "0.78, 0.02)", "0.78, 0.03)", json!({"license":"CC-BY-4.0","author":"Someone"}));
    assert_eq!(conflict(&pair.merge(Value::Null).unwrap_err()), ["asset:license"]);
    pair.merge(json!({"cabinet":{"asset:license":"theirs"}})).unwrap();
    assert_eq!((asset(&pair.ours).license.as_str(), asset(&pair.ours).author.as_str()), ("CC-BY-4.0", "Someone"));
}
#[test]
fn undoing_an_edit_leaves_later_rights_alone() {
    let lab = Lab::new();
    let build = |source: String, more: Value| {
        let mut a = json!({"id":"cabinet","quality":"draft","source":source,"views":[]});
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        lab.build(a).unwrap();
        lab.head()
    };
    build(CABINET.into(), json!({}));
    let wide = CABINET.replace("sphere(0.015)", "sphere(0.03)");
    let undone = build(wide.clone(), json!({"license":"CC0-1.0"}));
    build(wide.replace("0.78, 0.02)", "0.78, 0.03)"), json!({"distribute":false}));
    lab.put("revision.revert", json!({"base":lab.head(),"revision":undone})).unwrap();
    let made = lab.project().assets["cabinet"].clone();
    assert!(near(size(&lab, "knob")[0], 0.03) && near(size(&lab, "back")[2], 0.03));
    assert!(!made.distribute, "a later edit took it out of distribution");
    assert_eq!(made.license, "Original work made for this project", "the licence came with the edit that was undone");
}
#[test]
fn a_placed_character_stays_one() {
    let ranger = include_str!("../recipes/ranger.psy");
    let ours = Lab::new();
    ours.build(json!({"id":"cabinet","quality":"draft","source":ranger,"views":[],"place":{"as":"hero","at":[0, 0, 2]}})).unwrap();
    let pair = Pair { theirs: ours.peer(), ours };
    let bits = [(&pair.ours, "left", 1.4), (&pair.theirs, "right", 1.5)];
    for (lab, name, y) in bits {
        let source = format!("{ranger}\npart(\"{name}\", box(0.05, 0.05, 0.05).at([0, {y}, 0]))\n");
        lab.build(json!({"id":"cabinet","source":source,"views":[],"place":{"as":"hero"}})).unwrap();
    }
    let told = pair.merge(Value::Null).unwrap();
    assert!(told.get("kept").is_none(), "{told}");
    let r = record(&pair.ours);
    assert!(r.find("left").is_some() && r.find("right").is_some());
    let p = pair.ours.project();
    let hero = &p.by_id("hero").unwrap().components;
    assert_eq!(serde_json::to_value(&hero.body).unwrap()["kind"], "kinematic");
    let shown = hero.visual.as_ref().unwrap();
    assert_eq!(shown.clip.as_deref(), Some("wave"));
    let feet = hero.transform.translation[1] + shown.translation[1];
    assert!(feet.abs() < 1e-4 && hero.transform.translation[2] == 2., "{feet}");
}
/// Two copies of the scene with a placed cabinet and a rope between two others.
fn tied() -> Pair {
    let ours = Lab::new();
    ours.build(json!({"id":"cabinet","quality":"draft","source":CABINET,"views":[],"place":{"as":"cab","at":[0, 0.1, 2]}})).unwrap();
    let ball = json!({"Transform":{"translation":[9, 1, 9]},"Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.4},"mass":70}});
    let mut all = joints_of(&ours.project());
    for id in ["rope", "chain"] {
        all.push(json!({"id":id,"a":"lamp","b":"hook","kind":{"type":"distance","distance":1}}));
    }
    ours.put("scene.patch", json!({"base":ours.head(),"ops":[{"op":"create","id":"lamp","components":ball},{"op":"create","id":"hook","components":ball},
        {"op":"game.set","field":"play.physics.joints","value":all}]})).unwrap();
    Pair { theirs: ours.peer(), ours }
}
/// Change joints on one side: a new value for a field, or None to delete.
fn retie(lab: &Lab, edits: &[(&str, &str, Option<Value>)]) {
    let mut all = joints_of(&lab.project());
    for (id, field, value) in edits {
        match value {
            Some(v) => *all.iter_mut().find(|j| j["id"] == *id).unwrap().pointer_mut(field).unwrap() = v.clone(),
            None => all.retain(|j| j["id"] != *id),
        }
    }
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"game.set","field":"play.physics.joints","value":all}]})).unwrap();
}
fn set(lab: &Lab, id: &str, component: &str, field: &str, value: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"set","entity":id,"component":component,"field":field,"value":value}]})).unwrap();
}
fn again(lab: &Lab, from: &str, to: &str) {
    lab.build(json!({"id":"cabinet","quality":"draft","source":CABINET.replace(from, to),"views":[],"place":{"as":"cab"}})).unwrap();
}

#[test]
fn joints_that_people_made_merge_one_by_one() {
    let distance = |p: &world::Project, id: &str| joints_of(p).iter().find(|j| j["id"] == id).map(|j| j["kind"]["distance"].as_f64().unwrap());
    // Whether or not the model was placed again on both sides.
    for placed in [true, false] {
        let pair = tied();
        if placed {
            again(&pair.ours, "sphere(0.015)", "sphere(0.03)");
            again(&pair.theirs, "limits: [0, 100]", "limits: [0, 60]");
        }
        retie(&pair.theirs, &[("rope", "/kind/distance", Some(json!(2.5))), ("chain", "", None)]);
        retie(&pair.ours, &[("rope", "/contacts", Some(json!(true)))]);
        pair.ours.put("branch.merge", json!({"base":pair.ours.head(),"from":pair.theirs.branch()})).unwrap();
        let p = pair.ours.project();
        assert_eq!((distance(&p, "rope"), distance(&p, "chain")), (Some(2.5), None), "placed {placed}");
        let all = joints_of(&p);
        assert_eq!(all.iter().find(|j| j["id"] == "rope").unwrap()["contacts"], true);
        assert!(all.iter().any(|j| j["id"] == "cab.door"));
    }
    // Both changed one thing, so nobody's change is dropped in silence.
    let pair = tied();
    again(&pair.ours, "sphere(0.015)", "sphere(0.03)");
    again(&pair.theirs, "limits: [0, 100]", "limits: [0, 60]");
    retie(&pair.theirs, &[("rope", "/kind/distance", Some(json!(2.5)))]);
    retie(&pair.ours, &[("rope", "/kind/distance", Some(json!(4)))]);
    let e = pair.ours.put("branch.merge", json!({"base":pair.ours.head(),"from":pair.theirs.branch()})).unwrap_err();
    assert!(message("m", &e).to_string().contains("joints"), "{e:#}");
}
#[test]
fn what_people_set_on_a_placed_model_survives_a_merge() {
    let pair = tied();
    again(&pair.ours, "sphere(0.015)", "sphere(0.03)");
    set(&pair.ours, "cab.door", "Body", "mass", json!(4));
    set(&pair.ours, "cab", "Visual", "castsShadow", json!(false));
    again(&pair.theirs, "limits: [0, 100]", "limits: [0, 60]");
    set(&pair.theirs, "cab.door", "Body", "friction", json!(0.1));
    retie(&pair.theirs, &[("cab.door", "/contacts", Some(json!(true)))]);
    pair.merge(Value::Null).unwrap();
    let p = pair.ours.project();
    let door = p.by_id("cab.door").unwrap().components.body.clone().unwrap();
    assert_eq!((door.mass, door.friction), (4., 0.1));
    assert!(!p.by_id("cab").unwrap().components.visual.as_ref().unwrap().casts_shadow);
    let joint = joints_of(&p).into_iter().find(|j| j["id"] == "cab.door").unwrap();
    assert!((joint["kind"]["limits"][1].as_f64().unwrap() - 60f64.to_radians()).abs() < 1e-3 && joint["contacts"] == true, "{joint}");
    // And the next placement still knows which is which.
    again(&pair.ours, "sphere(0.015)", "sphere(0.02)");
    let p = pair.ours.project();
    let door = p.by_id("cab.door").unwrap().components.body.clone().unwrap();
    assert_eq!((door.mass, door.friction), (4., 0.1));

    // Two weights for one door are for the caller to decide.
    let pair = tied();
    for (lab, from, to, mass) in [(&pair.ours, "sphere(0.015)", "sphere(0.03)", 4), (&pair.theirs, "limits: [0, 100]", "limits: [0, 60]", 6)] {
        again(lab, from, to);
        set(lab, "cab.door", "Body", "mass", json!(mass));
    }
    let e = pair.ours.put("branch.merge", json!({"base":pair.ours.head(),"from":pair.theirs.branch()})).unwrap_err();
    assert!(message("m", &e).to_string().contains("cab.door/components/Body/mass"), "{}", message("m", &e));
}
#[test]
fn a_car_that_both_sides_changed_still_drives() {
    let cart = r#"const body = part("body", box(0.8, 0.3, 2).at([0, 0.45, 0]))
for (const [i, x, z] of [[0, -0.5, -0.8], [1, 0.5, -0.8], [2, -0.5, 0.8], [3, 0.5, 0.8]])
  part(`wheel_${i}`, cylinder({ radius: 0.2, height: 0.1, axis: "x" }).at([x, 0.2, z]), { parent: body, joint: spin({ axis: "x" }) })
part("bar", box(0.6, 0.1, 0.1).at([0, 0.65, 0]), { parent: body })"#;
    let build = |lab: &Lab, source: String, place: Value| lab.build(json!({"id":"cart","quality":"draft","source":source,"views":[],"place":place})).unwrap();
    let ours = Lab::new();
    build(&ours, cart.into(), json!({"as":"cart","drive":true}));
    let pair = Pair { theirs: ours.peer(), ours };
    let (left, right) = (("box(0.8, 0.3, 2)", "box(0.8, 0.32, 2)"), ("box(0.6, 0.1, 0.1)", "box(0.6, 0.3, 0.1)"));
    build(&pair.ours, cart.replace(left.0, left.1), json!({"as":"cart"}));
    build(&pair.theirs, cart.replace(right.0, right.1), json!({"as":"cart"}));
    pair.ours.put("branch.merge", json!({"base":pair.ours.head(),"from":pair.theirs.branch()})).unwrap();
    let one = Lab::new();
    build(&one, cart.replace(left.0, left.1).replace(right.0, right.1), json!({"as":"cart","drive":true}));
    let (a, b) = (pair.ours.project(), one.project());
    let of = |p: &world::Project| p.by_id("cart").unwrap().components.clone();
    assert_eq!((of(&a).body, of(&a).plugin_data, of(&a).driver), (of(&b).body, of(&b).plugin_data, of(&b).driver), "as if one agent had made both changes");
    assert_eq!(a.scripts, b.scripts);
}
fn joints_of(p: &world::Project) -> Vec<Value> {
    p.game.play.iter().flat_map(|v| &v.physics.joints).map(|j| serde_json::to_value(j).unwrap()).collect()
}

#[test]
fn an_older_edit_can_be_undone_under_a_newer_one() {
    let lab = Lab::new();
    lab.build(json!({"id":"cabinet","quality":"draft","source":CABINET,"views":[]})).unwrap();
    let wide = CABINET.replace("sphere(0.015)", "sphere(0.03)");
    lab.build(json!({"id":"cabinet","quality":"draft","source":wide,"views":[]})).unwrap();
    let bad = lab.head();
    lab.build(json!({"id":"cabinet","quality":"draft","source":wide.replace("0.78, 0.02)", "0.78, 0.03)"),"views":[]})).unwrap();
    lab.put("revision.revert", json!({"base":lab.head(),"revision":bad})).unwrap();
    assert!(near(size(&lab, "knob")[0], 0.03) && near(size(&lab, "back")[2], 0.03));

    // An edit that a later one built upon says how to go on.
    let first = lab.head();
    lab.build(json!({"id":"cabinet","quality":"draft","source":wide.replace("sphere(0.03)", "sphere(0.01)"),"views":[]})).unwrap();
    let second = lab.head();
    lab.build(json!({"id":"cabinet","source":wide.replace("sphere(0.03)", "sphere(0.02)"),"views":[]})).unwrap();
    let e = lab.put("revision.revert", json!({"base":lab.head(),"revision":second})).unwrap_err();
    assert_eq!(conflict(&e), ["knob"]);
    assert!(message("m", &e)["fix"].as_str().unwrap().contains(&first));
}
