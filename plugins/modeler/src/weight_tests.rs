//! What placed models weigh: from their materials, or as the recipe states.
use super::{tests::Lab, *};

/// A gate whose post is steel and whose leaf is wood.
const GATE: &str = r#"const steel = material("steel")
const post = part("post", box(0.2, 1, 0.2).move([0, 0.5, 0]), { material: steel })
part("leaf", box(0.8, 0.8, 0.04).move([0.52, 0.5, 0]), { parent: post, material: material("oak"), joint: hinge({ axis: "y", at: [0.1, 0.5, 0], limits: [0, 90] }) })"#;

fn build(lab: &Lab, source: &str, place: Value) -> Value {
    let mut a = json!({"id":"m","source":source,"views":[],"quality":"draft"});
    if !place.is_null() {
        a["place"] = place;
    }
    lab.build(a).unwrap()
}
fn loose() -> Value {
    json!({"as":"m","fixed":false})
}
fn record(lab: &Lab) -> Record {
    stored(&lab.project(), "m", "head").unwrap()
}
fn mass(lab: &Lab, id: &str) -> f32 {
    lab.project().by_id(id).unwrap().components.body.as_ref().unwrap().mass
}
fn edit(lab: &Lab, component: &str, field: &str, value: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"set","entity":"m","component":component,"field":field,"value":value}]})).unwrap();
}
fn question(told: &Value) -> Vec<&str> {
    told["notices"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|n| n.contains("Is it solid?")).collect()
}

#[test]
fn a_stated_mass_wins_over_the_material() {
    let lab = Lab::new();
    let told = build(&lab, GATE, loose());
    assert_eq!((mass(&lab, "m"), told["placed"]["bodies"][0]["weighs"].as_str()), (312., Some("steel 7800 kg/m³")));
    let plain = record(&lab);
    assert!(!json!(plain).to_string().contains("mass"), "nothing new is stored where nothing is stated");

    let stated = GATE.replace("{ material: steel }", "{ material: steel, mass: 25.5 }");
    let told = build(&lab, &stated, loose());
    let rows = &told["placed"]["bodies"];
    assert_eq!((mass(&lab, "m"), rows[0]["weighs"].as_str()), (25.5, Some("stated")));
    assert!(rows[1]["weighs"].as_str().unwrap().contains("oak 700"), "{rows}");
    assert!(told["changes"]["changed"]["post"] == "mass by its material → 25.5 kg", "{}", told["changes"]);
    let now = record(&lab);
    assert!(now.digest != plain.digest && now.parts[0].digest != plain.parts[0].digest && now.parts[1].digest == plain.parts[1].digest);
    // The model looks as it did, to the byte.
    let glb = |source: &str| {
        let lab = Lab::new();
        build(&lab, source, Value::Null);
        lab.project().assets["m"].digest.clone()
    };
    assert_eq!(glb(GATE), glb(&stated));

    // Twice the size has eight times the volume, whoever said the weight.
    edit(&lab, "Transform", "scale", json!([2, 2, 2]));
    build(&lab, &stated, loose());
    assert_eq!(mass(&lab, "m"), 204.);
    // What somebody set in the scene stays, whatever the recipe says next.
    edit(&lab, "Body", "mass", json!(50));
    let told = build(&lab, &stated.replace("25.5", "30"), loose());
    assert_eq!(mass(&lab, "m"), 50.);
    assert!(told["notices"].to_string().contains("mass"), "{}", told["notices"]);
}

#[test]
fn the_stated_mass_follows_the_recipe_and_undo() {
    let lab = Lab::new();
    let with = |kg: &str| GATE.replace("{ material: steel }", &format!("{{ material: steel, mass: {kg} }}"));
    build(&lab, &with("20"), loose());
    build(&lab, &with("30"), loose());
    let heavier = lab.head();
    assert_eq!(mass(&lab, "m"), 30.);
    // A later change of another part does not stand in the way.
    build(&lab, &with("30").replace("0.04", "0.05"), loose());
    lab.put("revision.revert", json!({"base":lab.head(),"revision":heavier})).unwrap();
    assert_eq!((record(&lab).parts[0].mass, mass(&lab, "m")), (Some(20.), 20.));
    // Gone from the recipe, the material counts again.
    build(&lab, GATE, loose());
    assert_eq!((record(&lab).parts[0].mass, mass(&lab, "m")), (None, 312.));
}

#[test]
fn a_merge_keeps_the_mass_of_one_side_and_the_shape_of_the_other() {
    let ours = Lab::new();
    build(&ours, GATE, loose());
    let theirs = ours.peer();
    build(&ours, &GATE.replace("{ material: steel }", "{ material: steel, mass: 25 }"), loose());
    build(&theirs, &GATE.replace("0.8, 0.04", "0.8, 0.06"), loose());
    ours.put("branch.merge", json!({"base":ours.head(),"from":theirs.branch()})).unwrap();
    let r = record(&ours);
    assert!(r.parts[0].mass == Some(25.) && (r.parts[1].size()[2] - 0.06).abs() < 1e-9);
    assert_eq!(mass(&ours, "m"), 25.);
}

