//! Levels of built and of imported models, as the importer and the player
//! read them, and what `model.compare` says of them.
use super::{
    mesh,
    tests::{Lab, code},
};
use art::visual::Imported;
use crate::kernel::compare::{Ask, compare};
use pe_importers::model::pipeline::prep;
use serde_json::{Value, json};

const POT: &str = r##"
const clay = material("clay", { color: "#a65f3d" }), brass = material("brass")
const pot = part("pot", cylinder(0.3, 0.6).bevel("all", 0.06).on([0, 0, 0]).paint(brass, "top"), { material: clay })
part("lid", sphere(0.16).scale([1, 0.3, 1]).at([0, 0.62, 0]), { parent: pot, material: brass, joint: slider({ axis: "y", limits: [0, 0.3] }) })
"##;

pub fn asset(lab: &Lab, id: &str) -> (world::Asset, Vec<u8>, Imported) {
    let a = lab.project().assets[id].clone();
    let bytes = engine::assets::bytes(&lab.project_root(), &a).unwrap();
    let model = prep::imported(&a, &bytes).unwrap();
    (a, bytes, model)
}
pub fn import(lab: &Lab, id: &str, file: &[u8]) {
    std::fs::create_dir_all(lab.project_root().join("assets")).unwrap();
    std::fs::write(lab.project_root().join("assets/in.glb"), file).unwrap();
    lab.put("asset.import", json!({"base":lab.head(),"id":id,"path":"assets/in.glb","author":"Test","license":"CC0-1.0","distribute":true})).unwrap();
}
/// The player picks by these, from fine to coarse.
fn sizes(m: &Imported) -> Vec<f32> {
    m.model.steps.iter().map(|s| s.below).chain(m.model.detail.as_ref().map(|d| d.threshold)).collect()
}

