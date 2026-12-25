//! `look: "game"`. What needs the native player and a graphics device is left
//! out, with a line that says so, where there is no player.
use super::{game, pictures, stored, tests::Lab};
use engine::{assets, desktop};
use crate::kernel::preview::plan;
use serde_json::{Value, json};

const SAFE: &str = "material(\"shell\", \"steel\")
part(\"body\", box(0.5, 0.6, 0.4).cut(box(0.44, 0.54, 0.4).move([0, 0, -0.03])).on([0, 0, 0]), { material: \"shell\" })
part(\"door\", box(0.5, 0.6, 0.03).at([0, 0.3, -0.216]), { material: material(\"door\", \"paint\", { color: \"#b02818\" }), parent: \"body\", joint: hinge({ at: [-0.25, 0.3, -0.2], axis: \"y\", limits: [-110, 0] }) })";

fn player() -> bool {
    let found = desktop::local().is_ok();
    if found {
        card_turn::take_all();
    }
    if !found {
        println!("no native player, so nothing was drawn by the game's renderer");
    }
    found
}
fn sheet(out: &Value) -> image::RgbaImage {
    let list = out["previews"].as_array().unwrap();
    assert_eq!(list.len(), 1, "{out}");
    image::open(list[0].as_str().unwrap()).unwrap().to_rgba8()
}
/// `LOOK=/some/folder` keeps the pictures to look at.
fn keep(p: &image::RgbaImage, name: &str) -> image::RgbaImage {
    if let Ok(to) = std::env::var("LOOK") {
        p.save(format!("{to}/{name}.png")).unwrap();
    }
    p.clone()
}
/// The mean difference of a colour channel, of 255.
fn apart(a: &image::RgbaImage, b: &image::RgbaImage) -> f64 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.as_raw().len() as f64
}
/// Two traced pictures with the same settings. The samples are the same to the
/// bit, but on Vulkan the noise filter gives one of two results for them, which
/// differ in the last digit of a float. It changes between them at any moment,
/// and then one or two of nearly two million values round to the next step.
fn same_trace(a: &image::RgbaImage, b: &image::RgbaImage, what: &str) {
    assert_eq!(a.dimensions(), b.dimensions(), "{what}");
    let off: Vec<_> = a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| a.abs_diff(*b)).filter(|d| *d > 0).collect();
    let most = off.iter().max().copied().unwrap_or(0);
    println!("{what}: {} values differ, by {most} at most", off.len());
    assert!(most <= 1 && off.len() <= 12, "{what}: {} values differ, by up to {most} of 255", off.len());
}

#[test]
fn without_a_player_the_quick_pictures_come_and_the_answer_says_so() {
    let lab = Lab::new();
    game::NO_PLAYER.set(true);
    let built = lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","look":"game","views":["hero"]})).unwrap();
    let ask = |look: &str| lab.call("model.inspect", json!({"id":"safe","views":["hero"],"look":look}));
    let (shown, quick) = (ask("game").unwrap(), ask("quick").unwrap());
    game::NO_PLAYER.set(false);
    for out in [&built, &shown] {
        assert_eq!(out["look"], "quick", "{out}");
        assert!(out["game"]["missing"].is_string() && out["game"]["why"].as_str().unwrap().contains("native player"), "{out}");
        assert!(out["game"]["fix"].is_string());
    }
    assert!(quick["game"].is_null() && quick["look"].is_null());
    assert_eq!(sheet(&shown), sheet(&quick));
    // A cut is no fault of the machine, so the answer is a refusal.
    let cut = json!({"id":"safe","look":"game","views":[{"view":"front","section":{"axis":"x","at":0}}]});
    assert!(format!("{:?}", lab.call("model.inspect", cut).unwrap_err()).contains("quick_only"));
    let layer = json!({"id":"safe","look":"game","mask":"edges"});
    assert!(format!("{:?}", lab.call("model.inspect", layer).unwrap_err()).contains("quick_only"));
    let odd = lab.call("model.inspect", json!({"id":"safe","look":"film"})).unwrap_err();
    assert!(format!("{odd:?}").contains("quick"), "{odd:?}");
}

