//! Placing a model again over an earlier version of itself.
use super::tests::Lab;
use serde_json::{Value, json};

fn place(lab: &Lab, source: &str, place: Value) -> Value {
    lab.build(json!({"id":"cab","source":source,"views":[],"quality":"draft","place":place})).unwrap()
}
fn edit(lab: &Lab, ops: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}
fn joints(p: &world::Project) -> Vec<Value> {
    p.game.play.iter().flat_map(|v| &v.physics.joints).map(|j| serde_json::to_value(j).unwrap()).collect()
}
fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4)
}

const CAB: &str = r#"const box_ = part("body", box(1, 1, 0.5).on([0, 0, 0]))
part("door", box(0.98, 0.9, 0.02).at([0, 0.5, -0.27]), { parent: box_, joint: hinge({ axis: "y", at: [-0.49, 0.5, -0.27], limits: [0, 90] }) })"#;

#[test]
fn a_body_that_the_model_lost_leaves_the_scene_with_its_joints() {
    let lab = Lab::new();
    place(&lab, CAB, json!({"as":"cab1","at":[0, 0, 2]}));
    // Someone hung a lamp on the door and tied a weight to it.
    let ball = json!({"kind":"dynamic","shape":{"type":"sphere","radius":0.1}});
    edit(&lab, json!([
        {"op":"create","id":"lamp","parent":"cab1.door","components":{"Transform":{"translation":[0.5, 0.2, 0]},"Visual":{"kind":"sphere","size":[0.1, 0.1, 0.1],"color":"#ffffff"}}},
        {"op":"create","id":"weight","components":{"Transform":{"translation":[0, 3, 0]},"Body":ball}},
        {"op":"create","id":"hook","components":{"Transform":{"translation":[0, 4, 0]},"Body":{"kind":"static","shape":{"type":"sphere","radius":0.1}}}}]));
    let mut all = joints(&lab.project());
    assert_eq!(all.len(), 1);
    all.push(json!({"id":"cord","a":"weight","b":"cab1.door","kind":{"type":"distance","distance":2}}));
    all.push(json!({"id":"rope","a":"weight","b":"hook","kind":{"type":"distance","distance":2}}));
    edit(&lab, json!([{"op":"game.set","field":"play.physics.joints","value":all}]));

    let told = place(&lab, &CAB.replace("\"door\"", "\"gate\""), json!({"as":"cab1"}));
    let p = lab.project();
    assert!(p.by_id("cab1.door").is_none() && p.by_id("cab1.gate").is_some());
    // The new door has a joint, and what others tied together stays.
    let ids: Vec<Value> = joints(&p).iter().map(|j| j["id"].clone()).collect();
    assert_eq!(ids, ["rope", "cab1.gate"]);
    let lamp = p.by_id("lamp").unwrap();
    assert!(lamp.parent.is_none() && near(lamp.components.transform.translation, [0.01, 0.7, 1.73]), "{:?}", lamp.components.transform);
    assert!(told["notices"].to_string().contains("`lamp` hung on `cab1.door`"), "{}", told["notices"]);

    // The last joint goes too.
    place(&lab, CAB.lines().next().unwrap(), json!({"as":"cab1"}));
    let p = lab.project();
    assert!(p.by_id("cab1.gate").is_none() && p.by_id("cab1").is_some());
    assert_eq!(joints(&p).len(), 1);
}

const GATE: &str = r#"part("left", box(0.2, 1, 0.2).at([-1, 1, 0]), { joint: slider({ axis: "y", limits: [0, 1] }) })
part("right", box(0.2, 1, 0.2).at([1, 1, 0]), { joint: slider({ axis: "y", limits: [0, 1] }) })"#;

#[test]
fn a_model_without_a_fixed_part_keeps_its_place() {
    let lab = Lab::new();
    place(&lab, GATE, json!({"as":"gate","at":[5, 0.5, 5],"turn":90}));
    let at = |lab: &Lab, id: &str| lab.project().by_id(id).unwrap().components.transform.translation;
    // A quarter turn to the left takes +X to -Z.
    assert!(near(at(&lab, "gate.right"), [5., 1.5, 4.]), "{:?}", at(&lab, "gate.right"));
    let peer = lab.peer();
    place(&lab, &GATE.replace("[-1, 1, 0]", "[-1.1, 1, 0]"), json!({"as":"gate"}));
    assert!(near(at(&lab, "gate.right"), [5., 1.5, 4.]) && near(at(&lab, "gate.left"), [5., 1.5, 6.1]), "{:?}", at(&lab, "gate.left"));
    // Also when its first part has another name now.
    place(&lab, &GATE.replace("[-1, 1, 0]", "[-1.1, 1, 0]").replace("\"left\"", "\"far\""), json!({"as":"gate"}));
    assert!(near(at(&lab, "gate.far"), [5., 1.5, 6.1]) && lab.project().by_id("gate.left").is_none());
    place(&lab, &GATE.replace("[-1, 1, 0]", "[-1.1, 1, 0]"), json!({"as":"gate"}));

    // Both sides changed it, so the merge places it again.
    place(&peer, &GATE.replace("([1, 1, 0]", "([1.2, 1, 0]"), json!({"as":"gate"}));
    lab.put("branch.merge", json!({"base":lab.head(),"from":peer.branch()})).unwrap();
    assert!(near(at(&lab, "gate.left"), [5., 1.5, 6.1]) && near(at(&lab, "gate.right"), [5., 1.5, 3.8]), "{:?} {:?}", at(&lab, "gate.left"), at(&lab, "gate.right"));
}

