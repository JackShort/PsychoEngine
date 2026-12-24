//! What stays when a model is built again, and what the guide says to do next.
use super::{tests::Lab, *};
use engine::error::Args;

const CABINET: &str = r##"
const wood = material("wood", "wood", { color: "#8a5a30" })
const body = part("body", box(0.6, 0.8, 0.4).on([0, 0, 0]).cut(box(0.56, 0.76, 0.4).at([0, 0.4, -0.02]), "inside"), { material: wood })
part("door", box(0.59, 0.79, 0.02).at([0, 0.4, -0.212]).cut(cylinder({ radius: 0.02, height: 0.1 }).turn("x", 90).at([0.2, 0.5, -0.212])), {
  parent: body, material: wood, joint: hinge({ axis: "y", at: [-0.3, 0.4, -0.202], limits: [0, 110] }) })
"##;

fn told(built: &Value) -> String {
    built["notices"].to_string()
}

#[test]
fn a_new_colour_keeps_the_colliders_and_asks_for_nothing() {
    let lab = Lab::new();
    lab.build(json!({"id":"cabinet","source":CABINET,"views":[],"place":{"as":"cabinet_1","at":[0,0,0]}})).unwrap();
    // A session that was just opened has nothing in memory, like a program
    // that runs one command.
    let fresh = lab.peer();
    let red = CABINET.replace("#8a5a30", "#a02018");
    let second = fresh.build(json!({"id":"cabinet","source":red,"views":[]})).unwrap();
    assert!(second["ms"]["reused"].as_str().unwrap().ends_with("2 of 2 colliders"), "{}", second["ms"]);
    assert!(!told(&second).contains("old colliders"), "{second}");
    // It is the file that a build from nothing makes.
    let other = Lab::new();
    other.build(json!({"id":"cabinet","source":red,"views":[]})).unwrap();
    assert_eq!(fresh.project().assets["cabinet"].digest, other.project().assets["cabinet"].digest);

    // A new shape is fitted again, and the scene has to hear about it.
    let deep = red.replace("box(0.6, 0.8, 0.4)", "box(0.6, 0.8, 0.45)");
    let third = lab.peer().build(json!({"id":"cabinet","source":deep,"views":[]})).unwrap();
    assert!(third["ms"]["reused"].as_str().unwrap().ends_with("1 of 2 colliders"), "{}", third["ms"]);
    assert!(told(&third).contains("old colliders"), "{third}");
}

/// The texture size follows from the recipe alone. If it depended on the
/// build before, one recipe could give two models, and undo, compare and merge
/// would all be wrong.
#[test]
fn a_model_beside_a_texture_size_step_comes_back_exactly() {
    let slab = |deep: f64| format!("part(\"slab\", box(0.03, {deep:.5}, 0.03).on([0, 0, 0]), {{ material: material(\"m\", \"plastic\") }})");
    let build = |lab: &Lab, deep: f64| {
        let built = lab.build(json!({"id":"slab","source":slab(deep),"views":[],"quality":"standard"})).unwrap();
        (built["texture"]["size"].as_u64().unwrap(), lab.project().assets["slab"].digest.clone(), built)
    };
    let lab = Lab::new();
    // Close in on the step until 0.02 mm of depth is enough to cross it.
    let (mut low, mut high) = (0.004, 0.1);
    assert_eq!((build(&lab, low).0, build(&lab, high).0), (512, 1024));
    while high - low > 2e-5 {
        let middle = ((low + high) * 5e4).round() / 1e5;
        if middle <= low || middle >= high {
            break;
        }
        if build(&lab, middle).0 == 512 { low = middle } else { high = middle }
    }
    for (a, b) in [(low, high), (high, low)] {
        let warm = Lab::new();
        let first = build(&warm, a);
        let edited = build(&warm, b);
        let back = build(&warm, a);
        assert_ne!(first.0, edited.0);
        let fresh = |deep| build(&Lab::new(), deep).1;
        assert_eq!((&first.1, &back.1), (&fresh(a), &fresh(a)), "{a} → {b}");
        assert_eq!(edited.1, fresh(b));
        // The caller hears of it once, with a way to stop it.
        let line = edited.2["changes"]["texture"].as_str().unwrap_or_else(|| panic!("{}", edited.2));
        assert!(line.starts_with(&format!("size {} → {}", first.0, edited.0)), "{line}");
        assert!(line.contains(&format!("finish({{ atlas: {} }})", first.0)), "{line}");
        assert_eq!(edited.2["changes"].to_string().matches("atlas:").count(), 1, "{}", edited.2);
        let named = format!("{}\nfinish({{ atlas: {} }})", slab(b), first.0);
        let held = warm.build(json!({"id":"slab","source":named,"views":[]})).unwrap();
        assert_eq!(held["texture"]["size"], first.0);
        assert!(held["changes"].get("texture").is_none(), "{held}");
    }
}

