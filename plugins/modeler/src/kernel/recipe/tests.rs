use super::*;
use crate::kernel::doc::{ColliderKind, JointKind, Op};

fn ok(source: &str) -> Run {
    program(source, &Map::new()).unwrap_or_else(|f| panic!("{source}\n{f:?}"))
}
fn bad(source: &str) -> Box<Fault> {
    let f = program(source, &Map::new()).expect_err(source);
    let shown = format!("{} {}", f.message, f.fix);
    for ours in ["<program>", "__kit", "__host", "\u{1}", "site"] {
        assert!(!shown.contains(ours), "leaks {ours}: {f:?}");
    }
    assert!(f.line.is_none_or(|l| l as usize <= source.lines().count()), "not a recipe line: {f:?}");
    assert_ne!(f.code, "recipe_internal", "{f:?}");
    f
}
/// The operations that `shape` adds, ending with its own.
fn ops(shape: &str) -> Vec<Value> {
    let doc = ok(&format!("const a = box(1, 1, 1); const b = sphere(1)\npart(\"p\", {shape})")).doc;
    doc.nodes.iter().map(|n| serde_json::to_value(&n.op).unwrap()).collect()
}
/// `expected` is written the short way and gets the document's defaults.
fn makes(shape: &str, expected: Value) {
    let expected: Op = serde_json::from_value(expected).unwrap();
    assert_eq!(ops(shape).last().unwrap(), &serde_json::to_value(expected).unwrap(), "{shape}");
}

#[test]
fn solids() {
    makes("box(1, 2, 3, { round: 0.1 })", json!({"op":"box","size":[1,2,3],"round":0.1}));
    makes("box([1, 2, 3], { segments: 4 })", json!({"op":"box","size":[1,2,3],"segments":4}));
    makes("box({ depth: 3, height: 2, width: 1 })", json!({"op":"box","size":[1,2,3]}));
    makes("box({ from: [1, 5, -1], to: [2, 2, 0.5], round: 0.1 })", json!({"op":"transform","of":0,"moveBy":[1.5,3.5,-0.25]}));
    assert_eq!(ops("box({ from: [1, 5, -1], to: [2, 2, 0.5], round: 0.1 })")[0]["size"], json!([1.0, 3.0, 1.5]));
    makes("wedge(1, 2, 3, { lip: 0.2 })", json!({"op":"wedge","size":[1,2,3],"lip":0.2}));
    let cylinder = json!({"op":"cylinder","radius":0.5,"height":2,"top":0,"axis":"x","segments":12});
    makes("cylinder(0.5, 2, { top: 0, axis: \"x\", segments: 12 })", cylinder.clone());
    makes("cylinder({ segments: 12, axis: \"x\", top: 0, height: 2, radius: 0.5 })", cylinder);
    makes("tube(0.5, 0.1, 2, { axis: \"z\" })", json!({"op":"tube","radius":0.5,"wall":0.1,"height":2,"axis":"z"}));
    makes("sphere(mm(250))", json!({"op":"sphere","radius":0.25}));
    makes("capsule(0.1, 1)", json!({"op":"capsule","radius":0.1,"height":1}));
    makes("torus({ radius: 1, tube: cm(10) })", json!({"op":"torus","radius":1,"tube":0.1}));
    makes("mesh([[0,0,0],[1,0,0],[0,1,0],[0,0,1]], [[0,2,1],[0,1,3],[0,3,2],[1,2,3]], { names: \"skin\" })",
        json!({"op":"mesh","points":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],"faces":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]],"names":["skin"]}));
    let flat = json!({"op":"mesh","points":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],"faces":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]});
    makes("mesh([0,0,0, 1,0,0, 0,1,0, 0,0,1], [0,2,1, 0,1,3, 0,3,2, 1,2,3])", flat.clone());
    makes("mesh({ points: [0,0,0, 1,0,0, 0,1,0, 0,0,1], faces: [[0,2,1],[0,1,3],[0,3,2],[1,2,3]] })", flat);
}

#[test]
fn outlines_and_paths() {
    let profile = |outline: &str, expected: Value| {
        makes(&format!("extrude({outline}, 2)"), json!({"op":"extrude","height":2,"profile":expected}));
    };
    profile("rect(1, 2, { round: 0.1 })", json!({"kind":"rect","size":[1,2],"round":0.1}));
    profile("circle(1, { segments: 9 })", json!({"kind":"circle","radius":1,"segments":9}));
    profile("ellipse(1, 2)", json!({"kind":"ellipse","radii":[1,2]}));
    profile("ngon(6, 1, { round: 0.1 })", json!({"kind":"ngon","sides":6,"radius":1,"round":0.1}));
    profile("star(5, 2, 1)", json!({"kind":"star","points":5,"outer":2,"inner":1}));
    profile("slot(3, 1)", json!({"kind":"slot","length":3,"width":1}));
    profile("gear(12, 1, 0.1, { bore: 0.2 })", json!({"kind":"gear","teeth":12,"radius":1,"depth":0.1,"bore":0.2}));
    let triangle = json!({"kind":"polygon","points":[[0,0],[1,0],[0,1]]});
    profile("[[0,0],[1,0],[0,1]]", triangle.clone());
    profile("polygon([[0,0],[1,0],[0,1]])", triangle.clone());
    profile("polygon([[0,0],[9,0],[0,9]], { holes: [[[1,1],[2,1],[1,2]]] })",
        json!({"kind":"polygon","points":[[0,0],[9,0],[0,9]],"holes":[[[1,1],[2,1],[1,2]]]}));
    profile("outline([[0,0], [1,0], arc([2,1],[1,2]), curve([[0,3]],[0,2]), curve([[0,1],[1,1]],[0,0.5])])",
        json!({"kind":"outline","start":[0,0],"segments":[{"to":"line","end":[1,0]},{"to":"arc","through":[2,1],"end":[1,2]},
            {"to":"curve","controls":[[0,3]],"end":[0,2]},{"to":"curve","controls":[[0,1],[1,1]],"end":[0,0.5]}]}));
    let named = json!({"kind":"outline","start":[0,0],"segments":[{"to":"line","end":[1,0],"name":"low"},{"to":"arc","through":[1,1],"end":[0,1],"name":"far"}]});
    profile("outline([[0,0], edge(\"low\", [1,0]), edge(\"far\", arc([1,1],[0,1]))])", named.clone());
    profile("[[0,0], edge(\"low\", [1,0]), edge(\"far\", arc([1,1],[0,1]))]", named);
    let circle = json!({"kind":"circle","radius":1});
    profile("circle(1).offset(-0.1, { round: true })", json!({"kind":"offset","of":circle,"by":-0.1,"round":true}));
    profile("circle(1).round(0.1)", json!({"kind":"rounded","of":circle,"radius":0.1}));
    profile("circle(1).move([1,2])", json!({"kind":"moved","of":circle,"by":[1,2]}));
    profile("circle(1).turn(30)", json!({"kind":"moved","of":circle,"rotate":30}));
    profile("circle(1).scale(2)", json!({"kind":"moved","of":circle,"scale":2}));
    profile("circle(1).add([[0,0],[1,0],[0,1]])", json!({"kind":"union","items":[circle, triangle]}));
    profile("circle(1).cut(circle(1), circle(1))", json!({"kind":"cut","from":circle,"tools":[circle, circle]}));
    profile("circle(1).intersect(circle(1))", json!({"kind":"intersect","items":[circle, circle]}));

    makes("extrude(circle(1), 2, { axis: \"x\", taper: 0.5, twist: 90, segments: 8 })",
        json!({"op":"extrude","profile":circle,"height":2,"axis":"x","taper":0.5,"twist":90,"segments":8}));
    makes("revolve([[0,0],[1,0],[0,1]], { axis: \"z\", angle: 90 })", json!({"op":"revolve","profile":triangle,"axis":"z","angle":90}));
    let sweep = |path: &str, expected: Value| makes(&format!("sweep(1, {path})"), json!({"op":"sweep","profile":circle,"path":expected}));
    sweep("[[0,0,0],[0,1,0]]", json!({"kind":"line","points":[[0,0,0],[0,1,0]]}));
    sweep("line([[0,0,0],[0,1,0]], { closed: true, round: 0.1 })", json!({"kind":"line","points":[[0,0,0],[0,1,0]],"closed":true,"round":0.1}));
    sweep("spline([[0,0,0],{ y: 1 }], { closed: true })", json!({"kind":"spline","points":[[0,0,0],[0,1,0]],"closed":true}));
    sweep("helix(1, 0.1, 3, { axis: \"z\" })", json!({"kind":"helix","radius":1,"pitch":0.1,"turns":3,"axis":"z"}));
    makes("sweep(circle(1), [[0,0,0],[0,1,0]], { scale: [1, 0.5], twist: 90 })",
        json!({"op":"sweep","profile":circle,"path":{"kind":"line","points":[[0,0,0],[0,1,0]]},"scale":[1,0.5],"twist":90}));
    makes("loft([[circle(1), 0], { outline: circle(1), at: [1, 2, 3], rotate: [0, 45, 0], scale: 0.5 }], { smooth: true })",
        json!({"op":"loft","smooth":true,"sections":[{"profile":circle,"at":[0,0,0]},{"profile":circle,"at":[1,2,3],"rotate":[0,45,0],"scale":0.5}]}));
}

