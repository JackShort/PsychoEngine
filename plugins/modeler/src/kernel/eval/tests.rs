use super::*;
use glam::DVec3;
use serde_json::{Value, json};

pub fn read(v: Value) -> Doc {
    serde_json::from_value(v).unwrap()
}
pub(super) fn model(v: Value) -> Model {
    evaluate(&read(v), &mut Cache::default()).unwrap_or_else(|e| panic!("{e:?}")).0
}
#[track_caller]
pub(super) fn fault(v: Value) -> Box<Fault> {
    evaluate(&read(v), &mut Cache::default()).expect_err("this document should not build")
}
#[track_caller]
pub(super) fn near(a: DVec3, b: [f64; 3]) {
    assert!(a.distance(b.into()) < 1e-9, "{a} is not {b:?}");
}
fn digests(m: &Model) -> BTreeMap<&str, &str> {
    m.parts.iter().map(|p| (p.name.as_str(), p.digest.as_str())).collect()
}
/// A post on a base, and a lid hinged at the top of the post.
pub(super) fn stand() -> Value {
    json!({"version":1,"budget":{},"materials":[{"name":"wood"},{"name":"steel"}],
        "nodes":[
            {"op":"box","size":[1.,0.2,1.],"line":1},
            {"op":"box","size":[0.2,1.,0.2],"line":2},
            {"op":"place","of":1,"from":{"at":"bottom"},"to":{"of":0,"at":"top"},"line":3},
            {"op":"box","size":[0.6,0.1,0.6],"line":4},
            {"op":"place","of":3,"from":{"at":"bottom"},"to":{"of":2,"at":"top"},"line":5}],
        "parts":[
            {"name":"lid","node":4,"parent":"post","material":1,
                "joint":{"kind":"hinge","axis":[2.,0.,0.],"pivot":{"of":4,"at":"back"},"limits":[0.,90.]},
                "sockets":[{"name":"cup","anchor":{"at":"top"},"accepts":["cup"]}]},
            {"name":"base","node":0,"material":0},
            {"name":"post","node":2,"parent":"base"}]})
}
pub(super) fn edit(mut v: Value, path: &str, to: Value) -> Value {
    *v.pointer_mut(path).unwrap_or_else(|| panic!("{path}")) = to;
    v
}

#[test]
fn parts_come_out_in_part_space_with_parents_first() {
    let m = model(stand());
    assert_eq!(m.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["base", "post", "lid"]);
    assert_eq!(m.parts.iter().map(|p| p.parent).collect::<Vec<_>>(), [None, Some(0), Some(1)]);
    // The post takes its parent's material and the lid keeps its own.
    assert_eq!(m.parts.iter().map(|p| p.material).collect::<Vec<_>>(), [Some(0), Some(0), Some(1)]);
    let lid = &m.parts[2];
    near(lid.origin, [0., 1.15, 0.3]);
    let b = lid.solid.bounds().unwrap();
    near(b.min, [-0.3, -0.05, -0.6]);
    near(b.max, [0.3, 0.05, 0.]);
    let joint = lid.joint.as_ref().unwrap();
    assert_eq!(joint.axis, DVec3::X);
    assert_eq!(joint.limits, Some([0., std::f64::consts::FRAC_PI_2]));
    // A socket with no shape of its own is on the part, in part space.
    near(lid.sockets[0].frame.translation, [0., 0.05, -0.3]);
    assert_eq!(lid.sockets[0].frame.matrix3, glam::DMat3::IDENTITY);
    let whole = m.bounds().unwrap();
    near(whole.min, [-0.5, -0.1, -0.5]);
    near(whole.max, [0.5, 1.2, 0.5]);
    // Turned a quarter about its back edge, the lid stands up.
    let up = m.world(&[("lid".to_owned(), std::f64::consts::FRAC_PI_2)].into());
    near(up[2].transform_point3(DVec3::new(0., 0., -0.6)), [0., 1.75, 0.3]);
}

