//! Placing a model again changes what the recipe changed, keeps what a person
//! set, and says so when it cannot do both.
use super::tests::{Lab, code};
use engine::error::message;
use serde_json::{Value, json};
use world::{BodyKind, Project};

pub(super) const CRATE: &str = r#"part("crate", box(0.5, 0.5, 0.5).move([0, 0.25, 0]))"#;
pub(super) const DOOR: &str = r#"const f = part("frame", box(1, 0.1, 0.1).move([0, 0.05, 0]))
part("door", box(0.8, 1.6, 0.05).move([0, 1, 0]), { parent: f, touches: ["frame"], joint: hinge({ axis: "y", at: [-0.4, 1, 0], limits: [0, 90] }) })"#;

fn build(lab: &Lab, id: &str, source: Option<&str>, place: Value) -> anyhow::Result<Value> {
    let mut a = json!({"id":id,"views":[],"quality":"draft"});
    if let Some(s) = source {
        a["source"] = json!(s);
    }
    if !place.is_null() {
        a["place"] = place;
    }
    lab.build(a)
}
fn put(lab: &Lab, id: &str, source: Option<&str>, place: Value) -> Value {
    build(lab, id, source, place).unwrap()
}
fn edit(lab: &Lab, ops: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}
fn set(lab: &Lab, id: &str, component: &str, field: &str, value: Value) {
    edit(lab, json!([{"op":"set","entity":id,"component":component,"field":field,"value":value}]));
}
fn body(lab: &Lab, id: &str) -> world::Body {
    lab.project().by_id(id).unwrap().components.body.clone().unwrap()
}
fn visual(lab: &Lab, id: &str) -> world::Visual {
    lab.project().by_id(id).unwrap().components.visual.clone().unwrap()
}
fn at(lab: &Lab, id: &str) -> [f32; 3] {
    lab.project().by_id(id).unwrap().components.transform.translation
}
fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}
fn joints(p: &Project) -> Vec<Value> {
    p.game.play.iter().flat_map(|v| &v.physics.joints).map(|j| serde_json::to_value(j).unwrap()).collect()
}
fn joint(lab: &Lab, id: &str) -> Value {
    joints(&lab.project()).into_iter().find(|j| j["id"] == id).unwrap()
}
fn tie(lab: &Lab, all: Vec<Value>) {
    edit(lab, json!([{"op":"game.set","field":"play.physics.joints","value":all}]));
}
fn notices(told: &Value) -> String {
    told["notices"].to_string()
}

#[test]
fn a_loose_model_stays_loose() {
    let lab = Lab::new();
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","at":[1, 2, 3],"fixed":false}));
    put(&lab, "crate", Some(&CRATE.replace("box(0.5", "box(0.6")), json!({"as":"c1"}));
    let b = body(&lab, "c1");
    assert_eq!((b.kind, b.mass), (BodyKind::Dynamic, 105.));
    // Asked for, it changes.
    put(&lab, "crate", None, json!({"as":"c1","fixed":true}));
    assert_eq!(body(&lab, "c1").kind, BodyKind::Static);
    put(&lab, "crate", None, json!({"as":"c1"}));
    assert_eq!(body(&lab, "c1").kind, BodyKind::Static);
    // A lift that a script moves.
    set(&lab, "c1", "Body", "kind", json!("kinematic"));
    put(&lab, "crate", Some(CRATE), json!({"as":"c1"}));
    assert_eq!(body(&lab, "c1").kind, BodyKind::Kinematic);
}