#[test]
fn combinations_and_modifiers() {
    // In these, node 0 is `a` and node 1 is `b` when both are used.
    makes("union(a, [b])", json!({"op":"union","items":[0,1]}));
    makes("[a, [b]]", json!({"op":"union","items":[0,1]}));
    makes("a.add(b)", json!({"op":"union","items":[0,1]}));
    makes("a.cut(b, \"bore\")", json!({"op":"cut","from":0,"tools":[1],"label":"bore"}));
    makes("a.cut([b, a])", json!({"op":"cut","from":0,"tools":[1,0]}));
    makes("a.intersect(b)", json!({"op":"intersect","items":[0,1]}));
    makes("hull(a, b)", json!({"op":"hull","items":[0,1]}));
    makes("blend([a, b], 0.1, { cell: 0.05, minus: b })", json!({"op":"blend","items":[0,1],"radius":0.1,"cell":0.05,"minus":[1]}));
    makes("a.slice([0, 0.2, 0], \"top\", { label: \"face\" })", json!({"op":"slice","of":0,"point":[0,0.2,0],"normal":[0,1,0],"label":"face"}));
    makes("a.bevel(0.1)", json!({"op":"bevel","of":0,"edges":"all","width":0.1}));
    makes("a.bevel(0.1, { fit: true })", json!({"op":"bevel","of":0,"edges":"all","width":0.1,"fit":0.25}));
    makes("a.bevel(0.1, { fit: 0.5 })", json!({"op":"bevel","of":0,"edges":"all","width":0.1,"fit":0.5}));
    makes("a.bevel(0.1, { fit: false })", json!({"op":"bevel","of":0,"edges":"all","width":0.1}));
    makes("a.bevel([\"top\", { between: [\"front\", \"left\"], not: \"concave\", angle: [80, 100], longer: 0.1, min: [0,0,0], max: { y: 1 }, axis: \"y\", convex: true, of: \"left\" }], 0.1, { segments: 3, curve: -0.5 })",
        json!({"op":"bevel","of":0,"width":0.1,"segments":3,"shape":-0.5,"edges":["top",{"between":["front","left"],"not":"concave","angle":[80,100],"longer":0.1,"min":[0,0,0],"max":[0,1,0],"axis":"y","convex":true,"of":"left"}]}));
    makes("a.shell(0.1, { open: \"top\" })", json!({"op":"shell","of":0,"wall":0.1,"open":["top"]}));
    makes("a.bend(\"y\", 45, { toward: \"right\" })", json!({"op":"bend","of":0,"axis":"y","angle":45,"toward":[1,0,0]}));
    makes("a.bend(\"x\", 45, { hold: 0 })", json!({"op":"bend","of":0,"axis":"x","angle":45,"hold":0}));
    makes("a.twist(\"y\", 45)", json!({"op":"twist","of":0,"axis":"y","angle":45}));
    makes("a.taper(\"y\", 0.5)", json!({"op":"taper","of":0,"axis":"y","scale":0.5}));
    makes("a.subdivide(2, { keep: \"top\" })", json!({"op":"subdivide","of":0,"levels":2,"keep":"top"}));
    makes("a.mirror(\"x\", { at: 0.5, both: false })", json!({"op":"mirror","of":0,"axis":"x","at":0.5,"both":false}));
    makes("a.row(3, [1, 0, 0])", json!({"op":"array","of":0,"layout":{"kind":"line","count":3,"step":[1,0,0]}}));
    makes("a.ring(6, { axis: \"z\", center: [1, 0, 0], angle: 180 })", json!({"op":"array","of":0,"layout":{"kind":"ring","count":6,"axis":"z","center":[1,0,0],"angle":180}}));
    makes("a.grid({ x: 2, z: 3 }, [1, 0, 1], { centered: true })", json!({"op":"array","of":0,"layout":{"kind":"grid","counts":[2,1,3],"step":[1,0,1],"centered":true}}));
    makes("a.name(\"grip\", \"side\")", json!({"op":"rename","of":0,"surfaces":"side","name":"grip"}));
    makes("a.mark(\"tip\", [0, 1, 0], \"top\")", json!({"op":"mark","of":0,"name":"tip","point":[0,1,0],"normal":[0,1,0]}));
    makes("a.paint(material(\"steel\"), \"top\")", json!({"op":"paint","of":0,"material":0,"surfaces":"top"}));
}

#[test]
fn placement() {
    makes("a.move({ y: 1 })", json!({"op":"transform","of":0,"moveBy":[0,1,0]}));
    makes("a.move(0, 1, 0)", json!({"op":"transform","of":0,"moveBy":[0,1,0]}));
    makes("a.turn(\"y\", 45, { pivot: [1, 0, 0] })", json!({"op":"transform","of":0,"rotate":[0,45,0],"pivot":[1,0,0]}));
    makes("a.turn([10, 20, 30])", json!({"op":"transform","of":0,"rotate":[10,20,30]}));
    makes("a.scale(2)", json!({"op":"transform","of":0,"scale":[2,2,2]}));
    makes("a.scale({ y: 2 })", json!({"op":"transform","of":0,"scale":[1,2,1]}));
    let place = |shape: &str, from: Value, to: Value, more: Value| {
        let mut op = json!({"op":"place","of":0,"from":from,"to":to});
        op.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        makes(shape, op);
    };
    place("a.at([1, 2, 3])", json!({"of":0,"at":"center"}), json!({"point":[1,2,3]}), json!({}));
    place("a.on(b, { gap: 0.1, spin: 45, offset: [1, 2] })", json!({"of":0,"at":"bottom"}), json!({"of":1,"at":"top"}), json!({"contact":true,"gap":0.1,"spin":45,"offset":[1,2]}));
    place("a.on([0, 0, 0])", json!({"of":0,"at":"bottom"}), json!({"point":[0,0,0]}), json!({"face":true}));
    place("a.on(b.at(\"front\"))", json!({"of":0,"at":"bottom"}), json!({"of":1,"at":"front"}), json!({"face":true}));
    place("a.on(spot([0, 1, 0], [0, 0, 2]), { from: \"top\", turn: false })", json!({"of":0,"at":"top"}), json!({"point":[0,1,0],"normal":[0,0,1]}), json!({}));
    place("a.under(b)", json!({"of":0,"at":"top"}), json!({"of":1,"at":"bottom"}), json!({"contact":true}));
    place("a.against(b, \"front\")", json!({"of":0,"at":"back"}), json!({"of":1,"at":"front"}), json!({"contact":true}));
    place("a.against(b, \"bore.side\")", json!({"of":0,"at":"bottom"}), json!({"of":1,"at":"bore.side"}), json!({"face":true}));
    place("a.under(b, { touch: false })", json!({"of":0,"at":"top"}), json!({"of":1,"at":"bottom"}), json!({}));
    place("a.beside(b, \"left\", { gap: 0.2 })", json!({"of":0,"at":"right","uv":[0.5,0]}), json!({"of":1,"at":"left","uv":[0.5,0]}), json!({"contact":true,"gap":0.2}));
    place("a.on(b.at(\"top\", 0.25))", json!({"of":0,"at":"bottom"}), json!({"of":1,"at":"top","uv":[0.25,0.5]}), json!({"face":true}));
}