#[test]
fn children_follow_a_posed_parent() {
    let mut doc = stand();
    doc["nodes"].as_array_mut().unwrap().extend([
        json!({"op":"box","size":[0.1,0.1,0.1]}),
        json!({"op":"place","of":5,"from":{"at":"bottom"},"to":{"of":4,"at":"front"},"face":true}),
    ]);
    doc["parts"].as_array_mut().unwrap().push(json!({"name":"handle","node":6,"parent":"lid",
        "joint":{"kind":"spin","axis":[0.,0.,1.],"pivot":{"at":"center"}}}));
    let m = model(doc);
    let i = m.find("handle").unwrap();
    near(m.world(&BTreeMap::new())[i].translation, [0., 1.15, -0.35]);
    let up = m.world(&[("lid".to_owned(), std::f64::consts::FRAC_PI_2)].into());
    near(up[i].translation, [0., 1.8, 0.3]);
}

#[test]
fn digests_change_only_with_the_part_itself() {
    let base = model(stand());
    let before = digests(&base);
    let changed = |v: Value| {
        let m = model(v);
        let after = digests(&m);
        before.iter().filter(|(k, d)| after[*k] != **d).map(|(k, _)| k.to_string()).collect::<Vec<_>>()
    };
    assert!(changed(stand()).is_empty());
    // Lines, unused operations, part order and new parents do not matter.
    assert!(changed(edit(stand(), "/nodes/0/line", json!(90))).is_empty());
    let mut more = stand();
    more["nodes"].as_array_mut().unwrap().push(json!({"op":"sphere","radius":9.}));
    more["parts"].as_array_mut().unwrap().reverse();
    assert!(changed(more).is_empty());
    assert!(changed(edit(stand(), "/materials", json!([{"name":"wood"},{"name":"steel"},{"name":"new"}]))).is_empty());
    // A wider base moves nothing that stands on it.
    assert_eq!(changed(edit(stand(), "/nodes/0/size/0", json!(2.))), ["base"]);
    // A lower post carries the lid with it.
    assert_eq!(changed(edit(stand(), "/nodes/1/size/1", json!(0.9))), ["lid", "post"]);
    assert_eq!(changed(edit(stand(), "/materials/1", json!({"name":"steel","settings":{"rough":0.2}}))), ["lid"]);
    assert_eq!(changed(edit(stand(), "/materials/0", json!({"name":"oak"}))), ["base", "post"]);
    for (path, to) in [
        ("/parts/0/joint/limits/1", json!(80.)),
        ("/parts/0/joint/axis", json!([0., 1., 0.])),
        ("/parts/0/joint/kind", json!("spin")),
        ("/parts/0/joint/pivot/at", json!("front")),
        ("/parts/0/sockets/0/anchor/at", json!("bottom")),
        ("/parts/0/sockets/0/accepts/0", json!("plate")),
    ] {
        assert_eq!(changed(edit(stand(), path, to)), ["lid"], "{path}");
    }
    let mut hull = stand();
    hull["parts"][0]["colliders"] = json!([{"kind":"hull"}]);
    assert_eq!(changed(hull), ["lid"]);
}

#[test]
fn moving_a_parent_keeps_the_digest_of_a_jointed_child() {
    let doc = |x: f64| {
        json!({"version":1,"budget":{},"nodes":[
            {"op":"box","size":[1.,1.,1.]},{"op":"transform","of":0,"moveBy":[x,0.,0.]},{"op":"box","size":[0.1,0.1,0.1]}],
            "parts":[{"name":"parent","node":1,"joint":{"kind":"spin","axis":[0.,1.,0.],"pivot":{"at":"center"}}},
                {"name":"child","node":2,"parent":"parent","joint":{"kind":"spin","axis":[0.,1.,0.],"pivot":{"at":"center"}}},
                {"name":"fixed","node":2,"parent":"child"}]})
    };
    let (a, b) = (model(doc(0.)), model(doc(3.)));
    assert_ne!(a.parts[0].digest, b.parts[0].digest);
    assert_eq!(a.parts[1].digest, b.parts[1].digest);
    assert_eq!(a.parts[2].digest, b.parts[2].digest);
    near(b.parts[1].origin, [-3., 0., 0.]);
    near(b.parts[2].origin, [0., 0., 0.]);
}