#[test]
fn parts_of_one_body_and_very_light_or_heavy_ones_weigh_what_they_state() {
    let lab = Lab::new();
    // Two parts that never move apart are one body.
    let two = r#"const a = part("a", box(1, 1, 1).move([0, 0.5, 0]), { mass: 4 })
part("b", box(0.1, 0.1, 0.1).on(a), { parent: a, material: material("steel") })"#;
    let told = build(&lab, two, loose());
    assert_eq!(mass(&lab, "m"), 11.8);
    assert_eq!(told["placed"]["bodies"][0]["weighs"], "stated for `a`, else steel 7800 kg/m³");
    for kg in ["0.005", "90000"] {
        build(&lab, &format!("part(\"a\", box(1, 1, 1), {{ mass: {kg} }})"), loose());
        assert_eq!(mass(&lab, "m"), kg.parse::<f32>().unwrap());
    }
}

#[test]
fn thick_metal_is_a_question_and_a_real_block_is_not() {
    let asks = |source: &str, place: Value| {
        let told = build(&Lab::new(), source, place);
        question(&told).iter().map(|s| s.to_string()).collect::<Vec<_>>()
    };
    let steel = "const steel = material(\"steel\")\n";
    let cabinet = format!("{steel}part(\"shell\", box(0.6, 1.8, 0.6).move([0, 0.9, 0]), {{ material: steel }})");
    let heard = asks(&cabinet, loose());
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("5054 kg") && heard[0].contains("part(\"shell\", shape, { mass: ... })") && heard[0].contains("shell("), "{heard:?}");
    // One question, however many bodies raise it.
    let row = format!("{steel}const a = part(\"a\", box(1, 1, 1).move([0, 0.5, 0]), {{ material: steel }})\nfor (const i of range(4)) part(`door_${{i}}`, box(1, 1, 0.2).move([2 + i * 1.1, 0.5, 0]), {{ material: steel, parent: a, joint: slider({{ axis: \"x\", limits: [0, 1] }}) }})");
    let heard = asks(&row, loose());
    assert!(heard.len() == 1 && heard[0].contains("2 more") && heard[0].contains("in `a`"), "{heard:?}");

    // Stated, hollowed, or never to move.
    assert!(asks(&cabinet.replace("material: steel }", "material: steel, mass: 60 }"), loose()).is_empty());
    assert!(asks(&cabinet.replace("0.6).move", "0.6).shell(0.002).move"), loose()).is_empty());
    assert!(asks(&cabinet, json!({"as":"m","fixed":true})).is_empty());
    // An anvil, a dumbbell and a steel plate are what they look like.
    for solid in [
        "const foot = box(0.3, 0.1, 0.24).move([0, 0.05, 0])\npart(\"anvil\", union(foot, box(0.14, 0.12, 0.14).on(foot, { gap: -0.005 }), box(0.45, 0.12, 0.13).move([0, 0.27, 0]), cylinder({ radius: 0.05, height: 0.25, top: 0.01, axis: \"x\" }).move([0.33, 0.28, 0])), { material: steel })",
        "const end = extrude(ngon(6, 0.09), 0.16, { axis: \"x\" })\npart(\"dumbbell\", union(end.move([-0.15, 0.09, 0]), end.move([0.15, 0.09, 0]), cylinder({ radius: 0.017, height: 0.2, axis: \"x\" }).move([0, 0.09, 0])), { material: steel })",
        "part(\"plate\", box(2, 0.012, 3).move([0, 0.006, 0]), { material: steel })",
        "part(\"log\", box(1, 1, 3).move([0, 0.5, 0]), { material: material(\"oak\") })",
    ] {
        assert_eq!(asks(&format!("{steel}{solid}"), loose()), Vec::<String>::new(), "{solid}");
    }
}

/// Kilograms that the real things weigh, from their usual sizes. The cottage
/// is a building, which nobody places loose.
const REAL: &[(&str, f64, f64)] = &[
    ("crate", 35., 65.), ("barrel", 17., 24.), ("tree", 400., 900.), ("lantern", 2., 5.), ("lamp", 2., 4.5), ("cart", 60., 130.),
    ("chest", 45., 80.), ("ranger", 25., 45.), ("guinea_pig", 0.7, 1.2), ("duck", 0.7, 1.6), ("turret", 600., 1100.), ("sword", 1., 2.), ("desk", 70., 140.),
    ("rifle", 2.8, 4.5), ("pickup", 1800., 2000.), ("guard", 95., 130.),
];
/// Builds one recipe, prints its table and says what is off.
fn off(e: &crate::kernel::recipe::Example) -> Vec<String> {
    let Some((_, least, most)) = REAL.iter().find(|r| r.0 == e.name) else {
        return if e.name == "cottage" { vec![] } else { vec![format!("{}: say in REAL what a real one weighs", e.name)] };
    };
    let told = build(&Lab::new(), e.source, loose());
    let rows = told["placed"]["bodies"].as_array().unwrap();
    let total: f64 = rows.iter().filter_map(|r| r["kilograms"].as_f64()).sum();
    let each: Vec<String> = rows.iter().map(|r| format!("\n    {} {} {}", r["id"], r["kilograms"], r["weighs"])).collect();
    println!("{} {total:.2} kg{}", e.name, each.concat());
    let mut wrong: Vec<String> = question(&told).iter().map(|q| format!("{}: {q}", e.name)).collect();
    if !(*least..=*most).contains(&total) {
        wrong.push(format!("{}: {total:.1} kg, not {least} to {most}", e.name));
    }
    wrong
}
#[test]
fn shipped_recipes_weigh_what_the_real_things_do() {
    let wrong: Vec<String> = std::thread::scope(|s| {
        let running: Vec<_> = crate::kernel::recipe::EXAMPLES.iter().map(|e| s.spawn(move || off(e))).collect();
        running.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
