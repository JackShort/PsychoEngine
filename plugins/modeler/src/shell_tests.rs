//! Far levels that are one closed surface, as an asset has them.
use super::{
    cheap_tests::asset,
    mesh,
    tests::{Lab, code},
};
use serde_json::{Value, json};

/// A shed of boards with a roof of single tiles, a door, a pane in front of a
/// room, a bench in it, and a glass bowl that stands free.
const SHED: &str = r##"
const board = material("board", { color: "#8a6a44" }), clay = material("clay", { color: "#b0583a" })
const pane = material("pane", { color: "#c0d4d0", opacity: 0.4 }), bowl = material("bowl", { color: "#80a0c0", opacity: 0.3 }), red = material("red", { color: "#c02018" })
const walls = part("walls", box(2, 1.6, 2.4).on([0, 0, 0]).cut(box(1.8, 1.5, 2.2).on([0, 0.05, 0])).cut(box(0.7, 1.2, 0.4).on([0.4, 0.05, -1.2])).cut(box(0.6, 0.5, 0.4).at([-0.5, 1, -1.2])), { material: board })
const tiles = []
for (const side of [0, 180]) for (let row = 0; row < 8; row++) for (let i = 0; i < 9; i++)
  tiles.push(box(0.27, 0.025, 0.24).turn("x", 4).move([-1.12 + i * 0.28, 0.02, 0.08 + row * 0.19]).turn("x", 38).move([0, 2.6, 0]).turn("y", side).move([0, 0, 0]))
part("roof", union(...tiles), { parent: walls, material: clay })
part("ceiling", box(2, 0.04, 2.4).on([0, 1.6, 0]), { parent: walls, material: board })
part("bench", box(0.6, 0.5, 1.4).on([-0.5, 0.05, 0.2]), { parent: walls, material: red })
part("pane", box(0.62, 0.52, 0.01).at([-0.5, 1, -1.15]), { parent: walls, material: pane })
part("door", box(0.69, 1.18, 0.05).at([0.4, 0.66, -1.17]), { parent: walls, material: red, joint: hinge({ axis: "y", at: [0.75, 0.66, -1.17], limits: [0, 90] }) })
part("bowl", sphere(0.14).scale([1, 0.6, 1]).at([1.3, 0.09, -0.6]), { parent: walls, material: bowl, collider: "none" })
"##;
fn shed(levels: &str) -> String {
    format!("{SHED}finish({{ levels: {levels} }})")
}
fn build(lab: &Lab, source: &str) -> Value {
    lab.build(json!({"id":"shed","source":source,"quality":"draft","views":[]})).unwrap()
}

#[test]
fn of_two_ways_the_nearer_one_stays_and_the_answer_names_it() {
    let lab = Lab::new();
    let rows = |shell: &str| build(&lab, &shed(&format!("[{{ triangles: 500, maps: true{shell} }}]")))["levels"][0].clone();
    let (parts, shell) = (rows(", shell: false"), rows(", shell: true"));
    println!("{parts:#}\n{shell:#}");
    assert_eq!([&parts["way"], &shell["way"]], ["reduced", "shell"]);
    let good = |r: &Value| r["goodTo"].as_u64().unwrap();
    assert!(good(&shell) > 2 * good(&parts), "{} against {}", good(&shell), good(&parts));
    let free = rows("");
    assert_eq!((&free["way"], good(&free), &free["otherGoodTo"]), (&json!("shell"), good(&shell), &parts["goodTo"]));
    // A box is best as it is.
    let source = "part(\"slab\", box(3, 0.2, 2).subdivide(4, { keep: \"all\" }))\nfinish({ levels: [{ triangles: 60, maps: true }] })";
    let slab = lab.build(json!({"id":"slab","source":source,"quality":"draft","views":[]})).unwrap()["levels"][0].clone();
    assert_eq!(slab["way"], "reduced", "{slab:#}");
    assert!(good(&slab) >= slab["otherGoodTo"].as_u64().unwrap());
}

#[test]
fn a_shell_has_no_inside_and_its_door_still_opens() {
    let lab = Lab::new();
    let out = build(&lab, &shed("[{ triangles: 700, shell: true }]"));
    let row = &out["levels"][0];
    println!("{row:#}");
    // It has maps without being asked, and the bowl is a mesh of its own.
    assert!(row["maps"]["texels"].as_u64() >= Some(512));
    assert_eq!(row["keeps"], json!(["bowl"]));
    let (_, _, model) = asset(&lab, "shed");
    let low = mesh::read(&model, 1).unwrap().set;
    let of = |part: &str| {
        let node = model.model.rig.nodes.iter().position(|n| n.name == part).unwrap();
        (0..model.model.pieces.len()).filter(|&k| model.model.pieces[k].node == Some(node)).collect::<Vec<_>>()
    };
    let whole = low.whole();
    // One triangle without a size holds the place of a piece that is gone.
    assert!((0..whole.triangles.len()).filter(|&t| whole.cross(t).length() > 1e-12).count() <= 700);
    let count = |part: &str| (0..whole.triangles.len()).filter(|&t| of(part).contains(&(whole.material(t) as usize)) && whole.cross(t).length() > 1e-12).count();
    assert!(count("door") >= 12, "{}", count("door"));
    assert!(count("bowl") > 0);
    assert_eq!((count("bench"), count("pane")), (0, 0));
    // Nothing is left in the room.
    let inside = |p: glam::Vec3| p.x.abs() < 0.7 && (0.3..1.3).contains(&p.y) && p.z.abs() < 0.9;
    assert!(!whole.triangles.iter().flatten().any(|&i| inside(whole.positions[i as usize])));
}

#[test]
fn a_new_colour_keeps_the_shell_and_paints_it_again() {
    let lab = Lab::new();
    let text = shed("[{ triangles: 700, shell: true }]");
    let first = build(&lab, &text);
    let digest = |lab: &Lab| asset(lab, "shed").0.digest;
    let was = digest(&lab);
    let second = build(&lab, &text.replace("#b0583a", "#3a58b0"));
    assert!(!first["ms"]["reused"].as_str().unwrap().ends_with("levels"));
    assert!(second["ms"]["reused"].as_str().unwrap().ends_with("levels"), "{}", second["ms"]);
    assert_eq!(first["levels"], second["levels"]);
    assert_ne!(digest(&lab), was);
    // Without anything to go by the same bytes come out.
    let other = Lab::new();
    build(&other, &text);
    assert_eq!(digest(&other), was);
}

#[test]
fn a_shell_without_maps_is_refused() {
    let lab = Lab::new();
    let e = lab.build(json!({"id":"shed","source":shed("[{ triangles: 700, shell: true, maps: false }]"),"quality":"draft","views":[]})).unwrap_err();
    assert_eq!(code(&e), "levels_shell", "{e}");
}