#[test]
fn only_changed_nodes_are_rebuilt() {
    let mut cache = Cache::default();
    let mut run = |v: Value| {
        let (m, s) = evaluate(&read(v), &mut cache).unwrap();
        assert_eq!(s.nodes, s.built + s.reused);
        (m, s.built, s.reused)
    };
    let (first, built, reused) = run(stand());
    assert_eq!((built, reused), (5, 0));
    let (again, built, reused) = run(edit(stand(), "/nodes/3/line", json!(40)));
    assert_eq!((built, reused), (0, 5));
    assert!(first.parts.iter().zip(&again.parts).all(|(a, b)| Arc::ptr_eq(&a.solid, &b.solid)));
    // The lid's box, and its place on the post.
    assert_eq!(run(edit(stand(), "/nodes/3/size/0", json!(0.7))).1, 2);
    // Undo costs nothing.
    assert_eq!(run(stand()).1, 0);
    // Moving a node to another index costs nothing. Two equal nodes cost one.
    let twin = json!({"version":1,"budget":{},"nodes":[
        {"op":"box","size":[9.,9.,9.]},{"op":"box","size":[0.2,1.,0.2]},{"op":"box","size":[3.,3.,3.]},{"op":"box","size":[3.,3.,3.]}],
        "parts":[{"name":"a","node":1},{"name":"b","node":2},{"name":"c","node":3}]});
    let (_, built, reused) = run(twin);
    assert_eq!((built, reused), (1, 2));
}

#[test]
fn a_bevel_that_shrank_to_fit_is_measured_every_time() {
    let plate = |fit: Value| {
        json!({"version":1,"budget":{},"nodes":[{"op":"box","size":[1.,0.1,1.]},
            {"op":"bevel","of":0,"edges":"all","width":0.08,"fit":fit,"line":7},{"op":"transform","of":1,"moveBy":[0.,1.,0.]}],
            "parts":[{"name":"plate","node":2}]})
    };
    let mut cache = Cache::default();
    assert_eq!(evaluate(&read(plate(Value::Null)), &mut cache).unwrap_err().code, "bevel_too_wide");
    for _ in 0..2 {
        let doc = read(plate(json!(0.5)));
        evaluate(&doc, &mut cache).unwrap();
        let told = narrowed(&doc, &cache);
        assert_eq!(told.len(), 1);
        assert!(told[0].starts_with("Line 7: `plate` 0.0") && told[0].ends_with("instead of 0.08 m"), "{}", told[0]);
        assert!(notes(&doc, &cache).is_empty(), "The recipe agreed to it.");
    }
    let roomy = read(edit(plate(json!(0.5)), "/nodes/1/width", json!(0.02)));
    evaluate(&roomy, &mut cache).unwrap();
    assert!(narrowed(&roomy, &cache).is_empty());
}

#[test]
fn a_wall_that_is_only_nearly_even_says_so() {
    // A ball cut out of a corner leaves an inside whose moved faces miss.
    let doc = json!({ "version": 1, "nodes": [
        { "op": "box", "size": [0.8, 0.6, 0.8] },
        { "op": "sphere", "radius": 0.3 },
        { "op": "transform", "of": 1, "moveBy": [0.4, 0.3, 0.4] },
        { "op": "cut", "from": 0, "tools": [2] },
        { "op": "shell", "of": 3, "wall": 0.08, "line": 7 },
    ], "parts": [{ "name": "bowl", "node": 4 }] });
    let doc: Doc = serde_json::from_value(doc).unwrap();
    let mut cache = Cache::default();
    // Told again when the shape comes out of the cache.
    for _ in 0..2 {
        evaluate(&doc, &mut cache).unwrap();
        let [note] = &notes(&doc, &cache)[..] else { panic!("{:?}", notes(&doc, &cache)) };
        assert_eq!((note.code.as_str(), &note.parts[..]), ("shell_rounded", &["bowl".to_owned()][..]));
        assert!(note.message.starts_with("Line 7: In `bowl`:") && note.message.contains("even to"), "{}", note.message);
    }
}
#[test]
fn the_cache_stays_within_its_limit_and_results_do_not_depend_on_it() {
    let round = |r: f64| {
        json!({"version":1,"budget":{},"nodes":[{"op":"cylinder","radius":r,"height":1.,"segments":256}],
            "parts":[{"name":"a","node":0}]})
    };
    let mut small = Cache::with_limit(100_000);
    for i in 1..40 {
        let (m, _) = evaluate(&read(round(f64::from(i) * 0.1)), &mut small).unwrap();
        assert!(small.bytes() <= 100_000, "{}", small.bytes());
        assert_eq!(m.parts[0].digest, model(round(f64::from(i) * 0.1)).parts[0].digest);
    }
    assert!(!small.is_empty());
    let mut none = Cache::with_limit(0);
    evaluate(&read(stand()), &mut none).unwrap();
    assert_eq!((none.len(), none.bytes()), (0, 0));
}