#[test]
fn what_a_person_set_on_a_body_stays() {
    let lab = Lab::new();
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","at":[1, 2, 3],"fixed":false}));
    for (field, value) in [("mass", json!(3)), ("friction", json!(0.05)), ("angularDamping", json!(2)), ("layer", json!(4))] {
        set(&lab, "c1", "Body", field, value);
    }
    for (field, value) in [("castsShadow", json!(false)), ("color", json!("#ff0000"))] {
        set(&lab, "c1", "Visual", field, value);
    }
    let check = |lab: &Lab| {
        let (b, v) = (body(lab, "c1"), visual(lab, "c1"));
        assert_eq!((b.mass, b.friction, b.angular_damping, b.layer), (3., 0.05, 2., 4));
        assert_eq!((v.casts_shadow, v.color.as_str()), (false, "#ff0000"));
    };
    let told = put(&lab, "crate", None, json!({"as":"c1"}));
    check(&lab);
    assert!(told["notices"].is_null() || !notices(&told).contains("mass"), "nothing had to give way: {told}");
    // The recipe changes the weight and the shape. Twice, since what stayed
    // once has to stay again.
    for (wide, kilograms) in [("0.6", "105"), ("0.7", "122.5")] {
        let told = put(&lab, "crate", Some(&CRATE.replace("box(0.5", &format!("box({wide}"))), json!({"as":"c1"}));
        check(&lab);
        assert!(notices(&told).contains("mass 3") && notices(&told).contains(kilograms), "{told}");
        let half = format!("{}", wide.parse::<f32>().unwrap() / 2.);
        assert!(json!(body(&lab, "c1").shape).to_string().contains(&half[..3]), "the shape follows the recipe: {:?}", body(&lab, "c1").shape);
    }
}

#[test]
fn a_change_without_a_new_placement_in_between_does_not_look_like_an_edit() {
    let lab = Lab::new();
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","fixed":false}));
    put(&lab, "crate", None, json!({"as":"c2","at":[4, 0, 0],"fixed":false}));
    set(&lab, "c2", "Body", "mass", json!(3));
    for wide in ["box(0.6", "box(0.7", "box(0.8"] {
        put(&lab, "crate", Some(&CRATE.replace("box(0.5", wide)), Value::Null);
    }
    let told = put(&lab, "crate", None, json!({"as":"c1"}));
    assert_eq!(body(&lab, "c1").mass, 140., "{told}");
    put(&lab, "crate", None, json!({"as":"c2"}));
    assert_eq!(body(&lab, "c2").mass, 3.);
}

#[test]
fn what_a_person_set_on_a_joint_stays() {
    let lab = Lab::new();
    put(&lab, "door", Some(DOOR), json!({"as":"d1"}));
    let mut all = joints(&lab.project());
    all[0]["kind"]["limits"] = json!([0, 0.5]);
    all[0]["contacts"] = json!(true);
    tie(&lab, all);
    // The hinge moves, and the stop stays where it was set.
    put(&lab, "door", Some(&DOOR.replace("at: [-0.4, 1, 0]", "at: [-0.4, 1.2, 0]")), json!({"as":"d1"}));
    let j = joint(&lab, "d1.door");
    assert_eq!((&j["kind"]["limits"], &j["contacts"]), (&json!([0.0, 0.5]), &json!(true)), "{j}");
    assert!((j["anchorB"][1].as_f64().unwrap() - 1.2).abs() < 1e-5, "{j}");
    // The recipe changes the same stop.
    let told = put(&lab, "door", Some(&DOOR.replace("[0, 90]", "[0, 45]")), json!({"as":"d1"}));
    assert_eq!(joint(&lab, "d1.door")["kind"]["limits"], json!([0.0, 0.5]));
    assert!(notices(&told).contains("d1.door") && notices(&told).contains("limits [0, 0.5] (the recipe now gives [0, 0.785398])"), "{told}");
}

