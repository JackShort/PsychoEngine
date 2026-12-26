use super::{
    Kind,
    gather::{self, Scene, gather},
    look::{Ask, Moments, look},
    pictures::{Spot, draw},
};
use crate::kernel::lint::{PAIRS, Stand, close, cross, flicker, stand, swallowed, weigh};
use rayon::prelude::*;
use crate::tests::Lab;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Instant};

/// Every crossing of a project, without any rule: `LINT_PROJECT=folder
/// LINT_OUT=folder cargo test … every_crossing -- --ignored --nocapture`.
#[test]
#[ignore = "reads a project from outside"]
fn every_crossing_of_a_project() {
    let (root, out) = (PathBuf::from(std::env::var("LINT_PROJECT").unwrap()), PathBuf::from(std::env::var("LINT_OUT").unwrap()));
    let clock = Instant::now();
    let p = engine::project::read(&root).unwrap();
    let Scene { things, left, lamps } = gather(&root, &p, false).unwrap();
    println!("{} things in {:.1} s, left {}", things.len(), clock.elapsed().as_secs_f64(), gather::told(&left));
    let boxes: Vec<_> = things.iter().map(|t| t.placed.bounds()).collect();
    let pairs = close(&boxes, 0.);
    let triangles: usize = {
        let mut seen: std::collections::BTreeMap<*const _, usize> = Default::default();
        things.iter().for_each(|t| drop(seen.insert(std::sync::Arc::as_ptr(&t.placed.shape), t.placed.shape.triangles)));
        println!("{} shapes", seen.len());
        seen.values().sum()
    };
    println!("{triangles} triangles in shapes");
    let clock = Instant::now();
    let mut weights: Vec<(usize, [usize; 2])> = pairs.par_iter().map(|&[a, b]| (weigh(&things[a].placed, &things[b].placed, 1e-3, PAIRS), [a, b])).collect();
    weights.sort_unstable_by(|a, b| b.cmp(a));
    weights.iter().take(5).for_each(|(n, [a, b])| println!("WEIGHT {n} {} x {}", things[*a].id, things[*b].id));
    println!("weighed in {:.1} s", clock.elapsed().as_secs_f64());
    let clock = Instant::now();
    let mut found: Vec<_> = pairs
        .par_iter()
        .filter(|[a, b]| things[*a].group != things[*b].group)
        .filter_map(|&[a, b]| Some((a, b, cross(&things[a].placed, &things[b].placed, 1e-4)?)))
        .collect();
    found.sort_by(|x, y| y.2.depth.total_cmp(&x.2.depth));
    println!("{} near pairs, {} cross, {:.1} s", pairs.len(), found.len(), clock.elapsed().as_secs_f64());
    let mut rows = vec![];
    for (k, (a, b, c)) in found.iter().enumerate() {
        let (s, t) = (&things[*a], &things[*b]);
        println!("{k} {} [{}] {:?} x {} [{}] {:?}: {:.1} mm{} at {:.2}", s.id, s.what, s.body, t.id, t.what, t.body, c.depth * 1e3, if c.sheet { " sheet" } else { "" }, c.at);
        rows.push(json!({"n":k,"a":s.id,"b":t.id,"what":[s.what,t.what],"moves":[s.moves,t.moves],"mm":c.depth*1e3,"sheet":c.sheet,"at":c.at.to_array()}));
    }
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("rows.json"), serde_json::to_vec_pretty(&rows).unwrap()).unwrap();
    for (a, b, _) in &found {
        for (a, b) in [(a, b), (b, a)] {
            if swallowed(&things[*a].placed, &things[*b].placed) {
                println!("SWALLOWED {} in {} moves {:?}", things[*a].id, things[*b].id, [things[*a].moves, things[*b].moves]);
            }
        }
    }
    let clock = Instant::now();
    let flat: Vec<_> = close(&boxes, 1e-3).into_par_iter().flat_map_iter(|[a, b]| flicker(&things[a].placed, &things[b].placed, PAIRS).unwrap_or_default().into_iter().map(move |f| (a, b, f))).filter(|f| f.2.area > 1e-3).collect();
    println!("{} flush pairs, {:.1} s", flat.len(), clock.elapsed().as_secs_f64());
    for (a, b, f) in &flat {
        println!("FLUSH {} [{}] x {} [{}]: {:.1} cm2 at {:.2} faces {:.2}", things[*a].id, things[*a].what, things[*b].id, things[*b].what, f.area * 1e4, f.at, f.normal);
    }
    let clock = Instant::now();
    let groups: std::collections::BTreeSet<&str> = things.iter().map(|t| t.group.as_str()).collect();
    let terrain = p.game.terrain();
    let ground = |x: f64, z: f64| Some(f64::from(terrain.height(x as f32, z as f32))).filter(|_| terrain.form != world::Landform::Void);
    let stands: Vec<_> = groups
        .par_iter()
        .map(|g| {
            let (own, others): (Vec<_>, Vec<_>) = things.iter().partition(|t| t.group == **g);
            let [own, others] = [own, others].map(|l| l.into_iter().map(|t| &t.placed).collect::<Vec<_>>());
            (*g, stand(&own, &others, &ground))
        })
        .collect();
    println!("stands {:.1} s", clock.elapsed().as_secs_f64());
    for (g, s) in stands.iter().filter(|s| s.1 != Stand::Held) {
        println!("STAND {g}: {s:?}");
    }
    let clock = Instant::now();
    let scene = Scene { things, lamps, left: vec![] };
    for (what, s) in scene.things.iter().filter_map(|t| Some((&t.what, t.skin.as_ref()?))).collect::<std::collections::BTreeMap<_, _>>() {
        println!("SKIN {what} {s:?}");
    }
    let ask = Ask { kinds: Kind::ALL.into(), allow: vec![], near: None, count: false, most: PAIRS };
    let (told, given_up) = super::with_world(&p, true, |world| look(&scene, &Moments::default(), &ask, world)).unwrap();
    println!("looked in {:.1} s, given up {given_up:?}", clock.elapsed().as_secs_f64());
    for f in told.iter().filter(|f| f.kind != Kind::Built) {
        println!("TOLD {} {} at {:.2?}", f.kind.name(), f.message, f.at);
    }
    let things = scene.things;
    if std::env::var("LINT_DRAW").is_ok() {
        found.par_iter().enumerate().for_each(|(k, (a, b, c))| {
            let spot = Spot { shapes: [a, b].map(|i| (things[*i].placed.shape.as_ref(), things[*i].placed.place)), at: c.at, depth: c.depth, label: format!("{k} {} x {}", things[*a].id, things[*b].id) };
            std::fs::write(out.join(format!("{k:03}.png")), draw(&spot, 420).unwrap().png().unwrap()).unwrap();
        });
    }
}