#[test]
fn threads_do_not_change_the_result() {
    let nodes: Vec<Value> = (0..40)
        .flat_map(|i| {
            let a = json!({"op":"cylinder","radius":0.1 + 0.01 * f64::from(i),"height":1.,"segments":24});
            [a, json!({"op":"twist","of":2 * i,"axis":"y","angle":30 + i})]
        })
        .collect();
    let parts: Vec<Value> = (0..40).map(|i| json!({"name":format!("p{i}"),"node":2 * i + 1})).collect();
    let doc = json!({"version":1,"budget":{},"nodes":nodes,"parts":parts});
    let on = |n: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap();
        pool.install(|| model(doc.clone()))
    };
    let (a, b) = (on(1), on(6));
    assert!(a.parts.iter().zip(&b.parts).all(|(a, b)| a.solid == b.solid && a.digest == b.digest));
}

#[test]
fn faults_name_the_part_the_line_and_a_fix() {
    let check = |v: Value, code: &str, part: &str, line: u32, fix: &str| {
        let e = fault(v);
        assert_eq!((e.code.as_str(), e.part.as_deref(), e.line), (code, Some(part), Some(line)), "{e}");
        assert!(e.fix.contains(fix), "{e}");
    };
    check(edit(stand(), "/nodes/4/to/at", json!("tpo")), "unknown_anchor", "lid", 5, "`top`");
    check(edit(stand(), "/parts/2/parent", json!("bsae")), "unknown_part", "post", 3, "`base`");
    check(edit(stand(), "/parts/0/joint/limits", json!([9., 1.])), "joint_limits", "lid", 5, "[1, 9]");
    check(edit(stand(), "/parts/0/joint/axis", json!([0., 0., 0.])), "joint_axis", "lid", 5, "axis");
    check(edit(stand(), "/parts/0/joint/pivot/at", json!("bakc")), "unknown_anchor", "lid", 5, "`back`");
    check(edit(stand(), "/parts/0/material", json!(7)), "unknown_material", "lid", 5, "Declare");
    check(edit(stand(), "/parts/2/name", json!("lid")), "duplicate_part", "lid", 3, "lid_2");
    let mut ring = stand();
    ring["parts"][1]["parent"] = json!("lid");
    let e = fault(ring);
    assert_eq!(e.code, "parent_cycle");
    assert!(e.message.contains("`lid` to `post` to `base` to `lid`"), "{e}");
    assert!(e.part.is_some() && e.line.is_some());
    let mut paint = stand();
    paint["nodes"][1] = json!({"op":"paint","of":0,"material":5,"line":2});
    check(paint, "unknown_material", "post", 2, "Declare");
    check(edit(stand(), "/nodes/1", json!({"op":"subdivide","of":0,"levels":0,"line":2})), "subdivide_levels", "post", 2, "subdivide(2)");
    check(edit(stand(), "/nodes/1", json!({"op":"blend","items":[0],"radius":-1.,"line":2})), "blend_radius", "post", 2, "0.02");
    assert_eq!(fault(edit(stand(), "/nodes/2/of", json!(4))).code, "bad_reference");
    assert_eq!(fault(edit(stand(), "/parts", json!([]))).code, "no_parts");
    assert_eq!(fault(edit(stand(), "/version", json!(9))).code, "document_version");
}

#[test]
fn a_fault_keeps_the_finished_work() {
    let mut cache = Cache::default();
    evaluate(&read(edit(stand(), "/nodes/4/to/at", json!("tpo"))), &mut cache).unwrap_err();
    let (_, s) = evaluate(&read(stand()), &mut cache).unwrap();
    assert_eq!((s.built, s.reused), (1, 4));
}

/// One box with this operation applied to it.
fn one(op: Value) -> Value {
    json!({"version":1,"budget":{},"materials":[{"name":"a"},{"name":"b"}],
        "nodes":[{"op":"box","size":[1.,1.,1.]},{"op":"mark","of":0,"name":"pin","point":[0.5,0.,0.],"normal":[1.,0.,0.]},op],
        "parts":[{"name":"a","node":2}]})
}
fn names(m: &Model) -> Vec<&str> {
    m.parts[0].solid.surfaces.iter().map(|s| s.name.as_str()).collect()
}

