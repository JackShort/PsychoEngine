use super::*;
#[test]
fn examples() {
    let methods: Value = serde_json::from_str(include_str!("tools.json")).unwrap();
    for (name, decl) in methods.as_object().unwrap() {
        let r = handle(name, &decl["example"], &Files::new()).unwrap();
        assert_ne!(r.0["ok"], false, "{name}");
        assert!(!r.1.is_empty());
    }
}
fn cooked(method: &str, args: Value) -> (Value, Vec<Product>) {
    handle(method, &args, &Files::new()).unwrap()
}
fn file(files: &[Product], id: &str) -> Value {
    let f = files.iter().find(|f| f.id == id).unwrap();
    assert_eq!(f.mime, "application/json");
    serde_json::from_slice(&f.data).unwrap()
}
fn reject(method: &str, args: Value) {
    let failure = handle(method, &args, &Files::new());
    assert!(failure.is_err(), "{method}: unexpected success for {args}");
}

#[test]
fn exact_integers_agree_across_tools_and_json_transports() {
    let first = cooked("create", json!({"preset":"lintel"}));
    let mut input = file(&first.1, "source");
    let known = first.0["hash"].clone();
    input["pieces"][1]["centre"][0] = json!(-0.0);
    input["pieces"][0]["size"][0] = json!(1.0);
    input["version"] = json!(1.0);
    let changed = cooked(
        "edit",
        json!({"source":input,"expected":known,
        "ops":[{"op":"test","path":"/pieces/0/size/0","value":1.0}]}),
    );
    assert_eq!(changed.0, first.0);
    assert_eq!(changed.1[0].data, first.1[0].data);
    let bytes = bytes(&input);
    let mut files = Files::new();
    files.insert("source".into(), &bytes);
    let from_file = handle("create", &json!({"expected":known}), &files).unwrap();
    assert_eq!(first.0, from_file.0);
    assert!(handle("create", &json!({"preset":"wall"}), &files).is_err());
    input["pieces"][0]["size"][0] = json!(0.99999);
    reject("compile", json!({"source":input,"expected":known}));
}
#[test]
fn transactions_are_atomic_and_do_not_touch_the_input() {
    let seed = cooked("create", json!({}));
    let original = &seed.1[0].data;
    let mut selected = Files::new();
    selected.insert("source".into(), original);
    let input = bytes(&file(&seed.1, "source"));
    let rejected = json!({"ops":[{"op":"replace","path":"/material","value":"glass"},
                              {"op":"test","path":"/material","value":"brick"}]});
    assert!(handle("edit", &rejected, &selected).is_err());
    assert_eq!(original, &input);
    let after = handle("compile", &json!({}), &selected).unwrap();
    assert_eq!(seed.0["hash"], after.0["hash"]);
}
fn gap_case(cover: Option<(f64, f64)>) -> Value {
    let mut x = json!({"version":1,"id":"patch","joinGap":0.1,"pieces":[
        {"id":"a","centre":[-0.55,0,0],"size":[1,2,3]},
        {"id":"b","centre":[0.55,0,0],"size":[1,2,3]}
    ],"anchors":["a"]});
    if let Some((y, height)) = cover {
        x["pieces"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"c","centre":[0,y,0],"size":[0.1,height,3]}));
    }
    x
}