#[test]
fn a_pose_moves_pieces_of_the_stored_asset() {
    let lab = Lab::new();
    lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","views":[]})).unwrap();
    let p = lab.project();
    let (record, asset) = (stored(&p, "safe", "head").unwrap(), &p.assets["safe"]);
    let doc = crate::kernel::recipe::run(&record.source, &Default::default()).unwrap();
    let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    let owners = super::place::owners(&model, asset, &assets::bytes(&lab.project_root(), asset).unwrap()).unwrap();
    let ask = json!({"views":["hero",{"view":"hero","pose":{"door":-90}},{"view":"hero","focus":["door"]}]});
    let plan = plan(&model, &pictures::shots(&model, &ask, &[]).unwrap(), [320; 2]).unwrap();
    let list = |k: usize| game::bodies(&model, &plan.stands[k], &owners).unwrap();
    let (shut, open, door) = (list(0), list(1), list(2));
    assert_eq!((shut.len(), open.len(), door.len()), (2, 2, 1));
    assert!(shut.iter().all(|b| b.0.abs_diff_eq(glam::DAffine3::IDENTITY, 1e-9)));
    // The hinge stays where it is, and the pieces stay the same.
    let pin = glam::DVec3::new(-0.25, 0.3, -0.2);
    assert!(open[1].0.transform_point3(pin).distance(pin) < 1e-9 && !open[1].0.abs_diff_eq(glam::DAffine3::IDENTITY, 0.1));
    assert_eq!(shut.iter().map(|b| b.1).collect::<Vec<_>>(), open.iter().map(|b| b.1).collect::<Vec<_>>());
    assert_eq!((door[0].1, shut[0].1 & shut[1].1), (shut[1].1, 0));
}