#[test]
fn a_model_keeps_the_size_that_the_scene_gave_it() {
    let lab = Lab::new();
    place(&lab, CAB, json!({"as":"cab1","at":[1, 0, 2]}));
    let small = lab.project();
    edit(&lab, json!([{"op":"set","entity":"cab1","component":"Transform","field":"scale","value":[2, 2, 2]}]));
    place(&lab, &CAB.replace("0.98", "0.96"), json!({"as":"cab1"}));
    let p = lab.project();
    let (body, door) = (&p.by_id("cab1").unwrap().components, &p.by_id("cab1.door").unwrap().components);
    assert_eq!((body.transform.scale, door.transform.scale), ([2.; 3], [2.; 3]));
    assert!(near(body.transform.translation, [1., 0., 2.]) && near(door.transform.translation, [1. - 0.98, 1., 2. - 0.54]), "{:?}", door.transform);
    // What it bumps into is as large as what it shows, and hangs where it is.
    let top = |p: &world::Project| {
        let shape = serde_json::to_value(&p.by_id("cab1").unwrap().components.body).unwrap()["shape"]["vertices"].clone();
        serde_json::from_value::<Vec<[f32; 3]>>(shape).unwrap().iter().map(|v| v[1]).fold(0., f32::max)
    };
    assert!((top(&p) - 2.).abs() < 1e-4 && (top(&small) - 1.).abs() < 1e-4, "{}", top(&p));
    let anchor = |p: &world::Project| serde_json::from_value::<[f32; 3]>(joints(p)[0]["anchorB"].clone()).unwrap();
    assert!(near(anchor(&p), anchor(&small).map(|x| x * 2.)), "{:?}", anchor(&p));
    // Eight times the room weighs eight times as much.
    let mass = |p: &world::Project| p.by_id("cab1.door").unwrap().components.body.as_ref().unwrap().mass;
    assert!((mass(&p) / mass(&small) - 8. * 0.96 / 0.98).abs() < 0.05, "{} {}", mass(&p), mass(&small));
}

#[test]
fn a_screw_that_the_model_lost_takes_its_hidden_body_along() {
    let lab = Lab::new();
    let jar = r#"const jar = part("jar", cylinder(0.05, 0.1).on([0, 0, 0]))
part("cap", cylinder(0.05, 0.02).at([0, 0.111, 0]), { parent: jar, joint: screw({ axis: "y", at: [0, 0.1, 0], pitch: 0.004, limits: [0, 1800] }) })"#;
    let hidden = || lab.project().by_id("jar1.cap.slide").is_some();
    place(&lab, jar, json!({"as":"jar1"}));
    assert!(hidden() && joints(&lab.project()).len() == 2);
    // A hinge in its place needs no helper.
    place(&lab, &jar.replace("screw(", "hinge(").replace("pitch: 0.004, limits: [0, 1800]", "limits: [0, 90]"), json!({"as":"jar1"}));
    assert!(!hidden() && joints(&lab.project()).len() == 1);
    place(&lab, jar, json!({"as":"jar1"}));
    place(&lab, jar.lines().next().unwrap(), json!({"as":"jar1"}));
    assert!(!hidden() && lab.project().by_id("jar1.cap").is_none() && joints(&lab.project()).is_empty());
}