/// Boxes and balls: a name, a kind, a size, a place and a body.
fn scene(list: &[(&str, &str, [f64; 3], [f64; 3], &str)]) -> Lab {
    let lab = Lab::new();
    let ops: Vec<Value> = list
        .iter()
        .map(|(id, kind, size, at, body)| {
            let mut c = json!({"Transform":{"translation":at},"Visual":{"kind":kind,"size":size,"color":"#808080"}});
            if !body.is_empty() {
                c["Body"] = json!({"kind":body,"shape":{"type":"box","halfExtents":size.map(|x| x / 2.)}});
            }
            json!({"op":"create","id":id,"components":c})
        })
        .collect();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
    lab
}
fn lint(lab: &Lab, a: Value) -> Value {
    lab.call("scene.lint", a).unwrap()
}
fn told<'a>(out: &'a Value, kind: &str) -> Vec<&'a Value> {
    out["issues"].as_array().unwrap().iter().filter(|i| i["kind"] == kind).collect()
}
const TABLE: (&str, &str, [f64; 3], [f64; 3], &str) = ("table", "box", [2., 0.8, 1.], [0., 0.4, 0.], "static");

#[test]
fn every_planted_fault_is_found_to_the_millimetre() {
    let lab = scene(&[
        TABLE,
        ("crate", "box", [0.4; 3], [0.5, 0.8 + 0.2 - 0.03, 0.], "dynamic"),
        ("cup", "box", [0.08, 0.1, 0.08], [-0.5, 0.8 + 0.05 + 0.02, 0.], ""),
        ("coin", "box", [0.02, 0.01, 0.02], [0., 0.4, 0.], ""),
        ("poster", "box", [0.6, 0.4, 0.02], [0., 0.4, -0.49], ""),
        ("lost", "box", [0.5; 3], [6., -1., 0.], ""),
    ]);
    let out = lint(&lab, json!({}));
    let only = |kind: &str| {
        let list = told(&out, kind);
        assert_eq!(list.len(), 1, "{kind}: {}", out["issues"]);
        list[0].clone()
    };
    let near = |v: &Value, mm: f64| assert!((v["mm"].as_f64().unwrap() - mm).abs() <= 1., "{v} is not {mm}");
    let inside = only("inside");
    assert_eq!((&inside["target"], &inside["with"]), (&json!("crate"), &json!("table")));
    near(&inside, 30.);
    let floats = only("floats");
    assert_eq!(floats["target"], "cup");
    near(&floats, 20.);
    assert_eq!(only("hidden")["target"], "coin");
    let flat = only("flicker");
    assert!((flat["cm2"].as_f64().unwrap() - 2400.).abs() < 1., "{flat}");
    assert_eq!(only("buried")["target"], "lost");
    assert_eq!((&out["ok"], out["issues"].as_array().unwrap().len()), (&json!(false), 5), "{}", out["issues"]);
    // A sheet of the three pairs, on request.
    assert!(out.get("previews").is_none());
    let seen = lint(&lab, json!({"pictures":true}));
    let sheet = seen["previews"][0].as_str().unwrap();
    let sheet = image::open(sheet).unwrap().to_rgb8();
    let red = sheet.pixels().filter(|p| f32::from(p[0]) > 2. * f32::from(p[2]) && p[0] > 60).count();
    let blue = sheet.pixels().filter(|p| f32::from(p[2]) > 1.3 * f32::from(p[0]) && p[2] > 60).count();
    assert!(red > 1000 && blue > 1000, "{red} {blue}");
    // One kind, and a pair that is meant.
    let one = lint(&lab, json!({"kinds":["floats"]}));
    assert_eq!(one["issues"].as_array().unwrap().len(), 1);
    assert_eq!(told(&lint(&lab, json!({"allow":[["cra*", "table"]]})), "inside").len(), 0);
    assert!(lab.call("scene.lint", json!({"kinds":["odd"]})).unwrap_err().to_string().contains("moving, inside"));
}