#[test]
fn copies_and_mirrors_join_and_carry_marks() {
    let with = |op: Value, at: &str| {
        let mut v = one(op);
        v["parts"][0]["sockets"] = json!([{"name":"s","anchor":{"at":at}}]);
        model(v)
    };
    let apart = with(json!({"op":"array","of":1,"layout":{"kind":"line","count":3,"step":[2.,0.,0.]}}), "pin.2");
    assert!((apart.parts[0].solid.volume() - 3.).abs() < 1e-9);
    near(apart.parts[0].sockets[0].frame.translation, [4.5, 0., 0.]);
    let touching = with(json!({"op":"array","of":1,"layout":{"kind":"line","count":3,"step":[1.,0.,0.]}}), "pin.2");
    assert!((touching.parts[0].solid.volume() - 3.).abs() < 1e-9);
    assert_eq!(touching.parts[0].solid.shells().len(), 1);
    assert!(touching.parts[0].solid.closure().is_closed());
    let both = with(json!({"op":"mirror","of":1,"axis":"x","at":2.}), "pin.1");
    near(both.parts[0].sockets[0].frame.translation, [3.5, 0., 0.]);
    near(both.parts[0].sockets[0].frame.matrix3.y_axis, [-1., 0., 0.]);
    assert!((both.parts[0].solid.volume() - 2.).abs() < 1e-9);
    let only = with(json!({"op":"mirror","of":1,"axis":"x","at":2.,"both":false}), "pin");
    near(only.parts[0].solid.bounds().unwrap().min, [3.5, -0.5, -0.5]);
}

#[test]
fn copies_of_copies_keep_every_mark() {
    // Three pins in a row, and the row mirrored: six marks, none lost.
    let socket = |at: &str| {
        let mut v = one(json!({"op":"array","of":1,"layout":{"kind":"line","count":3,"step":[2.,0.,0.]}}));
        v["nodes"].as_array_mut().unwrap().push(json!({"op":"mirror","of":2,"axis":"x","at":10.}));
        v["parts"][0]["node"] = json!(3);
        v["parts"][0]["sockets"] = json!([{"name":"s","anchor":{"at":at}}]);
        model(v).parts[0].sockets[0].frame.translation
    };
    let x: Vec<f64> = ["pin", "pin.0", "pin.1", "pin.2", "pin.3", "pin.4", "pin.5"].iter().map(|at| socket(at).x).collect();
    for (a, b) in x.iter().zip([0.5, 0.5, 2.5, 4.5, 19.5, 17.5, 15.5]) {
        assert!((a - b).abs() < 1e-9, "{x:?}");
    }
}
#[test]
fn a_tilted_part_touches_the_slope_with_its_whole_foot() {
    let doc = |tilt: bool| {
        json!({"version":1,"budget":{},"materials":[{"name":"a"}],"nodes":[
            {"op":"box","size":[2.,1.,2.]},{"op":"slice","of":0,"point":[0.,0.2,0.],"normal":[0.,-1.,0.5]},{"op":"box","size":[0.2,0.5,0.2]},
            {"op":"place","of":2,"from":{"at":"bottom"},"to":{"of":1,"at":"top"},"contact":true,"tilt":tilt},
            {"op":"union","items":[1,3]}],
            "parts":[{"name":"a","node":4}]})
    };
    let joined = |tilt| model(doc(tilt)).parts[0].solid.clone();
    let (flat, edge) = (joined(true), joined(false));
    // The foot, 0.2 by 0.2, disappears from both surfaces where it touches.
    assert!((edge.area() - flat.area() - 2. * 0.04).abs() < 1e-6, "{} and {}", edge.area(), flat.area());
    assert!((flat.volume() - edge.volume()).abs() < 1e-6);
}

#[test]
fn painting_and_renaming_pick_surfaces() {
    let m = model(one(json!({"op":"paint","of":1,"material":1,"surfaces":"top"})));
    let painted: Vec<_> = m.parts[0].solid.surfaces.iter().filter(|s| s.material == Some(1)).map(|s| s.name.as_str()).collect();
    assert_eq!(painted, ["top"]);
    assert!(names(&model(one(json!({"op":"rename","of":1,"surfaces":"top","name":"seat"})))).contains(&"seat"));
    let all = model(one(json!({"op":"rename","of":1,"name":"seat"})));
    assert!(names(&all).iter().all(|n| n.starts_with("seat.")) && names(&all).contains(&"seat.top"));
    let e = fault(one(json!({"op":"paint","of":1,"material":1,"surfaces":"topp"})));
    assert_eq!((e.code.as_str(), e.fix.as_str()), ("unknown_surface", "`top`"));
}

