//! Assemblies and libraries as recipes use them.
use super::{library::*, *};
use crate::kernel::{eval, model::Model};
use glam::DVec3;

fn run(source: &str, shelf: &[Library]) -> Run {
    program_with(source, &Map::new(), shelf).unwrap_or_else(|f| panic!("{source}\n{f:?}"))
}
fn built(doc: &Doc) -> Model {
    eval::evaluate(doc, &mut Default::default()).unwrap_or_else(|f| panic!("{f:?}")).0
}
fn origin(m: &Model, name: &str) -> DVec3 {
    m.world(&Default::default())[m.find(name).unwrap()].translation
}
fn middle(m: &Model, name: &str) -> DVec3 {
    m.parts[m.find(name).unwrap()].solid.bounds().unwrap().center() + origin(m, name)
}
const GATE: &str = r#"
const gate = () => {
  const post = box(0.1, 1, 0.1).move([-0.5, 0.5, 0])
  const leaf = box(0.8, 0.8, 0.04).move([0, 0.5, 0])
  const knob = sphere(0.03).move([0.35, 0.5, -0.04])
  return assembly(post, {
    leaf: { shape: leaf, joint: hinge({ axis: [0, 1, 0.5], at: leaf.at("left"), limits: [0, 90] }), touches: ["base"], sockets: { grip: "right" } },
    knob: { shape: knob, parent: "leaf", touches: ["leaf"], joint: spin({ axis: "z", at: [0.35, 0.5, -0.02] }) },
  }, { sockets: { cap: post.at("top") } })
}
"#;

#[test]
fn each_piece_of_an_assembly_states_its_own_mass() {
    let gate = GATE.replace("sockets: { grip", "mass: 3, sockets: { grip").replace("{ sockets: { cap", "{ mass: 5, sockets: { cap");
    let masses = |source: &str| built(&run(source, &[]).doc).parts.iter().map(|p| p.mass).collect::<Vec<_>>();
    assert_eq!(masses(&format!("{gate}part(\"g\", gate().move([3, 0, 0]))")), [Some(5.), Some(3.), None]);
    assert_eq!(masses(&format!("{gate}part(\"g\", gate(), {{ mass: 7 }})")), [Some(7.), Some(3.), None]);
    // Nothing is written where nothing is stated, so older digests hold.
    assert!(!serde_json::to_string(&run(&format!("{GATE}part(\"g\", gate())"), &[]).doc).unwrap().contains("mass"));
}

#[test]
fn an_assembly_moves_as_one_and_keeps_its_joints() {
    let still = built(&run(&format!("{GATE}part(\"g\", gate())"), &[]).doc);
    let moved = built(&run(&format!("{GATE}part(\"g\", gate().turn(\"y\", 90).move([3, 1, 0]))"), &[]).doc);
    assert_eq!(moved.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["g", "g_leaf", "g_knob"]);
    assert_eq!(moved.parts[2].parent, Some(1));
    // A quarter turn about y takes [x, y, z] to [z, y, -x].
    let turned = |p: DVec3| DVec3::new(p.z + 3., p.y + 1., -p.x);
    for name in ["g", "g_leaf", "g_knob"] {
        assert!(middle(&moved, name).distance(turned(middle(&still, name))) < 1e-9, "{name}");
        assert!(origin(&moved, name).distance(if name == "g" { DVec3::ZERO } else { turned(origin(&still, name)) }) < 1e-9, "{name}");
    }
    let axis = moved.parts[1].joint.as_ref().unwrap().axis;
    assert!(axis.distance(DVec3::new(0.5, 1., 0.).normalize()) < 1e-9, "{axis}");
    let sockets = |i: usize| moved.parts[i].sockets[0].frame.translation + origin(&moved, &moved.parts[i].name);
    assert!(sockets(0).distance(turned(DVec3::new(-0.5, 1., 0.))) < 1e-9);
    assert!(sockets(1).distance(turned(DVec3::new(0.4, 0.5, 0.))) < 1e-9);
}