#[test]
fn a_scene_that_is_right_has_nothing_to_tell() {
    let lab = scene(&[
        TABLE,
        ("crate", "box", [0.4; 3], [0.5, 1., 0.], "dynamic"),
        ("cup", "box", [0.08, 0.1, 0.08], [-0.5, 0.85, 0.], ""),
        // Set into the ground, let into each other, and hung a finger off the wall.
        ("post", "box", [0.1, 1.2, 0.1], [3., 0.4, 0.], "static"),
        ("rail", "box", [1.5, 0.08, 0.05], [3.75, 0.8, 0.], "static"),
        ("wall", "box", [4., 3., 0.2], [0., 1.5, 3.], "static"),
        ("window", "box", [1., 1., 0.04], [0., 1.5, 2.87], ""),
        // The game drops it.
        ("ball", "sphere", [0.2; 3], [-3., 2., 0.], "dynamic"),
    ]);
    let out = lint(&lab, json!({}));
    assert_eq!((&out["ok"], &out["issues"]), (&json!(true), &json!([])));
    // What is built into each other is counted, and listed when asked for.
    assert_eq!(out["counts"]["built"], 1);
    let built = lint(&lab, json!({"kinds":["built"]}));
    assert!(told(&built, "built").len() == 1 && built["ok"] == true, "{built}");
    // What was not kept is not called new.
    lint(&lab, json!({"save":"right"}));
    let later = lint(&lab, json!({"against":"right","kinds":["built"]}));
    assert_eq!((&later["against"]["new"], &later["against"]["notLookedForThen"]), (&json!(0), &json!(["built"])));
}