/// Where the built shape ends up, which is what an agent cares about.
fn bounds(shape: &str) -> [[f64; 3]; 2] {
    let doc = ok(&format!("const a = box(1, 2, 3); const b = box(5, 7, 9)\npart(\"p\", {shape})")).doc;
    let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap_or_else(|f| panic!("{shape}: {f:?}"));
    let b = model.bounds().unwrap();
    [b.min.to_array(), b.max.to_array()].map(|p| p.map(|x| (x * 1e6).round() / 1e6 + 0.))
}
#[test]
fn aligned_shapes_share_the_named_edges() {
    // Every side a shape can be placed on, with every pair of edges there.
    let axes = [("left", 0, 0), ("right", 0, 1), ("bottom", 1, 0), ("top", 1, 1), ("front", 2, 0), ("back", 2, 1)];
    let target = bounds("b");
    for (side, axis, end) in axes {
        for (first, i, m) in axes.iter().filter(|a| a.1 != axis) {
            for (second, j, n) in axes.iter().filter(|a| a.1 != axis && a.1 != *i) {
                let got = bounds(&format!("a.against(b, \"{side}\", {{ align: [\"{first}\", \"{second}\"] }})"));
                assert_eq!(got[1 - end][axis], target[end][axis], "{side} touches");
                assert_eq!((got[*m][*i], got[*n][*j]), (target[*m][*i], target[*n][*j]), "{side} {first} {second}");
            }
            let got = bounds(&format!("a.against(b, \"{side}\", {{ align: \"{first}\", inset: 0.25 }})"));
            let inward = if *m == 0 { 0.25 } else { -0.25 };
            assert_eq!(got[*m][*i], target[*m][*i] + inward, "{side} {first} inset");
        }
    }
    let got = bounds("a.beside(b, \"right\", { align: \"back\" })");
    assert_eq!((got[0][0], got[0][1], got[1][2]), (target[1][0], target[0][1], target[1][2]));
}
#[test]
fn placed_shapes_touch_what_is_really_there() {
    let base = "box(4, 1, 4).add(box(0.5, 3, 0.5).move([1.5, 1, 1.5]))";
    assert_eq!(bounds(&format!("a.on({base})"))[0][1], 0.5, "beside the pillar, not at its height");
    assert_eq!(bounds(&format!("a.on({base}, {{ gap: -0.1 }})"))[0][1], 0.4);
    assert_eq!(bounds(&format!("a.on({base}, {{ touch: false }})"))[0][1], 2.5);
    assert_eq!(bounds(&format!("a.on({base}, {{ align: [\"back\", \"right\"] }})"))[0][1], 2.5);
}
#[test]
fn sinking_a_part_in_means_it_may_overlap() {
    let touches = |on: &str| run(&format!("const base = part(\"base\", box(1, 1, 1))\npart(\"top\", box(1, 1, 1).on(base{on}))"), &Map::new()).unwrap().parts[1].touches.clone();
    assert_eq!(touches(", { gap: -0.01 }"), ["base"]);
    assert!(touches("").is_empty());
}
#[test]
fn facing_turns_the_named_side() {
    // `a` is 1 x 2 x 3, so its longest side tells which way it looks.
    let length = |s: &str| { let [lo, hi] = bounds(s); [0, 1, 2].map(|i| hi[i] - lo[i]) };
    assert_eq!(length("a.facing(\"right\")"), [3., 2., 1.]);
    assert_eq!(length("a.facing(\"top\")"), [1., 3., 2.]);
    assert_eq!(length("a.facing(\"right\", \"top\")"), [2., 1., 3.]);
    // A thin marker on one side must end up on the side it was aimed at.
    for side in ["front", "back", "left", "right", "top", "bottom"] {
        for (way, d) in [("[1, 0, 0]", [1., 0., 0.]), ("[0, -1, 0]", [0., -1., 0.]), ("[0, 0, 1]", [0., 0., 1.]), ("[1, 2, -2]", [1. / 3., 2. / 3., -2. / 3.])] {
            let shape = format!("box(0.01, 0.01, 0.01).against(sphere(1), \"{side}\").facing({way}, \"{side}\")");
            let [lo, hi] = bounds(&shape);
            for i in 0..3 {
                assert!(((lo[i] + hi[i]) / 2. - d[i] * 1.005).abs() < 0.012, "{shape} {lo:?} {hi:?}");
            }
        }
    }
}