#[test]
fn intervening_pieces_reduce_or_block_auto_join_area() {
    let clear = recipe::read(&gap_case(None)).unwrap();
    assert_eq!(clear.joins.len(), 1);
    assert_eq!(clear.joins[0].value["area"], 6.);
    let full = recipe::read(&gap_case(Some((0., 2.)))).unwrap();
    assert_eq!(full.joins.len(), 2);
    assert!(full.joins.iter().all(|j| j.edge != [0, 1]));
    let clipped = recipe::read(&gap_case(Some((-0.5, 1.)))).unwrap();
    let cut = clipped.joins.iter().find(|j| j.edge == [0, 1]).unwrap();
    assert_eq!(cut.value["area"], 3.);
    assert_eq!(cut.centre, [0., 0.5, 0.]);
    let mut turned = gap_case(Some((0.5, 1.)));
    for p in turned["pieces"].as_array_mut().unwrap() {
        p["centre"].as_array_mut().unwrap().rotate_left(1);
        p["size"].as_array_mut().unwrap().rotate_left(1);
    }
    let flipped = recipe::read(&turned).unwrap();
    let cut = flipped.joins.iter().find(|j| j.edge == [0, 1]).unwrap();
    assert_eq!(cut.centre, [-0.5, 0., 0.]);
    // Separations are dry by default. A corner touching another member
    // cannot generate a nonzero load-bearing joint.
    let mut dry = gap_case(None);
    dry["joinGap"] = json!(0.);
    assert_eq!(recipe::read(&dry).unwrap().joins.len(), 0);
    dry["pieces"][1]["centre"] = json!([0.45, 2., 0.]);
    assert!(recipe::read(&dry).unwrap().joins.is_empty());
}
#[test]
fn explicit_cross_gap_join_is_authored_not_inferred() {
    let mut overrides = gap_case(Some((0., 2.)));
    overrides["joins"] = json!([{
      "id":"strap","first":"b","second":"a","centre":[0.,1.,0.],"normal":[-1.,0.,0.],
      "area":0.25,"threshold":0.65,"material":"metal","properties":{"retention":0.45}
    }]);
    let a = recipe::read(&overrides).unwrap();
    assert_eq!(a.joins.len(), 3);
    let strap = a.joins.iter().find(|j| j.label == "strap").unwrap();
    assert_eq!(strap.edge, [0, 1]);
    assert_eq!(strap.retention, 0.45);
    assert_eq!(strap.strength, 0.65);
    reject(
        "fracture",
        json!({"source":overrides,"region":"b","weights":[1,2]}),
    );
    overrides["automatic"] = json!(false);
    let manual = recipe::read(&overrides).unwrap();
    assert_eq!(manual.joins.len(), 1);
    assert_eq!(manual.joins[0].key, strap.key);
}

#[test]
fn repeated_cuts_keep_group_members_anchors_and_total_mass() {
    for axis in 0..3 {
        let mut input = author::preset("lintel").unwrap();
        input.as_object_mut().unwrap().remove("groups");
        let start = cooked("create", json!({"source":input})).0;
        let a = cooked(
            "fracture",
            json!({"source":input,"axis":axis,
                    "region":"foot","weights":[1,2,1]}),
        );
        let b = cooked(
            "fracture",
            json!({"source":file(&a.1,"source"),"axis":(axis+1)%3,
                    "region":"foot.slab1","weights":[1,3]}),
        );
        let final_doc = file(&b.1, "source");
        let c = recipe::read(&final_doc).unwrap();
        assert_eq!(
            c.joins
                .iter()
                .map(|j| &j.label)
                .collect::<BTreeSet<_>>()
                .len(),
            c.joins.len()
        );
        assert_eq!(c.pins.count(), 4);
        assert_eq!(c.groups["foot"], c.pins);
        assert_eq!(c.groups["foot.slab1"].count(), 2);
        assert_eq!(b.0["parts"], 6);
        for k in ["volumeM3", "massKg"] {
            let delta = (start[k].as_f64().unwrap() - b.0[k].as_f64().unwrap()).abs();
            assert!(delta < 1.0e-9, "axis {axis} {k} {delta}");
        }
    }
}
#[test]
fn valid_direct_and_bounded_paths() {
    let m = cooked("connections", json!({})).0;
    let path = &m["projection"]["paths"]["tip"];
    assert_eq!(path["parts"], json!(["tip", "middle", "foot"]));
    assert_eq!(path["bonds"].as_array().unwrap().len(), 2);
    let mut short = author::preset("lintel").unwrap();
    short["poolLimit"] = json!(1);
    let limited = cooked(
        "connections",
        json!({
          "source":short,"failed":["seam.foot.middle"]
        }),
    )
    .0;
    assert_eq!(limited["complete"], false);
    assert_eq!(limited["projection"]["supported"], 1);
    assert_eq!(limited["projection"]["paths"]["tip"]["attached"], false);
    assert_eq!(limited["missingOwners"], json!([6]));
    assert_ne!(limited["warnings"], json!([]));
    reject(
        "connections",
        json!({"failed":["seam.foot.middle","seam.foot.middle"]}),
    );
    reject("connections", json!({"failed":["seam.foot.right"]}));
}