#[test]
fn a_baseline_tells_only_what_changed() {
    let lab = scene(&[TABLE, ("crate", "box", [0.4; 3], [0.5, 0.97, 0.], "dynamic"), ("cup", "box", [0.08, 0.1, 0.08], [-0.5, 0.87, 0.], "")]);
    assert_eq!(lint(&lab, json!({"save":"start"}))["saved"]["findings"], 2);
    let again = lint(&lab, json!({"against":"start"}));
    assert_eq!((&again["issues"], &again["against"]["same"]), (&json!([]), &json!(2)));
    let set = |id: &str, y: f64| {
        let old = lab.project().by_id(id).unwrap().components.transform.translation;
        let t = json!([old[0] + 0.1, y, old[2]]);
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"set","entity":id,"component":"Transform","field":"translation","value":t}]})).unwrap();
    };
    // Aside and no deeper is the same fault. Deeper is worse, and the cup now stands.
    set("crate", 0.97);
    assert_eq!(lint(&lab, json!({"against":"start"}))["issues"], json!([]));
    set("crate", 0.95);
    set("cup", 0.85);
    let out = lint(&lab, json!({"against":"start"}));
    let a = &out["against"];
    assert_eq!([&a["new"], &a["worse"], &a["solved"], &a["gone"]], [&json!(0), &json!(1), &json!(1), &json!(0)], "{out}");
    assert!(out["issues"][0]["message"].as_str().unwrap().contains("It was 30.0 before"), "{out}");
    assert!(lab.call("scene.lint", json!({"against":"other"})).unwrap_err().to_string().contains("save: \"other\""));
}

#[test]
fn a_thing_that_falls_through_another_is_told_with_its_ticks() {
    // The shelf is drawn but has no collider, so that the ball goes through it.
    let lab = scene(&[TABLE, ("shelf", "box", [1., 0.1, 1.], [4., 1., 0.], ""), ("leg", "box", [0.1, 0.95, 0.1], [4.4, 0.475, 0.], ""), ("ball", "sphere", [0.2; 3], [4., 2., 0.], "dynamic")]);
    let run = lab.put("run.start", json!({"seat":0})).unwrap()["run"].as_str().unwrap().to_owned();
    lab.put("run.step", json!({"run":run,"ticks":90,"expectedTick":0})).unwrap();
    let out = lint(&lab, json!({"run":run,"ticks":[0, 90]}));
    let list = told(&out, "moving");
    assert_eq!(list.len(), 1, "{out}");
    let f = list[0];
    assert_eq!((&f["target"], &f["with"]), (&json!("ball"), &json!("shelf")));
    let [from, to, worst] = [&f["ticks"][0], &f["ticks"][1], &f["worstAt"]].map(|v| v.as_u64().unwrap());
    assert!(0 < from && from < worst && worst < to && to < 90, "{f}");
    // Before it gets there nothing is wrong, and it passes the leg closely.
    assert_eq!(told(&lint(&lab, json!({"run":run,"ticks":[0, from - 1]})), "moving").len(), 0);
    let near = lint(&lab, json!({"run":run,"ticks":[0, 90],"near":400}));
    assert!(told(&near, "near").iter().any(|n| n["with"] == "leg"), "{near}");
    assert!(lab.call("scene.lint", json!({"ticks":[0, 5]})).unwrap_err().to_string().contains("run"));
}

#[test]
fn models_over_the_limit_are_named_and_not_measured() {
    let lab = scene(&[TABLE, ("ball", "sphere", [0.2; 3], [0., 0.9, 0.], "")]);
    let few = super::gather::within(&lab.project_root(), &lab.project(), false, 100).unwrap();
    // The table's twelve triangles fit, the ball's do not.
    assert_eq!(few.things.len(), 1);
    assert!(few.left[0].0 == "ball" && few.left[0].1.contains("more than the 100"), "{:?}", few.left);
}