#[test]
fn an_assembly_can_stand_on_things_and_hold_others() {
    let m = built(&run(&format!(r#"{GATE}
const floor = part("floor", box(2, 0.2, 2).on([0, 0, 0]))
const g = part("g", gate().on(floor))
const sign = part("sign", box(0.2, 0.1, 0.01).against(g.leaf, "front"))"#), &[]).doc);
    assert!((middle(&m, "g").y - 0.7).abs() < 1e-9 && (origin(&m, "g_leaf").y - 0.7).abs() < 1e-9);
    let sign = &m.parts[m.find("sign").unwrap()];
    assert_eq!(sign.parent, m.find("g_leaf"));
    // Half the leaf and half the sign apart.
    assert!((middle(&m, "g_leaf").z - middle(&m, "sign").z - 0.025).abs() < 1e-9, "{}", middle(&m, "sign"));
    assert_eq!(m.parts[m.find("g").unwrap()].parent, m.find("floor"));
}

#[test]
fn assemblies_nest() {
    let m = built(&run(&format!(r#"{GATE}
const lever = () => assembly(box(0.05, 0.05, 0.01), {{ arm: {{ shape: box(0.1, 0.01, 0.01).move([0.05, 0, -0.02]), joint: hinge({{ axis: "z", at: [0, 0, -0.02], limits: [0, 30] }}) }} }})
const door = assembly(box(0.1, 2, 0.1), {{ leaf: {{ shape: box(1, 2, 0.04).move([0.6, 0, 0]), joint: hinge({{ axis: "y", at: [0.1, 0, 0] }}) }},
  handle: {{ shape: lever().move([1, 0, -0.03]), parent: "leaf" }} }})
part("d", door.turn("y", 180).move([0, 5, 0]))"#), &[]).doc);
    let names: Vec<&str> = m.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["d", "d_leaf", "d_handle", "d_handle_arm"]);
    assert!(origin(&m, "d_handle_arm").distance(DVec3::new(-1., 5., 0.05)) < 1e-9, "{}", origin(&m, "d_handle_arm"));
    assert!(middle(&m, "d_handle_arm").distance(DVec3::new(-1.05, 5., 0.05)) < 1e-9);
    assert!(m.parts[3].joint.as_ref().unwrap().axis.distance(-DVec3::Z) < 1e-9);
}

#[test]
fn an_assembly_that_is_changed_becomes_one_shape_and_says_so() {
    let r = run(&format!("{GATE}part(\"g\", gate().move([0, 0, 1]).row(3, [2, 0, 0]))"), &[]);
    let m = built(&r.doc);
    assert_eq!(m.parts.len(), 1);
    assert_eq!(r.notes[0].code, "assembly_fixed");
    let b = m.parts[0].solid.bounds().unwrap();
    assert!((b.size().x - (4. + 0.95)).abs() < 1e-9 && (b.center().z - 1.).abs() < 0.05, "{b:?}");
    // Three gates of post, leaf and knob.
    let one = 0.1 * 0.1 + 0.8 * 0.8 * 0.04;
    assert!((m.parts[0].solid.volume() - 3. * one).abs() < 3e-3, "{}", m.parts[0].solid.volume());
    assert!(m.parts[0].solid.closure().is_closed());
}

fn pegs(version: &str) -> Library {
    let source = r#"library("pegs", { version: "VERSION", license: "MIT", about: "Pegs" })
const chamfer = (s, by) => s.bevel(["top", "bottom"], by) // entry("fake", {}, 1)
entry("peg", { about: "A round peg", tags: ["fastener"], params: {
  length: { value: 0.04, min: 0.01, max: 0.2, about: "overall" },
  sides: { value: 12, min: 3, max: 64, whole: true }, tip: { value: "flat", options: ["flat", "point"] }, body: { material: "wood" },
} }, ({ length, sides, tip, body }) => {
  if (tip === "point" && length < 0.02) throw new Error("A pointed peg needs 0.02 of length")
  return chamfer(cylinder(0.005, length, { segments: sides }), 0.001).paint(body)
})
entry("pair", { about: "Two pegs" }, () => own.peg({ length: 0.03 }).row(2, [0.02, 0, 0]))
entry("broken", { about: "Always fails" }, () =>
  box(1, 1, -1))
entry("greedy", { about: "Wants to be a model" }, () => part("x", box(1, 1, 1)))
"#;
    Library { id: "pegs".into(), version: version.into(), source: source.replace("VERSION", version) }
}

#[test]
fn a_library_says_what_it_offers() {
    let c = catalog(&pegs("1.2.0").source, &[]).unwrap();
    assert_eq!((c.header.id.as_str(), c.header.version.as_str(), c.header.license.as_str()), ("pegs", "1.2.0", "MIT"));
    assert_eq!(c.entries.keys().collect::<Vec<_>>(), ["broken", "greedy", "pair", "peg"]);
    let peg = &c.entries["peg"];
    assert_eq!(peg.tags, ["fastener"]);
    assert_eq!(json!(peg.params["length"]), json!({"type":"number","value":0.04,"min":0.01,"max":0.2,"about":"overall"}));
    assert_eq!(peg.params["body"]["type"], "material");
    for (source, code) in [("entry(\"a\", { about: \"x\" }, () => box(1, 1, 1))", "library_unnamed"),
        ("library(\"a\", { version: \"one\", license: \"MIT\" })\nentry(\"a\", { about: \"x\" }, () => box(1, 1, 1))", "library_version"),
        ("library(\"a\", { version: \"1.0.0\", license: \"MIT\" })", "library_empty"),
        ("library(\"a\", { version: \"1.0.0\" })", "missing_argument"),
        ("library(\"a\", { version: \"1.0.0\", license: \"MIT\" })\n}})()", "syntax")] {
        let f = catalog(source, &[]).unwrap_err();
        println!("{f}");
        assert_eq!(f.code, code);
    }
}

#[test]
fn recipes_use_libraries_and_mistakes_are_explained() {
    let shelf = [pegs("1.2.0")];
    let r = run("const pegs = use(\"pegs@1\")\npart(\"a\", pegs.peg({ length: 0.1 }))\npart(\"b\", pegs.pair().move([0, 1, 0]))", &shelf);
    assert_eq!(r.used["pegs"].iter().collect::<Vec<_>>(), ["pair", "peg"]);
    let m = built(&r.doc);
    assert!((m.parts[0].solid.bounds().unwrap().size().y - 0.1).abs() < 1e-9);
    assert_eq!(m.materials.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["pegs_wood"]);
    // The recipe's own line is remembered, not the library's.
    assert!(r.doc.nodes.iter().all(|n| matches!(n.line, Some(2 | 3))));
    let own = run("const pegs = use(\"pegs\")\nconst red = material(\"red\")\npart(\"a\", pegs.peg({ body: red }))", &shelf);
    assert_eq!(own.doc.materials.len(), 1);

    for (line, code, says) in [
        ("use(\"pgs@1\")", "unknown_library", "pegs@1.2.0"),
        ("use(\"pegs@2\")", "library_version", "version 1.2.0"),
        ("use(\"pegs@1\").pegg()", "unknown_entry", "peg"),
        ("use(\"pegs@1\").peg({ lenght: 0.1 })", "unknown_option", "length"),
        ("use(\"pegs@1\").peg({ length: 3 })", "out_of_range", "from 0.01 to 0.2"),
        ("use(\"pegs@1\").peg({ sides: 4.5 })", "out_of_range", "whole number"),
        ("use(\"pegs@1\").peg({ tip: \"round\" })", "unknown_value", "flat, point"),
        ("use(\"pegs@1\").peg({ tip: \"point\", length: 0.01 })", "recipe_error", "needs 0.02 of length"),
        ("use(\"pegs@1\").broken()", "out_of_range", "at line 12 of the library"),
        ("use(\"pegs@1\").greedy()", "not_in_library", "cannot call part()"),
    ] {
        let f = program_with(&format!("const a = 1\npart(\"p\", {line})"), &Map::new(), &shelf).unwrap_err();
        println!("{f}");
        assert_eq!((f.code.as_str(), f.line), (code, Some(2)), "{line}: {f:?}");
        assert!(f.message.contains(says), "{line}: {f:?}");
    }
}

#[test]
fn a_trimmed_library_makes_the_same_parts() {
    let whole = pegs("1.2.0");
    let recipe = "part(\"b\", use(\"pegs@1\").pair())";
    let r = run(recipe, std::slice::from_ref(&whole));
    let small = Library { source: trim(&whole.source, &r.used["pegs"]), ..whole.clone() };
    assert!(!small.source.contains("broken") && !small.source.contains("greedy") && small.source.contains("chamfer"));
    assert_eq!(run(recipe, &[small]).doc, r.doc);
    assert_eq!(uses("// use(\"no@1\")\nconst t = 'use(\"no@1\")'\nconst a = use(\"pegs@1\"), b = use( 'x' )\nshape.use(\"no\")"),
        [("pegs@1".to_owned(), 3), ("x".to_owned(), 3)]);
}

#[test]
fn a_library_is_as_confined_as_a_recipe() {
    for (body, code) in [("Math.random()", "no_random"), ("Date.now()", "no_clock"), ("fetch(\"x\")", "unknown_name"), ("__kit.api", "undefined_value"), ("__host.given()", "undefined_value")] {
        let l = Library { id: "a".into(), version: "1.0.0".into(), source: format!("entry(\"a\", {{ about: \"x\" }}, () => {{ {body}\nreturn box(1, 1, 1) }})") };
        let f = program_with("part(\"p\", use(\"a\").a())", &Map::new(), &[l]).unwrap_err();
        println!("{f}");
        assert_eq!((f.code.as_str(), f.line), (code, Some(1)), "{f:?}");
    }
}

/// Every entry builds, is closed, and causes no findings that its place in a
/// model would not explain. At the ends of each parameter it builds too, or
/// says in its own words why not.
#[test]
fn the_built_in_library_is_sound() {
    let lib = stock();
    assert_eq!(lib.id, "stock");
    let found = catalog(&lib.source, &[]).unwrap();
    assert!(found.entries.len() >= 20);
    let mut wrong = vec![];
    for (name, e) in &found.entries {
        assert!(!e.about.is_empty() && !e.tags.is_empty(), "{name}");
        let doc = sample(lib, &[], name, &Map::new()).unwrap();
        let m = built(&doc);
        assert!(m.triangles() < 8000, "{name} has {} triangles", m.triangles());
        for f in crate::kernel::check::check(&m, &doc).findings {
            if !["off_ground", "tips_over"].contains(&f.code.as_str()) {
                wrong.push(format!("{name}: {} {}", f.code, f.message));
            }
        }
        for (key, p) in &e.params {
            let ends = [p.get("min"), p.get("max")].into_iter().flatten().cloned();
            let options = p.get("options").and_then(Value::as_array).cloned().unwrap_or_default();
            let flip = (p["type"] == "boolean").then(|| json!(p["value"] != true));
            for v in ends.chain(options).chain(flip) {
                let made = sample(lib, &[], name, &Map::from_iter([(key.clone(), v.clone())])).and_then(|d| eval::evaluate(&d, &mut Default::default()));
                match made {
                    Ok((m, _)) => {
                        for p in &m.parts {
                            if !p.solid.closure().is_closed() || p.solid.volume() <= 0. {
                                wrong.push(format!("{name}({key}: {v}): {} is not closed", p.name));
                            }
                        }
                    }
                    Err(f) if f.code == "recipe_error" && f.message.ends_with('.') => {}
                    Err(f) => wrong.push(format!("{name}({key}: {v}): {f}")),
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn an_assembly_leans_to_a_slope_with_all_its_pieces() {
    let build = |tilt: &str| built(&run(&format!(r#"
const ramp = part("ramp", box(4, 0.2, 4).turn("z", 20).move([0, 1, 0]))
const stand = () => {{
  const foot = box(0.4, 0.1, 0.4).move({{ y: 0.05 }})
  const arm = box(0.1, 1, 0.1).move({{ y: 0.6 }})
  return assembly(foot, {{ arm: {{ shape: arm, joint: hinge({{ axis: "x", at: arm.at("bottom") }}) }} }})
}}
part("s", stand().on(ramp{tilt}))"#), &[]).doc);
    let m = build(", { tilt: true }");
    let up = DVec3::new(-libm::sin(20f64.to_radians()), libm::cos(20f64.to_radians()), 0.);
    // The arm's middle is 0.55 above the foot's, straight out from the slope.
    let rise = middle_of(&m, "s_arm") - middle_of(&m, "s");
    assert!(rise.distance(up * 0.55) < 1e-6, "{rise}");
    // The whole base lies on the slope.
    let top = (middle_of(&m, "ramp") + up * 0.1).dot(up);
    let i = m.find("s").unwrap();
    let low = m.parts[i].solid.points.iter().map(|p| (*p + origin(&m, "s")).dot(up) - top).fold(f64::MAX, f64::min);
    assert!(low.abs() < 1e-6, "{low}");
    let axis = m.parts[m.find("s_arm").unwrap()].joint.as_ref().unwrap().axis;
    assert!(axis.dot(up).abs() < 1e-9, "{axis}");
    // Without it the pieces stay upright.
    let level = build("");
    assert!((middle_of(&level, "s_arm") - middle_of(&level, "s")).distance(DVec3::Y * 0.55) < 1e-9);
}

/// By volume, so that a turned box has its middle where it should.
fn middle_of(m: &Model, name: &str) -> DVec3 {
    let s = &m.parts[m.find(name).unwrap()].solid;
    let (mut sum, mut all) = (DVec3::ZERO, 0.);
    for t in 0..s.triangles.len() {
        let [a, b, c] = s.corners(t);
        let six = a.dot(b.cross(c));
        sum += (a + b + c) * six / 4.;
        all += six;
    }
    sum / all + origin(m, name)
}

#[test]
fn copied_holes_inside_an_assembly_have_names() {
    let source = |spot: &str| format!(r#"
const rack = () => {{
  const plate = box(1, 0.1, 0.2).cut(cylinder(0.03, 1).row(3, [0.3, 0, 0]).move([-0.3, 0, 0]), "bore")
  return assembly(plate, {{ lid: {{ shape: box(1, 0.02, 0.2).move({{ y: 0.3 }}), joint: slider({{ axis: "y", limits: [0, 0.1] }}) }} }})
}}
const r = part("r", rack().move([0, 1, 0]))
part("peg", cylinder(0.02, 0.4).on({spot}))"#);
    let x = |spot: &str| {
        let m = built(&run(&source(spot), &[]).doc);
        middle(&m, "peg").x
    };
    let mut found = [0, 1, 2].map(|i| x(&format!("r.at(\"bore.{i}\")")));
    found.sort_by(f64::total_cmp);
    for (x, want) in found.into_iter().zip([-0.3, 0., 0.3]) {
        assert!((x - want).abs() < 1e-6, "{found:?}");
    }
    let doc = run(&source("r.at(\"bore\")"), &[]).doc;
    let e = eval::evaluate(&doc, &mut Default::default()).err().unwrap();
    assert_eq!(e.code, "ambiguous_anchor");
    assert!(["bore.0", "bore.1", "bore.2"].iter().all(|n| e.message.contains(n)), "{e}");
}

/// Every entry as it comes, and with each number at its least and its most.
#[test]
fn no_stock_piece_passes_through_itself() {
    let lib = stock();
    let found = catalog(&lib.source, &[]).unwrap();
    assert!(found.entries.len() >= 24);
    let mut bad = vec![];
    for (name, entry) in &found.entries {
        let mut tries = vec![Map::new()];
        for (key, fact) in &entry.params {
            let fact = serde_json::to_value(fact).unwrap();
            let ends = ["min", "max"].into_iter().filter_map(|k| fact.get(k).filter(|v| v.is_number()));
            tries.extend(ends.map(|v| Map::from_iter([(key.clone(), v.clone())])));
        }
        for values in tries {
            // An extreme may be refused, but what is made must be sound.
            let Ok(doc) = sample(lib, &[], name, &values) else { continue };
            let mut cache = eval::Cache::default();
            let Ok((m, _)) = eval::evaluate(&doc, &mut cache) else { continue };
            bad.extend(eval::notes(&doc, &cache).into_iter().filter(|n| n.code == "shape_joined").map(|n| format!("{name} {values:?}: {}", n.message)));
            for p in &m.parts {
                let n = crate::kernel::csg::crossings(&p.solid, 9).unwrap().len();
                if n > 0 || !p.solid.closure().is_closed() {
                    bad.push(format!("{name} {values:?}: `{}` crosses {n} times, {:?}", p.name, p.solid.closure()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}