#[test]
fn a_surface_with_a_misleading_name_says_where_it_faces() {
    let wrong = |shape: &str| {
        let doc = crate::kernel::recipe::program(&format!("const red = material(\"red\")\npart(\"a\", {shape}.paint(red, \"front\"))"), &Default::default()).unwrap().doc;
        fault(serde_json::to_value(&doc).unwrap())
    };
    // The outline lies in x and y, so its underside looks to the front.
    let e = wrong("extrude(rect(1, 1), 0.2, { axis: \"z\" })");
    assert!(e.message.contains("`bottom` (faces front)") && e.message.contains("`top` (faces back)"), "{e}");
    assert_eq!(e.fix, "`bottom`");
    // What is called after its own side needs no word more.
    let e = wrong("extrude(rect(1, 1), 0.2)");
    assert!(e.message.contains("`bottom`") && !e.message.contains("(faces bottom)"), "{e}");
}

#[test]
fn a_transform_scales_turns_then_moves_about_its_pivot() {
    let m = model(one(json!({"op":"transform","of":1,"moveBy":[0.,0.,1.],"rotate":[0.,90.,0.],"scale":[2.,1.,1.],"pivot":[-0.5,0.,0.]})));
    let b = m.parts[0].solid.bounds().unwrap();
    near(b.min, [-1., -0.5, -1.]);
    near(b.max, [0., 0.5, 1.]);
    assert_eq!(fault(one(json!({"op":"transform","of":1,"scale":[1.,0.,1.]}))).code, "flat_scale");
    let e = fault(one(json!({"op":"mark","of":1,"name":"top","point":[0.,0.,0.],"normal":[0.,1.,0.]})));
    assert_eq!(e.code, "mark_name");
}

#[test]
fn bevels_are_chamfers_until_asked_to_be_round() {
    let volume = |more: Value| {
        let mut op = json!({"op":"bevel","of":1,"edges":{"between":["top","front"]},"width":0.2});
        op.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        model(one(op)).parts[0].solid.volume()
    };
    assert!((volume(json!({})) - 0.98).abs() < 1e-9);
    // A quarter circle leaves (1 - pi / 4) of the corner's square empty.
    let round = 1. - 0.04 * (1. - std::f64::consts::FRAC_PI_4);
    for more in [json!({"segments":12}), json!({"shape":1.,"segments":12}), json!({"shape":1.})] {
        assert!((volume(more.clone()) - round).abs() < 5e-4, "{more}: {}", volume(more.clone()));
    }
    let e = fault(one(json!({"op":"bevel","of":1,"edges":"topp","width":0.1})));
    assert_eq!((e.code.as_str(), e.part.as_deref(), e.fix.as_str()), ("no_edges", Some("a"), "`top`"));
}