#[test]
fn a_model_does_not_take_over_something_else() {
    let lab = Lab::new();
    let ball = json!({"Transform":{"translation":[9, 1, 9]},"Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.4},"mass":70},"Visual":{"kind":"sphere"}});
    edit(&lab, json!([{"op":"create","id":"hero","components":ball},{"op":"create","id":"hero_2","components":ball},{"op":"create","id":"d1.door","components":ball}]));
    let before = lab.project().scene.entities.clone();
    let e = build(&lab, "crate", Some(CRATE), json!({"as":"hero"})).unwrap_err();
    assert_eq!(code(&e), "name_taken");
    let said = message("m", &e).to_string();
    assert!(said.contains("hero_1"), "{said}");
    // The door would need a name that belongs to someone else.
    assert_eq!(code(&build(&lab, "door", Some(DOOR), json!({"as":"d1"})).unwrap_err()), "name_taken");
    // Another model is something else too.
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","at":[3, 0, 0]}));
    assert_eq!(code(&build(&lab, "door", Some(DOOR), json!({"as":"c1"})).unwrap_err()), "name_taken");
    assert_eq!(lab.project().scene.entities[..before.len()], before);
}

#[test]
fn a_model_that_hangs_on_something_keeps_its_place() {
    let lab = Lab::new();
    put(&lab, "door", Some(DOOR), json!({"as":"d1","at":[1, 0, 0]}));
    let turned = json!([0, 0.70710677, 0, 0.70710677]);
    edit(&lab, json!([{"op":"create","id":"ship","components":{"Transform":{"translation":[10, 2, 0],"rotation":turned}}},
        {"op":"reparent","entity":"d1","parent":"ship","preserveWorld":true}]));
    let (base, door) = (at(&lab, "d1"), at(&lab, "d1.door"));
    assert!(near(door, [0.6, 1., 0.]), "{door:?}");
    for _ in 0..2 {
        put(&lab, "door", Some(&DOOR.replace("0.05).move([0, 1", "0.06).move([0, 1")), json!({"as":"d1"}));
        assert!(near(at(&lab, "d1"), base) && near(at(&lab, "d1.door"), door), "{:?} {:?}", at(&lab, "d1"), at(&lab, "d1.door"));
    }
    assert_eq!(lab.project().by_id("d1").unwrap().parent.as_deref(), Some("ship"));
    // A new place is one in the world, whatever it hangs on.
    put(&lab, "door", None, json!({"as":"d1","at":[4, 0, 5]}));
    assert!(near(at(&lab, "d1.door"), [3.6, 1., 5.]), "{:?}", at(&lab, "d1.door"));
}

const FLAG: &str = r#"part("pole", cylinder(0.05, 2).move([0, 1, 0]))
clip("wave", { seconds: 1, loop: true, tracks: { pole: [{ time: 0, move: [0, 0, 0] }, { time: 0.5, move: [0, 0.1, 0] }] } })"#;

#[test]
fn a_model_that_plays_no_clip_stays_still() {
    let lab = Lab::new();
    put(&lab, "flag", Some(FLAG), json!({"as":"flag","clip":false}));
    assert_eq!(visual(&lab, "flag").clip, None);
    put(&lab, "flag", Some(&FLAG.replace("0.05, 2", "0.06, 2")), json!({"as":"flag"}));
    assert_eq!(visual(&lab, "flag").clip, None);
    put(&lab, "flag", None, json!({"as":"flag","clip":"wave"}));
    set(&lab, "flag", "Visual", "speed", json!(0.5));
    put(&lab, "flag", None, json!({"as":"flag"}));
    assert_eq!((visual(&lab, "flag").clip.as_deref(), visual(&lab, "flag").speed), (Some("wave"), 0.5));
    // The first clip that a model ever has plays.
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","at":[3, 0, 0]}));
    put(&lab, "crate", Some(&format!("{CRATE}\n{}", FLAG.lines().nth(1).unwrap().replace("pole", "crate"))), json!({"as":"c1"}));
    assert_eq!(visual(&lab, "c1").clip.as_deref(), Some("wave"));
}

#[test]
fn a_joint_that_a_person_made_stays_whatever_it_is_called() {
    let lab = Lab::new();
    put(&lab, "crate", Some(CRATE), json!({"as":"c1","at":[9, 0, 0],"fixed":false}));
    put(&lab, "door", Some(DOOR), json!({"as":"d1"}));
    edit(&lab, json!([{"op":"create","id":"wall","components":{"Transform":{"translation":[9, 0, 2]},"Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5, 0.5, 0.5]}}}}]));
    let mut all = joints(&lab.project());
    all.push(json!({"id":"c1","a":"c1","b":"wall","anchorB":[0, 0, -2],"kind":{"type":"ball"}}));
    tie(&lab, all.clone());
    put(&lab, "crate", None, json!({"as":"c1"}));
    assert_eq!(joint(&lab, "c1")["b"], "wall");
    // One that has the name the model needs for its own.
    all.push(json!({"id":"d1.gate","a":"c1","b":"wall","kind":{"type":"distance","distance":3}}));
    tie(&lab, all);
    let e = build(&lab, "door", Some(&DOOR.replace("\"door\"", "\"gate\"")), json!({"as":"d1"})).unwrap_err();
    assert_eq!(code(&e), "joint_name_taken");
}

#[test]
fn a_clip_that_keeps_a_model_in_pieces_is_named() {
    let lab = Lab::new();
    let many = r#"const f = part("f", box(20, 0.1, 1).move([0, 0.05, 0]))
for (let i = 0; i < 40; i++) part("p" + i, box(0.2, 0.2, 0.2).move([i * 0.4 - 8, 0.2, 0]))
part("d", box(0.2, 1, 0.1).move([9, 0.6, 0]), { parent: f, joint: hinge({ axis: "y", at: [8.9, 0.6, 0], limits: [0, 90] }) })"#;
    put(&lab, "many", Some(many), json!({"as":"many"}));
    let clip = r#"clip("nod", { seconds: 1, tracks: { p3: [{ time: 0, move: [0, 0, 0] }, { time: 1, move: [0, 1, 0] }] } })"#;
    let said = format!("{:#}", build(&lab, "many", Some(&format!("{many}\n{clip}")), json!({"as":"many"})).unwrap_err());
    assert!(said.contains("`nod`") && said.contains("`p3`") && !said.contains("fewer materials"), "{said}");
}

/// A cart on four wheels with a door.
const CART: &str = r#"const body = part("body", box(0.8, 0.3, 2).at([0, 0.45, 0]))
for (const [i, x, z] of [[0, -0.5, -0.8], [1, 0.5, -0.8], [2, -0.5, 0.8], [3, 0.5, 0.8]])
  part(`wheel_${i}`, cylinder({ radius: 0.2, height: 0.1, axis: "x" }).at([x, 0.2, z]), { parent: body, joint: spin({ axis: "x" }) })
part("door", box(0.04, 0.5, 0.6).at([0.42, 0.86, 0]), { parent: body, joint: hinge({ axis: "y", at: [0.42, 0.86, -0.3], limits: [0, 70] }) })"#;
fn data(lab: &Lab, id: &str) -> Value {
    lab.project().by_id(id).unwrap().components.plugin_data["vehicles.Vehicle"].clone()
}
fn tune(lab: &Lab, id: &str, field: &str, value: Value) {
    let mut driver = serde_json::to_value(lab.project().by_id(id).unwrap().components.driver.clone()).unwrap();
    driver["bindings"]["vehicle"]["params"]["tune"][field] = value;
    edit(lab, json!([{"op":"component.set","entity":id,"component":"Driver","value":driver}]));
}
fn plug(lab: &Lab, id: &str, field: &str, value: Value) {
    let mut all = json!(lab.project().by_id(id).unwrap().components.plugin_data);
    all["vehicles.Vehicle"][field] = value;
    edit(lab, json!([{"op":"component.set","entity":id,"component":"PluginData","value":all}]));
}

#[test]
fn a_car_keeps_the_weight_and_the_settings_that_it_was_given() {
    let lab = Lab::new();
    put(&lab, "cart", Some(CART), json!({"as":"cart","drive":true}));
    let (light, spring) = (body(&lab, "cart").mass, data(&lab, "cart")["struts"][0][2].as_f64().unwrap());
    set(&lab, "cart", "Body", "mass", json!(light * 2.));
    plug(&lab, "cart", "abs", json!(0.25));
    plug(&lab, "cart", "reduction", json!(5));
    tune(&lab, "cart", "power", json!(1.5));
    for _ in 0..2 {
        let told = put(&lab, "cart", None, json!({"as":"cart"}));
        assert_eq!(body(&lab, "cart").mass, light * 2.);
        let now = data(&lab, "cart");
        assert_eq!((&now["abs"], &now["reduction"]), (&json!(0.25), &json!(5)), "{told}");
        // Its springs carry what it weighs now, less the door.
        let ratio = now["struts"][0][2].as_f64().unwrap() / spring;
        assert!((1.8..=2.).contains(&ratio), "{ratio}");
        assert!(!notices(&told).contains("keeps"), "{told}");
    }
    // Off its wheels it has no use for them, and says what went.
    let told = put(&lab, "cart", None, json!({"as":"cart","drive":false}));
    let said = notices(&told);
    assert!(said.contains("tune.power 1.5") && said.contains("abs 0.25") && said.contains("reduction 5"), "{said}");
    assert!(!said.contains("struts") && !said.contains("controls"), "{said}");
    // With nothing changed there is nothing to say.
    put(&lab, "cart", None, json!({"as":"cart","drive":true}));
    let told = put(&lab, "cart", None, json!({"as":"cart","drive":false}));
    assert!(!notices(&told).contains("settings"), "{told}");
}

#[test]
fn two_cars_of_one_model_keep_to_themselves() {
    let lab = Lab::new();
    put(&lab, "cart", Some(CART), json!({"as":"cart_1","drive":true}));
    let told = put(&lab, "cart", None, json!({"as":"cart_2","at":[4, 0, 0],"drive":true}));
    assert!(notices(&told).contains("parked"), "{told}");
    set(&lab, "cart_2", "Body", "mass", json!(900));
    tune(&lab, "cart_2", "power", json!(0.5));
    let other = |lab: &Lab| -> Vec<world::Entity> { lab.project().scene.entities.iter().filter(|e| e.id.starts_with("cart_2")).cloned().collect() };
    let (two, tied) = (other(&lab), joint(&lab, "cart_2.door"));
    // A new door for the first car alone.
    let wide = CART.replace("box(0.04, 0.5, 0.6)", "box(0.05, 0.5, 0.6)");
    let told = put(&lab, "cart", Some(&wide), json!({"as":"cart_1"}));
    assert!(notices(&told).contains("`cart_2` in the scene still has the old"), "{told}");
    assert_eq!((other(&lab), joint(&lab, "cart_2.door")), (two, tied));
    let told = put(&lab, "cart", None, json!({"as":"cart_2"}));
    assert!(!notices(&told).contains("still has the old"), "{told}");
    assert_eq!(body(&lab, "cart_2").mass, 900.);
    let driver = serde_json::to_value(lab.project().by_id("cart_2").unwrap().components.driver.clone()).unwrap();
    assert_eq!(driver["bindings"]["vehicle"]["params"]["tune"], json!({"player":false,"power":0.5}));
    assert_eq!(joints(&lab.project()).len(), 2);
    // Neither one's wheels come loose when the other stops being a car.
    put(&lab, "cart", None, json!({"as":"cart_1","drive":false}));
    assert_eq!(lab.project().by_id("cart_2.wheel_0").unwrap().parent.as_deref(), Some("cart_2"));
    assert_eq!(joints(&lab.project()).len(), 6);
}

#[test]
fn a_screw_in_a_scene_keeps_what_was_set() {
    let lab = Lab::new();
    let jar = r#"const jar = part("jar", cylinder(0.1, 0.3).at([0, 0.15, 0]), { material: material("clay", "ceramic") })
part("cap", cylinder(0.08, 0.04).at([0, 0.33, 0]), { parent: jar, material: material("lid", "steel"), joint: screw({ axis: "y", at: [0, 0.3, 0], pitch: 0.02, limits: [0, 720] }) })"#;
    put(&lab, "jar", Some(jar), json!({"as":"j","at":[1, 0, 0]}));
    let share = body(&lab, "j.cap.slide").mass;
    set(&lab, "j.cap", "Body", "mass", json!(9));
    set(&lab, "j.cap.slide", "Body", "linearDamping", json!(0.7));
    let mut all = joints(&lab.project());
    all.iter_mut().find(|j| j["id"] == "j.cap.slide").unwrap()["kind"]["maxForce"] = json!(5000);
    tie(&lab, all);
    let taller = jar.replace("cylinder(0.08, 0.04)", "cylinder(0.08, 0.05)");
    for source in [jar, &taller] {
        put(&lab, "jar", Some(source), json!({"as":"j"}));
        assert_eq!((body(&lab, "j.cap").mass, body(&lab, "j.cap.slide").linear_damping), (9., 0.7));
        assert_eq!(joint(&lab, "j.cap.slide")["kind"]["maxForce"], 5000.);
        assert_eq!(joints(&lab.project()).len(), 2);
    }
    assert!((body(&lab, "j.cap.slide").mass / share - 1.25).abs() < 0.01);
}

#[test]
fn a_door_that_was_left_open_stays_open() {
    let lab = Lab::new();
    put(&lab, "door", Some(DOOR), json!({"as":"d1","at":[2, 0, 0],"turn":30}));
    let turn = |lab: &Lab| glam::Quat::from_array(lab.project().by_id("d1.door").unwrap().components.transform.rotation);
    let shut = turn(&lab);
    let open = shut * glam::Quat::from_rotation_y(0.6);
    set(&lab, "d1.door", "Transform", "rotation", json!(open.to_array()));
    let before = at(&lab, "d1.door");
    put(&lab, "door", Some(&DOOR.replace("0.05).move([0, 1", "0.06).move([0, 1")), json!({"as":"d1"}));
    assert!(turn(&lab).angle_between(open) < 1e-3 && near(at(&lab, "d1.door"), before));
    // The base was moved alone, and the door comes after it.
    set(&lab, "d1", "Transform", "translation", json!([5, 0, 5]));
    set(&lab, "d1.door", "Transform", "rotation", json!(shut.to_array()));
    put(&lab, "door", None, json!({"as":"d1"}));
    let hinge = glam::Vec3::from(at(&lab, "d1.door")) - glam::Vec3::new(5., 0., 5.);
    assert!((hinge - shut * glam::Vec3::new(-0.4, 1., 0.)).length() < 1e-4 && turn(&lab).angle_between(shut) < 1e-3, "{hinge}");
}

#[test]
fn what_was_taken_out_of_the_scene_is_told_about() {
    let lab = Lab::new();
    put(&lab, "door", Some(DOOR), json!({"as":"d1"}));
    tie(&lab, vec![]);
    let told = put(&lab, "door", None, json!({"as":"d1"}));
    assert!(joints(&lab.project()).is_empty() && notices(&told).contains("stays out"), "{told}");
    edit(&lab, json!([{"op":"remove","entity":"d1.door"}]));
    let told = put(&lab, "door", None, json!({"as":"d1"}));
    assert!(lab.project().by_id("d1.door").is_some() && notices(&told).contains("is back"), "{told}");
    assert_eq!(joints(&lab.project()).len(), 1);
}

#[test]
fn a_part_weighs_what_its_material_does() {
    let lab = Lab::new();
    let weigh = |stuff: &str, shape: &str| {
        let source = format!("part(\"a\", {shape}, {{ material: {stuff} }})");
        let told = put(&lab, "a", Some(&source), json!({"as":"a","fixed":false}));
        let row = &told["placed"]["bodies"][0];
        (row["kilograms"].as_f64().unwrap(), row["weighs"].as_str().unwrap().to_owned())
    };
    let cube = "box(1, 1, 1).move([0, 0.5, 0])";
    for (stuff, kilograms, word) in [
        ("material(\"hull\", \"steel\")", 7800., "steel 7800"),
        ("material(\"steel\", \"oak\")", 700., "oak 700"),
        ("material(\"coat\", \"paint\")", 700., "`coat` as wood"),
        ("material(\"dark_steel\", \"paint\")", 7800., "steel 7800"),
        ("material(\"goldfish\")", 700., "`goldfish` as wood"),
        ("material(\"blackRubber2\")", 1100., "rubber 1100"),
        ("material(\"plating\", \"titanium\")", 4500., "titanium 4500"),
    ] {
        let (mass, from) = weigh(stuff, cube);
        assert!((mass - kilograms).abs() < 0.01 && from.contains(word), "{stuff}: {mass} {from}");
    }
    // One of its six sides is steel.
    let (mass, from) = weigh("material(\"m\", \"wood\")", &format!("{cube}.paint(material(\"plate\", \"steel\"), \"top\")"));
    assert!((mass - (700. * 5. + 7800.) / 6.).abs() < 1. && from == "steel 7800, wood 700 kg/m³", "{mass} {from}");
    // A material of the project tells by its own name.
    edit(&lab, json!([{"op":"material.set","id":"painted_steel","material":{"color":"#335577","roughness":0.3,"metallic":0.0}}]));
    let (mass, _) = weigh("material(\"hull\", { shared: \"painted_steel\" })", cube);
    assert!((mass - 7800.).abs() < 0.01, "{mass}");
}
#[test]
fn every_preset_has_a_weight() {
    let prelude = include_str!("kernel/recipe/prelude/model.psy");
    let list = prelude.split("const PRESETS = [").nth(1).unwrap().split(']').next().unwrap();
    let unknown: Vec<&str> = list.split('"').skip(1).step_by(2).filter(|p| super::place::known(p).is_none()).collect();
    assert_eq!(unknown, ["paint"], "paint is only a coat");
}