/// A material of the project with a shader and an image parameter of its own.
#[test]
fn a_material_of_the_project_is_drawn_as_itself() {
    const TANK: &str = "const hull = material(\"hull\", { shared: \"stripes_red\" })
part(\"tank\", box(1, 0.8, 1).on([0, 0, 0]), { material: hull })
part(\"cap\", box(0.3, 0.1, 0.3).on([0, 0.8, 0]), { material: material(\"brass\") })
part(\"lid\", box(0.3, 0.02, 0.3).at([0, 0.92, 0]), { material: hull, parent: \"cap\", joint: hinge({ at: [0, 0.9, 0.15], axis: \"x\", limits: [0, 90] }) })";
    let lab = Lab::new();
    // The colour outside the shader is green, and no quick picture has stripes.
    let master = json!({"color":"#30a040","roughness":0.7,"metallic":0.0,"functions":["band"],
        "params":{"dark":{"kind":"color","default":"#101018"},"light":{"kind":"color","default":"#e8e8e8"}},
        "surface":"var o = oe_surface(p); o.base = mix(params.dark, params.light, band(p.position.y)); return o;"});
    let ops = json!([
        {"op":"material.function","id":"band","function":{"params":[{"name":"y","type":"f32"}],"returns":"f32","body":"return step(0.5, fract(y * 5.0));"}},
        {"op":"material.set","id":"stripes","material":master},
        {"op":"material.set","id":"never_used","material":{"color":"#ffffff"}},
        {"op":"material.instance","id":"stripes_red","instance":{"parent":"stripes","params":{"light":"#e01818"}}},
    ]);
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
    lab.build(json!({"id":"tank","source":TANK,"quality":"draft","views":[]})).unwrap();
    let ask = |look: &str, pose: Value| lab.look(json!({"id":"tank","look":look,"views":[{"view":"front","pose":pose}]}));
    let quick = ask("quick", json!({}));
    let said = quick["notices"].to_string();
    assert!(said.contains("stand-in") && said.contains("look: \\\"game\\\""), "{said}");
    if !player() {
        return;
    }
    // Reds and darks take turns up the front. A lid that turns moves pieces.
    for (name, pose) in [("shared", json!({})), ("shared-open", json!({"lid":80}))] {
        let out = ask("game", pose);
        assert_eq!(out["look"], "game", "{out}");
        assert!(!out["notices"].to_string().contains("stand-in"), "{}", out["notices"]);
        let p = keep(&sheet(&out), name);
        let red: Vec<bool> = (p.height() / 3..p.height() * 4 / 5).map(|y| p.get_pixel(p.width() / 2, y).0).map(|c| c[0] > 90 && c[0] > c[1] * 2).collect();
        let turns = red.windows(2).filter(|w| w[0] != w[1]).count();
        assert!((3..=8).contains(&turns), "{turns} turns of colour");
        assert!(!p.pixels().any(|c| c.0[1] > 90 && c.0[1] > c.0[0].saturating_mul(2)), "the stand-in's green");
    }
    // A part alone needs an asset of its own, which has to find the material too.
    let out = lab.look(json!({"id":"tank","look":"game","views":[{"view":"front","focus":["tank"]}]}));
    let p = keep(&sheet(&out), "shared-alone");
    assert!(p.pixels().filter(|c| c.0[0] > 90 && c.0[0] > c.0[1].saturating_mul(2)).count() > 5000, "{}", out["game"]);
    let lone = lab.build(json!({"id":"tank","look":"game","views":["hero"]})).unwrap();
    assert!(lone["look"] == "game" && !lone["notices"].to_string().contains("stand-in"), "{}", lone["notices"]);
    keep(&sheet(&lone), "shared-build");
}

/// An image of the project goes along, also to a part that is drawn alone.
#[test]
fn a_material_of_the_project_brings_its_image() {
    if !player() {
        return;
    }
    let lab = Lab::new();
    let checks = image::RgbImage::from_fn(256, 256, |x, y| image::Rgb(if (x / 128 + y / 128) % 2 == 0 { [230, 30, 30] } else { [30, 30, 230] }));
    let folder = lab.project_root().join("assets");
    std::fs::create_dir_all(&folder).unwrap();
    checks.save(folder.join("checks.png")).unwrap();
    lab.put("asset.import", json!({"base":lab.head(),"id":"checks","path":"assets/checks.png","license":"CC0-1.0","author":"test","distribute":true,"settings":{"kind":"surface"}})).unwrap();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"material.set","id":"tiles","material":{"baseSurface":"checks","roughness":0.8,"repeat":2.0}}]})).unwrap();
    let source = "part(\"a\", box(1, 1, 1).on([0, 0, 0]), { material: material(\"m\", { shared: \"tiles\" }) })
part(\"b\", box(0.2, 0.2, 0.2).on([0, 1, 0]), { material: material(\"rubber\") })";
    lab.build(json!({"id":"cube","source":source,"quality":"draft","views":[]})).unwrap();
    for (name, view) in [("image", json!({"view":"front"})), ("image-alone", json!({"view":"front","focus":["a"]}))] {
        let out = lab.look(json!({"id":"cube","look":"game","views":[view]}));
        let p = keep(&sheet(&out), name);
        let count = |k: usize| p.pixels().filter(|c| c.0[k] > 80 && c.0[k] > c.0[2 - k].saturating_mul(2)).count() as f64;
        let (red, blue) = (count(0), count(2));
        assert!(red > 2e4 && (red / blue - 1.).abs() < 0.2, "{name}: {red} red, {blue} blue");
    }
}