/// The plants of the ground stay out of the rooms, but not out of the yard.
#[test]
fn grass_stays_out_of_the_floor_of_a_house() {
    let lab = Lab::new();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"game.set","field":"environment.vegetation","value":1}]})).unwrap();
    let built = |source: &str, place: Value| lab.build(json!({"id":"house","source":source,"views":[],"quality":"draft","place":place})).unwrap()["notices"].to_string();
    let areas = || lab.project().by_id("house").unwrap().components.clearing.clone().map(|c| c.areas.iter().map(|a| (a.center, a.size)).collect::<Vec<_>>());
    // Two rooms at a right angle, of planks with gaps, and a tall chest that hides what is under it.
    let house = r#"part("house", union(
        box(0.19, 0.04, 4).row(20, [0.2, 0, 0]).at([0, 0.08, 0]), box(2, 0.1, 2).at([3, 0.05, 1]),
        box(0.1, 2.5, 4).at([-2.05, 1.25, 0]), box(0.5, 1, 0.5).at([-1, 0.55, 0])))"#;
    let said = built(house, json!({"at":[3, 0, 2],"turn":30}));
    assert!(said.contains("Clearing"), "{said}");
    let near = |a: &[f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.02 && (a[1] - b[1]).abs() < 0.02;
    let two = areas().unwrap();
    let covers = |x: f32, z: f32| two.iter().any(|(c, s)| (x - c[0]).abs() < s[0] / 2. && (z - c[1]).abs() < s[1] / 2.);
    assert!(two.len() == 2 && covers(-1.98, -1.98) && covers(1.9, 1.9) && covers(3.9, 0.1) && covers(0.004, 0.5) && !covers(3., -0.1) && !covers(-2.1, 0.) && !covers(4.1, 1.), "{two:?}");
    assert!(!built(house, json!({})).contains("Clearing"));

    // Up in the air it takes no grass away, and back down it does.
    built(house, json!({"at":[3, 2, 2]}));
    assert_eq!(areas(), None);
    built(house, json!({"at":[3, 0, 2]}));
    // Another floor, another clearing, unless a person wrote it.
    let hut = "part(\"house\", box(3, 0.2, 2).on([0, 0, 0]))";
    built(hut, json!({}));
    let one = areas().unwrap();
    assert!(one.len() == 1 && near(&one[0].0, [0., 0.]) && near(&one[0].1, [3., 2.]), "{one:?}");
    let patch = |value: Value| lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"component.set","entity":"house","component":"Clearing","value":value}]})).unwrap();
    patch(json!({"areas":[{"size":[9, 9]}]}));
    built(house, json!({}));
    assert_eq!(areas().unwrap()[0].1, [9., 9.]);

    // A tent has no floor, and a cart that may drive off leaves no bare patch.
    for (id, source, place) in [
        ("tent", "part(\"tent\", box(3, 2, 3).cut(box(2.9, 1.95, 2.9).on([0, -0.01, 0])).on([0, 0, 0]))", json!({})),
        ("cart", "part(\"cart\", box(3, 0.2, 2).on([0, 0, 0]))", json!({"fixed":false})),
    ] {
        lab.build(json!({"id":id,"source":source,"views":[],"quality":"draft","place":place})).unwrap();
        assert_eq!(lab.project().by_id(id).unwrap().components.clearing, None, "{id}");
    }
}

/// A hall on the ground of a new project shows grass in its floor, and
/// lowering the ground takes the hall along.
#[test]
fn a_floor_in_the_ground_is_told_with_what_helps() {
    let lab = Lab::new();
    let hall = "part(\"floor\", box(12, 0.2, 8).on([0, -0.2, 0]))";
    let told = |place: Value, source: &str| {
        let out = lab.build(json!({"id":"hall","source":source,"views":[],"quality":"draft","place":place})).unwrap();
        out["notices"].to_string()
    };
    let first = told(json!({}), hall);
    assert!(first.contains("a floor of 96 m²") && first.contains("void"), "{first}");
    assert!(!told(json!({"at":[0, 0.06, 0]}), hall).contains("m² in the surface"));
    // A door step or the feet of a chair are meant to stand there.
    assert!(!told(json!({"at":[0, 0, 0]}), "part(\"step\", box(1.5, 0.04, 1).on([0, 0, 0]))").contains("m² in the surface"));
    // What the notice says does help.
    lab.put("terrain.configure", json!({"base":lab.head(),"value":{"form":"void"}})).unwrap();
    assert!(!told(json!({"at":[0, 0, 0]}), hall).contains("m² in the surface"));
}

/// A new project looks at its middle from sixteen metres away, where a cup is
/// three pixels wide.
#[test]
fn a_camera_that_nobody_set_is_offered_a_view_of_the_model() {
    let lab = Lab::new();
    let told = |lab: &Lab, ask: Value| {
        let out = place(lab, CAB, ask);
        let all: Vec<String> = out["notices"].as_array().into_iter().flatten().map(|n| n.as_str().unwrap().to_owned()).collect();
        all.into_iter().find(|n| n.contains("The scene's camera"))
    };
    let offer = told(&lab, json!({"as":"cab1","at":[30, 0, 2],"turn":90})).unwrap();
    let ops: Value = serde_json::from_str(offer.split("`scene.patch`: ").nth(1).unwrap()).unwrap();
    edit(&lab, ops["ops"].clone());
    let p = lab.project();
    let camera = &p.by_id("camera").unwrap().components;
    let (eye, lens) = (glam::Vec3::from(camera.transform.translation), camera.camera.as_ref().unwrap());
    let to = glam::Vec3::from(lens.target) - eye;
    assert!(near(lens.target, [30., 0.5, 2.]) || glam::Vec3::from(lens.target).distance(glam::vec3(30., 0.5, 2.)) < 0.1, "{lens:?}");
    // Every corner of it is in the picture, and it fills a good part.
    let widest = [-1f32, 1.].into_iter().flat_map(|x| [-1f32, 1.].map(|z| glam::vec3(30. + x * 0.28, 0., 2. + z * 0.5))).flat_map(|c| [c, c + glam::Vec3::Y])
        .map(|c| (c - eye).angle_between(to).to_degrees()).fold(0f32, f32::max);
    assert!(widest < lens.fov / 2. && widest > lens.fov / 5., "{widest} of {}", lens.fov);
    // It looks at the front, which was turned from -Z toward -X.
    assert!(to.x > 0.3 * to.length(), "{to}");
    // Now the camera is somebody's.
    assert_eq!(told(&lab, json!({"as":"cab1"})), None);
}