#[test]
fn a_change_says_first_what_happened_to_the_shape() {
    let lab = Lab::new();
    let sign = CABINET.replace("limits: [0, 110] }) })", "limits: [0, 110] }), decals: [{ at: [-0.1, 0.6, -0.222], text: \"A\", size: 0.05 }] })");
    assert_ne!(sign, CABINET);
    lab.build(json!({"id":"cabinet","source":sign,"views":[]})).unwrap();
    let change = |from: &str, to: &str| {
        let next = sign.replace(from, to).replace("text: \"A\"", "text: \"B\"");
        assert_ne!(next, sign);
        let built = lab.build(json!({"id":"cabinet","source":next,"views":[]})).unwrap();
        let text = built["changes"]["changed"]["door"].as_str().unwrap().to_owned();
        lab.build(json!({"id":"cabinet","source":sign,"views":[]})).unwrap();
        text
    };
    // The hole moves. Size, volume and triangles stay as they were.
    let moved = change("at([0.2, 0.5, -0.212])", "at([0.1, 0.3, -0.212])");
    assert!(moved.starts_with("reshaped: ") && moved.ends_with("; decals"), "{moved}");
    // A change too small for three digits still shows two different numbers.
    let taller = change("box(0.59, 0.79, 0.02)", "box(0.59, 0.7903, 0.02)");
    assert!(taller.starts_with("reshaped: size in y 0.7900 → 0.7903 m"), "{taller}");
    assert_eq!(change("nothing", "nothing"), "decals");
}

#[test]
fn work_reaches_main_and_the_files_the_way_the_guide_says() {
    let lab = Lab::new();
    lab.build(json!({"id":"cabinet","source":CABINET,"views":[],"quality":"draft","place":{"as":"cabinet_1","at":[0,0,0]}})).unwrap();
    let guide = guide::read("model").unwrap();
    let steps: Vec<Value> = guide.lines().filter(|l| l.starts_with("{\"name\":")).map(|l| serde_json::from_str(l).unwrap()).collect();
    let step = |name: &str| steps.iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("the guide has no {name}"))["args"].clone();
    let files = lab.project_root().join("game.json");
    let before = std::fs::read(&files).unwrap();

    let mut open = step("session.open");
    open["project"] = json!(lab.project_root());
    let main = lab.call_plain("session.open", open).unwrap();
    let mut merge = step("branch.merge");
    (merge["session"], merge["base"], merge["from"]) = (main["session"].clone(), main["revision"].clone(), json!(lab.branch()));
    let merged = lab.call_plain("branch.merge", merge).unwrap();
    assert_eq!(std::fs::read(&files).unwrap(), before, "nothing is written before the last step");
    let mut sync = step("workspace.sync");
    (sync["session"], sync["base"]) = (main["session"].clone(), merged["revision"].clone());
    lab.call_plain("workspace.sync", sync).unwrap();
    let written = world::digest(&std::fs::read(&files).unwrap());
    assert_ne!(written, world::digest(&before));
    let scenes = std::fs::read_dir(lab.project_root().join("scenes")).unwrap();
    let text: String = scenes.map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap()).collect();
    assert!(text.contains("cabinet_1.door"));
}

#[test]
fn a_script_reads_and_drives_a_placed_joint_as_the_guide_shows() {
    let guide = guide::read("model joints").unwrap();
    for (form, want) in [
        ("{motorSpeed: 1.5, maxTorque: 20}", 110f64),
        ("{spring: {stiffness: 12, damping: 1.6, rest: 1.2}}", 1.2f64.to_degrees()),
    ] {
        assert!(guide.contains(form), "{form}");
        let lab = Lab::new();
        let source = format!(
            "return {{step(f){{const angle=f.joints[\"door_1.leaf\"].angle\nreturn {{state:{{first:f.state.first??angle,angle}},joints:{{\"door_1.leaf\":{form}}}}}}}}}"
        );
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"script.set","id":"game","source":source}]})).unwrap();
        let door = CABINET.replace("part(\"door\"", "part(\"leaf\"");
        lab.build(json!({"id":"door","source":door,"views":[],"quality":"draft","place":{"as":"door_1","at":[0,0,0]}})).unwrap();
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        lab.put("run.step", json!({"run":run,"ticks":400,"expectedTick":0})).unwrap();
        let state = lab.call("play.inspect", json!({"run":run})).unwrap()["state"].clone();
        let angle = state["angle"].as_f64().unwrap_or_else(|| panic!("{state}")).to_degrees();
        assert!(state["first"].as_f64().unwrap().abs() < 1e-3, "{state}");
        assert!((angle - want).abs() < 4., "{form}: {angle}");
    }
}