#[test]
fn bad_inputs_return_diagnostics() {
    for source in [
        Value::Null,
        json!(false),
        json!([]),
        json!({}),
        json!({"version":2}),
        json!({"id":17,"version":1,"pieces":[]}),
        json!({"id":"x","version":1,"pieces":[1]}),
    ] {
        let r = cooked("validate", json!({"source":source}));
        assert_eq!(r.0["ok"], false);
        assert!(!r.0["issue"].as_str().unwrap().is_empty());
        assert_eq!(file(&r.1, "validation"), r.0);
    }
    for (k, v) in [
        ("id", json!("constructor")),
        ("pieces", json!([])),
        ("groups", json!({"foot":["tip"]})),
        ("groups", json!({"east":["tip","tip"]})),
        ("groups", json!({"east":["lost"]})),
        ("anchors", json!(["foot", "foot"])),
        ("anchors", json!(["east", "middle"])),
        ("free", json!(true)),
        ("support", json!("lintel.pin0")),
        ("velocity", json!([0, 0])),
        ("poolLimit", json!(0)),
        ("poolLimit", json!(65)),
        ("active", json!(1.5)),
        ("cosmeticPieces", json!(65_537)),
        ("material", json!("unknown")),
        ("joins", json!([{}])),
        ("unknown", json!(false)),
    ] {
        let mut source = author::preset("lintel").unwrap();
        source[k] = v;
        reject("compile", json!({"source":source}));
    }
    for (k, v) in [
        ("id", json!("tip")),
        ("centre", json!([0, 1.9, 0])),
        ("size", json!([0, 1, 1])),
        ("size", json!([2000, 2000, 2000])),
        ("properties", json!({"density":0})),
        ("properties", json!({"friction":4.5})),
        ("color", json!("#éxxabc")),
        ("unknown", json!(false)),
    ] {
        let mut source = author::preset("lintel").unwrap();
        source["pieces"][0][k] = v;
        reject("prepare", json!({"source":source}));
    }
    for op in [
        json!({"op":"unknown","path":"/material","value":"glass"}),
        json!({"op":"add","path":"/~1","value":"x"}),
        json!({"op":"replace","path":"/pieces/03","value":{}}),
        json!({"op":"remove","path":"/material","value":false}),
        json!({"op":"remove","path":"/missing"}),
    ] {
        reject("edit", json!({"ops":[op]}));
    }
    for args in [
        json!({"region":"missing","weights":[1,1]}),
        json!({"region":"tip","weights":[1]}),
        json!({"region":"foot","axis":3,"weights":[1,1]}),
        json!({"region":"middle","weights":[-1,1]}),
        json!({"region":"foot","axis":2,"gap":0.25,"weights":[1,2,3]}),
        json!({"region":"tip","weights":vec![1;4096]}),
    ] {
        reject("fracture", args);
    }
}