/// The one proof that counts: the same model placed in a new project and
/// captured through the same camera by `render.capture` is the same picture.
#[test]
fn the_picture_is_the_one_the_game_draws() {
    if !player() {
        return;
    }
    let lab = Lab::new();
    lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","views":[]})).unwrap();
    let first = lab.head();
    lab.build(json!({"id":"safe","source":SAFE.replace("#b02818", "#1840b0"),"quality":"draft","views":[]})).unwrap();
    let before = (lab.head(), lab.project());
    let look = |rev: &str, views: Value| {
        let out = lab.call("model.inspect", json!({"id":"safe","revision":rev,"look":"game","views":views})).unwrap();
        assert_eq!((&out["look"], &out["game"]["renderer"]), (&json!("game"), &json!("native player")), "{out}");
        println!("{}", out["game"]);
        keep(&sheet(&out), &format!("{rev}-{}", views[0]["pose"]["door"]))
    };
    let one = json!([{"view":"hero","label":"x"}]);
    let (now, then) = (look(&before.0, one.clone()), look(&first, one.clone()));
    let open = look(&first, json!([{"view":"hero","label":"x","pose":{"door":-90}}]));
    assert!(apart(&now, &then) > 2., "an earlier revision has its own colour");
    assert!(apart(&open, &then) > 2., "the door stands open");
    assert_eq!((lab.head(), lab.project()), before, "looking changes nothing");
    assert!(lab.project().scene.entities.len() == 1);

    // The same in a scene of the project itself.
    let p = &before.1;
    let doc = crate::kernel::recipe::run(&stored(p, "safe", "head").unwrap().source, &Default::default()).unwrap();
    let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    let edge = pictures::edge(1);
    let plan = plan(&model, &pictures::shots(&model, &json!({"views":one}), &[]).unwrap(), [edge; 2]).unwrap();
    let low = plan.stands[0].bounds;
    let at = glam::DVec3::new(-low.center().x, -low.min.y, -low.center().z);
    lab.build(json!({"id":"safe","quality":"draft","views":[],"place":{"as":"safe","at":at.to_array(),"fixed":true}})).unwrap();
    let ground = json!({"op":"game.set","field":"terrain","value":{"turf":game::GROUND,"trail":game::GROUND,"beach":game::GROUND}});
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[ground]})).unwrap();
    let ask = json!({"camera":game::camera(&plan.eyes[0], at),"resolution":[edge, edge],"warmup":32,"backend":"native"});
    let shot = lab.put("render.capture", ask).unwrap();
    let real = image::open(shot["previews"][0].as_str().unwrap()).unwrap().to_rgba8();
    let real = keep(&real, "capture");
    lab.call("render.close", json!({})).unwrap();
    // The label and the ruler are only on ours.
    let inner = |p: &image::RgbaImage| image::imageops::crop_imm(p, 0, 60, edge, edge - 130).to_image();
    let far = apart(&inner(&now), &inner(&real));
    println!("against render.capture: {far:.3} of 255");
    assert!(far < 1.5, "{far}");
    let quick = sheet(&lab.call("model.inspect", json!({"id":"safe","revision":before.0,"views":one})).unwrap());
    assert!(apart(&inner(&quick), &inner(&real)) > 5. * far.max(0.5));
}

#[test]
fn traced_settings_are_checked_before_any_work() {
    let lab = Lab::new();
    lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","views":[]})).unwrap();
    let ask = |mut a: Value| {
        a["id"] = json!("safe");
        a["views"] = json!(["hero"]);
        lab.call("model.inspect", a)
    };
    for (a, code) in [
        (json!({"look":"game","trace":{"samples":64}}), "traced_only"),
        (json!({"look":"game","background":true,"requestKey":"a"}), "traced_only"),
        (json!({"look":"traced","trace":{"samples":0}}), "bad_trace"),
        (json!({"look":"traced","trace":{"smaples":9}}), "bad_trace"),
        (json!({"look":"traced","trace":{"points":[[0.5,0.5]]}}), "bad_trace"),
        (json!({"look":"traced","mask":"edges"}), "quick_only"),
        (json!({"pass":"direct"}), "real_only"),
        (json!({"look":"game","pass":"uvChequer"}), "bad_pass"),
        (json!({"look":"traced","pass":"specular"}), "bad_pass"),
        (json!({"look":"game","pass":"uv","passes":["uv"]}), "bad_pass"),
    ] {
        let said = format!("{:?}", ask(a.clone()).unwrap_err());
        assert!(said.contains(code) && !said.contains("pathTrace"), "{a}: {said}");
    }
    game::NO_PLAYER.set(true);
    let out = ask(json!({"look":"traced"})).unwrap();
    game::NO_PLAYER.set(false);
    assert!(out["look"] == "quick" && out["traced"]["missing"].is_string() && out["game"].is_null(), "{out}");
}

