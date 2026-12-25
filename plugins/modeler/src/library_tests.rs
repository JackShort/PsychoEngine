//! Libraries through real commands: installed from a file, pinned in a model,
//! upgraded on request and carried to another project.
use super::tests::{Lab, code};
use super::*;

fn brackets(version: &str, depth: &str) -> String {
    format!(
        r#"library("brackets", {{ version: "{version}", license: "MIT", about: "Shelf brackets" }})
const stock = use("stock@1")
entry("arm", {{ about: "A plain arm", tags: ["shelf"], params: {{ length: {{ value: 0.2, min: 0.05, max: 0.6 }} }} }}, ({{ length }}) => box(0.02, {depth}, length))
entry("pin", {{ about: "A pin to hang things on" }}, () => stock.bolt({{ length: 0.05 }}).turn("x", 90))
"#
    )
}
impl Lab {
    fn write(&self, name: &str, text: &str) {
        let file = self.project_root().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    fn apply(&self, a: Value) -> Result<Value> {
        let mut a = a;
        a["base"] = json!(self.head());
        self.put("kit.apply", a)
    }
    fn record(&self, id: &str) -> Record {
        stored(&self.project(), id, "head").unwrap()
    }
}
fn depth(lab: &Lab, rev: Option<&str>) -> f64 {
    let mut a = json!({"id":"shelf","section":{"axis":"z","at":0},"views":[]});
    if let Some(rev) = rev {
        a["revision"] = json!(rev);
    }
    // Built again from the stored state, not read from the table.
    let size: [f64; 2] = serde_json::from_value(lab.look(a)["cut"][0]["size"].clone()).unwrap();
    size[0].max(size[1])
}

#[test]
fn a_model_keeps_the_library_version_it_was_built_with() {
    let lab = Lab::new();
    lab.write("parts/brackets.psy", &brackets("1.0.0", "0.02"));
    // Seen before it is installed.
    let draft = lab.call("model.parts", json!({"path":"parts/brackets.psy","entry":"arm","params":{"length":0.4}})).unwrap();
    assert_eq!(draft["size"][2], 0.4);
    assert_eq!(code(&lab.build(json!({"id":"shelf","source":"part(\"arm\", use(\"brackets@1\").arm())"})).unwrap_err()), "unknown_library");

    let done = lab.apply(json!({"path":"parts/brackets.psy"})).unwrap();
    assert_eq!(done["details"]["models"], json!(["arm", "pin"]));
    let source = "const b = use(\"brackets@1\")\nconst arm = part(\"arm\", b.arm({ length: 0.3 }))\npart(\"pin\", b.pin().at([0, 0, -0.15]), { parent: arm, touches: [\"arm\"] })";
    let built = lab.build(json!({"id":"shelf","quality":"draft","source":source,"views":[]})).unwrap();
    assert_eq!(built["libraries"], json!({"brackets":"1.0.0","stock":"1.0.0"}));
    let first = lab.head();
    let kept = lab.record("shelf").libraries;
    assert!(kept["stock"].source.contains("entry(\"bolt\"") && !kept["stock"].source.contains("entry(\"door\""), "only what was used is stored");

    // The library moves on. The model does not.
    lab.write("parts/brackets.psy", &brackets("1.1.0", "0.05"));
    lab.apply(json!({"path":"parts/brackets.psy"})).unwrap();
    let again = lab.build(json!({"id":"shelf","views":[]})).unwrap();
    assert!(again["changes"]["changed"].as_object().unwrap().is_empty(), "{again}");
    assert!(again["notices"][0].as_str().unwrap().contains("brackets 1.1.0 is available"), "{again}");
    assert!((depth(&lab, None) - 0.02).abs() < 1e-9);

    let moved = lab.build(json!({"id":"shelf","update":["brackets"],"views":[]})).unwrap();
    assert_eq!(moved["libraries"]["brackets"], "1.1.0");
    assert!(moved["changes"]["changed"]["arm"].is_string());
    assert!((depth(&lab, None) - 0.05).abs() < 1e-9);
    assert!((depth(&lab, Some(&first)) - 0.02).abs() < 1e-9, "the old revision still builds the old model");

    // Even with the library gone.
    lab.put("kit.remove", json!({"base":lab.head(),"id":"brackets"})).unwrap();
    assert!((depth(&lab, None) - 0.05).abs() < 1e-9);
    lab.build(json!({"id":"shelf","quality":"draft","source":source.replace("0.3", "0.25"),"views":[]})).unwrap();
}

#[test]
fn an_entry_that_was_not_kept_asks_for_an_update() {
    let lab = Lab::new();
    lab.write("b.psy", &brackets("1.0.0", "0.02"));
    lab.apply(json!({"path":"b.psy"})).unwrap();
    lab.build(json!({"id":"shelf","quality":"draft","source":"part(\"arm\", use(\"brackets\").arm())","views":[]})).unwrap();
    // The same version is still here, so all of it can be used.
    lab.build(json!({"id":"shelf","quality":"draft","source":"part(\"arm\", use(\"brackets\").pin())","dryRun":true,"views":[]})).unwrap();
    lab.write("b.psy", &brackets("1.1.0", "0.05"));
    lab.apply(json!({"path":"b.psy"})).unwrap();
    let e = lab.build(json!({"id":"shelf","source":"part(\"arm\", use(\"brackets\").pin())"})).unwrap_err();
    let shown = engine::error::message("model.build", &e);
    assert_eq!(shown["code"], "unknown_entry");
    assert!(shown["fix"].as_str().unwrap().contains("update: [\"brackets\"]"), "{shown}");
    lab.build(json!({"id":"shelf","quality":"draft","source":"part(\"arm\", use(\"brackets\").pin())","update":true,"views":[]})).unwrap();
}

#[test]
fn a_library_travels_like_a_kit_and_broken_ones_stay_out() {
    let lab = Lab::new();
    lab.write("b.psy", &brackets("1.0.0", "0.02"));
    lab.apply(json!({"path":"b.psy"})).unwrap();
    let bundle = lab.call("kit.bundle", json!({"id":"brackets"})).unwrap();
    let other = Lab::new();
    other.apply(json!({"manifest":bundle["manifest"],"digest":bundle["digest"],"dependencies":bundle["dependencies"]})).unwrap();
    other.build(json!({"id":"shelf","quality":"draft","source":"part(\"arm\", use(\"brackets@1\").arm())","views":[]})).unwrap();

    let before = other.head();
    for (text, want) in [
        (brackets("1.1.0", "0"), "out_of_range"),
        (brackets("1.1.0", "0.02").replace("stock@1", "stock@9"), "library_version"),
        (brackets("1.1.0", "0.02").replace("license: \"MIT\", ", ""), "missing_argument"),
    ] {
        other.write("b.psy", &text);
        let e = other.apply(json!({"path":"b.psy"})).unwrap_err();
        assert_eq!(code(&e), want, "{e:#}");
    }
    let mut lie = bundle["manifest"].clone();
    lie["version"] = json!("2.0.0");
    assert!(other.apply(json!({"manifest":lie})).unwrap_err().to_string().contains("must match"));
    assert_eq!(other.head(), before);
}

#[test]
fn parts_can_be_searched_and_seen() {
    let lab = Lab::new();
    let clock = std::time::Instant::now();
    let all = lab.call("model.parts", json!({})).unwrap();
    println!("a sheet of everything took {:?}", clock.elapsed());
    assert_eq!(all["libraries"][0]["library"], "stock@1.0.0");
    assert!(all["rows"].as_array().unwrap().len() >= 20);
    super::tests::keep(&all, "parts");
    let top = |q: &str| lab.call("model.parts", json!({"query":q,"views":[]})).unwrap()["rows"][0]["entry"].clone();
    assert_eq!(top("hinge"), "stock.hinge");
    assert_eq!(top("door handle"), "stock.handle");
    assert_eq!(top("turns down"), "stock.lever");
    assert_eq!(top("wheels"), "stock.wheel");
    assert_eq!(lab.call("model.parts", json!({"query":"spaceship"})).unwrap()["total"], 0);

    let door = lab.call("model.parts", json!({"entry":"stock.door","params":{"width":1.1}})).unwrap();
    super::tests::keep(&door, "door");
    assert_eq!(door["pieces"][0], json!({"piece":"leaf","joint":"hinge"}));
    assert_eq!(door["params"]["width"]["value"], 0.9);
    // The line it offers is a recipe.
    lab.build(json!({"id":"door","quality":"draft","source":door["use"],"views":[],"place":{"as":"door_1"}})).unwrap();
    let e = lab.call("model.parts", json!({"entry":"dor"})).unwrap_err();
    assert_eq!(engine::error::message("model.parts", &e)["fix"], "`door`");
}

/// A library that is built on another one shows what that one makes now.
#[test]
fn a_picture_follows_the_libraries_under_its_entry() {
    let lab = Lab::new();
    let low = |shape: &str| format!("library(\"low\", {{ version: \"1.0.0\", license: \"MIT\" }})\nentry(\"peg\", {{ about: \"A peg\" }}, () => {shape})\n");
    lab.write("high.psy", "library(\"high\", { version: \"1.0.0\", license: \"MIT\" })\nconst low = use(\"low@1\")\nentry(\"post\", { about: \"A post\" }, () => low.peg())\n");
    let picture = || std::fs::read(lab.call("model.parts", json!({"library":"high"})).unwrap()["previews"][0].as_str().unwrap()).unwrap();
    lab.write("low.psy", &low("box(0.1, 0.1, 0.1)"));
    lab.apply(json!({"path":"low.psy"})).unwrap();
    lab.apply(json!({"path":"high.psy"})).unwrap();
    let first = picture();
    assert!(first == picture(), "nothing changed");
    lab.write("low.psy", &low("sphere(0.3)").replace("1.0.0", "1.0.1"));
    lab.apply(json!({"path":"low.psy"})).unwrap();
    assert!(first != picture(), "the picture still shows the old peg");
}

#[test]
fn the_guide_examples_work() {
    let text = guide::read("model library").unwrap();
    let code: Vec<&str> = text.split("```js\n").skip(1).map(|t| t.split("```").next().unwrap()).collect();
    let lab = Lab::new();
    let made = lab.build(json!({"id":"frame","quality":"draft","views":[],
        "source":format!("part(\"frame\", box(1, 0.02, 1).on([0, 0, 0]))\n{}", code[0])})).unwrap();
    let names: Vec<String> = lab.record("frame").parts.iter().map(|p| p.name.clone()).collect();
    assert_eq!(names, ["frame", "hinge", "hinge_leaf", "bolt"], "{made}");
    lab.write("fence.psy", code[1]);
    lab.call("model.parts", json!({"path":"fence.psy","entry":"post","params":{"height":2}})).unwrap();
    lab.apply(json!({"path":"fence.psy"})).unwrap();
    lab.build(json!({"id":"post","quality":"draft","views":[],"source":"part(\"post\", use(\"fence@1\").post())"})).unwrap();
}