#[test]
fn a_material_says_how_the_engine_draws_it() {
    let r = ok(r##"
const lining = material("lining", "fabric", { shading: { family: "fabric", weight: 0.7, roughness: 0.55,
  sheen: { weight: 0.65, roughness: 0.4, color: [0.9, 0.85, 0.7] }, coat: { weight: 0.85, roughness: 0.08, ior: 1.55, tint: [1, 0.25, 0.2], normalScale: 0.15 },
  blendMask: { mode: "heightSlope", contrast: 0.8, slopeBias: 0.5, slopeSharpness: 0.8, heightBias: -0.1 }, displacementScale: 0.04, displacementFrequency: 6 } })
material("eye", { color: "#fff", shading: { depth: 0.45, ior: 1.376, family: "eye", iris: 0.16 } })
material("skin", { shading: { family: "skin", skinSpecular: 0.6 } })
material("plate", "steel", { anisotropy: { strength: 0.8, rotation: 1.5 } })
part("a", box(1, 1, 1), { material: lining })
"##);
    let v = serde_json::to_value(&r.doc).unwrap();
    // The example of docs/materials.md, unchanged.
    assert_eq!(v["materials"][0]["shading"], json!({"family":"fabric","weight":0.7,"roughness":0.55,
        "sheen":{"weight":0.65,"roughness":0.4,"color":[0.9,0.85,0.7]},"coat":{"weight":0.85,"roughness":0.08,"ior":1.55,"tint":[1.0,0.25,0.2],"normalScale":0.15},
        "blendMask":{"mode":"heightSlope","contrast":0.8,"slopeBias":0.5,"slopeSharpness":0.8,"heightBias":-0.1},"displacementScale":0.04,"displacementFrequency":6.0}));
    assert_eq!(v["materials"][1], json!({"name":"eye","settings":{"color":"#ffffff"},"shading":{"family":"eye","ior":1.376,"iris":0.16,"depth":0.45}}));
    // What was not given stays out: it is not the same as the default.
    assert_eq!(v["materials"][2], json!({"name":"skin","preset":"skin","shading":{"family":"skin","skinSpecular":0.6}}));
    assert!(v["materials"][3]["anisotropy"]["strength"] == json!(0.8));
    assert_eq!(serde_json::from_value::<Doc>(v).unwrap(), r.doc);
}
#[test]
fn a_new_surface_rebuilds_no_shape() {
    let of = |shading: &str| ok(&format!("const m = material(\"m\"{shading})\npart(\"a\", box(1, 1, 1).bevel(\"all\", 0.1), {{ material: m }})\npart(\"b\", sphere(1).at([5, 0, 0]))")).doc;
    let mut cache = crate::kernel::eval::Cache::default();
    let (plain, _) = crate::kernel::eval::evaluate(&of(""), &mut cache).unwrap();
    let (skin, stats) = crate::kernel::eval::evaluate(&of(", { shading: { family: \"skin\" } }"), &mut cache).unwrap();
    assert_eq!(stats.built, 0);
    assert_eq!(plain.parts[1].digest, skin.parts[1].digest, "a part without the material");
    assert_ne!(plain.parts[0].digest, skin.parts[0].digest);
}
#[test]
fn a_document_from_elsewhere_is_checked_too() {
    let mut doc = ok("part(\"a\", box(1, 1, 1), { material: material(\"m\", { shading: { family: \"eye\", iris: 0.2 } }) })").doc;
    doc.materials[0].shading.as_mut().unwrap().iris = Some(0.9);
    let f = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap_err();
    assert!(f.code == "out_of_range" && f.message.contains("0.05 to 0.5"), "{f:?}");
}
#[test]
fn parts_and_settings() {
    let r = ok(r##"
const { h, kind } = params({ h: { value: 2, min: 1, max: 3, about: "height" }, kind: { value: "a", options: ["a", "b"] }, on: true })
const steel = material("steel", { wear: 0.3 })
const m = material("trim", "paint", { color: [1, 0, 0.5], roughness: 0.2, metallic: 0, glow: "#fff", strength: 2, opacity: 1, dirt: 0, scale: 1, seed: 3 })
material("custom", { color: "#102030" })
const base = part("base", box(1, h, 1), { material: steel, collider: ["box", { kind: "hull", shape: sphere(1) }, sphere(2)] })
const slide = part("slide", box(1, 1, 1).on(base), { joint: slider({ axis: "z", limits: [-0.3, 0], physics: { force: 5 } }), touches: [base, "wheel"], sockets: { tip: "front", rail: { at: base.at("top"), accepts: "scope" }, free: [0, 1, 0] } })
part("wheel", cylinder(1, 1), { parent: "late", joint: spin({ axis: [1, 0, 0] }) })
part("late", box(1, 1, 1), { parent: null, joint: ball({ at: slide.at("top"), lean: 30 }) })
part("free", box(1, 1, 1).on(base), { parent: null, material: "trim" })
clip("go", { tracks: { slide: [[0, 0, "smooth"], [1.5, -0.2]], free: [{ time: 0, move: [0, 1, 0], rotate: { y: 9 }, scale: 2, ease: "step" }] } })
clip("spin", { seconds: 2, loop: true, tracks: { wheel: [[0, 0], [2, 720]] } })
rig([{ name: "hip", head: [0, 0, 0], tail: [0, 1, 0], radius: 0.2 }, { name: "leg", parent: "hip", tail: [0, 2, 0] }], { skin: [base] })
budget({ triangles: 100, materials: 3, size: [1, 1, 1] })
finish({ atlas: 1024, wear: 0.2, dirt: 0.1, bake: true })
"##);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let v = serde_json::to_value(&r.doc).unwrap();
    assert_eq!(v["params"]["h"], json!({"value":2,"min":1.0,"max":3.0,"about":"height"}));
    assert_eq!(v["params"]["kind"], json!({"value":"a","options":["a","b"]}));
    assert_eq!(v["materials"][0], json!({"name":"steel","preset":"steel","settings":{"wear":0.3}}));
    assert_eq!(v["materials"][1], json!({"name":"trim","preset":"paint","settings":{"color":"#ff0080","roughness":0.2,"metallic":0,"opacity":1,"dirt":0,"glow":"#ffffff","strength":2,"scale":1,"seed":3}}));
    assert_eq!(v["materials"][2], json!({"name":"custom","settings":{"color":"#102030"}}));
    let part = |name: &str| r.doc.parts.iter().find(|p| p.name == name).unwrap();
    let order: Vec<&str> = r.doc.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(order, ["base", "slide", "late", "wheel", "free"], "parents come first");
    let base = part("base");
    assert_eq!(base.material, Some(0));
    assert_eq!(base.colliders.iter().map(|c| (c.kind, c.node.is_some())).collect::<Vec<_>>(), [(ColliderKind::Box, false), (ColliderKind::Hull, true), (ColliderKind::Auto, true)]);
    let slide = part("slide");
    assert_eq!((slide.parent.as_deref(), &slide.touches), (Some("base"), &vec!["base".to_owned(), "wheel".into()]));
    let joint = slide.joint.as_ref().unwrap();
    assert_eq!((joint.kind, joint.axis, joint.limits, &joint.pivot.of, joint.pivot.at.as_str()), (JointKind::Slider, [0., 0., 1.], Some([-0.3, 0.]), &Some(slide.node), "center"));
    assert_eq!(joint.physics["force"], 5);
    assert_eq!((slide.sockets[0].anchor.of, slide.sockets[0].anchor.at.as_str()), (Some(slide.node), "front"));
    assert_eq!((slide.sockets[1].anchor.of, slide.sockets[1].accepts.as_slice()), (Some(base.node), ["scope".to_owned()].as_slice()));
    assert_eq!(slide.sockets[2].anchor.point, Some([0., 1., 0.]));
    let ball = part("late").joint.as_ref().unwrap();
    assert_eq!((ball.kind, ball.limits, ball.pivot.of), (JointKind::Ball, Some([-30., 30.]), Some(slide.node)));
    assert_eq!((part("free").parent.as_ref(), part("free").material), (None, Some(1)));
    assert_eq!(v["clips"][0], json!({"name":"go","seconds":1.5,"looping":false,"tracks":[
        {"part":"slide","keys":[{"time":0.0,"value":0.0,"ease":"smooth"},{"time":1.5,"value":-0.2}]},
        {"part":"free","keys":[{"time":0.0,"moveBy":[0.0,1.0,0.0],"rotate":[0.0,9.0,0.0],"scale":[2.0,2.0,2.0],"ease":"step"}]}]}));
    assert_eq!(v["rig"], json!({"bones":[{"name":"hip","head":[0.0,0.0,0.0],"tail":[0.0,1.0,0.0],"radius":0.2},{"name":"leg","parent":"hip","head":[0.0,1.0,0.0],"tail":[0.0,2.0,0.0]}],"skin":["base"]}));
    assert_eq!(v["budget"], json!({"triangles":100,"materials":3,"size":[1.0,1.0,1.0]}));
    assert_eq!(v["finish"], json!({"atlas":1024,"wear":0.2,"dirt":0.1,"bake":true}));
}

#[test]
fn parameters_change_the_document() {
    let text = "const { h, style } = params({ h: { value: 2, min: 1, max: 3 }, style: { value: \"a\", options: [\"a\", \"b\"] } })\npart(\"p\", box(1, h, 1))";
    let with = |v: Value| program(text, v.as_object().unwrap());
    let doc = with(json!({"h": 2.5, "style": "b"})).unwrap().doc;
    assert_eq!((&doc.params["h"].value, &doc.params["style"].value), (&json!(2.5), &json!("b")));
    assert_eq!(serde_json::to_value(&doc.nodes[0].op).unwrap()["size"], json!([1.0, 2.5, 1.0]));
    for (given, code, part) in [
        (json!({"h": 9}), "param_out_of_range", "h=3"),
        (json!({"style": "c"}), "param_out_of_range", "style=a"),
        (json!({"h": "tall"}), "wrong_type", "number"),
        (json!({"hh": 2}), "unknown_param", "h=2"),
    ] {
        let f = with(given).unwrap_err();
        assert_eq!((f.code.as_str(), f.line), (code, None), "the caller chose the value: {f:?}");
        assert!(format!("{f}").contains(part), "{f}");
    }
    let f = program("part(\"p\", box(1, 1, 1))", json!({"h": 2}).as_object().unwrap()).unwrap_err();
    assert_eq!(f.code, "unknown_param");
}

/// Source, code, line, words of the message, whole fix.
const FAULTS: &[(&str, &str, Option<u32>, &str, &str)] = &[
    ("part(\"a\", cylinder({ radios: 0.2, height: 1 }))", "unknown_option", Some(1), "radius, height, top, axis, segments", "part(\"a\", cylinder({ radius: 0.2, height: 1 }))"),
    // An option that is given already is not what a wrong one meant.
    ("part(\"a\", box(1, 1, 1).ring(5, { axis: \"z\", radius: 0.1 }))", "unknown_option", Some(1), "ring() has no option \"radius\"", "shape.move([0.3, 0, 0]).ring(6)"),
    ("part(\"a\", rect(1, 1).scale([1, 0]))", "out_of_range", Some(1), "scale() by[1]", "outline.scale([1, 0.5])"),
    ("part(\"a\", cylinder({ r: 0.2, h: 1 }))", "unknown_option", Some(1), "\"r\" or \"h\"", "part(\"a\", cylinder({ radius: 0.2, height: 1 }))"),
    ("part(\"a\",\n  cylinder({\n    radius: '0.2',\n    height: 1 }))", "wrong_type", Some(3), "a number above 0, not \"0.2\"", "radius: 0.2,"),
    ("part(\"a\", cylinder({ radius: 0.2 }))", "missing_argument", Some(1), "needs height (a number above 0)", "cylinder({ radius: 0.2, height: 0.5 })"),
    ("part(\"a\", box(1, 1, -1))", "out_of_range", Some(1), "depth is -1", "box(0.4, 0.2, 0.3)"),
    ("part(\"a\", box(1, 1, 20000))", "out_of_range", Some(1), "metres", "mm(250) or 0.25"),
    ("part(\"a\", box(1, 1, 0 / 0))", "not_a_number", Some(1), "NaN", "box(0.4, 0.2, 0.3)"),
    ("part(\"a\", sphere(1, 2, 3))", "extra_argument", Some(1), "takes radius and then options { segments }", "sphere(0.2)"),
    ("part(\"a\", box(1, 1, 1, { segments: 3.4 }))", "out_of_range", Some(1), "whole number from 3 to 512", "part(\"a\", box(1, 1, 1, { segments: 3 }))"),
    ("part(\"a\", tube(1, 2, 1))", "out_of_range", Some(1), "less than radius, which is 1", "tube({ radius: 1, wall: 0.125, height: 1 })"),
    ("part(\"a\", capsule(1, 1))", "out_of_range", Some(1), "at least twice the radius: 2", "sphere(1)"),
    ("part(\"a\", torus(1, 1))", "out_of_range", Some(1), "less than radius", "torus({ radius: 1, tube: 0.25 })"),
    ("part(\"a\", box(1, 1, 1)\n  .cut(sphere(0.2))\n  .fillet(\"top\", 0.1))", "unknown_method", Some(3), "\"fillet\"", ".bevel(\"top\", 0.1))"),
    ("part(\"a\", box(1, 1, 1)\n  .bevel(\"all\", 0.1)\n  .bevel(\"top\", \"0.1\"))", "wrong_type", Some(3), "bevel() width", ".bevel(\"top\", 0.1))"),
    ("function bolt(r) {\n  return cylinder(r, 0.1)\n    .bevel(\"top\", r, { segmnts: 3 })\n}\nfunction pair() {\n  return bolt(1)\n}\npart(\"a\", pair())", "unknown_option", Some(3), "inside bolt(), called on line 6", ".bevel(\"top\", r, { segments: 3 })"),
    ("const bolt = (r) => cylinder(r, 0.1)\n\npart(\"a\", bolt())", "undefined_value", Some(1), "radius got undefined", "cylinder({ radius: 0.2, height: 0.5 })"),
    ("let s = box(1, 1, 1)\nfor (const i of range(3)) {\n  s = s\n    .cut(sphere(0.1))\n    .move([0, \"1\", 0])\n}\npart(\"a\", s)", "wrong_type", Some(5), "move() by[1]", ".move([0, 1, 0])"),
    ("part(\"a\", cube(1, 1, 1))", "unknown_name", Some(1), "\"cube\"", "part(\"a\", box(1, 1, 1))"),
    ("const steel = material(\"steel\")\npart(\"a\", box(1, 1, 1).paint(steal))", "unknown_name", Some(2), "\"steal\"", "part(\"a\", box(1, 1, 1).paint(steel))"),
    ("bevel(box(1, 1, 1))", "unknown_name", Some(1), "method of a shape", "shape.bevel(...)"),
    ("part(\"a\", cone(1, 1))", "unknown_name", Some(1), "\"cone\"", "cylinder({ radius: 0.2, height: 0.4, top: 0 })"),
    ("part(\"a\", box(1, 1, 1))\npart(\"a\", box(1, 1, 2))", "duplicate_name", Some(2), "made on line 1", "part(\"a_2\", ...)"),
    ("part(\"arm\", box(1, 1, 1))\npart(\"lid\", box(1, 1, 2), { parent: \"amr\" })", "unknown_part", Some(2), "arm, lid", "part(\"lid\", box(1, 1, 2), { parent: \"arm\" })"),
    ("part(\"arm\", box(1, 1, 1), { touches: \"amr\" })", "unknown_part", Some(1), "touches", "part(\"arm\", box(1, 1, 1), { touches: \"arm\" })"),
    ("part(\"a\", box(1, 1, 1), { parent: \"b\" })\npart(\"b\", box(1, 1, 1), { parent: \"a\" })", "parent_loop", Some(1), "a > b > a", "parent: null on one of them"),
    ("part(\"a b\", box(1, 1, 1))", "bad_name", Some(1), "letters, digits, _ and -", "part(\"a_b\", box(1, 1, 1))"),
    ("part(\"a\", box(1, 1, 1), { colider: \"box\" })", "unknown_option", Some(1), "collider", "part(\"a\", box(1, 1, 1), { collider: \"box\" })"),
    ("part(\"a\", box(1, 1, 1), { collider: \"bx\" })", "unknown_value", Some(1), "capsule, hull, hulls, none", "part(\"a\", box(1, 1, 1), { collider: \"box\" })"),
    ("part(\"a\", box(1, 1, 1), { mass: -2 })", "out_of_range", Some(1), "in kilograms, from 0.001 to 1000000", "part(\"body\", box(1, 1, 1))"),
    ("part(\"a\", box(1, 1, 1), { mass: 1 / 0 })", "out_of_range", Some(1), "mass is Infinity", "part(\"body\", box(1, 1, 1))"),
    ("part(\"a\", box(1, 1, 1), { mass: 0 / 0 })", "not_a_number", Some(1), "mass is NaN", "part(\"body\", box(1, 1, 1))"),
    ("part(\"a\", box(1, 1, 1), { mass: \"12\" })", "wrong_type", Some(1), "mass", "part(\"a\", box(1, 1, 1), { mass: 12 })"),
    ("part(\"a\", box(1, 1, 1), { weight: 12 })", "unknown_option", Some(1), "mass", "part(\"a\", box(1, 1, 1), { mass: 12 })"),
    ("part(\"a\", box(1, 1, 1), { kg: 12 })", "unknown_option", Some(1), "mass", "part(\"a\", box(1, 1, 1), { mass: 12 })"),
    ("part(\"a\", box(1, 1, 1), { density: 2700 })", "unknown_option", Some(1), "mass, in kilograms", "part(\"anvil\", shape, { mass: 60 })"),
    ("material(\"m\", { density: 2700 })", "unknown_option", Some(1), "mass, in kilograms", "part(\"anvil\", shape, { mass: 60 })"),
    ("part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\", mass: 3 }) })", "unknown_option", Some(1), "hinge() has no option \"mass\"", "part(\"anvil\", shape, { mass: 60 })"),
    ("part(\"a\", circle(1))", "wrong_type", Some(1), "not an outline", "extrude(outline, 0.1) gives an outline a height"),
    ("part(\"a\", extrude(sphere(1), 2))", "wrong_type", Some(1), "not a shape", "extrude(rect(0.4, 0.2), 0.1)"),
    ("part(\"a\", sphere)", "wrong_type", Some(1), "a function that was not called", "part(\"body\", box(1, 1, 1))"),
    ("const a = part(\"a\", box(1, 1, 1))\na.cut(sphere(1))", "part_is_finished", Some(2), "already a part", "part(\"a\", shape.cut(...))"),
    ("const a = part(\"a\", box(1, 1, 1))\npart(\"b\", sphere(1).on(a.top))", "unknown_method", Some(2), "a.at(\"top\")", "part(\"b\", sphere(1).on(a.at(\"top\")))"),
    ("const w = box(1, 1, 1).width", "unknown_method", Some(1), "measured after", "const width = 0.4"),
    ("part(\"a\", box(1, 1, 1).at(\"top\").move([0, 1, 0]))", "unknown_method", Some(1), "only a point and a direction", "shape.move(...).at(\"top\")"),
    ("part(\"a\", box(1, 1, 1).turn(45))", "wrong_type", Some(1), "not 45", "shape.turn(\"y\", 45)"),
    ("part(\"a\", box(1, 1, 1).turn(\"y\"))", "missing_argument", Some(1), "angle in degrees", "shape.turn(\"y\", 45)"),
    ("part(\"a\", box(1, 1, 1).turn(\"Y\", 45))", "wrong_type", Some(1), "\"Y\"", "part(\"a\", box(1, 1, 1).turn(\"y\", 45))"),
    ("part(\"a\", box(1, 1, 1).move([0, 1]))", "wrong_type", Some(1), "the list has 2 numbers", "shape.move([0, 0.1, 0])"),
    ("part(\"a\", box(1, 1, 1).scale(0))", "out_of_range", Some(1), "leaves nothing", "shape.scale(0.5)"),
    ("const b = box(1, 1, 1)\npart(\"a\", b.on(b, { align: \"top\" }))", "out_of_range", Some(2), "the top has no top edge", "\"back\""),
    ("const b = box(1, 1, 1)\npart(\"a\", b.on(b, { inset: 1 }))", "missing_argument", Some(2), "needs align", "{ align: [\"front\", \"left\"], inset: 0.05 }"),
    ("part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\", limits: [90, 0] }) })", "out_of_range", Some(1), "smaller number goes first", "limits: [0, 90]"),
    ("part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\", limits: [10, 90] }) })", "out_of_range", Some(1), "must include 0", "limits: [0, 90]"),
    ("part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\", limits: [-480, 480] }) })", "out_of_range", Some(1), "at most 360", "limits: [-180, 180]"),
    ("part(\"a\", box(1, 1, 1), { joint: \"hinge\" })", "wrong_type", Some(1), "a joint such as", "part(\"body\", box(1, 1, 1))"),
    ("part(\"a\", box(1, 1, 1), { material: \"steel\" })", "unknown_material", Some(1), "no material called \"steel\"", "const steel = material(\"steel\")"),
    ("material(\"m\", \"steal\")", "unknown_value", Some(1), "preset", "material(\"m\", \"steel\")"),
    ("material(\"m\", { gaze: \"out\" })", "unknown_option", Some(1), "where an eye looks, for the family \"eye\" only", "material(\"eye\", { iris: \"#4a7a9c\", shading: { family: \"eye\" } })"),
    ("material(\"m\", { iris: \"#4a7a9c\" })", "unknown_option", Some(1), "for the family \"eye\" only", "material(\"eye\", { iris: \"#4a7a9c\", shading: { family: \"eye\" } })"),
    ("material(\"m\", { shading: \"skin\" })", "wrong_type", Some(1), "an object such as", "material(\"m\", { shading: { family: \"skin\" } })"),
    ("material(\"m\", { shading: { weight: 1 } })", "missing_argument", Some(1), "\"clearcoat\"", "material(\"face\", \"skin\", { shading: { family: \"skin\", weight: 0.6 } })"),
    ("material(\"m\", { shading: { family: \"fabrik\" } })", "unknown_value", Some(1), "material() shading.family", "material(\"m\", { shading: { family: \"fabric\" } })"),
    ("material(\"m\", { shading: { family: \"skin\", wieght: 1 } })", "unknown_option", Some(1), "weight", "material(\"m\", { shading: { family: \"skin\", weight: 1 } })"),
    ("material(\"m\", { shading: { family: \"skin\", iris: 0.2 } })", "unknown_option", Some(1), "only for the family \"eye\"", "shading: { family: \"eye\", iris: 0.2 }"),
    ("material(\"m\", { shading: { family: \"clearcoat\", ior: 3 } })", "out_of_range", Some(1), "from 1 to 2.5", "material(\"face\", \"skin\", { shading: { family: \"skin\", weight: 0.6 } })"),
    ("material(\"m\", { shading: { family: \"standard\", coat: { ruffness: 0.1 } } })", "unknown_option", Some(1), "shading.coat has no option", "material(\"m\", { shading: { family: \"standard\", coat: { roughness: 0.1 } } })"),
    ("material(\"m\", { shading: { family: \"fabric\", sheen: { color: \"#ff8000\" } } })", "wrong_type", Some(1), "linear [red, green, blue]", "material(\"m\", { shading: { family: \"fabric\", sheen: { color: [1,0.216,0] } } })"),
    ("material(\"m\", { anisotropy: { strength: 0.8, rotation: 90 } })", "out_of_range", Some(1), "in radians", "material(\"m\", { anisotropy: { strength: 0.8, rotation: 1.5708 } })"),
    ("material(\"m\", { anisotropy: { map: \"brushed.png\" } })", "unknown_option", Some(1), "It takes strength, rotation", "material(\"plate\", \"steel\", { anisotropy: { strength: 0.8, rotation: 0 } })"),
    ("material(\"m\", { shading: { family: \"skin\" }, anisotropy: {} })", "unknown_option", Some(1), "not on skin", "Remove anisotropy, or use shading: { family: \"standard\" }."),
    ("material(\"m\", { color: \"8a5a2b\" })", "wrong_type", Some(1), "a color such as", "material(\"m\", { color: \"#8a5a2b\" })"),
    ("part(\"a\", box(1, 1, 1), { decals: [{ text: \"A\", sign: \"screw\", at: \"top\", size: 1 }] })", "unknown_option", Some(1), "has text and sign", "decals: [{ text: \"07\", at: \"front\", size: 0.1, color: \"#ffffff\" }]"),
    ("part(\"a\", box(1, 1, 1), { decals: { at: \"top\", size: 1 } })", "missing_argument", Some(1), "draws nothing", "decals: [{ text: \"07\", at: \"front\", size: 0.1, color: \"#ffffff\" }]"),
    ("part(\"a\", box(1, 1, 1), { decals: [{ text: \"A\", at: \"top\" }] })", "missing_argument", Some(1), "needs size", "decals: [{ text: \"07\", at: \"front\", size: 0.1, color: \"#ffffff\" }]"),
    ("part(\"a\", box(1, 1, 1), { decals: [{ text: \"5 €\", at: \"top\", size: 1 }] })", "bad_letter", Some(1), "\"€\"", "decals: [{ text: \"07\", at: \"front\", size: 0.1, color: \"#ffffff\" }]"),
    ("part(\"a\", box(1, 1, 1), { decals: [{ sign: \"vents\", at: \"top\", size: 1 }] })", "unknown_value", Some(1), "arrow", "part(\"a\", box(1, 1, 1), { decals: [{ sign: \"vent\", at: \"top\", size: 1 }] })"),
    ("part(\"a\", box(1, 1, 1), { decals: [{ sign: \"vent\", at: \"top\", sise: 1 }] })", "unknown_option", Some(1), "size", "part(\"a\", box(1, 1, 1), { decals: [{ sign: \"vent\", at: \"top\", size: 1 }] })"),
    ("part(\"body\", box(1, 1, 1))\nfinish({ detail: { bdy: 2 } })", "unknown_part", Some(2), "\"bdy\"", "finish({ detail: { body: 2 } })"),
    ("material(\"m\")\nmaterial(\"m\")", "duplicate_name", Some(2), "line 1", "material(\"m_2\", ...)"),
    ("part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\", limits: [0, 90] }) })\nclip(\"c\", { tracks: {\n  a: [[0, 0], [1, 100]] } })", "out_of_range", Some(3), "limits 0 to 90", "a: [[0, 0], [1, 90]] } })"),
    ("part(\"lid\", box(1, 1, 1))\nclip(\"c\", { tracks: { lidd: [[0, 0], [1, 1]] } })", "unknown_part", Some(2), "\"lidd\"", "clip(\"c\", { tracks: { lid: [[0, 0], [1, 1]] } })"),
    ("part(\"a\", box(1, 1, 1))\nclip(\"c\", { tracks: { a: [[0, 0], [1, 9]] } })", "no_joint", Some(2), "it has no joint", "{ time: 1, rotate: [0, 9, 0] }, or give the part a joint"),
    ("clip(\"c\", { seconds: 1, tracks: { a: [[0, 0], [2, 9]] } })", "out_of_range", Some(1), "key at 2 s", "seconds: 2"),
    ("clip(\"c\", { tracks: { a: [[1, 0], [0, 9]] } })", "out_of_range", Some(1), "order of time", "clip(\"open\", { seconds: 1, tracks: { lid: [[0, 0], [1, 90]] } })"),
    ("part(\"a\", box(1, 1, 1))\nclip(\"c\", { seconds: 1, tracks: { a: [{ time: 0, aim: [0, 1, 0] }] } })", "unknown_part", Some(2), "not a bone", "{ time: 0, rotate: [0, 45, 0] }"),
    ("clip(\"c\", { tracks: { a: [{ time: 0, rotate: [0, 1, 0], reach: [0, 1, 0] }] } })", "extra_argument", Some(1), "both rotate and reach", "Leave out reach"),
    ("clip(\"c\", { tracks: { a: [{ time: 0, aim: [0, 1, 0], pole: \"left\" }] } })", "missing_argument", Some(1), "needs reach", "{ time: 1, reach: [0.1, 1.2, -0.3], pole: \"right\" }"),
    ("box(1, 1, 1).bevel({ between: \"top\" }, 0.1)", "wrong_type", Some(1), "two surface names", "{ between: [\"top\", \"side\"] }"),
    ("box(1, 1, 1).bevel({ between: [\"top\", \"left\", \"right\"] }, 0.1)", "wrong_type", Some(1), "two surface names", "{ between: [\"top\", [\"left\", \"right\"]] }"),
    ("loft([[circle(1), 0], { outline: circle(1), at: 1, rotate: [9, 0, 0] }], { axis: \"z\" })", "extra_argument", Some(1), "rotate a section", "loft(sections).turn(\"x\", 90)"),
    ("scatter(box(1, 1, 1), [[0, 0, 0]], { seed: 0.5 })", "out_of_range", Some(1), "seed is 0.5", "scatter(box(1, 1, 1), [[0, 0, 0]], { seed: 1 })"),
    ("rig([{ name: \"hip\", head: [0, 0, 0], tail: [0, 1, 0] }, { name: \"b\", parent: \"hop\", tail: [0, 2, 0] }])", "unknown_part", Some(1), "not listed before it", "rig([{ name: \"hip\", head: [0, 0, 0], tail: [0, 1, 0] }, { name: \"b\", parent: \"hip\", tail: [0, 2, 0] }])"),
    ("budget({ triangles: 1 })\nbudget({ triangles: 2 })", "duplicate_name", Some(2), "line 1", ""),
    ("const s = params({ size: 5 })\npart(\"a\", box(s.sise, 1, 1))", "undefined_value", Some(2), "no parameter \"sise\"", "part(\"a\", box(s.size, 1, 1))"),
    ("params({ size: { value: 5, max: 2 } })", "param_out_of_range", Some(1), "default 5", "value: 2"),
    ("params({ size: { max: 2 } })", "missing_argument", Some(1), "needs a value", "params({ height: { value: 1.2, min: 0.5, max: 2, about: \"overall height\" } })"),
    ("box({ from: [0, 0, 0], to: [1, 0, 1] })", "out_of_range", Some(1), "same y", "box({ from: [-0.2, 0, -0.1], to: [0.2, 0.3, 0.1] })"),
    ("box({ from: [0, 0, 0] })", "missing_argument", Some(1), "needs to", "box({ from: [-0.2, 0, -0.1], to: [0.2, 0.3, 0.1] })"),
    ("extrude([[0, 0], edge(\"top\", [1, 0]), [0, 1]], 1)", "bad_name", Some(1), "already use", "edge(\"top_face\", [0.1, 0.2])"),
    ("random()", "missing_argument", Some(1), "needs a seed", "const r = random(7); r.between(0.9, 1.1)"),
    ("vec.ad([0, 0, 0], [0, 0, 0])", "unknown_method", Some(1), "vec.ad", "vec.add([0, 0, 0], [0, 0, 0])"),
    ("range(0, 1, 0)", "out_of_range", Some(1), "endless", "range(4) or range(1, 5) or range(0, 1, 0.25)"),
    ("const hinge = part(\"a\", box(1, 1, 1), { joint: hinge({ axis: \"y\", at: \"top\" }) })", "name_hides_function", Some(1), "hides the function hinge()", "Rename yours, such as hingePart."),
    ("part(\"a\", b)\nconst b = box(1, 1, 1)", "used_too_early", Some(1), "\"b\"", "Move `const b = ...` above this line."),
    ("const b = box(1, 1, 1)\nb = b.move([0, 1, 0])", "constant_changed", Some(2), "const", "let b = ... where it is made, or a new const here"),
    ("const x = {}\npart(\"a\", box(x.y.z, 1, 1))", "undefined_value", Some(2), "no \"z\"", "Check the spelling of the name before the dot, and that its function returns a value."),
    ("const f = () => f()\nf()", "endless_recursion", Some(1), "calling itself", "Stop at a depth: if (depth > 4) return shape"),
    ("Math.random()", "no_random", Some(1), "different model", "const r = random(7); r.between(0, 1)"),
    ("new Date()", "no_clock", Some(1), "no clock", "Remove the date, or pass a value with params()."),
    ("throw new Error(\"no legs\")", "recipe_error", Some(1), "no legs", ""),
    ("const a = 1\nfor (const i of [1, 2]) { a }\nwhile (true) {\n  a\n}", "too_many_steps", Some(3), "block on line 3", "Work out once, before the loop, what stays the same, check each loop's end, or repeat a finished shape with .row(), .ring(), .grid() or scatter()."),
    ("for (let i = 0; i < 9000; i++) box(1, 1, 1 + i / 1000)", "too_many_nodes", Some(1), "more than 5000", "rivet.row(20, [0.1, 0, 0])"),
    ("for (let i = 0; i < 600; i++) part(\"p\" + i, box(1, 1, 1))", "too_many_parts", Some(1), "at most 512", "part(\"rivets\", rivet.row(8, [0.1, 0, 0]))"),
    ("const q = [\"x\"]\nfor (let i = 0; i < 40; i++) { q.push(...q) }", "too_much_memory", Some(2), "too long", "Check for a list that grows without end, or repeat shapes with .row(), .ring() or .grid()."),
    ("part(\"a\", box(1,\n  2, [3, 4)\npart(\"b\", box(1, 1, 1))", "syntax", Some(2), "2, [3, 4)", "Look for a missing comma, quote or bracket just before that point."),
    ("const n = 1\npart(\"a\", box(1, 1, 1)", "syntax", Some(2), "The \"(\" on line 2 is never closed", "Add the missing \")\"."),
    ("const a = 1", "no_parts", None, "no parts", "part(\"body\", box(1, 1, 1))"),
];
#[test]
fn mistakes_are_explained_on_their_own_line() {
    let mut wrong = vec![];
    for &(source, code, line, words, fix) in FAULTS {
        let f = bad(source);
        if f.code != code || f.line != line || !f.message.contains(words) || f.fix != fix {
            wrong.push(format!("{source}\n  {f:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
#[test]
fn unused_results_and_jumping_loops_are_noted() {
    let r = ok("const b = box(1, 1, 1)\nb.move([0, 1, 0])\nsphere(1)\npart(\"a\", b, { joint: spin({ axis: \"y\" }) })\nclip(\"c\", { loop: true, tracks: { a: [[0, 0], [1, 90]] } })\nconsole.log(\"built\", b)");
    let said: Vec<_> = r.notes.iter().map(|n| (n.code.as_str(), n.message.split(':').next().unwrap())).collect();
    assert_eq!(said, [("clip_jumps", "Line 5"), ("unused_shape", "Line 2"), ("unused_shape", "Line 3")]);
    assert_eq!(r.doc.nodes.len(), 1, "unused shapes are not built");
    let looped = ok("const b = box(1, 1, 1)\nfor (const i of range(5)) b.move([i + 1, 0, 0])\npart(\"a\", b)");
    assert_eq!(looped.notes.len(), 1, "{:?}", looped.notes);
    assert_eq!(r.logs, ["built {\"is\":\"shape\"}"]);
}
#[test]
fn equal_shapes_share_one_node_and_runs_repeat_exactly() {
    let text = "const r = random(\"seed\")\nconst bolt = () => cylinder(0.1, 0.2).bevel(\"top\", 0.01)\npart(\"a\", [bolt(), bolt().move([r.between(1, 2), r.whole(1, 6), r.pick([1, 2])]), bolt()])";
    let doc = ok(text).doc;
    assert_eq!(doc.nodes.len(), 4);
    assert_eq!(doc.nodes[0].line, Some(2));
    assert_eq!(serde_json::to_string(&doc).unwrap(), serde_json::to_string(&ok(text).doc).unwrap());
}
#[test]
fn random_numbers_are_even_and_in_range() {
    let logs = ok("const r = random(3)\nconst n = range(6000).map(() => r.whole(1, 6))\nconsole.log(range(1, 7).map((k) => n.filter((x) => x === k).length))\nconst f = range(4000).map(() => r.between(-1, 1))\nconsole.log([Math.min(...f), Math.max(...f)])\npart(\"a\", box(1, 1, 1))").logs;
    let counts: Vec<f64> = serde_json::from_str(&logs[0]).unwrap();
    assert!(counts.iter().sum::<f64>() == 6000. && counts.iter().all(|c| (850. ..1150.).contains(c)), "{counts:?}");
    let [low, high]: [f64; 2] = serde_json::from_str(&logs[1]).unwrap();
    assert!((-1. ..-0.99).contains(&low) && (0.99..1.).contains(&high));
}
#[test]
fn a_recipe_states_its_levels_as_numbers_or_as_an_error() {
    let of = |levels: &str| ok(&format!("part(\"a\", box(1, 1, 1))\nfinish({{ levels: {levels} }})")).doc.finish["levels"].clone();
    assert_eq!(of("[2000, { triangles: 300, error: mm(5) }]"), json!([{"triangles": 2000}, {"triangles": 300, "error": 0.005}]));
    assert_eq!(of("500"), json!([{"triangles": 500}]));
    for wrong in ["[{ triangle: 300 }]", "[{}]", "[2]", "[\"half\"]"] {
        let e = bad(&format!("part(\"a\", box(1, 1, 1))\nfinish({{ levels: {wrong} }})"));
        assert!(e.line == Some(2) && !e.fix.is_empty(), "{e:?}");
    }
}
#[test]
fn helpers() {
    let logs = ok("console.log([mm(5), cm(5), deg(Math.PI), range(4), range(1, 3), range(0, 1, 0.25), polar(2, 90, 1), polar(1, 0)])\nconsole.log([vec.add([1,2,3],[1,1,1]), vec.sub([1,2,3],[1,1,1]), vec.scale([1,2,3], 2), vec.mix([0,0,0],[2,2,2],0.5), vec.dot([1,2,3],[1,1,1]), vec.cross([1,0,0],[0,1,0]), vec.length([3,4,0]), vec.distance([0,0,0],[3,4,0]), vec.unit([0,3,4])])\npart(\"a\", box(1, 1, 1))").logs;
    let read = |i: usize| serde_json::from_str::<Value>(&logs[i]).unwrap();
    assert_eq!(read(0), json!([0.005, 0.05, 180, [0, 1, 2, 3], [1, 2], [0, 0.25, 0.5, 0.75], [2, 1, 0], [0, 0, -1]]));
    assert_eq!(read(1), json!([[2, 3, 4], [0, 1, 2], [2, 4, 6], [1, 1, 1], 6, [0, 0, 1], 5, 5, [0, 0.6, 0.8]]));
}
#[test]
fn own_names_may_hide_ours_and_types_are_ignored() {
    let doc = ok("const line: number = 2\nlet body = box(line, 1, 1)\nfunction range(n: number) { return n }\npart(\"a\", body.move([range(1), 0, 0]))").doc;
    assert_eq!(doc.nodes.len(), 2);
}

#[test]
fn examples_run_at_the_ends_of_every_parameter() {
    for Example { name, source: text } in EXAMPLES {
        let r = ok(text);
        assert!(r.notes.is_empty(), "{name}: {:?}", r.notes);
        assert!(!r.doc.parts.is_empty() && r.doc.budget.triangles.is_some(), "{name}");
        for (key, p) in &r.doc.params {
            for v in [p.min, p.max].into_iter().flatten() {
                let v = if v.fract() == 0. { json!(v as i64) } else { json!(v) };
                program(text, json!({ key: v }).as_object().unwrap()).unwrap_or_else(|f| panic!("{name} {key}={v}: {f:?}"));
            }
        }
    }
}
/// Builds the solids too, and fails on anything the checks would tell an agent.
fn sound(what: &str, doc: &Doc, tidy: bool, cache: &mut crate::kernel::eval::Cache) -> Vec<String> {
    let (model, _) = match crate::kernel::eval::evaluate(doc, cache) {
        Ok(m) => m,
        Err(f) => return vec![format!("{what}: line {:?} {}: {}", f.line, f.code, f.message)],
    };
    let least = if tidy { crate::kernel::check::Level::Warning } else { crate::kernel::check::Level::Problem };
    let found = crate::kernel::check::check(&model, doc).findings;
    found.into_iter().filter(|f| f.level <= least).map(|f| format!("{what}: {}: {}", f.code, f.message)).collect()
}
#[test]
fn examples_build_clean_and_keep_building_when_parameters_change() {
    // One cache for each recipe, as when an agent changes a parameter.
    let faults = |Example { name, source }: &Example| {
        let mut cache = Default::default();
        let doc = ok(source).doc;
        let mut wrong = sound(name, &doc, true, &mut cache);
        for (key, p) in &doc.params {
            for v in [p.min, p.max].into_iter().flatten() {
                let v = if v.fract() == 0. { json!(v as i64) } else { json!(v) };
                let doc = program(source, json!({ key: v }).as_object().unwrap()).unwrap().doc;
                wrong.extend(sound(&format!("{name} {key}={v}"), &doc, false, &mut cache));
            }
        }
        wrong
    };
    let mut wrong: Vec<String> = std::thread::scope(|s| {
        let running: Vec<_> = EXAMPLES.iter().map(|e| s.spawn(move || faults(e))).collect();
        running.into_iter().flat_map(|r| r.join().unwrap()).collect()
    });
    let example = API.split("```js\n").nth(1).unwrap().split("```").next().unwrap();
    wrong.extend(sound("API.md", &ok(example).doc, true, &mut Default::default()));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
#[test]
fn the_reference_names_everything_and_its_example_runs() {
    let functions = "params part hinge slider spin screw ball clip rig budget material finish box wedge cylinder tube sphere capsule torus extrude revolve sweep loft mesh union hull blend ellipsoid limb rock rect circle ellipse ngon star slot gear polygon outline arc curve edge line spline helix mm cm deg range polar random vec assembly use";
    let methods = "offset round move turn scale add cut intersect slice bevel shell bend twist taper subdivide displace reduce mirror row ring grid paint name mark on under against beside at facing";
    for name in functions.split(' ').chain(methods.split(' ')) {
        assert!(API.contains(&format!("{name}(")) || API.contains(&format!("`{name}`")), "{name} is missing");
    }
    assert!(API.len() < 11_400, "{} bytes", API.len());
    let example = API.split("```js\n").nth(1).unwrap().split("```").next().unwrap();
    assert!(ok(example).notes.is_empty());
}

/// A coat of several colours: the region takes one, the rest keeps its own.
#[test]
fn paint_takes_a_region_and_leaves_the_shape_as_it_was() {
    let built = |paint: &str| {
        let text = format!("const a = material(\"a\")\nconst b = material(\"b\")\npart(\"p\", blend([sphere(0.2), sphere(0.12).at([0, 0.24, 0])], 0.06).paint(a){paint})");
        crate::kernel::eval::evaluate(&ok(&text).doc, &mut Default::default()).unwrap().0.parts.remove(0).solid
    };
    let (plain, coat) = (built(""), built(".paint(b, ellipsoid(0.24, 0.3, 0.2).at([0, 0, -0.16]))"));
    let area = |s: &crate::kernel::solid::Solid, m: u32| {
        let of = |t: usize| { let [a, b, c] = s.corners(t); (b - a).cross(c - a).length() * 0.5 };
        (0..s.triangles.len()).filter(|&t| s.surfaces[s.owner[t] as usize].material == Some(m)).map(of).sum::<f64>()
    };
    let (all, rest, patch) = (area(&plain, 0), area(&coat, 0), area(&coat, 1));
    assert!(patch > all * 0.05 && patch < all * 0.3, "{patch} of {all}");
    assert!((rest + patch - all).abs() < all * 1e-6, "nothing is left inside: {} and {all}", rest + patch);
    assert!((plain.volume() - coat.volume()).abs() < plain.volume() * 1e-6);
}

/// What the checks say about a recipe, by code.
fn told(source: &str, code: &str) -> Vec<crate::kernel::check::Finding> {
    let doc = ok(source).doc;
    let (model, _) = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap();
    crate::kernel::check::check(&model, &doc).findings.into_iter().filter(|f| f.code == code).collect()
}
#[test]
fn a_socket_for_a_hand_means_that_a_model_need_not_stand() {
    let hung = |sockets: &str, more: &str| told(&format!("part(\"p\", box(1, 1, 1).at([0, 4, 0]), {{ sockets: {{ grip: {{ at: \"top\"{sockets} }} }} }}){more}"), "off_ground").len();
    assert_eq!(hung("", ""), 1);
    assert_eq!(hung(", accepts: [\"lamp\"]", ""), 1);
    assert_eq!(hung(", accepts: [\"hand\"]", ""), 0);
    assert_eq!(hung("", "\nbudget({ held: true })"), 0);
    // A lantern has a handle and still stands.
    assert_eq!(hung(", accepts: [\"hand\"]", "\nbudget({ held: false })"), 1);
}
#[test]
fn a_model_with_too_many_pieces_to_place_is_told_on_the_line_that_makes_them() {
    let wheels = |colors: usize, joint: &str| {
        let bands: Vec<String> = (0..colors).map(|i| format!("box(0.1, 0.1, 0.1).at([0, {i} * 0.1 + 0.05, 0]).paint(paints[{i}])")).collect();
        format!("const paints = range(9).map((i) => material(`m${{i}}`, {{ color: \"#808080\" }})); part(\"body\", box(9, 0.1, 1).at([0, 0.05, 2]), {{ material: paints[8] }})\nfor (const i of range(6)) {{\n  part(`wheel_${{i}}`, union({}).move([i, 0, 0]){joint})\n}}", bands.join(", "))
    };
    let spin = ", { joint: spin({ axis: \"x\" }) }";
    // 6 x 5 and the body are 31.
    assert!(told(&wheels(5, spin), "too_many_pieces").is_empty());
    let f = told(&wheels(7, spin), "too_many_pieces");
    assert_eq!(f.len(), 1);
    assert!(f[0].message.starts_with("Line 3: `wheel_0`") && f[0].message.contains("42 of the model's 43 pieces"), "{}", f[0].message);
    assert_eq!(f[0].fix, "Paint each with 5 instead of 7 materials here.");
    // Parts that do not move are joined, and so is a model without joints.
    assert!(told(&wheels(7, ""), "too_many_pieces").is_empty());
}

/// The bounds of the only part, once built.
fn built(text: &str) -> crate::kernel::model::Model {
    crate::kernel::eval::evaluate(&ok(text).doc, &mut Default::default()).unwrap_or_else(|e| panic!("{text}\n  {e:?}")).0
}
#[test]
fn a_loft_runs_along_any_axis_like_an_extrusion() {
    let outline = "polygon([[0, 0], [0.3, 0], [0, 0.1]])";
    for axis in ["x", "y", "z"] {
        let size = |shape: String| {
            let m = built(&format!("part(\"a\", {shape})"));
            assert!(m.parts[0].solid.volume() > 0. && m.parts[0].solid.closure().is_closed());
            let b = m.bounds().unwrap();
            let top = m.parts[0].solid.surfaces.iter().position(|s| s.name == "top").unwrap() as u32;
            let t = m.parts[0].solid.owner.iter().position(|o| *o == top).unwrap();
            (b.min, b.max, m.parts[0].solid.normal(t))
        };
        let a = size(format!("loft([[{outline}, -1], [{outline}, 1]], {{ axis: \"{axis}\" }})"));
        let b = size(format!("extrude({outline}, 2, {{ axis: \"{axis}\" }})"));
        assert!(a.0.distance(b.0) < 1e-9 && a.1.distance(b.1) < 1e-9 && a.2.distance(b.2) < 1e-9, "{axis}: {a:?} {b:?}");
    }
    // A section's place stays a place in the model.
    let m = built("part(\"a\", loft([[circle(0.1), 0], [circle(0.1), [0.5, 0, 2]]], { axis: \"z\" }))");
    assert!(m.bounds().unwrap().max.distance(glam::DVec3::new(0.6, 0.1, 2.)) < 1e-3, "{:?}", m.bounds());
}
#[test]
fn thousands_of_scattered_copies_cost_a_few_nodes_and_repeat_exactly() {
    let text = |more: &str| format!(
        "const oak = material(\"oak\")\nconst tile = box(0.1, 0.01, 0.1)\nconst places = range(100).flatMap((x) => range(80).map((z) => [x * 0.2, 0, z * 0.2]))\npart(\"a\", scatter([tile, tile.scale(1.2), tile.paint(oak)], places, {{ {more} }}))"
    );
    let doc = ok(&text("seed: 4, turn: [2, 10, 2], shift: [0.01, 0, 0.01], scale: 0.1")).doc;
    assert!(doc.nodes.len() < 10, "{}", doc.nodes.len());
    assert_eq!(doc, ok(&text("seed: 4, turn: [2, 10, 2], shift: [0.01, 0, 0.01], scale: 0.1")).doc);
    assert_ne!(doc, ok(&text("seed: 5, turn: [2, 10, 2], shift: [0.01, 0, 0.01], scale: 0.1")).doc);
    let places = |doc: &Doc| -> usize {
        doc.nodes.iter().map(|n| if let Op::Array { layout: crate::kernel::doc::Layout::Places { places }, .. } = &n.op { places.len() } else { 0 }).sum()
    };
    assert_eq!(places(&doc), 8000);
    let m = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    assert_eq!(m.parts[0].solid.triangles.len(), 8000 * 12);
    // Without wobble each copy is where it was asked for.
    let m = built("part(\"a\", scatter(box(0.2, 0.1, 0.4), [[1, 0, 0], { at: [3, 0, 0], turn: 90, scale: 2 }]))");
    let b = m.bounds().unwrap();
    assert!(b.min.distance(glam::DVec3::new(0.9, -0.1, -0.2)) < 1e-9 && b.max.distance(glam::DVec3::new(3.4, 0.1, 0.2)) < 1e-9, "{b:?}");
}

#[test]
fn a_screw_and_a_ball_say_what_they_need() {
    let r = ok("const neck = part(\"neck\", cylinder(0.1, 0.4))\npart(\"cap\", cylinder(0.12, 0.1).on(neck), { joint: screw({ axis: \"y\", at: neck.at(\"top\"), pitch: 0.004, limits: [0, 1800] }) })\npart(\"pad\", box(1, 0.1, 1).at([0, 2, 0]), { parent: neck, joint: ball({ at: [0, 2, 0], lean: 6 }) })\nclip(\"rock\", { tracks: { pad: [[0, 0], [1, -6], [2, 6]], cap: [[0, 0], [2, 1800]] } })");
    let joint = |i: usize| serde_json::to_value(r.doc.parts[i].joint.as_ref().unwrap()).unwrap();
    assert_eq!((&joint(1)["kind"], &joint(1)["pitch"], &joint(1)["limits"]), (&json!("screw"), &json!(0.004), &json!([0., 1800.])));
    assert_eq!(joint(2)["limits"], json!([-6., 6.]));
    let e = |joint: &str, clip: &str| run(&format!("part(\"a\", box(1, 1, 1), {{ joint: {joint} }})\n{clip}"), &Map::new()).unwrap_err();
    assert_eq!(e("screw({ axis: \"y\", limits: [0, 720] })", "").code, "missing_argument");
    assert_eq!(e("screw({ axis: \"y\", pitch: 0, limits: [0, 720] })", "").code, "out_of_range");
    let past = e("ball({ at: \"bottom\", lean: 6 })", "clip(\"c\", { tracks: { a: [[0, 0], [1, -8]] } })");
    assert!(past.code == "out_of_range" && past.message.contains("limits -6 to 6"), "{past}");
}
#[test]
fn a_cut_takes_several_tools_like_add() {
    let cut = |args: &str| serde_json::to_value(&ok(&format!("const a = box(1, 1, 1)\nconst b = sphere(0.2)\nconst c = sphere(0.3)\npart(\"p\", a.cut({args}))")).doc.nodes.last().unwrap().op).unwrap();
    for args in ["b, c", "[b, c]"] {
        assert_eq!(cut(args)["tools"], json!([1, 2]), "{args}");
    }
    for args in ["b, c, \"bore\"", "b, c, { label: \"bore\" }", "[b, c], \"bore\"", "{ tools: [b, c], label: \"bore\" }"] {
        let made = cut(args);
        assert_eq!((&made["tools"], &made["label"]), (&json!([1, 2]), &json!("bore")), "{args}");
    }
    assert_eq!(run("part(\"p\", box(1, 1, 1).cut(\"bore\"))", &Map::new()).unwrap_err().code, "wrong_type");
}