#[test]
fn passes_of_both_renderers_come_in_one_sheet() {
    if !player() {
        return;
    }
    let lab = Lab::new();
    let passes = ["beauty", "geomNormals", "uvChecker", "backfaces", "tangentSign", "matcap"];
    let built = lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","look":"game","views":["hero"],"pass":"geomNormals"})).unwrap();
    assert!(built["look"] == "game" && built["passes"]["geomNormals"].as_str().unwrap().contains("normals"), "{built}");
    let ask = |look: &str| lab.look(json!({"id":"safe","look":look,"views":["hero","front"],"passes":passes}));
    let (game, traced) = (ask("game"), ask("traced"));
    assert!(game["look"] == "game" && game["passes"].as_object().unwrap().len() == passes.len(), "{game}");
    let (game, traced) = (keep(&sheet(&game), "passes-game"), keep(&sheet(&traced), "passes-traced"));
    // A row for each view and a column for each pass. The first column has light.
    let edge = (game.width() + 2) / passes.len() as u32;
    assert_eq!((game.width(), game.height()), (edge * 6 - 2, edge * 2 - 2));
    let data = |p: &image::RgbaImage| image::imageops::crop_imm(p, edge, 0, p.width() - edge, p.height()).to_image();
    let far = apart(&data(&game), &data(&traced));
    println!("the passes of the two renderers: {far:.2} of 255");
    assert!(far < 2., "{far}");
    // Every face that is seen shows its front, before a stage left dark.
    let tile = |k: u32| image::imageops::crop_imm(&game, edge * k + 2, 40, edge - 4, edge - 80).to_image();
    let share = |p: image::RgbaImage, c: [u8; 3]| p.pixels().filter(|q| q.0[..3] == c).count() as f64 / f64::from(p.width() * p.height());
    assert!(share(tile(3), [74, 122, 190]) > 0.2 && share(tile(3), [222, 58, 44]) == 0.);
    assert!(share(tile(3), [24, 26, 31]) > 0.1);
    assert_eq!(share(tile(4), [232, 32, 168]), 0., "a generated mesh has right tangents");
}

/// The colour that most of the pixels have which show anything. White is also
/// the colour of labels, so it counts only where nothing else is.
fn main_colour(p: &image::RgbaImage) -> [u8; 3] {
    let mut seen = std::collections::HashMap::<[u8; 3], usize>::new();
    for c in p.pixels().map(|p| [p[0], p[1], p[2]]).filter(|c| ![[24, 26, 31], [24, 27, 32], [255; 3]].contains(c)) {
        *seen.entry(c).or_default() += 1;
    }
    seen.into_iter().max_by_key(|(c, n)| (*n, *c)).map_or([255; 3], |(c, _)| c)
}

#[test]
fn quick_passes_hold_the_numbers_of_the_game() {
    // Flat faces, each of one material, seen straight on.
    const BLOCK: &str = "part(\"block\", box(0.4, 0.4, 0.4).on([0, 0, 0]), { material: material(\"dye\", \"paint\", { color: \"#3a7a52\", roughness: 0.35, metallic: 0 }) })";
    let lab = Lab::new();
    lab.build(json!({"id":"block","source":BLOCK,"quality":"draft","views":[]})).unwrap();
    let passes = ["geomNormals", "normals", "tangents", "bitangents", "tangentSign", "backfaces", "albedo", "roughness", "metallic", "ao", "matcap"];
    let views = ["front", "right", "top"];
    let ask = |look: &str| lab.call("model.inspect", json!({"id":"block","look":look,"views":views,"passes":passes})).unwrap();
    let out = ask("quick");
    assert!(out["passes"].as_object().unwrap().len() == passes.len() && out.get("game").is_none(), "{out}");
    let quick = keep(&sheet(&out), "quick-passes");
    let edge = (quick.width() + 2) / passes.len() as u32;
    let tile = |p: &image::RgbaImage, i: usize, k: usize| {
        let (x, y, m) = (edge * k as u32, edge * i as u32, edge / 4);
        main_colour(&image::imageops::crop_imm(p, x + m, y + m, edge - 2 * m, edge - 2 * m).to_image())
    };
    // The front looks along -Z, whose half bright blue is black.
    assert_eq!(tile(&quick, 0, 0), [128, 128, 0]);
    assert_eq!(tile(&quick, 2, 0), [128, 255, 128]);
    assert_eq!(tile(&quick, 0, 8), [0; 3]);
    if !player() {
        return;
    }
    let game = keep(&sheet(&ask("game")), "quick-passes-game");
    for (i, view) in views.iter().enumerate() {
        for (k, pass) in passes.iter().enumerate() {
            let (a, b) = (tile(&quick, i, k), tile(&game, i, k));
            let far = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            println!("{view} {pass}: {a:?} {b:?}");
            // Their cameras differ a little, and so does what clay reflects.
            assert!(far <= if *pass == "matcap" { 12 } else { 4 }, "{view} {pass}: {a:?} in the quick preview, {b:?} in the game");
        }
    }
}