/// Every option that the guide shows for `model.build` and `model.inspect`,
/// as it stands there.
#[test]
fn the_options_in_the_guide_work() {
    let guide = guide::read("model").unwrap();
    let show = |start: &str| -> Value {
        let text = guide.split('`').skip(1).step_by(2).find(|t| t.starts_with(start)).unwrap_or_else(|| panic!("the guide has no {start}"));
        let read = |t: &str| serde_json::from_str::<Value>(t).unwrap_or_else(|e| panic!("{text}: {e}"));
        if text.starts_with('{') {
            return read(text);
        }
        let (key, value) = text.split_once(':').unwrap();
        json!({key.trim_matches('"'):read(value)})
    };
    let join = |mut a: Value, b: Value| {
        a.as_object_mut().unwrap().extend(b.as_object().unwrap().clone());
        a
    };
    let lab = Lab::new();
    let first: Value = serde_json::from_str(guide.lines().find(|l| l.starts_with("{\"name\":\"model.build\"")).unwrap()).unwrap();
    lab.build(join(first["args"].clone(), json!({"quality":"draft"}))).unwrap();
    let source = r##"
part("seat", box(0.45, 0.04, 0.45).on([0, 0.43, 0]), { sockets: { muzzle: "front" } })
part("leg", box(0.05, 0.44, 0.05).on([0, 0, 0]), { parent: "seat", touches: ["seat"] })
part("hinge", cylinder({ radius: 0.005, height: 0.3 }).at([-0.235, 0.6, 0]), { parent: "seat" })
part("door", box(0.3, 0.3, 0.02).at([-0.4, 0.6, 0]), { parent: "seat", joint: hinge({ axis: "y", at: [-0.24, 0.6, 0], limits: [0, 90] }) })
"##;
    lab.build(json!({"id":"chair","source":source,"quality":"draft","views":[]})).unwrap();
    let old = lab.head();
    let chair = |more: Value| lab.build(join(json!({"id":"chair","source":source}), more.clone())).unwrap_or_else(|e| panic!("{more}: {e:?}"));
    chair(show("only: "));
    chair(show("views: [\""));
    chair(show("poses: "));
    chair(show("views: []"));
    chair(json!({"views":[show("\"focus\": {")]}));
    let photo = lab.project_root().join("assets/photo.png");
    std::fs::create_dir_all(photo.parent().unwrap()).unwrap();
    image::RgbImage::from_fn(200, 200, |x, y| image::Rgb(if (60..140).contains(&x) && y > 80 { [20; 3] } else { [240; 3] })).save(&photo).unwrap();
    chair(show("reference: "));
    lab.build(json!({"id":"chair","source":source.replace("0.04, 0.45", "0.06, 0.45"),"views":[]})).unwrap();
    let mut back = show("restore: ");
    back["restore"]["revision"] = json!(old);
    let restored = lab.build(join(json!({"id":"chair","views":[]}), back)).unwrap();
    assert!(restored["restored"]["seat"].is_string(), "{restored}");
    lab.build(join(json!({"id":"chair","views":[]}), show("place: {\"as\": \"chair_1\""))).unwrap();
    let cut = lab.look(join(json!({"id":"chair"}), show("section: ")));
    assert!(!cut["cut"].as_array().unwrap().is_empty(), "{cut}");

    // Shoulder, elbow and wrist of someone 1.8 m tall.
    let figure = r##"
part("body", union(box(0.36, 0.6, 0.2).at([0, 1.2, 0]), box(0.6, 0.08, 0.08).at([0.44, 1.42, 0])))
rig([
  { name: "chest", head: [0, 0.92, 0], tail: [0, 1.45, 0], radius: 0.2 },
  { name: "arm_right", parent: "chest", head: [0.2, 1.42, 0], tail: [0.47, 1.42, 0], radius: 0.05 },
  { name: "forearm_right", parent: "arm_right", tail: [0.74, 1.42, 0], radius: 0.05 },
], { skin: ["body"] })
clip("wave", { seconds: 1, loop: true, tracks: { forearm_right: [{ time: 0, rotate: [0, 0, 0] }, { time: 0.5, rotate: [0, 0, 60] }, { time: 1, rotate: [0, 0, 0] }] } })
"##;
    let views = json!([show("\"pose\": {\"forearm_right\""), show("\"focus\": [\"forearm_right\"]"), {"pose":show("{\"forearm_right\"")}, show("{\"view\": \"front\", \"clip\"")]);
    lab.build(json!({"id":"figure","source":figure,"quality":"draft","views":views})).unwrap_or_else(|e| panic!("{e:?}"));
}