#[test]
fn a_cut_is_made_of_what_was_cut() {
    // A beam painted 0, with one end painted 1.
    let look = |tool: Value, op: Value| {
        let mut nodes = vec![
            json!({"op":"box","size":[2.,0.2,0.2]}),
            json!({"op":"paint","of":0,"material":0}),
            json!({"op":"paint","of":1,"material":1,"surfaces":"right"}),
        ];
        nodes.extend(tool.as_array().unwrap().iter().cloned());
        nodes.push(op);
        let last = nodes.len() - 1;
        let m = model(json!({"version":1,"materials":[{"name":"a"},{"name":"b"},{"name":"c"}],"nodes":nodes,"parts":[{"name":"beam","node":last}]}));
        m.parts[0].solid.surfaces.iter().map(|s| (s.name.clone(), s.material)).collect::<BTreeMap<_, _>>()
    };
    let hole = |size: [f64; 3], at: [f64; 3]| json!([{"op":"box","size":size},{"op":"transform","of":3,"moveBy":at}]);
    let cut = json!({"op":"cut","from":2,"tools":[4],"label":"slot"});
    // A blind hole from above: the walls touch the top, and the floor only them.
    let s = look(hole([0.4, 0.2, 0.1], [0., 0.1, 0.]), cut.clone());
    assert_eq!((s["slot.left"], s["slot.bottom"], s["right"]), (Some(0), Some(0), Some(1)));
    // One in the painted end takes that paint.
    assert_eq!(look(hole([0.1, 0.1, 0.1], [1., 0., 0.]), cut.clone())["slot.top"], Some(1));
    // A void touches nothing.
    assert_eq!(look(hole([0.1, 0.1, 0.1], [0., 0., 0.]), cut.clone())["slot.top"], Some(0));
    // Paint on the tool wins, for the faces that have it.
    let mut tool = hole([0.4, 0.2, 0.1], [0., 0.1, 0.]);
    tool.as_array_mut().unwrap().push(json!({"op":"paint","of":4,"material":2,"surfaces":"bottom"}));
    let s = look(tool, json!({"op":"cut","from":2,"tools":[5],"label":"slot"}));
    assert_eq!((s["slot.left"], s["slot.bottom"]), (Some(0), Some(2)));
    let s = look(json!([]), json!({"op":"slice","of":2,"point":[0.,0.,0.],"normal":[0.,1.,0.],"label":"sawn"}));
    assert_eq!(s["sawn"], Some(0));
}

#[test]
fn cuts_in_a_row_take_the_same_materials_as_one_by_one() {
    let recipe = |paint: &str, tool: &str, cuts: usize| {
        let text = format!(
            "const oak = material(\"oak\", {{ color: \"#885522\" }}), tin = material(\"tin\", {{ color: \"#aaaaaa\" }})
             let s = box(1, 0.2, 0.4){paint}
             for (let i = 0; i < {cuts}; i++) s = s.cut(box(0.06, 0.1, 0.1 + 0.05 * i){tool}.move([i * 0.05 - 0.3, 0.1, 0.1]), \"slot\" + i)
             part(\"rail\", s)"
        );
        crate::kernel::recipe::program(&text, &Default::default()).unwrap().doc
    };
    for paint in ["", ".paint(oak)", ".paint(oak).paint(tin, \"top\")", ".paint(tin, \"top\")"] {
        for tool in ["", ".paint(tin)"] {
            let digest = |cache: &mut Cache| evaluate(&recipe(paint, tool, 8), cache).unwrap().0.parts[0].clone();
            let row = digest(&mut Cache::default());
            // Each step is kept, so the next run has a single cut to make.
            let mut cache = Cache::default();
            (1..8).for_each(|cuts| drop(evaluate(&recipe(paint, tool, cuts), &mut cache).unwrap()));
            let single = digest(&mut cache);
            assert_eq!(row.solid.surfaces, single.solid.surfaces, "{paint} {tool}");
            if paint == ".paint(oak)" && tool.is_empty() {
                assert!(row.solid.surfaces.iter().all(|s| s.material == Some(0)));
            }
        }
    }
}

/// The border of a painted region parts the triangles that it crosses.
#[test]
fn a_painted_region_says_what_it_added() {
    let source = "const skin = material(\"skin\", { color: \"#808080\" })\nconst white = material(\"white\", { color: \"#ffffff\" })\npart(\"ball\", sphere(1).paint(white, box(0.5, 0.5, 3)), { material: skin })\npart(\"other\", sphere(0.3).move([3, 0, 0]).paint(white, \"side\"), { material: skin })";
    let doc = crate::kernel::recipe::run(source, &Default::default()).unwrap();
    let mut cache = Cache::default();
    let model = evaluate(&doc, &mut cache).unwrap().0;
    let plain = crate::kernel::recipe::run("part(\"ball\", sphere(1))", &Default::default()).unwrap();
    let plain = evaluate(&plain, &mut Cache::default()).unwrap().0.parts[0].solid.triangles.len();
    let told = painted(&doc, &cache);
    assert_eq!(told, [Painted { line: "Line 3: ".into(), part: "ball".into(), triangles: [plain, model.parts[0].solid.triangles.len()] }]);
    assert!(told[0].triangles[1] > plain + 50, "{told:?}");
    // A second build takes the shape from the cache and still says so.
    evaluate(&doc, &mut cache).unwrap();
    assert_eq!(painted(&doc, &cache), told);
}