#[test]
fn the_traced_look_draws_the_same_views_and_says_what_it_did() {
    if !player() {
        return;
    }
    let lab = Lab::new();
    lab.build(json!({"id":"safe","source":SAFE,"quality":"draft","views":[]})).unwrap();
    let before = lab.head();
    let views = json!(["hero", {"view":"hero","pose":{"door":-90}}]);
    let ask = |mut a: Value| {
        a["id"] = json!("safe");
        a["views"] = views.clone();
        lab.look(a)
    };
    let game = keep(&sheet(&ask(json!({"look":"game"}))), "traced-beside-game");
    let out = ask(json!({"look":"traced","trace":{"samples":64}}));
    println!("{}", out["traced"]);
    let about = &out["traced"];
    assert!(out["look"] == "traced" && about["renderer"].as_str().unwrap().contains("path tracer"), "{out}");
    assert_eq!((&about["samples"], &about["denoised"]), (&json!(64), &json!(true)), "{about}");
    // The stage has the sky of a new project, clouds included.
    let left: Vec<_> = about["notTraced"].as_array().unwrap().iter().map(|n| &n["feature"]).collect();
    assert_eq!(left, ["volumetric clouds"], "{about}");
    assert!(about["ms"].as_f64().unwrap() > 0. && about["stopped"].is_null());
    let traced = keep(&sheet(&out), "traced");
    // The same shapes at the same places, in much the same light.
    let far = apart(&game, &traced);
    println!("against the game's renderer: {far:.2} of 255");
    assert!(far > 0.05 && far < 12., "{far}");
    same_trace(&sheet(&ask(json!({"look":"traced","trace":{"samples":64}}))), &traced, "the same settings again");
    let short = ask(json!({"look":"traced","trace":{"samples":65536,"timeLimit":1}}));
    assert!(short["traced"]["stopped"].as_str().unwrap().contains("2 of 2"), "{}", short["traced"]);

    // As a job it tells how far it is, and stops when asked.
    let job = lab.put("model.inspect", json!({"id":"safe","look":"traced","views":views,"background":true,"trace":{"samples":65536}})).unwrap();
    let state = || lab.call("job.status", json!({"job":job["job"]})).unwrap();
    let wait = |enough: &dyn Fn(&Value) -> bool| {
        for _ in 0..600 {
            let now = state();
            if enough(&now) {
                return now;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("nothing happened: {}", state())
    };
    let running = wait(&|s| s["progress"]["phase"] == "trace" && s["progress"]["completed"].as_u64() > Some(0));
    println!("{}", running["progress"]);
    assert_eq!(running["progress"]["pictures"], json!({"done":0,"of":2}));
    assert_eq!(lab.put("job.cancel", json!({"job":job["job"]})).unwrap()["state"], "cancelled");
    let clock = std::time::Instant::now();
    let done = lab.put("model.inspect", json!({"id":"safe","look":"traced","views":views,"background":true,"trace":{"samples":64}})).unwrap();
    let done = lab.call("job.wait", json!({"job":done["job"],"timeoutMs":120_000})).unwrap();
    println!("the next one came after {:.1?}", clock.elapsed());
    assert_eq!(done["state"], "succeeded", "{done}");
    same_trace(&sheet(&done["result"]), &traced, "after a cancelled job");

    // With a build, and it changes nothing but what was built.
    assert_eq!(lab.head(), before);
    let built = lab.build(json!({"id":"safe","look":"traced","trace":{"samples":16},"views":["hero"]})).unwrap();
    assert!(built["look"] == "traced" && built["traced"]["samples"] == 16 && built["previews"].as_array().unwrap().len() == 1, "{built}");
    lab.call("render.close", json!({})).unwrap();
}

/// One camera for all renderers: the outline of the model is at the same
/// place in the quick picture, the game's and the traced one.
#[test]
fn one_camera_gives_one_outline_in_every_look() {
    const THING: &str = "const m = material(\"dye\", \"paint\", { color: \"#d8d0c0\" })
part(\"mug\", tube({ radius: 0.14, wall: 0.02, height: 0.3 }).at([0, 0.15, 0]), { material: m })
part(\"arm\", box(0.3, 0.04, 0.05).at([0.28, 0.22, -0.04]), { material: m })";
    if !player() {
        return;
    }
    let lab = Lab::new();
    lab.build(json!({"id":"mug","source":THING,"quality":"draft","views":[]})).unwrap();
    let size = [420, 280];
    // Around it, tilted, from below, and one in which it leaves the frame.
    let views = json!([
        {"eye":[0.5, 0.6, -0.9],"target":[0.08, 0.14, 0],"fov":32,"size":size},
        {"eye":[-0.7, 0.35, 0.5],"target":[0.08, 0.14, 0],"fov":40,"roll":17,"size":size},
        {"eye":[0.3, -0.3, -0.7],"target":[0.08, 0.14, 0],"fov":45,"roll":-6,"size":size},
        {"eye":[0.35, 0.4, -0.45],"target":[0.2, 0.25, 0],"fov":25,"size":size}
    ]);
    let masks: Vec<Vec<super::outline::Mask>> = ["quick", "game", "traced"]
        .iter()
        .map(|look| {
            let mut a = json!({"id":"mug","look":look,"views":views,"passes":["geomNormals"]});
            if *look == "traced" {
                a["trace"] = json!({"samples":16,"denoise":false});
            }
            let out = lab.call("model.inspect", a).unwrap();
            // Without its renderer the quick one would be compared with itself.
            assert!(*look == "quick" || out["look"] == *look, "{out}");
            let p = keep(&sheet(&out), &format!("one-camera-{look}"));
            println!("{look}: {:?}", p.dimensions());
            // Two pixels lie between the pictures of a sheet.
            let columns = (p.width() + 2) / (size[0] + 2);
            (0..4)
                .map(|i| {
                    let (x0, y0) = (i % columns * (size[0] + 2), i / columns * (size[1] + 2));
                    let ground = p.get_pixel(x0 + size[0] - 3, y0 + size[1] - 3).0;
                    // The label, the scale and the axes of the quick picture are
                    // no part of it.
                    super::outline::Mask::new(size[0] as usize, size[1] as usize, |x, y| {
                        let written = y < 24 || y > 250 && x < 130 || x > 370 && !(50..230).contains(&y);
                        !written && p.get_pixel(x0 + x as u32, y0 + y as u32).0.iter().zip(ground).any(|(a, b)| a.abs_diff(b) > 40)
                    })
                })
                .collect()
        })
        .collect();
    for other in 1..3 {
        for i in 0..4 {
            let (a, b) = (masks[0][i].edge(), masks[other][i].edge());
            assert!(a.len() > 300 && b.len() > 300, "{other} {i}: {} {}", a.len(), b.len());
            let far = super::outline::distances(&a, &b).into_iter().chain(super::outline::distances(&b, &a)).collect::<Vec<_>>();
            let mean = far.iter().sum::<f64>() / far.len() as f64;
            let worst = far.iter().copied().fold(0., |m: f64, d| if d <= m { m } else { d });
            println!("look {other}, view {i}: {mean:.3} on average, {worst:.2} at worst");
            assert!(mean < 0.5 && worst <= 1.5, "look {other}, view {i}: {mean} {worst}");
        }
    }
}