#[test]
fn asymmetric_holders_and_queries_use_independent_frames() {
    use geometry::{add, sub, turn};
    use solid::{bounds, norm};
    use std::array::from_fn;
    for policy in ["innerBox", "convex", "auto"] {
        let (out, files) = cooked(
            "compileSolid",
            json!({"ops":[{"op":"add","path":"/collision","value":policy}]}),
        );
        let data = file(&files, "geometry");
        let shape = file(&files, "surfaces");
        let b = file(&files, "binding");
        let members = &b["records"]["tablet"]["Collection"];
        assert!(members["holderFrames"] == true);
        let xyz = |v: &Value| vector(v, "coordinate", -1e4, 1e4).unwrap();
        let parse_q = |v: &Value| -> Q { from_fn(|j| v[j].as_f64().unwrap()) };
        let mut separated = 0;
        for i in 0..out["parts"].as_u64().unwrap() as usize {
            let id = members["hold"][i].as_str().unwrap();
            let actor = &b["actors"][id];
            let holder = xyz(&members["holderPivot"][i]);
            let q = parse_q(&members["holderRotation"][i]);
            let pivot = xyz(&b["controller"]["bodies"][id]["pivot"]);
            assert_eq!(holder, pivot);
            assert_eq!(q, parse_q(&actor["rotation"]));
            let key = b["keys"][i].as_str().unwrap();
            let c = xyz(&data["pieces"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == key)
                .unwrap()["centre"]);
            let mut world = Vec::new();
            for part in actor["visual"]["parts"].as_array().unwrap() {
                let model = part["asset"].as_str().unwrap();
                let offset = xyz(&part["translation"]);
                let rotation = parse_q(&part["rotation"]);
                let back_to_asset = |p| add(holder, turn(q, add(offset, turn(rotation, p))));
                assert!(norm(sub(back_to_asset(ZERO), c)) < 1e-10);
                for v in shape["models"][model]["request"]["geometry"]["positions"]
                    .as_array()
                    .unwrap()
                {
                    world.push(back_to_asset(xyz(v)));
                }
            }
            let (lo, hi) = bounds(world.into_iter());
            let centre = xyz(&members["local"][i]);
            let half = xyz(&members["radius"][i]);
            assert!(norm(sub(add(centre, half), hi)) < 1e-10);
            assert!(norm(sub(sub(centre, half), lo)) < 1e-10);
            if norm(sub(holder, centre)) > 1e-3 {
                separated += 1
            }
        }
        assert!(separated > 0, "the control must include distinct origins");
    }
}
#[test]
fn voronoi_diagonals_support_rounded_body_vertices() {
    use geometry::{cross, dot, sub};
    // The fan on piece 0x20 of seed 9 was convex in the original asset,
    // then crossed its own supporting plane by 0.66 micrometres in f32.
    let mut tested = 0;
    for seed in [9, 37, 101, 344, 56412] {
        let count = 12;
        let (_, files) = cooked(
            "compileSolid",
            json!({"ops":[
            {"op":"replace","path":"/pattern","value":{"type":"voronoi","count":count,"seed":seed}},
            {"op":"replace","path":"/anchors","value":[]},
            {"op":"add","path":"/free","value":true}]}),
        );
        let doc = file(&files, "binding");
        for slot in 0..count {
            let key = format!("tablet.piece{:x}", 1 << slot);
            let shape = &doc["actors"][&key]["body"]["shape"];
            assert_eq!(shape["type"], "convex", "{seed} {key}");
            let points: Vec<V> = shape["vertices"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| {
                    vector(v, "support", -1e4, 1e4)
                        .unwrap()
                        .map(|x| x as f32 as f64)
                })
                .collect();
            let (lo, hi) = solid::bounds(points.iter().copied());
            for tri in shape["triangles"].as_array().unwrap() {
                let [a, b, c] = [0, 1, 2].map(|i| points[tri[i].as_u64().unwrap() as usize]);
                let n = solid::unit(cross(sub(b, a), sub(c, a))).unwrap();
                let gap = points.iter().map(|&p| dot(n, sub(p, a))).fold(0., f64::max);
                assert!(
                    gap <= 2. * f32::EPSILON as f64 * solid::norm(sub(hi, lo)),
                    "{seed} {key} {gap}"
                );
                tested += 1;
            }
        }
    }
    assert!(tested > 500);
}
#[test]
fn resolve_cosmetic_materials() {
    let mut doc = surface::preset();
    let (initial, _) = cooked("inspectSolid", json!({"source":doc}));
    doc["effects"] = json!({
        "palette":{"stone":{"color":"#A08000","finish":[0.77,0.1,0.04,0.3],
                              "style":"splinter","count":32}},
        "launch":[-1,3,0.4,1.5],"physics":[0.025,-2,9.81,0.5],"cleanup":[3.2,0.1,6,2],
        "wind":0,"floor":-4,"cues":5,"splash":true
    });
    let (after, files) = cooked("compileSolid", json!({"source":doc}));
    assert_eq!(initial["massKg"], after["massKg"]);
    assert_ne!(initial["hash"], after["hash"]);
    let outcome = file(&files, "binding");
    let emitter = &outcome["records"]["tablet"]["Debris"];
    assert_eq!(emitter["counts"][0], 32);
    assert_eq!(emitter["styles"][0][3], 2);
    assert_eq!(emitter["styles"][0][2], 0.);
    let green = emitter["styles"][0][1].as_f64().unwrap();
    assert!((green - 0.2158605).abs() < 1.0e-7);
    assert_eq!(
        emitter["finish"][0],
        doc["effects"]["palette"]["stone"]["finish"]
    );
    assert_eq!(emitter["wind"], 0.);
    assert_eq!(emitter["physics"][1], -2.);
    assert_eq!(emitter["floor"], -4.);
    assert_eq!(emitter["cues"], 5);
    assert_eq!(emitter["splash"], true);
    assert_eq!(
        file(&files, "probe")["entities"][0]["components"]["Debris"],
        *emitter
    );
}
#[test]
fn reject_invalid_effects_in_both_pipelines() {
    for problem in [
        json!(false),
        json!({"capacity":2}),
        json!({"wind":-0.01}),
        json!({"palette":[]}),
        json!({"palette":{"absent":{}}}),
        json!({"cues":33}),
        json!({"splash":2}),
        json!({"launch":[1,2,3,-1]}),
        json!({"physics":[1,0,0,0.77]}),
        json!({"physics":[0.03,1,9.81,1.1]}),
        json!({"floor":400000.}),
        json!({"cleanup":[1,0,0,2]}),
        json!({"cleanup":[1,1,61,0]}),
        json!({"cleanup":[1,1,3,1.5]}),
    ] {
        let mut solid = surface::preset();
        solid["effects"] = problem.clone();
        reject("inspectSolid", json!({"source":solid}));
        let mut assembly = author::preset("lintel").unwrap();
        assembly["effects"] = problem;
        reject("compile", json!({"source":assembly}));
    }
    for bad in [
        json!({"style":"razor"}),
        json!({"color":"#é00db"}),
        json!({"finish":[1,0,-1,0]}),
        json!({"color":[2,1,1]}),
        json!({"count":-1}),
        json!({"count":1025}),
        json!({"size":4}),
    ] {
        let mut solid = surface::preset();
        solid["effects"] = json!({"palette":{"stone":bad}});
        reject("compileSolid", json!({"source":solid}));
    }
}
#[test]
fn material_cascade_has_source_attribution() {
    let mut src = author::preset("lintel").unwrap();
    src["properties"] = json!({"retention":0.18,"cosmetic":{"style":"prism","count":5},
                              "interior":"earth-red","density":1900});
    src["pieces"][1]["properties"] = json!({"density":1960,"cosmetic":{"style":"grit","count":3}});
    src["joins"] = json!([{"id":"lip","first":"foot","second":"middle","area":0.28,
        "centre":[-0.5,1.9,0],"normal":[1,0,0],"threshold":0.77,
        "properties":{"cosmetic":{"style":"shard","count":7},"retention":0.23}}]);
    let (inspection, _) = cooked("inspect", json!({"source":src,"part":"middle"}));
    let p = &inspection["part"];
    assert_eq!(p["profile"]["density"], 1960.);
    assert_eq!(p["profile"]["interior"], "earth-red");
    assert_eq!(p["origin"]["density"], "region/middle");
    assert_eq!(p["origin"]["retention"], "collection/lintel");
    assert_eq!(p["origin"]["restitution"], "preset/brick");
    let lip = p["responses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == "lip")
        .unwrap();
    assert_eq!(lip["origin"]["retention"], "join/lip");
    assert_eq!(lip["thresholdSource"], "join/lip");
    let (_, files) = cooked("compile", json!({"source":src}));
    let b = file(&files, "binding");
    let rules = &b["records"]["lintel"]["FragmentPolicy"];
    assert_eq!(rules["length"], 5);
    let k = rules["keys"]
        .as_array()
        .unwrap()
        .iter()
        .position(|v| *v == lip["key"])
        .unwrap();
    assert_eq!(rules["styles"][k], 1);
    assert_eq!(rules["counts"][k], 7);
    src["effects"] = json!({"palette":{"brick":{"style":"shard","count":14}}});
    let (_, files) = cooked("compile", json!({"source":src}));
    assert!(
        file(&files, "binding")["records"]["lintel"]
            .get("FragmentPolicy")
            .is_none()
    );
    for p in [
        json!({"interior":""}),
        json!({"cosmetic":{"count":12}}),
        json!({"cosmetic":{"style":"xx","count":12}}),
        json!({"cosmetic":{"style":"shard","count":1025}}),
    ] {
        reject("material", json!({"name":"brick","properties":p}));
    }
}
#[test]
fn aggregate_preserves_member_winding_and_owners() {
    for method in ["compile", "compileSolid"] {
        let mut source = if method == "compile" {
            author::preset("rail").unwrap()
        } else {
            let mut s = surface::preset();
            s["pattern"] = json!({"type":"masonry","courses":2,"blocks":2,"stagger":0});
            s
        };
        source["collision"] = json!("compound");
        source["anchors"] = json!([]);
        source["free"] = json!(true);
        let args = json!({"source":source});
        let (report, rows) = cooked(method, args.clone());
        assert_eq!(report["collision"]["box"], 0);
        assert!(report["collision"]["compound"].as_u64().unwrap() > 0);
        let b = file(&rows, "binding");
        let controls = b["controller"]["bodies"].as_object().unwrap();
        assert_eq!(b, file(&cooked(method, args).1, "binding"));
        for (key, p) in controls {
            let n = p["members"].as_u64().unwrap().count_ones() as usize;
            let body = &b["actors"][key]["body"];
            let shape = &body["shape"];
            let solids = if n == 1 {
                vec![shape]
            } else {
                assert_eq!(shape["type"], "compound");
                shape["parts"].as_array().unwrap().iter().collect()
            };
            assert_eq!(solids.len(), n);
            assert_eq!(body["inertiaOrientation"].as_array().unwrap().len(), 4);
            assert!(
                body["centerOfMass"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|x| x.as_f64() == Some(0.))
            );
            for s in solids {
                assert_eq!(s["type"], "convex");
                let pts: Vec<_> = s["vertices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| vector(v, "vertex", -1000., 1000.).unwrap())
                    .collect();
                let mut edges = BTreeSet::new();
                for tri in s["triangles"].as_array().unwrap() {
                    let [a, b, c] = [0, 1, 2].map(|i: usize| tri[i].as_u64().unwrap() as usize);
                    for edge in [(a, b), (b, c), (c, a)] {
                        assert!(edges.insert(edge));
                    }
                    let n = geometry::cross(
                        geometry::sub(pts[b], pts[a]),
                        geometry::sub(pts[c], pts[a]),
                    );
                    assert!(
                        pts.iter()
                            .all(|&p| geometry::dot(geometry::sub(p, pts[a]), n) < 1e-6)
                    );
                }
                assert!(edges.iter().all(|&(a, b)| edges.contains(&(b, a))));
            }
        }
    }
}
#[test]
fn compound_rejects_interiors_and_oversized_owners() {
    let mut source = author::preset("lintel").unwrap();
    source["collision"] = json!("compound");
    source["pieces"][0]["centre"][0] = json!(-0.8);
    reject("compile", json!({"source":source}));
    source["anchors"] = json!([]);
    source["free"] = json!(true);
    source["groups"] = json!({});
    // 17 pieces (past legacy 16 cap) now succeeds cleanly.
    let members17 = (0..17)
        .map(|i| json!({"id":format!("p{i}"),"size":[1.,1.,1.],"centre":[i,0,0]}))
        .collect::<Vec<_>>();
    source["pieces"] = json!(members17);
    let (r17, _) = cooked("compile", json!({"source":source}));
    assert_eq!(r17["parts"], 17);

    // 257 pieces in one compound owner exceeds MAX_COMPOUND_SOLIDS (256) and is rejected; 256 succeeds.
    let ids257: Vec<String> = (0..257).map(|i| format!("p{i}")).collect();
    let members257: Vec<Value> = (0..257)
        .map(|i| json!({"id":format!("p{i}"),"size":[1.,1.,1.],"centre":[i,0,0]}))
        .collect();
    source["pieces"] = json!(members257);
    source["groups"] = json!({"all": ids257});
    source["clusters"] = json!(["all"]);
    source["split"] = json!(true);
    reject("compile", json!({"source":source}));

    source["pieces"].as_array_mut().unwrap().pop();
    source["groups"]["all"].as_array_mut().unwrap().pop();
    let (r256, _) = cooked("compile", json!({"source":source}));
    assert_eq!(r256["parts"], 256);
}

#[test]
fn round2_lifted_cooker_ceilings() {
    // 1. cosmeticPieces up to 65_536 compiles cleanly (aligned with runtime schema.rs)
    let mut src = author::preset("lintel").unwrap();
    src["cosmeticPieces"] = json!(65_536);
    let (_, files) = cooked("compile", json!({"source": src}));
    let b = file(&files, "binding");
    assert_eq!(b["records"]["lintel"]["Debris"]["capacity"], 65_536);

    // 2. Edit batch > 48 ops (64 ops) and JSON pointer path > 300 chars succeed
    let mut ops = Vec::with_capacity(64);
    for i in 0..64 {
        ops.push(json!({"op": "add", "path": "/cosmeticPieces", "value": 800 + i}));
    }
    let (r, _) = cooked("edit", json!({"ops": ops}));
    assert_eq!(r["ok"], true);

    let seg = "a".repeat(45);
    let mut deep = json!(1);
    for _ in 0..8 {
        deep = json!({ seg.clone(): deep });
    }
    let long_path = format!("/_tmp/{}", vec![seg.as_str(); 8].join("/"));
    assert!(long_path.len() > 350 && long_path.len() <= 1024);
    let path_ops = json!([
        {"op": "add", "path": "/_tmp", "value": deep},
        {"op": "test", "path": long_path, "value": 1},
        {"op": "remove", "path": "/_tmp"}
    ]);
    let (r, _) = cooked("edit", json!({"ops": path_ops}));
    assert_eq!(r["ok"], true);

    // 3. Convex hull with 72 vertices (> legacy 64 cap) compiles with collision="convex"
    //    and sourceAsset.pieces with 40 indices (> legacy 32 cap) validates cleanly.
    let sides = 36usize;
    let mut positions = Vec::with_capacity(sides * 2);
    for &y in &[-1.0_f64, 1.0_f64] {
        for i in 0..sides {
            let a = std::f64::consts::TAU * (i as f64) / (sides as f64);
            positions.push(json!([a.cos(), y, -a.sin()]));
        }
    }
    let mut indices = Vec::new();
    for k in 1..sides - 1 {
        indices.extend([0, k + 1, k]); // bottom (-Y)
        indices.extend([sides, sides + k, sides + k + 1]); // top (+Y)
    }
    for i in 0..sides {
        let j = (i + 1) % sides;
        indices.extend([i, j, sides + j, i, sides + j, sides + i]);
    }
    let mut solid_doc = surface::preset();
    solid_doc["mesh"] = json!({"positions": positions, "indices": indices});
    solid_doc["pattern"] = json!({"type": "planes", "planes": [{"normal": [0, 1, 0], "point": [0, 0, 0]}]});
    solid_doc["collision"] = json!("convex");
    solid_doc["sourceAsset"] = json!({
        "id": "prism36",
        "digest": "0".repeat(64),
        "pin": "a".repeat(64),
        "meshId": "b".repeat(64),
        "pieces": (0..40u32).collect::<Vec<_>>(),
        "lod": "fine",
        "author": "PsychoEngine Test",
        "license": "MIT",
        "distribute": true
    });
    let (report, products) = cooked("compileSolid", json!({"source": solid_doc}));
    assert_eq!(report["collision"]["box"], 0);
    let binding = file(&products, "binding");
    let first_actor = binding["actors"].as_object().unwrap().values().next().unwrap();
    let shape = &first_actor["body"]["shape"];
    assert_eq!(shape["type"], "convex");
    assert_eq!(shape["vertices"].as_array().unwrap().len(), 72);
}
#[test]
fn scoped_owner_motion_and_explicit_body_policy() {
    for method in ["compile", "compileSolid"] {
        let mut src = if method == "compile" {
            author::preset("rail").unwrap()
        } else {
            surface::preset()
        };
        let opts = json!({"gravityScale":0,"linearDamping":0.012,"angularDamping":0.06,
            "canSleep":false,"terrain":false,"ccd":true,"buoyancy":1.6});
        src["body"] = opts.clone();
        src["motion"] = json!("query");
        let out = file(&cooked(method, json!({"source":src})).1, "binding");
        assert_eq!(out["controller"]["motion"], "query");
        for actor in out["actors"].as_object().unwrap().values() {
            let b = &actor["body"];
            for (name, x) in opts.as_object().unwrap() {
                if b["kind"] == "dynamic" {
                    assert_eq!(b[name], *x)
                } else {
                    assert!(b.get(name).is_none())
                }
            }
        }
        for policy in [
            json!({"shape":"sphere"}),
            json!({"velocity":[0,0,0]}),
            json!({"centerOfMass":[0,0,0]}),
            json!({"inertia":[1,1,1]}),
            json!({"lockRotation":1}),
            json!({"angularDamping":1000.1}),
            json!({"buoyancy":-1}),
            json!({"gravityScale":-101}),
            json!([]),
        ] {
            let mut bad = src.clone();
            bad["body"] = policy;
            reject(method, json!({"source":bad}));
        }
        src["motion"] = json!("lazy");
        reject(method, json!({"source":src}));
    }
}