#[test]
fn a_recipe_with_levels_makes_an_asset_that_has_them() {
    let lab = Lab::new();
    let source = format!("{POT}finish({{ levels: [900, {{ triangles: 200, error: 0.2 }}] }})");
    let out = lab.build(json!({"id":"pot","source":source,"quality":"draft","views":[]})).unwrap();
    println!("{:#}", out["levels"]);
    let rows = out["levels"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let (asset, _, model) = asset(&lab, "pot");
    assert_eq!(asset.settings["levels"]["rows"], out["levels"]);
    assert_eq!(mesh::count(&model), 3);
    for (level, most) in [(0, usize::MAX), (1, 900), (2, 200)] {
        let read = mesh::read(&model, level).unwrap();
        assert!(read.set.triangles() <= most);
        if level > 0 {
            assert_eq!(rows[level - 1]["triangles"], read.set.triangles());
            // What was measured while making it is what the asset has.
            let fine = mesh::read(&model, 0).unwrap();
            let r = compare(&fine.set, &read.set, &Ask::default()).unwrap();
            let told = rows[level - 1]["error"].as_f64().unwrap();
            assert!((r.surface.hausdorff - told).abs() < 0.15 * told + 1e-4, "{} against {told}", r.surface.hausdorff);
            assert_eq!(r.low.open_edges, 0);
        }
    }
    // Without them the same recipe gets a level that fits it.
    let out = lab.build(json!({"id":"pot","source":POT,"quality":"draft","views":[]})).unwrap();
    let (asset, _, model) = self::asset(&lab, "pot");
    assert_eq!((asset.settings["levels"]["rows"].as_array().unwrap().len(), mesh::count(&model)), (1, 2));
    assert!(out["levels"][0]["goodTo"].as_u64() > Some(100), "{:#}", out["levels"]);
}

#[test]
fn an_imported_model_gets_levels_in_place_and_keeps_the_rest() {
    let lab = Lab::new();
    import(&lab, "eye", include_bytes!("../../../tests/fixtures/shading.assets/eye.glb"));
    let (was, _, before) = asset(&lab, "eye");
    let out = lab.put("model.levels", json!({"base":lab.head(),"id":"eye","levels":[1500, 400, {"triangles":100,"shell":false}],"hull":"convex"})).unwrap();
    println!("{out:#}");
    let (now, _, after) = asset(&lab, "eye");
    assert_eq!((&now.author, &now.license, now.distribute), (&was.author, &was.license, was.distribute));
    assert_eq!((now.format.as_str(), &now.digest), ("model", &json!(out["digest"]).as_str().unwrap().to_owned()));
    assert_eq!(after.model.pieces.len(), before.model.pieces.len());
    for (a, b) in after.model.pieces.iter().zip(&before.model.pieces) {
        assert_eq!((a.material.texture, a.node, &a.material_name), (b.material.texture, b.node, &b.material_name));
    }
    let same = compare(&mesh::read(&before, 0).unwrap().set, &mesh::read(&after, 0).unwrap().set, &Ask::default()).unwrap();
    assert!(same.surface.hausdorff < 1e-6, "the finest level changed");
    let sizes = sizes(&after);
    assert!(sizes.len() == 3 && sizes.is_sorted_by(|a, b| a > b), "{sizes:?}");
    for level in 1..4 {
        let r = compare(&mesh::read(&after, 0).unwrap().set, &mesh::read(&after, level).unwrap().set, &Ask::default()).unwrap();
        println!("{level}: {} {:?}", r.verdict, r.uvs[0].shift);
        assert!(r.uvs[0].shift.unwrap().median < 0.01, "{:?}", r.uvs);
    }
    let hull = &out["hull"]["shapes"][0]["shape"];
    assert!(hull.is_object(), "{out}");

    // Once more, with others, replaces them.
    lab.put("model.levels", json!({"base":lab.head(),"id":"eye","levels":[800]})).unwrap();
    let (_, _, again) = asset(&lab, "eye");
    assert_eq!(mesh::count(&again), 2);
    assert_eq!(mesh::read(&again, 0).unwrap().set.triangles(), mesh::read(&after, 0).unwrap().set.triangles());
}

#[test]
fn a_skinned_import_keeps_its_joints_in_every_level() {
    let lab = Lab::new();
    import(&lab, "bar", include_bytes!("../../../tests/fixtures/path-tracer.assets/bar.glb"));
    lab.put("model.levels", json!({"base":lab.head(),"id":"bar","levels":[600, 120]})).unwrap();
    let (_, _, model) = asset(&lab, "bar");
    for level in 1..3 {
        let out = lab.call("model.compare", json!({"high":"bar","low":{"level":level}})).unwrap();
        println!("{level}: {} skin {}", out["verdict"], out["skin"]);
        assert!(out["skin"].as_f64().unwrap() < 0.15, "{}", out["skin"]);
        for p in &mesh::read(&model, level).unwrap().set.pieces {
            assert!(p.mesh.weights.iter().all(|w| (w.iter().sum::<f32>() - 1.).abs() < 1e-3));
        }
    }
}

/// Boxes and planks that only lie beside each other are the common case, and
/// each needs its twelve triangles.
const CRATE: &str = r##"
const wood = material("wood", { color: "#c49a5a" }), iron = material("iron", { color: "#30343a" })
const slats = []
for (let y = 0; y < 5; y++) for (const side of [0, 90, 180, 270]) slats.push(box(0.95, 0.17, 0.02).bevel("all", 0.004).at([0, 0.1 + y * 0.2, -0.49]).turn([0, side, 0]))
part("slats", union(...slats), { material: wood })
part("floor", box(0.98, 0.02, 0.98).bevel("all", 0.004).on([0, 0, 0]), { material: wood })
const nails = []
for (let y = 0; y < 5; y++) for (const x of [-0.44, 0.44]) nails.push(cylinder(0.004, 0.004).turn([90, 0, 0]).at([x, 0.1 + y * 0.2, -0.5025]))
part("nails", union(...nails), { material: iron })
"##;
#[test]
fn loose_planks_are_whole_from_afar_without_being_asked_for() {
    let lab = Lab::new();
    let out = lab.build(json!({"id":"crate","source":CRATE,"quality":"draft","views":[]})).unwrap();
    println!("{:#}", out["levels"]);
    let (_, _, model) = asset(&lab, "crate");
    let last = mesh::count(&model) - 1;
    let [high, low] = [0, last].map(|l| mesh::read(&model, l).unwrap().set);
    assert!(last > 0 && low.triangles() * 2 < high.triangles(), "{} of {}", low.triangles(), high.triangles());
    let r = compare(&high, &low, &Ask::default()).unwrap();
    assert_eq!((r.low.open_edges, r.materials.inside_out), (0, 0.), "{}", r.verdict);
    // It takes over at the size it is good to, and that is of use.
    let below = sizes(&model)[last - 1];
    assert!(below > 100. && below <= r.good_to as f32 * 1.05, "{below}: {}", r.verdict);
}

/// The second build only changes a colour, and so do the levels it finds.
#[test]
fn a_new_colour_keeps_the_levels_and_a_new_shape_does_not() {
    let lab = Lab::new();
    let build = |lab: &Lab, text: &str| {
        let out = lab.build(json!({"id":"crate","source":text,"quality":"draft","views":[]})).unwrap();
        let kept = out["ms"]["reused"].as_str().unwrap().ends_with("levels");
        (kept, out["levels"].clone(), asset(lab, "crate").0.digest)
    };
    let red = CRATE.replace("#c49a5a", "#a03020");
    let first = build(&lab, CRATE);
    let second = build(&lab, &red);
    assert!(!first.0 && second.0 && first.1 == second.1 && first.2 != second.2);
    // Another project has nothing to go by and gets the same bytes.
    assert_eq!(build(&Lab::new(), &red).2, second.2);
    let changes = [
        CRATE.replace("0.95, 0.17", "0.94, 0.17"),
        // Another material on the floor, and other levels.
        CRATE.replace("on([0, 0, 0]), { material: wood }", "on([0, 0, 0]), { material: iron }"),
        format!("{CRATE}finish({{ levels: [500] }})"),
        format!("{CRATE}finish({{ levels: [{{ triangles: 500, maps: true }}] }})"),
        format!("{CRATE}finish({{ levels: [{{ triangles: 500, error: 0.01 }}] }})"),
    ];
    for text in &changes {
        assert!(!build(&lab, text).0, "{text}");
        assert!(build(&lab, text).0, "{text}");
    }
}

/// Wide faces of a large model have their colour in the vertices. It decides
/// nothing about a level with maps, and one without them may lose it.
#[test]
fn a_new_paint_keeps_the_levels_that_have_maps() {
    let source = |color: &str, level: &str| format!(r##"
const red = material("red", "wood", {{ color: "{color}", dirt: 0.4 }}), blue = material("blue", "wood", {{ color: "#2040a0", dirt: 0.4 }})
const pegs = [0, 1, 2, 3].map((i) => box(2, 5, 2).bevel("all", mm(40)).on([i * 3, 0.3, 0]).paint(i % 2 ? red : blue))
part("rack", union(box(12, 0.4, 3).on([4.5, 0, 0]).paint(blue), ...pegs))
finish({{ levels: [{level}] }})"##);
    for (level, keeps) in [("{ triangles: 60, maps: true }", true), ("{ triangles: 80, shell: true }", true), ("{ triangles: 60, shell: false }", false)] {
        let lab = Lab::new();
        let build = |color: &str| lab.build(json!({"id":"rack","source":source(color, level),"quality":"draft","views":[]})).unwrap()["ms"]["reused"].as_str().unwrap().ends_with("levels");
        assert!(!build("#a02020"));
        assert_eq!(build("#20a020"), keeps, "{level}");
    }
}

/// Both would be good to any size, and the asset holds sizes up to 8192.
#[test]
fn a_flat_model_may_have_several_levels_that_are_perfect() {
    let lab = Lab::new();
    let source = "part(\"slab\", box(3, 0.2, 2).subdivide(5, { keep: \"all\" }))";
    let out = lab.build(json!({"id":"slab","source":source,"quality":"draft","views":[]})).unwrap();
    let rows = out["levels"].as_array().unwrap();
    assert!(rows.len() == 2 && rows.iter().all(|r| r["goodTo"].as_u64().unwrap() > 8192), "{rows:?}");
    let sizes = sizes(&asset(&lab, "slab").2);
    assert!(sizes.len() == 2 && sizes[0] > sizes[1] && sizes[1] > 8000., "{sizes:?}");
}

#[test]
fn what_will_not_please_is_said_beforehand() {
    let lab = Lab::new();
    let said = |a: Value| lab.build(a).unwrap()["notices"].to_string();
    let source = format!("{CRATE}finish({{ levels: [{{ triangles: 70, shell: false }}] }})");
    let torn = said(json!({"id":"crate","source":source,"quality":"draft","views":[]}));
    assert!(torn.contains("Level 1 is torn") || torn.contains("Level 1 is good to only"), "{torn}");
    assert!(!torn.contains("take longer"), "{torn}");
    let ball = "part(\"ball\", sphere(0.5, { segments: 200 }))";
    let long = lab.build(json!({"id":"ball","source":ball,"quality":"draft","views":[]})).unwrap();
    assert!(long["notices"].to_string().contains("The full build will take longer") && long["levels"].is_null(), "{long}");
}

/// A coat gets its levels unasked, and the last one is bare. What the asset
/// holds is read back, since the importer makes a coarse mesh of its own.
#[test]
fn far_away_a_coat_is_gone_from_the_asset() {
    let lab = Lab::new();
    let source = "part(\"egg\", ellipsoid(0.22, 0.34, 0.2).on([0, 0, 0]), { coat: { kind: \"fur\", length: 0.04, triangles: 9000 } })";
    let out = lab.build(json!({"id":"egg","source":source,"quality":"draft","views":[]})).unwrap();
    let rows = out["levels"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{out}");
    let (_, _, model) = asset(&lab, "egg");
    let coat = |level: usize| {
        let set = mesh::read(&model, level).unwrap().set;
        let is = |m: &u32| crate::kernel::glb::is_coat(&set.materials[*m as usize]);
        let count = set.pieces.iter().flat_map(|p| &p.mesh.materials).filter(|m| is(m)).count();
        (count, set.triangles())
    };
    let [near, thin, bare] = [0, 1, 2].map(coat);
    assert!(near.0 > 5000 && thin.0 * 3 > near.0 && thin.0 < near.0, "{near:?} {thin:?}");
    // One triangle without a size holds its place.
    assert_eq!(bare, (1, rows[1]["triangles"].as_u64().unwrap() as usize + 1));
}

/// Each level at the size at which the player takes it: feathers and fur, from
/// the side and from the front. The limits are what was measured in December
/// 2026 less 0.04 and 1.5 decibels. Lower ones need a look at the pictures.
#[test]
fn a_coat_looks_the_same_where_a_level_takes_over() {
    use super::sides::{Side, alike};
    use crate::kernel::preview::Lens;
    let mut bad = vec![];
    for (id, source, limits) in [
        ("duck", include_str!("../recipes/duck.psy"), [[[0.79, 22.2], [0.83, 23.7]], [[0.84, 19.7], [0.82, 18.7]]]),
        ("guinea_pig", include_str!("../recipes/guinea_pig.psy"), [[[0.79, 26.3], [0.84, 25.6]], [[0.67, 17.1], [0.73, 18.1]]]),
    ] {
        let lab = Lab::new();
        lab.build(json!({"id":id,"source":source,"quality":"draft","views":[]})).unwrap();
        let (a, bytes, model) = asset(&lab, id);
        let side = |level| Side::stored(lab.project(), id, level, a.clone(), bytes.clone(), &model).unwrap();
        let high = side(0);
        let sizes = sizes(&model);
        assert_eq!(sizes.len(), limits.len());
        for (k, (size, limits)) in sizes.iter().zip(limits).enumerate() {
            let found = alike([&high, &side(k + 1)], &[Lens::Right, Lens::Front], f64::from(*size));
            println!("{id} level {} at {size} pixels: {found:.3?}", k + 1);
            if found.iter().zip(limits).any(|(f, l)| f[0] < l[0] || f[1] < l[1]) {
                bad.push(format!("{id} level {} at {size} pixels has {found:.3?}, and {limits:?} is the least", k + 1));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

#[test]
fn any_two_models_can_be_compared() {
    let lab = Lab::new();
    let box_ = |w: f64| format!("part(\"b\", box({w}, 1, 1).on([0, 0, 0]))");
    lab.build(json!({"id":"a","source":box_(1.),"quality":"draft","views":[]})).unwrap();
    lab.build(json!({"id":"b","source":box_(1.2),"quality":"draft","views":[]})).unwrap();
    let ask = json!({"high":"a","low":"b","pixels":400});
    let out = lab.call("model.compare", ask.clone()).unwrap();
    println!("{}", serde_json::to_string_pretty(&out).unwrap());
    assert!((out["surface"]["hausdorff"].as_f64().unwrap() - 0.1).abs() < 1e-3);
    assert_eq!((&out["good"], &out["low"]["model"]), (&json!(false), &json!("b")));
    assert_eq!(out, lab.call("model.compare", ask).unwrap());
    // Raw lists, and an earlier revision of the same model.
    let raw = json!({"mesh":{"positions":[[0,0,0],[1,0,0],[0,1,0],[0,0,1]],"triangles":[[0,2,1],[0,1,3],[0,3,2],[1,2,3]]}});
    assert_eq!(lab.call("model.compare", json!({"high":raw,"low":raw})).unwrap()["surface"]["chamfer"], json!(0.));
    let old = lab.head();
    lab.build(json!({"id":"a","source":box_(2.),"quality":"draft","views":[]})).unwrap();
    let out = lab.call("model.compare", json!({"high":{"id":"a","revision":old},"low":"a"})).unwrap();
    assert!((out["surface"]["hausdorff"].as_f64().unwrap() - 0.5).abs() < 1e-3, "{}", out["surface"]);
}

#[test]
fn mistakes_say_what_to_do() {
    let lab = Lab::new();
    lab.build(json!({"id":"pot","source":POT,"quality":"draft","views":[]})).unwrap();
    import(&lab, "eye", include_bytes!("../../../tests/fixtures/shading.assets/eye.glb"));
    let set = |a: Value| lab.put("model.levels", { let mut a = a; a["base"] = json!(lab.head()); a }).unwrap_err();
    let look = |a: Value| lab.call("model.compare", a).unwrap_err();
    for (e, want) in [
        (set(json!({"id":"pot","levels":[500]})), "levels_in_recipe"),
        (set(json!({"id":"none","levels":[500]})), "unknown_model"),
        (set(json!({"id":"eye","levels":[9_000_000]})), "levels_order"),
        (set(json!({"id":"eye","levels":[{"triangle":3}]})), "levels_open"),
        (set(json!({"id":"eye","levels":[100, 400]})), "levels_order"),
        (look(json!({"high":"eye","low":{"level":7}})), "no_such_level"),
        (look(json!({"high":"eye","low":{"lod":1}})), "bad_side"),
    ] {
        let told = engine::error::message("model.levels", &e);
        println!("{told}");
        assert_eq!(code(&e), want);
        assert!(told["fix"].is_string(), "{told}");
    }
}

/// Both ways of writing one recipe's levels hold the same number of triangles.
#[test]
fn an_exported_model_carries_its_levels() {
    let lab = Lab::new();
    lab.build(json!({"id":"pot","source":format!("{POT}finish({{ levels: [900, 200] }})"),"quality":"draft","views":[]})).unwrap();
    let send = |a: Value| {
        let mut a = a;
        (a["id"], a["path"], a["replace"]) = (json!("pot"), json!("dist/pot.glb"), json!(true));
        let out = lab.put("model.export", a).unwrap();
        (out, std::fs::read(lab.project_root().join("dist/pot.glb")).unwrap())
    };
    let (out, all) = send(json!({}));
    assert_eq!(out["levels"].as_array().unwrap().len(), 2);
    let text = |f: &[u8]| String::from_utf8_lossy(f).contains("MSFT_lod");
    assert!(text(&all) && !text(&send(json!({"levels":false})).1));
    let (one, file) = send(json!({"level":2}));
    // Read by the importer, which shows the full model of the first file and
    // the cheap one of the second.
    let triangles = |f: &[u8]| pe_importers::model::pipeline::import_local("pot.glb", f, &json!({"mergeStatic":false})).unwrap().1["triangles"].as_u64().unwrap();
    assert_eq!(json!(triangles(&file)), one["levels"][0]);
    assert_eq!(json!(triangles(&all)), out["triangles"]);
}

#[test]
fn lists_of_numbers_become_a_model() {
    let lab = Lab::new();
    let cube = json!({"positions":[0,0,0, 1,0,0, 1,1,0, 0,1,0, 0,0,1, 1,0,1, 1,1,1, 0,1,1],
        "triangles":[0,2,1, 0,3,2, 4,5,6, 4,6,7, 0,1,5, 0,5,4, 3,7,6, 3,6,2, 0,4,7, 0,7,3, 1,2,6, 1,6,5],
        "materials":[0,0,0,0,0,0,1,1,0,0,0,0]});
    let ask = json!({"base":lab.head(),"id":"cube","mesh":cube,"materials":[{"name":"side","color":"#804020"},{"name":"top","color":"#20c040","roughness":0.3}]});
    let out = lab.put("model.mesh", ask.clone()).unwrap();
    println!("{out:#}");
    let (_, _, model) = asset(&lab, "cube");
    let names: Vec<_> = model.model.pieces.iter().map(|p| p.material_name.clone().unwrap()).collect();
    assert_eq!(names, ["side", "top"]);
    let set = mesh::read(&model, 0).unwrap().set;
    assert_eq!((set.pieces.len(), set.triangles(), set.vertices()), (1, 12, 24));
    assert!((set.whole().volume() - 1.).abs() < 1e-6);

    let mut bad = ask;
    bad["base"] = json!(lab.head());
    bad["mesh"]["triangles"][0] = json!(9);
    let told = engine::error::message("model.mesh", &lab.put("model.mesh", bad).unwrap_err());
    assert!(told["fix"].is_string() && told["message"].as_str().unwrap().contains('9'), "{told}");
}

/// A row for each view, and nothing when nothing is asked for.
#[test]
fn a_comparison_shows_both_and_a_map() {
    let lab = Lab::new();
    lab.build(json!({"id":"pot","source":format!("{POT}finish({{ levels: [900, 120] }})"),"quality":"draft","views":[]})).unwrap();
    let ask = |more: Value| {
        let mut a = json!({"high":"pot","low":{"level":2}});
        more.as_object().unwrap().iter().for_each(|(k, v)| a[k] = v.clone());
        lab.call("model.compare", a)
    };
    let size = |out: &Value| image::image_dimensions(out["previews"][0].as_str().unwrap()).unwrap();
    let all = ask(json!({})).unwrap();
    super::tests::keep(&all, "levels_compare");
    // Three sides and the worst place.
    assert_eq!(size(&all), (3 * 400 + 4, 4 * 400 + 6));
    assert!(all["thumbnails"][0].is_string());
    let (to, off) = (all["heat"]["to"].as_f64().unwrap(), all["surface"]["visible"]["p99"].as_f64().unwrap());
    assert!(to >= off && to < off * 20., "{to} for {off}");
    let one = ask(json!({"views":[{"view":"top","wireframe":true}],"heatTo":0.05})).unwrap();
    assert_eq!((size(&one), &one["heat"]["to"]), ((3 * 480 + 4, 480), &json!(0.05)));
    let none = ask(json!({"views":[]})).unwrap();
    assert!(none.get("previews").is_none() && none.get("heat").is_none());
    assert_eq!(none["surface"], all["surface"]);
    for (a, want) in [(json!({"look":"game","views":[{"view":"hero","pose":{"lid":0.1}}]}), "quick_only"), (json!({"views":["behind"]}), "unknown_view"), (json!({"look":"film"}), "unknown_look")] {
        assert_eq!(code(&ask(a).unwrap_err()), want);
    }
    // Without a player the quick pictures come, and why.
    super::game::NO_PLAYER.set(true);
    let out = ask(json!({"look":"game","views":["hero"]})).unwrap();
    super::game::NO_PLAYER.set(false);
    assert_eq!(out["look"], "quick");
    assert!(out["game"]["fix"].is_string() && out["previews"][0].is_string(), "{out}");
}

/// What the player gets for a comparison is one level and nothing else.
#[test]
fn a_level_alone_is_a_whole_model() {
    let lab = Lab::new();
    import(&lab, "bar", include_bytes!("../../../tests/fixtures/path-tracer.assets/bar.glb"));
    lab.put("model.levels", json!({"base":lab.head(),"id":"bar","levels":[600, 120]})).unwrap();
    let (a, bytes, model) = asset(&lab, "bar");
    for level in 0..3 {
        let only = prep::levels::only(&a, &bytes, level).unwrap();
        let one = prep::imported(&world::Asset { digest: world::digest(&only), bytes: only.len(), ..a.clone() }, &only).unwrap();
        assert_eq!(mesh::count(&one), 1);
        let [x, y] = [mesh::read(&model, level).unwrap().set, mesh::read(&one, 0).unwrap().set];
        assert_eq!((x.triangles(), x.vertices()), (y.triangles(), y.vertices()));
        assert!(compare(&x, &y, &Ask::default()).unwrap().surface.hausdorff < 1e-9);
        assert_eq!((one.model.rig.skins.len(), one.stream.keys.len()), (model.model.rig.skins.len(), model.stream.keys.len()));
    }
    assert!(prep::levels::only(&a, &bytes, 3).is_err());
}