#[test]
fn a_lamp_whose_light_goes_nowhere_is_told() {
    let lab = scene(&[TABLE, ("shade", "box", [0.4; 3], [3., 1., 0.], "")]);
    let light = |id: &str, at: [f64; 3], more: Value| {
        let mut l = json!({"color":"#fff5e0","radius":3,"lumens":200});
        l.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!({"op":"create","id":id,"components":{"Transform":{"translation":at},"Light":l}})
    };
    let down = json!({"spot":{"direction":[0, -1, 0],"inner":20,"outer":40}});
    let ops = json!([
        light("good", [0., 1.5, 0.], json!({})),
        light("shut", [3., 0.95, 0.], json!({})),
        light("lost", [0., 60., 0.], json!({})),
        // Two centimetres above the table, and the same looking up.
        light("pressed", [0., 0.82, 0.], down.clone()),
        light("raised", [0.3, 0.82, 0.], json!({"spot":{"direction":[0, 1, 0],"inner":20,"outer":40},"radius":0.5})),
        // Without shadows its light passes through everything.
        light("ghost", [3., 1., 0.], json!({"shadow":"none"})),
    ]);
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
    let out = lint(&lab, json!({}));
    let mut list: Vec<(&str, &str)> = told(&out, "dark").iter().map(|f| (f["target"].as_str().unwrap(), f["with"].as_str().unwrap_or("-"))).collect();
    list.sort_unstable();
    assert_eq!(list, [("lost", "-"), ("pressed", "table"), ("raised", "-"), ("shut", "shade")], "{out}");
    let shut = told(&out, "dark").into_iter().find(|f| f["target"] == "shut").unwrap();
    assert!((shut["mm"].as_f64().unwrap() - 150.).abs() < 1., "{shut}");
}

#[test]
fn a_collider_is_held_against_what_is_drawn() {
    let lab = scene(&[TABLE]);
    let thing = |id: &str, x: f64, size: [f64; 3], half: [f64; 3]| json!({"op":"create","id":id,"components":{
        "Transform":{"translation":[x, 0.5, 0.]},"Visual":{"kind":"box","size":size,"color":"#808080"},
        "Body":{"kind":"static","shape":{"type":"box","halfExtents":half}}}});
    let ops = json!([
        thing("fits", 5., [1.; 3], [0.5; 3]),
        // A player bumps into nothing 300 mm beside it, or walks 200 mm into it.
        thing("wide", 10., [1.; 3], [0.8, 0.5, 0.5]),
        thing("slim", 15., [1.; 3], [0.3, 0.5, 0.5]),
        thing("slim_too", 20., [1.; 3], [0.3, 0.5, 0.5]),
        // One in an entity of its own, half a metre beside the table.
        json!({"op":"create","id":"alone","components":{"Transform":{"translation":[1.25, 0.4, 0.]},"Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.25, 0.4, 0.5]}}}}),
    ]);
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
    // Much of that is meant, so only somebody who asks is told.
    assert_eq!(told(&lint(&lab, json!({})), "collider").len(), 0);
    let out = lint(&lab, json!({"kinds":["collider"]}));
    let list: Vec<(&str, f64)> = told(&out, "collider").iter().map(|f| (f["target"].as_str().unwrap(), f["mm"].as_f64().unwrap())).collect();
    let right = [("alone", 500.), ("wide", 300.), ("slim", 200.)];
    assert!(list.len() == 3 && list.iter().zip(right).all(|(a, b)| a.0 == b.0 && (a.1 - b.1).abs() < 3.), "{list:?}");
    // Two equal things are one finding.
    assert!(told(&out, "collider")[2]["message"].as_str().unwrap().contains("1 more `box`"), "{out}");
    assert_eq!(out["ok"], true);
}

#[test]
fn a_picture_on_a_model_is_measured_in_the_scene() {
    let lab = Lab::new();
    let source = r#"part("wall", box(1, 1, 0.1).on([0, 0, 0]), { material: material("brick", "brick") })"#;
    lab.build(json!({"id":"wall","source":source,"views":[]})).unwrap();
    let wall = |id: &str, x: f64, scale: [f64; 3]| json!({"op":"create","id":id,"components":{"Transform":{"translation":[x, 0, 0],"scale":scale},"Visual":{"kind":"model","asset":"wall"}}});
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[wall("one", 0., [1.; 3]), wall("two", 5., [2.; 3])]})).unwrap();
    let p = lab.project();
    let things = gather(&lab.project_root(), &p, false).unwrap().things;
    let fine = things[0].skin.as_ref().unwrap();
    let maps = lab.put("model.export", json!({"id":"wall","path":"dist/wall.glb"})).unwrap();
    let told = maps["contents"]["texels"]["middle"].as_f64().unwrap();
    // The scene and the export measure the same, but for what the asset's own
    // copy of the picture lost.
    assert!(fine.bare == 0. && fine.pulled < 0.01, "{fine:?}");
    let share = fine.texels.unwrap() / told;
    assert!([1., 0.5, 0.25].iter().any(|s| (share / s - 1.).abs() < 0.02), "{fine:?} {told}");
}
