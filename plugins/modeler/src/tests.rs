//! Whole-command tests: real recipes through a real project.
use super::*;
use engine::{
    error::{Args, message},
    service::{GRANTS, Service},
};
use std::{cell::Cell, path::PathBuf};

pub(super) struct Lab {
    pub(super) root: PathBuf,
    service: Service,
    session: String,
    keys: Cell<u32>,
    guest: bool,
}
impl Drop for Lab {
    fn drop(&mut self) {
        if !self.guest {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}
impl Lab {
    pub(super) fn new() -> Self {
        static LABS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        pe_importers::register_all();
        pe_pcg::register_all();
        crate::register_all();
        pe_vehicles::register_all();
        pe_terrain::register_all();
        let name = format!("engine_modeler_{}_{}", std::process::id(), LABS.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut service = Service::local();
        service.actor = "maker".into();
        service.allowed = GRANTS.iter().filter(|g| !matches!(**g, "acquire" | "native")).map(|g| g.to_string()).collect();
        service.scope = Some(root.clone());
        service.state = root.join("state");
        let path = root.join("game");
        service.call("project.create", json!({"path":path,"template":"blank","id":"lab","requestKey":"create"})).unwrap();
        let opened = service.call("session.open", json!({"project":path,"requestKey":"open"})).unwrap();
        Self { session: opened.text("session").unwrap().into(), root, service, keys: Cell::new(0), guest: false }
    }
    pub(super) fn call(&self, op: &str, mut a: Value) -> Result<Value> {
        a["session"] = json!(self.session);
        self.service.call(op, a)
    }
    /// A call that names its own session, or needs none.
    pub(super) fn call_plain(&self, op: &str, a: Value) -> Result<Value> {
        self.service.call(op, a)
    }
    pub(super) fn put(&self, op: &str, mut a: Value) -> Result<Value> {
        self.keys.set(self.keys.get() + 1);
        a["requestKey"] = json!(format!("k{}", self.keys.get()));
        self.call(op, a)
    }
    /// Another agent, on a branch cut from this one.
    pub(super) fn peer(&self) -> Self {
        self.keys.set(self.keys.get() + 1);
        let a = json!({"project":self.project_root(),"from":self.branch(),"requestKey":format!("peer{}", self.keys.get())});
        let opened = self.service.call("session.open", a).unwrap();
        Self { session: opened.text("session").unwrap().into(), root: self.root.clone(), service: self.service.clone(), keys: Cell::new(self.keys.get() * 1000), guest: true }
    }
    pub(super) fn branch(&self) -> String {
        self.call("session.attach", json!({})).unwrap().text("branch").unwrap().into()
    }
    pub(super) fn head(&self) -> String {
        self.call("session.attach", json!({})).unwrap().text("revision").unwrap().into()
    }
    pub(super) fn build(&self, mut a: Value) -> Result<Value> {
        a["base"] = json!(self.head());
        self.put("model.build", a)
    }
    pub(super) fn look(&self, a: Value) -> Value {
        self.call("model.inspect", a).unwrap()
    }
    pub(super) fn project_root(&self) -> PathBuf {
        self.root.join("game")
    }
    pub(super) fn project(&self) -> world::Project {
        let (db, s) = self.service.connect(&self.session).unwrap();
        store::read(&db.sql, &s.head).unwrap()
    }
}
pub(super) fn code(e: &anyhow::Error) -> String {
    message("model.build", e)["code"].as_str().unwrap_or_default().into()
}

/// A cupboard whose left edge carries the door.
const CUPBOARD: &str = r#"
const p = params({ width: { value: 0.6, min: 0.4, max: 1.2 }, height: { value: 0.8, min: 0.4, max: 2 } })
const oak = material("oak", "wood")
const brass = material("brass")
const wall = 0.02
const body = part("body", box(p.width, p.height, 0.4).move([0, p.height / 2, 0])
  .cut(box(p.width - 2 * wall, p.height - 2 * wall, 0.4).move([0, p.height / 2, -wall]), "inside"), { material: oak })
const leaf = box(p.width - 0.006, p.height - 0.006, 0.02).move([0, p.height / 2, -0.212])
const door = part("door", leaf, { parent: body, material: oak,
  joint: hinge({ axis: "y", at: [-p.width / 2, p.height / 2, -0.202], limits: [0, 110] }) })
part("knob", sphere(0.015).move([p.width / 2 - 0.05, p.height / 2, -0.236]), { parent: door, material: brass })
"#;

#[test]
fn a_new_recipe_says_which_chosen_values_it_drops() {
    let lab = Lab::new();
    let recipe = |more: &str| format!("const p = params({{ w: {{ value: 1 }}, h: {{ value: 1 }}{more} }})\npart(\"a\", box(p.w, p.h, 1).on([0, 0, 0]))");
    let build = |mut a: Value| {
        a["id"] = json!("a");
        a["views"] = json!([]);
        lab.build(a).unwrap()
    };
    build(json!({"source":recipe(", d: { value: 1 }"),"params":{"w":3,"h":1,"d":2}}));
    let now = build(json!({"source":recipe("")}));
    let told = now["notices"].to_string();
    assert_eq!(now["size"][0], 1.0);
    assert!(told.contains("`w` is 1 again, not 3") && told.contains("`d` (2) is gone") && told.contains("{\\\"w\\\":3}") && !told.contains("`h`"), "{told}");
    // Nothing to say when nothing was chosen, or when the values come along.
    assert!(build(json!({"source":recipe("")}))["notices"].is_null());
    build(json!({"params":{"w":3}}));
    let kept = build(json!({"source":recipe(" "),"params":{"w":3}}));
    assert!(kept["notices"].is_null() && kept["size"][0] == 3.0, "{kept}");
    // Values alone keep the rest.
    assert!(build(json!({"params":{"h":2}}))["notices"].is_null());
}
#[test]
fn a_recipe_becomes_a_model_with_history_and_pictures() {
    let lab = Lab::new();
    let first = lab.build(json!({"id":"cupboard","source":CUPBOARD})).unwrap();
    println!("{}", serde_json::to_string_pretty(&first).unwrap());
    assert_eq!(first["partCount"], 3);
    assert!(first["revision"].is_string());
    assert_eq!(first["thumbnails"].as_array().unwrap().len(), 1);
    let picture = std::path::PathBuf::from(first["previews"][0].as_str().unwrap());
    assert!(picture.is_file());
    if let Ok(dir) = std::env::var("MODELER_PICTURES") {
        std::fs::copy(&picture, format!("{dir}/cupboard.png")).unwrap();
    }
    assert!(first.to_string().len() < 4000, "{} bytes", first.to_string().len());

    // The importer kept every part and every metre.
    let imported = lab.call("models.inspect", json!({"id":"cupboard","table":"nodes"})).unwrap();
    let names: Vec<&str> = imported["rows"].as_array().unwrap().iter().filter_map(|r| r["name"].as_str()).collect();
    assert!(["body", "door", "knob"].iter().all(|n| names.contains(n)), "{names:?}");
    let size: Vec<f64> = serde_json::from_value(imported["summary"]["size"].clone()).unwrap();
    assert!((size[0] - 0.6).abs() < 1e-3 && (size[1] - 0.8).abs() < 1e-3, "{size:?}");

    // A new width moves and resizes parts. The recipe is not sent again.
    let wider = lab.build(json!({"id":"cupboard","params":{"width":0.9}})).unwrap();
    println!("{}", wider["changes"]);
    let changed = wider["changes"]["changed"].as_object().unwrap();
    assert!(changed["body"].as_str().unwrap().contains("size in x 0.6"), "{changed:?}");
    assert!(changed["knob"].as_str().unwrap().contains("moved (0.15"), "{changed:?}");
    assert_eq!(wider["size"][0], 0.9);

    // Each revision keeps its own recipe and parameters.
    let old = lab.look(json!({"id":"cupboard","revision":first["revision"],"what":"recipe"}));
    let new = lab.look(json!({"id":"cupboard","what":"recipe"}));
    assert_eq!(old["source"], CUPBOARD);
    assert_eq!((old["params"]["width"]["value"].as_f64(), new["params"]["width"]["value"].as_f64()), (Some(0.6), Some(0.9)));

    // Building the same thing again changes nothing.
    let again = lab.build(json!({"id":"cupboard"})).unwrap();
    assert_eq!(again["unchanged"], true);
    assert_eq!(again["changes"]["unchanged"], 3);
}

#[test]
fn a_failing_recipe_explains_itself_and_changes_nothing() {
    let lab = Lab::new();
    let before = lab.head();
    let e = lab.build(json!({"id":"thing","source":"part(\"a\", box(1, 1, 1))\npart(\"b\", bxo(1, 1, 1))"})).unwrap_err();
    let told = message("model.build", &e);
    println!("{told}");
    assert_eq!(told["line"], 2);
    assert!(told["message"].is_string() && told["code"].is_string());
    assert_eq!(lab.head(), before);
    assert!(lab.project().assets.is_empty());
}

#[test]
fn a_quick_look_at_one_part_is_never_saved() {
    let lab = Lab::new();
    lab.build(json!({"id":"cupboard","source":CUPBOARD})).unwrap();
    let head = lab.head();
    let look = lab.call("model.build", json!({"id":"cupboard","base":head,"only":["door"],"params":{"height":1}})).unwrap();
    assert_eq!((look["partCount"].as_u64(), look["dryRun"].as_bool()), (Some(1), Some(true)));
    assert_eq!(look["changes"]["removed"], json!([]));
    assert_eq!(lab.head(), head);
    let e = lab.call("model.build", json!({"id":"cupboard","base":head,"only":["dor"]})).unwrap_err();
    assert_eq!((code(&e).as_str(), message("", &e)["fix"].as_str()), ("unknown_part", Some("`door`")));
}

#[test]
fn one_part_returns_to_an_earlier_revision_and_stays_there() {
    let lab = Lab::new();
    let first = lab.build(json!({"id":"cupboard","source":CUPBOARD})).unwrap();
    let good = lab.look(json!({"id":"cupboard","part":"knob"}))["part"].clone();
    // A later edit makes the knob worse and the body better.
    let next = CUPBOARD.replace("sphere(0.015)", "box(0.1, 0.1, 0.01)").replace("const wall = 0.02", "const wall = 0.03");
    lab.build(json!({"id":"cupboard","source":next})).unwrap();
    let back = lab.build(json!({"id":"cupboard","restore":{"part":"knob","revision":first["revision"]}})).unwrap();
    println!("{}", back);
    let changed = back["changes"]["changed"].as_object().unwrap();
    assert_eq!(changed.keys().collect::<Vec<_>>(), ["knob"]);
    let now = lab.look(json!({"id":"cupboard","part":"knob"}))["part"].clone();
    assert_eq!((&now["volume"], &now["min"], &now["parent"]), (&good["volume"], &good["min"], &good["parent"]));
    // Editing another part keeps it, and so does a changed comment.
    let next = format!("// tidy\n{}", next.replace("const wall = 0.03", "const wall = 0.035"));
    let other = lab.build(json!({"id":"cupboard","source":next})).unwrap();
    assert_eq!(other["restored"]["knob"], first["revision"]);
    assert_eq!(other["changes"]["changed"].as_object().unwrap().keys().collect::<Vec<_>>(), ["body"]);
    // Editing the part itself wins, and says so.
    let edited = lab.build(json!({"id":"cupboard","source":next.replace("box(0.1, 0.1, 0.01)", "sphere(0.03)")})).unwrap();
    assert!(edited.get("restored").is_none());
    assert!(edited["notices"][0].as_str().unwrap().contains("knob"), "{edited}");
}

#[test]
fn a_placed_door_swings_to_its_limit_and_stops() {
    let lab = Lab::new();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[
        {"op":"terrain.configure","value":{"form":"flat"}},
        {"op":"script.set","id":"game","source":"function step(f) {\n  const push = f.tick < 60 ? [0, -6, 0] : f.tick < 90 ? [0, 6, 0] : [0, 0, 0]\n  return { actors: { cupboard_1: {}, \"cupboard_1.door\": { torque: push } } }\n}\nreturn {step}"}]})).unwrap();
    let built = lab.build(json!({"id":"cupboard","source":CUPBOARD,"place":{"as":"cupboard_1","at":[1,0,2],"turn":30}})).unwrap();
    println!("{}", built["placed"]);
    assert_eq!(built["placed"]["joints"], 1);
    let p = lab.project();
    let masks: Vec<u32> = ["cupboard_1", "cupboard_1.door"].iter().map(|id| p.by_id(id).unwrap().components.visual.as_ref().unwrap().section_mask).collect();
    assert_eq!(masks[0] & masks[1], 0);
    assert_eq!((masks[0] | masks[1]).count_ones(), 3);

    let run = lab.put("run.start", json!({"seat":0})).unwrap();
    let run = run.text("run").unwrap().to_owned();
    let mut widest = 0f64;
    let mut last = 0.;
    let mut shut = 0f64;
    for i in 0..36 {
        lab.put("run.step", json!({"run":run,"ticks":10,"expectedTick":i * 10})).unwrap();
        let actors = lab.call("play.actors", json!({"run":run,"id":"cupboard_1.door","fields":["rotation","translation"]})).unwrap();
        let q: [f64; 4] = serde_json::from_value(actors["rows"][0]["rotation"].clone()).unwrap();
        let turned = (2. * q[1].atan2(q[3])).to_degrees() - 30.;
        last = (turned + 540.).rem_euclid(360.) - 180.;
        widest = widest.max(last.abs());
        if i < 5 {
            shut = shut.max(last.abs());
        }
    }
    println!("door {last:.1} widest {widest:.1}");
    // Pushed inwards it stays shut. Pushed outwards it opens all the way.
    assert!(shut < 1., "{shut}");
    assert!((last.abs() - 110.).abs() < 3. && widest < 115., "door ended at {last}, widest {widest}");
}

#[test]
fn metal_brings_something_to_reflect_to_an_empty_scene() {
    let ball = |material: &str| {
        format!("material(\"m\", \"{material}\")\npart(\"ball\", sphere(0.2).on([0, 0, 0]), {{ material: \"m\" }})")
    };
    let ask = |id: &str, material: &str| {
        json!({"id":id,"source":ball(material),"quality":"draft","views":[],"place":{"as":id,"at":[1,0,2]}})
    };
    let probes = |lab: &Lab| lab.project().game.environment.reflection_probes.clone();
    let lab = Lab::new();
    let built = lab.build(ask("cup", "brass")).unwrap();
    assert!(built["notices"].to_string().contains("reflection probe"), "{}", built["notices"]);
    let made = probes(&lab);
    assert_eq!((made.len(), made[0].id.as_str()), (1, "cup"));
    assert!(made[0].influence([1., 0., 2.].into()) > 0.99, "{made:?}");
    assert!(made[0].origin().y > 0.4, "inside the model: {made:?}");
    // It is the one thing in the scene that nobody asked for, so the answer
    // names it, and taking the build back takes it along.
    assert_eq!(built["changes"], json!({"reflectionProbe":"cup"}));
    let placed = lab.head();
    lab.put("revision.revert", json!({"base":placed,"revision":placed})).unwrap();
    assert!(probes(&lab).is_empty() && lab.project().by_id("cup").is_none());
    lab.put("revision.revert", json!({"base":lab.head(),"revision":lab.head()})).unwrap();
    assert_eq!(probes(&lab), made);
    // The scene has one now, so nothing more is said or done.
    let more = lab.build(ask("pot", "copper")).unwrap();
    assert!(!more["notices"].to_string().contains("probe"), "{}", more["notices"]);
    assert_eq!(probes(&lab), made);

    // One lamp or marker is enough to leave the scene to its author.
    for components in [json!({"Transform":{},"Light":{"color":"#ffffff","lumens":800,"radius":6}}), json!({"Transform":{}})] {
        let lab = Lab::new();
        let op = json!({"op":"create","id":"thing","components":components});
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[op]})).unwrap();
        let built = lab.build(ask("cup", "brass")).unwrap();
        assert!(probes(&lab).is_empty() && built["changes"].is_null(), "{}", built["changes"]);
        assert!(built["notices"].to_string().contains("scene.patch"));
    }

    // Among other things an agent decides. Wood needs none.
    let lab = Lab::new();
    let built = lab.build(ask("box", "oak")).unwrap();
    assert!(!built["notices"].to_string().contains("probe") && probes(&lab).is_empty());
    let built = lab.build(ask("cup", "brass")).unwrap();
    assert!(built["notices"].to_string().contains("scene.patch") && probes(&lab).is_empty(), "{}", built["notices"]);
}

/// Four walls whose corners overlap, with a doorway in the front one.
fn hut(collider: &str, detail: &str) -> String {
    format!(
        r#"
const C = {{ collider: {collider} }}
const low = box(3.2, 0.1, 3.2).on([0, 0, 0])
const base = part("floor", low, C)
const wall = (name, w, h, d, at) => part(name, box(w, h, d).at(at){detail}, {{ ...C, parent: base, touches: [base] }})
wall("back", 3, 2.4, 0.2, [0, 1.25, 1.4])
wall("left", 0.2, 2.4, 3, [-1.4, 1.25, 0])
wall("right", 0.2, 2.4, 3, [1.4, 1.25, 0])
wall("front_left", 1, 2.4, 0.2, [-1, 1.25, -1.4])
wall("front_right", 1, 2.4, 0.2, [1, 1.25, -1.4])
wall("lintel", 1.4, 0.4, 0.2, [0, 2.25, -1.4])
"#
    )
}
#[test]
fn somebody_can_walk_through_a_placed_doorway() {
    let walker = |x: f32| json!({"Transform":{"translation":[x,1.05,-4]},"Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.25,"halfHeight":0.6}}});
    let fine = ".subdivide(5, { keep: \"all\" })";
    for (name, collider, detail, fixed, want) in [
        ("boxes", "\"box\"", "", true, "mesh"),
        ("hulls", "\"hulls\"", "", true, "mesh"),
        ("looks", "\"auto\"", "", true, "mesh"),
        ("detailed", "\"auto\"", fine, true, "mesh"),
        ("moving", "\"auto\"", "", false, "7 pieces"),
    ] {
        let lab = Lab::new();
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[
            {"op":"terrain.configure","value":{"form":"flat"}},
            {"op":"create","id":"guest","components":walker(0.)},
            {"op":"create","id":"thief","components":walker(-1.)},
            {"op":"script.set","id":"game","source":"function step(f) {\n  const go = { actions: [{ type: \"moveAndSlide\", value: { displacement: [0, 0, 0.05] } }] }\n  return { actors: { guest: go, thief: go } }\n}\nreturn {step}"}]})).unwrap();
        let built = lab.build(json!({"id":"hut","source":hut(collider, detail),"quality":"draft","views":[],"place":{"as":"hut_1","at":[0,0,0],"fixed":fixed}})).unwrap();
        println!("{name}: {} {} {}", built["triangles"], built["placed"], built["notices"]);
        assert!(built["placed"]["bodies"][0]["shape"].as_str().unwrap().starts_with(want), "{name}: {}", built["placed"]);
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        lab.put("run.step", json!({"run":run,"ticks":90,"expectedTick":0})).unwrap();
        let z = |id: &str| {
            let actors = lab.call("play.actors", json!({"run":run,"id":id,"fields":["translation"]})).unwrap();
            actors["rows"][0]["translation"][2].as_f64().unwrap()
        };
        let (guest, thief) = (z("guest"), z("thief"));
        println!("{name}: guest {guest:.2} thief {thief:.2}");
        // Four and a half metres would end at 0.5, in the middle of the room.
        assert!(guest > 0.3, "{name}: the doorway is closed at {guest}");
        // The wall stops them, or is pushed along when the hut can move.
        assert!(thief < if fixed { -1.6 } else { guest - 1.2 }, "{name}: the wall is open, {thief}");
        assert!(!built["notices"].to_string().contains("one hull"), "{name}: {}", built["notices"]);
    }
}
#[test]
fn a_moving_body_says_which_colliders_melted() {
    let lab = Lab::new();
    // More palings than one moving body can have pieces.
    let fence = r#"
const rail = part("rail", box(6, 0.1, 0.05).on([0, 0, 0]), { collider: "box" })
for (let i = 0; i < 24; i++) part(`paling_${i}`, box(0.05, 1, 0.05).at([-2.875 + i * 0.25, 0.55, 0]), { parent: rail, touches: [rail], collider: "box" })
"#;
    let ask = |fixed: bool| json!({"id":"fence","source":fence,"quality":"draft","views":[],"place":{"as":"fence_1","at":[0,0,0],"fixed":fixed}});
    let built = lab.build(ask(false)).unwrap();
    println!("{}\n{}", built["placed"], built["notices"]);
    let notices = built["notices"].as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect::<Vec<_>>();
    let told = notices.iter().find(|n| n.contains("one hull")).expect("a notice about the hull");
    for part in ["`fence_1`", "`paling_", "16 pieces", "litres", "collider: [", "fixed: true"] {
        assert!(told.contains(part), "{part}: {told}");
    }
    let built = lab.build(ask(true)).unwrap();
    assert!(!built["notices"].to_string().contains("one hull"), "{}", built["notices"]);
}
#[test]
fn a_cab_stays_open_when_it_moves() {
    let lab = Lab::new();
    let cab = |collider: &str| {
        format!(
            r#"part("cab", box(1.8, 1.5, 4).shell(0.1).cut(box(3, 0.6, 0.8).row(2, [0, 0, 2]), "window").on([0, 0, 0]), {{ {collider} }})"#
        )
    };
    let ask = |collider: &str| json!({"id":"cab","source":cab(collider),"quality":"draft","views":[],"place":{"as":"cab_1","at":[0,0,0],"fixed":false}});
    let built = lab.build(ask("")).unwrap();
    println!("{} {}", built["placed"], built["notices"]);
    let shape = built["placed"]["bodies"][0]["shape"].as_str().unwrap();
    assert!(shape.ends_with("pieces"), "{shape}");
    // Who asks for one hull gets it, and hears what it does.
    let built = lab.build(ask("collider: \"hull\"")).unwrap();
    println!("{} {}", built["placed"], built["notices"]);
    let told = built["notices"].to_string();
    assert!(told.contains("`cab`") && told.contains("times the room") && told.contains("hulls"), "{told}");
}

#[test]
fn an_edit_and_its_undo_store_the_same_file_as_a_fresh_build() {
    let source = |pod: &str| include_str!("../recipes/turret.psy").replacen("const pod = box(0.14", &format!("const pod = box({pod}"), 1);
    let build = |lab: &Lab, pod: &str| {
        lab.build(json!({"id":"turret","source":source(pod),"quality":"draft","views":[]})).unwrap();
        lab.project().assets["turret"].digest.clone()
    };
    let warm = Lab::new();
    let [first, edited, back] = ["0.14", "0.141", "0.14"].map(|pod| build(&warm, pod));
    assert_ne!(first, edited);
    assert_eq!(first, back);
    assert_eq!([first, edited], ["0.14", "0.141"].map(|pod| build(&Lab::new(), pod)));
}
#[test]
fn a_built_model_can_be_measured_and_compared() {
    let lab = Lab::new();
    let first = lab.build(json!({"id":"cupboard","source":CUPBOARD})).unwrap();
    let parts = lab.look(json!({"id":"cupboard"}));
    assert_eq!(parts["rows"].as_array().unwrap().len(), 3);
    assert_eq!(parts["rows"][1]["joint"], "hinge 0..110°");

    // The door leaf ends 2 mm in front of the body.
    let gap = lab.look(json!({"id":"cupboard","part":"door","to":"body"}));
    println!("{gap}");
    assert!((gap["distance"].as_f64().unwrap() - 0.002).abs() < 1e-5, "{gap}");
    let sunk = lab.look(json!({"id":"cupboard","part":"knob","to":"door"}));
    println!("{sunk}");
    assert!((sunk["depth"].as_f64().unwrap() - 0.001).abs() < 2e-4, "{sunk}");

    // Halfway up, the body is a U of 2 cm walls.
    let cut = lab.look(json!({"id":"cupboard","section":{"axis":"y","at":0.3}}));
    println!("{}", cut["cut"]);
    let body = &cut["cut"].as_array().unwrap().iter().find(|r| r["part"] == "body").unwrap()["area"];
    assert!((body.as_f64().unwrap() - (0.6 * 0.4 - 0.56 * 0.38)).abs() < 1e-5, "{body}");
    assert_eq!(cut["thumbnails"].as_array().unwrap().len(), 1);

    let walls = lab.look(json!({"id":"cupboard","what":"walls","part":"body"}));
    assert!((walls["walls"][0]["thinnest"].as_f64().unwrap() - 0.02).abs() < 1e-6, "{walls}");

    let there = lab.look(json!({"id":"cupboard","what":"walls","part":"body","at":[0.31, 0.5, 0]}));
    assert!((there["wall"]["thickness"].as_f64().unwrap() - 0.02).abs() < 1e-6 && there["wall"]["surface"] == "right", "{there}");
    let outline = lab.look(json!({"id":"cupboard","part":"body","section":{"axis":"y","at":0.3}}));
    assert!(outline["cut"][0]["loops"][0]["points"].as_array().unwrap().len() >= 8, "{}", outline["cut"]);
    let names = lab.look(json!({"id":"cupboard","what":"surfaces","part":"body","limit":100}));
    println!("{names}");
    assert!(names["rows"].as_array().unwrap().iter().any(|r| r["surface"] == "top"));
    assert!(names["rows"].as_array().unwrap().iter().any(|r| r["edge"].is_string()));

    lab.build(json!({"id":"cupboard","params":{"height":1.2}})).unwrap();
    let both = lab.look(json!({"id":"cupboard","from":first["revision"]}));
    println!("{both}");
    assert!(both["changes"]["changed"]["door"].as_str().unwrap().starts_with("reshaped: size"));
    keep(&both, "compare");
    keep(&cut, "section");
}
pub(super) fn keep(v: &Value, name: &str) {
    if let Ok(dir) = std::env::var("MODELER_PICTURES") {
        std::fs::copy(v["previews"][0].as_str().unwrap(), format!("{dir}/{name}.png")).unwrap();
    }
}

#[test]
fn a_reference_picture_scores_proportions() {
    let lab = Lab::new();
    // The photograph shows something as tall but a third wider.
    let photo = image::RgbaImage::from_fn(500, 500, |x, y| {
        image::Rgba(if (50..450).contains(&x) && (50..450).contains(&y) { [90, 60, 30, 255] } else { [240, 240, 240, 255] })
    });
    std::fs::create_dir_all(lab.root.join("game/assets")).unwrap();
    photo.save(lab.root.join("game/assets/photo.png")).unwrap();
    let a = json!({"id":"cupboard","source":CUPBOARD,"reference":{"path":"assets/photo.png","view":"front"}});
    let out = lab.build(a).unwrap();
    println!("{}", out["reference"]);
    assert_eq!(out["reference"]["overlap"], 0.75);
    assert_eq!(out["reference"]["aspect"], json!({"model":0.75,"reference":1.0}));
    assert!(out["reference"]["hints"][0].as_str().unwrap().contains("25% too narrow"));
    assert_eq!(out["previews"].as_array().unwrap().len(), 2);
    if let Ok(dir) = std::env::var("MODELER_PICTURES") {
        std::fs::copy(out["previews"][1].as_str().unwrap(), format!("{dir}/reference.png")).unwrap();
    }
}

/// A made-up photograph: the cupboard through a camera that nobody is told,
/// before a pale wall, larger than the frame. What is found has to put the
/// model over it, and a wrong size has to show.
#[test]
fn a_photograph_of_a_part_finds_its_camera_and_lies_over_the_model() {
    use glam::{DVec2, DVec3};
    use crate::kernel::{
        photo::Camera,
        preview::{Lens, Shot, silhouette},
    };
    let lab = Lab::new();
    lab.build(json!({"id":"cupboard","source":CUPBOARD,"views":[]})).unwrap();
    let doc = crate::kernel::recipe::run(CUPBOARD, &Default::default()).unwrap();
    let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    let hidden = Camera { eye: DVec3::new(0.9, 1.15, -1.5), target: DVec3::new(0.12, 0.5, 0.), fov: 30., roll: 3. };
    let size = [900, 600];
    let black = silhouette(&model, &Shot { lens: Lens::Camera(hidden), ..Shot::default() }, size).unwrap();
    let photo = image::RgbaImage::from_fn(size[0], size[1], |x, y| {
        let wall = (236 - x / 60 - y / 40) as u8;
        image::Rgba(if black.rgba[((y * size[0] + x) * 4) as usize] < 128 { [110, 74, 40, 255] } else { [wall, wall, wall - 4, 255] })
    });
    std::fs::create_dir_all(lab.root.join("game/assets")).unwrap();
    photo.save(lab.root.join("game/assets/photo.png")).unwrap();
    let record = lab.call("model.inspect", json!({"id":"cupboard"})).unwrap();
    println!("{record}");

    // The corners of the box around it, by their places and one by its name.
    let (lo, hi) = model.bounds().map(|b| (b.min, b.max)).unwrap();
    let see = |p: DVec3| hidden.see(p, DVec2::new(900., 600.)).unwrap().0.round().to_array();
    let points: Vec<Value> = (0..8).map(|i| DVec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z })).map(|p| json!({"pixel":see(p),"at":p.to_array()})).collect();
    let mut points = json!(points);
    let named = crate::kernel::preview::place(&model, "body").unwrap();
    points.as_array_mut().unwrap().push(json!({"pixel":see(named),"at":"body"}));
    let ask = json!({"path":"assets/photo.png","id":"cupboard","points":points});
    let out = lab.call("model.camera", ask.clone()).unwrap();
    println!("{out}");
    assert!(out["settled"] == true && out["off"].as_f64().unwrap() < 0.6 && out["points"][8]["name"] == "body", "{out}");
    let eye: Vec<f64> = serde_json::from_value(out["camera"]["eye"].clone()).unwrap();
    assert!(DVec3::from_slice(&eye).distance(hidden.eye) < 0.02, "{out}");
    assert_eq!(out["previews"].as_array().unwrap().len(), 1);
    // Pixels of a copy at half the size give the same.
    let mut half = ask.clone();
    half["size"] = json!([450, 300]);
    half["points"].as_array_mut().unwrap().iter_mut().for_each(|p| p["pixel"] = json!([p["pixel"][0].as_f64().unwrap() / 2., p["pixel"][1].as_f64().unwrap() / 2.]));
    let small = lab.call("model.camera", half).unwrap();
    assert!((small["camera"]["fov"].as_f64().unwrap() - 30.).abs() < 0.5, "{small}");
    let mut wrong = ask;
    wrong["size"] = json!([600, 600]);
    assert!(format!("{:?}", lab.call("model.camera", wrong).unwrap_err()).contains("bad_photo"));

    let reference = json!({"path":"assets/photo.png","camera":out["camera"]});
    let seen = lab.call("model.inspect", json!({"id":"cupboard","reference":reference})).unwrap();
    let r = &seen["reference"];
    println!("{r}");
    assert!(r["overlap"].as_f64().unwrap() > 0.985 && r["outline"]["off"].as_f64().unwrap() < 1.5, "{r}");
    // The same camera is a view, at the shape of the photograph.
    let view = lab.call("model.inspect", json!({"id":"cupboard","views":[out["camera"]]})).unwrap();
    let sheet = image::open(view["previews"][0].as_str().unwrap()).unwrap();
    assert!((f64::from(sheet.width()) / f64::from(sheet.height()) - 1.5).abs() < 0.01);
    // Turned around, it no longer fits, and the answer says where.
    let mut off = reference.clone();
    off["camera"]["target"][1] = json!(0.6);
    let r = lab.call("model.inspect", json!({"id":"cupboard","reference":off})).unwrap()["reference"].clone();
    assert!(r["overlap"].as_f64().unwrap() < 0.95 && !r["worst"].as_array().unwrap().is_empty(), "{r}");

    // A busy picture is no error when the camera is known.
    let noise = image::RgbaImage::from_fn(900, 600, |x, y| image::Rgba([(x / 7 * 97 % 256) as u8, (y / 5 * 57 % 256) as u8, ((x / 9 + y / 11) * 31 % 256) as u8, 255]));
    noise.save(lab.root.join("game/assets/noise.png")).unwrap();
    let mut busy = reference;
    busy["path"] = json!("assets/noise.png");
    let r = lab.call("model.inspect", json!({"id":"cupboard","reference":busy})).unwrap()["reference"].clone();
    assert!(r.get("overlap").is_none() && r["hints"][0].as_str().unwrap().contains("half and half"), "{r}");
}

#[test]
fn views_that_contradict_themselves_say_so() {
    let lab = Lab::new();
    lab.build(json!({"id":"cupboard","source":CUPBOARD,"views":[]})).unwrap();
    let eye = json!({"eye":[0, 1, -3],"target":[0, 0.4, 0]});
    let with = |k: &str, v: Value| {
        let mut e = eye.clone();
        e[k] = v;
        e
    };
    let ask = |views: Value| lab.call("model.inspect", json!({"id":"cupboard","views":views}));
    assert!(ask(json!([eye])).is_ok());
    for (views, code) in [
        (json!([with("view", json!("front"))]), "bad_view"),
        (json!([with("focus", json!({"at":[0, 0, 0]}))]), "bad_view"),
        (json!([with("fov", json!(180))]), "fov"),
        (json!([with("target", json!([0, 1, -3]))]), "target"),
        (json!([with("eye", json!([0, null, 1]))]), "eye"),
        (json!([with("aspect", json!(2)), {"view":"front","aspect":1}]), "mixed_sizes"),
        (json!([{"view":"front","size":0.2}]), "focus: {at, size}"),
    ] {
        let e = format!("{:?}", ask(views.clone()).map(|v| panic!("{views}: {v}")).unwrap_err());
        assert!(e.contains(code), "{views}: {e}");
    }
}

#[test]
fn an_exported_game_does_not_carry_the_recipe() {
    let lab = Lab::new();
    std::fs::write(lab.project_root().join("own.psy"), "library(\"own\", { version: \"1.0.0\", license: \"MIT\", about: \"Pegs\" })\nconst secretPeg = 0.02\nentry(\"peg\", { about: \"A peg\" }, () => cylinder(secretPeg, 0.05))\n").unwrap();
    lab.put("kit.apply", json!({"base":lab.head(),"path":"own.psy"})).unwrap();
    let source = format!("{CUPBOARD}\npart(\"peg\", use(\"own@1\").peg().at([0, 0.82, 0]), {{ parent: \"body\" }})");
    lab.build(json!({"id":"cupboard","source":source,"place":{}})).unwrap();
    let p = lab.project();
    let all = serde_json::to_string(&p).unwrap();
    assert!(all.contains("const wall") && all.contains("const secretPeg"));
    let out = lab.root.join("cooked");
    std::fs::create_dir(&out).unwrap();
    engine::project::cook_for(&p, &lab.root.join("game"), &out).unwrap();
    let mut open = vec![out];
    let mut files = 0;
    while let Some(dir) = open.pop() {
        for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            if f.is_dir() {
                open.push(f);
                continue;
            }
            files += 1;
            let bytes = std::fs::read(&f).unwrap();
            for secret in ["const wall", "secretPeg", "\"modeler\""] {
                assert!(!bytes.windows(secret.len()).any(|w| w == secret.as_bytes()), "{secret} in {}", f.display());
            }
        }
    }
    assert!(files > 1);
}

#[test]
fn a_live_game_accepts_a_reshaped_build() {
    let lab = Lab::new();
    lab.build(json!({"id":"cupboard","source":CUPBOARD})).unwrap();
    let source = r#"{"op":"create","id":"prop","at":[0,0,0],"components":{"Visual":{"kind":"model","asset":"cupboard"}}}"#;
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[serde_json::from_str::<Value>(source).unwrap()]})).unwrap();
    let old = lab.project();
    lab.build(json!({"id":"cupboard","source":CUPBOARD.replace("sphere(0.015)", "cylinder({ radius: 0.012, height: 0.02, axis: \"z\" })")})).unwrap();
    let report = pe_importers::model::pipeline::prep::compare_live(&lab.root.join("game"), &old, &lab.project(), false).unwrap();
    assert_eq!(report["compatible"], true, "{report}");
    assert_eq!(report["changed"][0]["id"], "cupboard");
}

/// A machine with every kind of joint, and far more small parts than a body
/// can pick from.
const MACHINE: &str = r#"
const steel = material("steel")
const bed = part("bed", box(2, 0.1, 1).move([0, 0.55, 0]), { material: steel })
for (let i = 0; i < 36; i++) part(`bolt_${i}`, cylinder(0.01, 0.03).move([-0.95 + i * 0.05, 0.61, 0.45]), { parent: bed, material: steel, touches: [bed] })
part("tray", box(0.4, 0.05, 0.3).move([0, 0.65, -0.1]), { parent: bed, material: steel, joint: slider({ axis: "x", at: [0, 0.65, -0.1], limits: [-0.5, 0.5] }) })
const wheel = part("wheel", cylinder(0.2, 0.05, { axis: "z" }).move([0.7, 0.55, -0.6]), { parent: bed, material: steel, joint: spin({ axis: "z", at: [0.7, 0.55, -0.6] }) })
part("lamp", box(0.05, 0.3, 0.05).move([-0.8, 0.8, 0]), { parent: bed, material: steel, joint: ball({ at: [-0.8, 0.63, 0], lean: 30 }) })
"#;

#[test]
fn a_machine_with_many_parts_moves_on_every_joint() {
    let lab = Lab::new();
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[
        {"op":"terrain.configure","value":{"form":"flat"}},
        {"op":"script.set","id":"game","source":"function step(f) {\n  return { actors: { m: {}, \"m.tray\": { force: [400, 0, 0] }, \"m.wheel\": { torque: [0, 0, 40] }, \"m.lamp\": { torque: [0, 0, 1] } } }\n}\nreturn {step}"}]})).unwrap();
    let built = lab.build(json!({"id":"machine","source":MACHINE,"views":[],"place":{"as":"m"}})).unwrap();
    println!("{built}");
    assert_eq!(built["placed"]["joints"], 3);
    // The stored table still names every bolt.
    assert_eq!(lab.look(json!({"id":"machine","limit":100}))["rows"].as_array().unwrap().len(), 40);
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    lab.put("run.step", json!({"run":run,"ticks":120,"expectedTick":0})).unwrap();
    let state = |id: &str| lab.call("play.actors", json!({"run":run,"id":id,"fields":["rotation","translation"]})).unwrap()["rows"][0].clone();
    let (tray, wheel, lamp) = (state("m.tray"), state("m.wheel"), state("m.lamp"));
    println!("{tray}\n{wheel}\n{lamp}");
    assert!((tray["translation"][0].as_f64().unwrap() - 0.5).abs() < 0.03, "{tray}");
    assert!((wheel["translation"][0].as_f64().unwrap() - 0.7).abs() < 0.01, "{wheel}");
    // The wheel turned about its own axle and nothing else.
    assert!(wheel["rotation"][0].as_f64().unwrap().abs() < 0.02 && wheel["rotation"][2].as_f64().unwrap().abs() > 0.05, "{wheel}");
    let q: [f64; 4] = serde_json::from_value(lamp["rotation"].clone()).unwrap();
    let lean = (1. - 2. * (q[0] * q[0] + q[2] * q[2])).acos().to_degrees();
    assert!(lean < 33., "the lamp leans {lean}");
}

/// The recipes shipped as examples go through the whole command.
#[test]
fn the_example_recipes_become_assets() {
    let lab = Lab::new();
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes");
    let mut seen = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|x| x != "psy") {
            continue;
        }
        let name = file.file_stem().unwrap().to_str().unwrap().to_owned();
        let built = lab.build(json!({"id":name,"source":std::fs::read_to_string(&file).unwrap(),"views":[],"quality":"draft","place":{"at":[seen * 3, 0, 0]}})).unwrap();
        println!("{name}: {} triangles, {} bytes, {}\n  {}\n  {}\n  {}", built["triangles"], built["bytes"], built["ms"], built["report"], built["placed"], built["notices"]);
        assert!(built["triangles"].as_u64().unwrap() > 100, "{built}");
        if name == "cottage" {
            // Colliders that overlap would melt into one hull and close the doorway.
            assert_eq!(built["placed"]["bodies"][0]["shape"], "12 pieces", "{}", built["placed"]);
        }
        seen += 1;
    }
    assert!(seen >= 6);
}

/// A rigged character keeps its bones, weights and clip on the way into a
/// game, and moves there as its previews show.
#[test]
fn a_rigged_character_waves_in_the_engine_as_in_its_previews() {
    use art::visual::Pose;
    use glam::{DVec3, Mat4, Vec3};
    use crate::kernel::{model::Target, organic::skin};
    let lab = Lab::new();
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes/ranger.psy")).unwrap();
    let bent = json!({"view":"front","focus":["forearm_right"],"pose":{"forearm_right":[0, 0, 90]}});
    let built = lab.build(json!({"id":"ranger","source":source,"views":[bent]})).unwrap();
    assert_eq!(built["clips"], json!(["wave"]), "{built}");
    keep(&built, "bent arm");

    let (db, s) = lab.service.connect(&lab.session).unwrap();
    let project = store::read(&db.sql, &s.head).unwrap();
    let asset = &project.assets["ranger"];
    let bytes = engine::assets::bytes(&db.root, asset).unwrap();
    let game = pe_importers::model::pipeline::prep::imported(asset, &bytes).unwrap();
    let rig = &game.model.rig;
    let made = rebuild(&db, &s, &stored(&project, "ranger", &s.head).unwrap()).unwrap().model;
    let skeleton = made.skeleton.as_ref().unwrap();

    // Every bone, hanging from the same parent.
    let node = |name: &str| rig.nodes.iter().position(|n| n.name == name).unwrap_or_else(|| panic!("no bone {name}"));
    for b in &skeleton.bones {
        let above = rig.nodes[node(&b.name)].parent.map(|p| rig.nodes[p].name.as_str());
        if let Some(p) = b.parent {
            assert_eq!(above, Some(skeleton.bones[p].name.as_str()), "{}", b.name);
        }
    }
    assert!(!rig.skins.is_empty() && rig.skins.iter().all(|s| s.joints.len() <= skeleton.bones.len()));
    let wave = rig.clips.iter().position(|c| c.name == "wave").expect("the clip is there");
    assert!((rig.clips[wave].length - 1.6).abs() < 1e-3);

    // Half way through the clip, both sides bend the skin alike.
    let time = 0.8;
    let turns = made.clips[0].tracks.iter().filter_map(|t| {
        let Target::Bone(i) = t.target else { return None };
        let key = t.keys.iter().min_by(|a, b| (a.time - time).abs().total_cmp(&(b.time - time).abs()))?;
        Some((skeleton.bones[i].name.clone(), key.rotation))
    });
    let posed = skin::pose(&made, &turns.collect());
    let flat = |m: &Model| -> Vec<DVec3> {
        let world = m.world(&BTreeMap::new());
        m.parts.iter().zip(world).flat_map(|(p, w)| p.solid.points.iter().map(move |&x| w.transform_point3(x))).collect()
    };
    let (rest, moved) = (flat(&made), flat(&posed));
    let fix = game.model.correction.as_ref().map_or(Mat4::IDENTITY, Mat4::from_cols_array);
    // The coarse level and the one seen from close by.
    let detail = game.model.detail.as_ref().expect("two levels");
    let place = |close: bool, clip: Option<usize>, seconds: f64| -> Vec<Vec3> {
        let mut pose = Pose::default();
        rig.sample(&game.stream.keys, clip, seconds as f32, false, &mut pose);
        let mut out = vec![];
        for (p, fine) in game.model.pieces.iter().zip(&detail.ranges) {
            let (stream, [first, count]) = if close { (&game.detail, *fine) } else { (&game.stream, [p.first, p.count]) };
            let skin = p.skin.expect("every part is skinned");
            for &i in &stream.indices[first as usize..(first + count) as usize] {
                let v = &stream.vertices[i as usize];
                let sum: u32 = v.weights.iter().map(|&w| u32::from(w)).sum();
                assert_eq!(sum, 255);
                let at = v.joints.iter().zip(v.weights).map(|(&j, w)| {
                    pose.joints[pose.starts[skin] + usize::from(j)].transform_point3(Vec3::from_array(v.pos)) * (f32::from(w) / 255.)
                });
                out.push(fix.transform_point3(at.sum()));
            }
        }
        out
    };
    // The engine reorders points and packs weights into bytes. A cheaper level
    // has points of its own between those of the model, so in both poses it only
    // has to lie as near to the model as it says.
    let error = built["levels"].as_array().unwrap().last().unwrap()["error"].as_f64().unwrap();
    for (close, error) in [(false, error), (true, 0.)] {
        let (still, waving) = (place(close, None, 0.), place(close, Some(wave), time));
        let (mut worst, mut total, mut count, mut travel) = (0f64, 0., 0, 0f64);
        for (a, b) in still.iter().zip(&waving).step_by(7) {
            let (a, b) = (a.as_dvec3(), b.as_dvec3());
            let nearest = |all: &[DVec3], x: DVec3| (0..all.len()).min_by(|&i, &j| all[i].distance_squared(x).total_cmp(&all[j].distance_squared(x))).unwrap();
            let near = nearest(&rest, a);
            assert!(rest[near].distance(a) < 1e-3 + error * 2., "{a} is not a point of the model");
            let off = moved[if close { near } else { nearest(&moved, b) }].distance(b);
            worst = worst.max(off);
            total += off;
            count += 1;
            travel = travel.max(a.distance(b));
        }
        let mean = total / f64::from(count);
        println!("{} triangles good to {error:.5} m, {count} points checked, moved up to {travel:.3} m, off by {mean:.6} m on average and {worst:.5} m at most", still.len() / 3);
        assert!(count > if close { 500 } else { 200 } && travel > 0.2, "the arm does not move: {travel}");
        assert!(mean < 2e-4 + error && worst < 2e-3 + error * 2., "{mean} {worst}");
    }
}
#[test]
fn a_pose_names_bones_and_joints() {
    let lab = Lab::new();
    let source = "part(\"arm\", limb([[0, 0, 0], [0, 1, 0]], 0.1))\nrig([{ name: \"low\", head: [0, 0, 0], tail: [0, 0.5, 0] }, { name: \"high\", parent: \"low\", tail: [0, 1, 0] }])";
    let ask = |pose: Value| lab.call("model.inspect", json!({"id":"arm","views":[{"view":"front","pose":pose}]}));
    lab.build(json!({"id":"arm","source":source,"views":[]})).unwrap();
    let seen = ask(json!({"high":[0, 0, 60]})).unwrap();
    assert_eq!(seen["thumbnails"].as_array().unwrap().len(), 1);
    let e = ask(json!({"high":60})).unwrap_err();
    assert_eq!((code(&e).as_str(), message("model.inspect", &e)["fix"].as_str().unwrap()), ("bad_pose", "{\"high\": [0, 0, 60]}"));
    assert_eq!(code(&ask(json!({"hihg":[0, 0, 60]})).unwrap_err()), "unknown_joint");
    // A bone may also be told where to go, and a view may show a clip.
    ask(json!({"high":{"reach":[0.3, 0.7, 0], "pole":[1, 0, 0]}})).unwrap();
    assert_eq!(code(&ask(json!({"high":{"reach":[0, 3, 0], "pole":[1, 0, 0]}})).unwrap_err()), "out_of_reach");
    let wave = format!("{source}\nclip(\"wave\", {{ tracks: {{ high: [{{ time: 0, rotate: [0, 0, 0] }}, {{ time: 1, aim: [1, 0.5, 0] }}] }} }})");
    let view = |time: f64| json!({"id":"arm","source":wave,"views":[{"view":"front","clip":"wave","time":time}]});
    assert_eq!(lab.build(view(1.)).unwrap()["thumbnails"].as_array().unwrap().len(), 1);
    assert_eq!(code(&lab.build(view(2.)).unwrap_err()), "clip_time");
    // Measuring sees the bend as well: the tip leaves the plane x = 0.3.
    let cut = |pose: Value| lab.look(json!({"id":"arm","section":{"axis":"x","at":-0.3},"pose":pose,"views":[]}))["cut"].as_array().unwrap().len();
    assert_eq!((cut(json!({})), cut(json!({"high":[0, 0, 80]}))), (0, 1));
}
/// The widest limits a recipe may give are also fine for the physics.
#[test]
fn a_hinge_may_cover_a_whole_turn() {
    let lab = Lab::new();
    for (i, limits) in ["[-180, 180]", "[0, 360]", "[-360, 0]"].iter().enumerate() {
        let source = format!("const base = part(\"base\", box(0.4, 0.4, 0.4).on([0, 0, 0]))\npart(\"dial\", cylinder(0.1, 0.05).on(base), {{ parent: base, joint: hinge({{ axis: [0, 0.6, 0.8], at: [0, 0.42, 0], limits: {limits} }}), touches: [base] }})");
        let built = lab.build(json!({"id":format!("dial_{i}"),"source":source,"views":[],"quality":"draft","place":{"at":[i * 2, 0, 0]}}));
        assert!(built.is_ok(), "{limits}: {built:?}");
    }
}

/// A desk lamp keeps its pose, a sign on hooks swings, a lid falls shut.
#[test]
fn joints_hold_only_what_would_sag() {
    let lab = Lab::new();
    let source = r#"
const base = part("base", box(0.4, 1, 0.4).on([0, 0, 0]))
part("arm", box(0.04, 0.04, 0.6).move([0, 1.02, -0.3]), { parent: base, joint: hinge({ axis: "x", at: [0, 1.02, 0], limits: [-60, 60] }), touches: [base] })
part("sign", box(0.3, 0.3, 0.02).move([0.6, 0.65, 0]), { parent: base, touches: [base], joint: hinge({ axis: "x", at: [0.6, 0.8, 0], limits: [-90, 90] }) })
part("lift", box(0.1, 0.1, 0.1).move([-0.3, 0.5, 0]), { parent: base, touches: [base], joint: slider({ axis: "y", at: [-0.3, 0.5, 0], limits: [-0.4, 0.4] }) })
part("loose", box(0.04, 0.04, 0.3).move([0.3, 0.5, -0.15]), { parent: base, touches: [base], joint: hinge({ axis: "x", at: [0.3, 0.5, 0], limits: [-60, 60], physics: { maxTorque: 0 } }) })
"#;
    lab.put("scene.patch", json!({"base":lab.head(),"ops":[
        {"op":"terrain.configure","value":{"form":"flat"}},
        {"op":"script.set","id":"game","source":"function step(f) {\n  return { actors: { s: {}, \"s.sign\": { torque: [f.tick < 20 ? 3 : 0, 0, 0] } }, state: null }\n}\nreturn {step}"}]})).unwrap();
    let built = lab.build(json!({"id":"stand","source":source,"views":[],"place":{"as":"s"}})).unwrap();
    println!("{}", built["placed"]);
    let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
    let lean = |id: &str| {
        let q: [f64; 4] = serde_json::from_value(lab.call("play.actors", json!({"run":run,"id":id,"fields":["rotation"]})).unwrap()["rows"][0]["rotation"].clone()).unwrap();
        (2. * q[0].atan2(q[3])).to_degrees()
    };
    let height = |id: &str| lab.call("play.actors", json!({"run":run,"id":id,"fields":["translation"]})).unwrap()["rows"][0]["translation"][1].as_f64().unwrap();
    lab.put("run.step", json!({"run":run,"ticks":20,"expectedTick":0})).unwrap();
    let (lift, swung) = (height("s.lift"), lean("s.sign"));
    lab.put("run.step", json!({"run":run,"ticks":160,"expectedTick":20})).unwrap();
    println!("arm {} sign {swung} -> {} lift {lift} -> {} loose {}", lean("s.arm"), lean("s.sign"), height("s.lift"), lean("s.loose"));
    assert!(lean("s.arm").abs() < 0.5);
    assert!((height("s.lift") - lift).abs() < 0.002);
    assert!(swung.abs() > 1.);
    assert!(lean("s.loose").abs() > 50.);
}

#[test]
fn a_model_keeps_its_sockets_and_colliders_with_the_asset() {
    let lab = Lab::new();
    let source = r#"
const post = part("post", box(0.2, 1, 0.2).on([0, 0, 0]), { sockets: { top: "top" } })
part("ball", sphere(0.1).move([0, 1.1, 0]), { parent: post, collider: "sphere", joint: ball({ at: [0, 1, 0], lean: 20 }) })
"#;
    lab.build(json!({"id":"post","source":source,"views":[]})).unwrap();
    let stored = &lab.project().assets["post"].settings[FIELD]["parts"];
    assert_eq!(stored[0]["fits"][0]["shape"]["type"], "box", "{stored}");
    assert_eq!(stored[1]["fits"][0]["shape"]["type"], "sphere", "{stored}");
    let part = lab.look(json!({"id":"post","part":"post"}))["part"].clone();
    assert_eq!(part["sockets"][0]["at"], json!([0.0, 1.0, 0.0]), "{part}");
    assert_eq!(part["sockets"][0]["normal"], json!([0.0, 1.0, 0.0]), "{part}");
    assert_eq!(part["collidersMade"][0]["type"], "box", "{part}");
    // Placing it from the stored shapes needs nothing else.
    let ready = lab.look(json!({"id":"post","what":"place"}));
    assert_eq!(ready["bodies"].as_array().unwrap().len(), 2, "{ready}");
}

/// Textures reach the asset, and signs survive a restore of their part.
#[test]
fn lettering_and_pictures_are_part_of_the_model() {
    let lab = Lab::new();
    let mut art = image::RgbaImage::from_pixel(64, 64, image::Rgba([250, 220, 20, 255]));
    for i in 0..64 {
        art.put_pixel(i, i, image::Rgba([200, 0, 0, 255]));
    }
    art.save(lab.root.join("game/badge.png")).unwrap();
    let source = |text: &str| {
        format!(
            r##"
const steel = material("steel")
const locker = part("locker", box(0.4, 0.9, 0.4).bevel("all", 0.006).on([0, 0, 0]), {{ material: material("paint") }})
part("plate", box(0.2, 0.1, 0.006).move([0, 0.7, -0.203]), {{ parent: locker, material: steel,
  decals: [{{ text: "{text}", at: "front", size: 0.05, color: "#101010" }}] }})
part("badge", box(0.12, 0.12, 0.006).move([0, 0.45, -0.203]), {{ parent: locker, material: steel,
  decals: [{{ image: "badge.png", at: "front", size: [0.1, 0.1] }}] }})
"##
        )
    };
    let first = lab.build(json!({"id":"locker","source":source("B7"),"views":["front"]})).unwrap();
    let from = std::path::PathBuf::from(first["previews"][0].as_str().unwrap());
    if let Ok(dir) = std::env::var("MODELER_PICTURES") {
        std::fs::copy(&from, format!("{dir}/locker.png")).unwrap();
    }
    let seen = image::open(&from).unwrap().to_rgb8();
    let yellow = seen.pixels().filter(|p| p[0] > 150 && p[1] > 120 && p[2] < 90).count();
    assert!(yellow > 200, "the badge shows {yellow} yellow pixels");
    println!("{}", lab.project().assets["locker"].settings["report"]);
    assert!(lab.project().assets["locker"].bytes > 100_000);
    let second = lab.build(json!({"id":"locker","source":source("C8"),"views":[]})).unwrap();
    assert_eq!(second["changes"]["changed"], json!({"plate":"decals"}), "{second}");
    let back = lab.build(json!({"id":"locker","views":[],"restore":{"part":"plate","revision":first["revision"]}})).unwrap();
    assert_eq!(back["changes"]["changed"], json!({"plate":"decals"}), "{back}");
    assert_eq!(back["digest"], first["digest"]);
    let missing = lab.build(json!({"id":"locker","source":source("B7").replace("badge.png", "none.png"),"views":[]})).unwrap_err();
    assert_eq!(code(&missing), "picture_missing");
    assert!(format!("{missing:#}").contains("none.png"), "{missing:#}");
}

/// A bevel that `fit` made narrower is measured, not found fault with.
#[test]
fn a_narrowed_bevel_is_told_once() {
    let lab = Lab::new();
    let source = |fit: &str| format!(r#"part("slab", box(0.2, 0.02, 0.2).bevel("all", 0.03{fit}))"#);
    let out = lab.build(json!({"id":"slab","source":source(", { fit: true }"),"views":[]})).unwrap();
    println!("{out}");
    let told = out["narrowed"].as_array().unwrap_or_else(|| panic!("{out}"));
    assert!(told.len() == 1 && told[0].as_str().unwrap().ends_with("instead of 0.03 m"), "{out}");
    assert!(!out["report"]["findings"].to_string().contains("bevel"), "Findings are marked on the pictures: {out}");
    // The second build takes the shape from the cache and still says so.
    let again = lab.build(json!({"id":"slab","source":source(", { fit: true }"),"views":[],"dryRun":true})).unwrap();
    assert!(again.to_string().contains("instead of 0.03 m"), "{again}");
    let refused = lab.build(json!({"id":"slab","source":source(""),"views":[]})).unwrap_err();
    println!("{refused:#}");
    assert_eq!(lab.project().assets.len(), 1);
}

/// The saved asset carries its textures, new colours do not shape anything
/// again, and a model that is too large for the project is refused.
#[test]
fn textures_are_imported_and_kept_within_the_asset_limit() {
    let lab = Lab::new();
    let stored = |lab: &Lab| lab.project().assets["cupboard"].clone();
    let first = lab.build(json!({"id":"cupboard","source":CUPBOARD,"views":[]})).unwrap();
    let detail = stored(&lab).settings["report"]["textureDetail"].clone();
    println!("{detail}");
    let layers = detail["layers"].as_array().unwrap();
    assert!(!layers.is_empty());
    assert!(layers.iter().all(|l| l["edge"] == 1024), "{detail}");

    let red = CUPBOARD.replace(r#"material("oak", "wood")"#, r##"material("oak", "wood", { color: "#a02018" })"##);
    assert_ne!(red, CUPBOARD);
    let old = stored(&lab).digest;
    let second = lab.build(json!({"id":"cupboard","source":red,"views":[]})).unwrap();
    println!("{} {}", first["ms"], second["ms"]);
    let reused = second["ms"]["reused"].as_str().unwrap();
    let all = |part: &str| part.split_once(" of ").is_some_and(|(a, b)| b.split(' ').next() == Some(a));
    assert!(reused.split(", ").all(all), "{reused}");
    assert_ne!(stored(&lab).digest, old);

    // A size over the quality's cap is lowered, and the caller is told.
    let large = format!("{CUPBOARD}\nfinish({{ atlas: 2048 }})");
    let capped = lab.build(json!({"id":"cupboard","source":large,"quality":"draft","views":[]})).unwrap();
    let size = |v: &Value| v["bytes"].as_u64().unwrap();
    assert!(size(&capped) < size(&first), "{} {}", capped["bytes"], first["bytes"]);
    assert_eq!(capped["texture"]["size"], 512);
    assert!(capped["texture"]["why"].as_str().unwrap().contains("asks for 2048"), "{capped}");

    let small = Lab::new();
    let ops = json!([{"op":"game.set","field":"budgets","value":{"assets":{"maxFileBytes":50_000}}}]);
    small.put("scene.patch", json!({"base":small.head(),"ops":ops})).unwrap();
    let refused = small.build(json!({"id":"cupboard","source":CUPBOARD,"quality":"draft","views":[]})).unwrap_err();
    println!("{refused:#}");
    assert_eq!(code(&refused), "model_too_large");
    assert!(small.project().assets.is_empty());
}

#[test]
#[ignore = "takes minutes without optimization"]
fn the_largest_textures_fit_in_an_asset() {
    let lab = Lab::new();
    // A small bolt needs less, and says so.
    let bolt = json!({"id":"bolt","source":"part(\"bolt\", cylinder(0.005, 0.03), { material: material(\"steel\") })","quality":"ultra","views":[]});
    let bolt = lab.build(bolt).unwrap();
    println!("{}", bolt["texture"]);
    assert!(bolt["texture"]["size"].as_u64().unwrap() < 2048, "{bolt}");
    let best = lab.build(json!({"id":"cupboard","source":CUPBOARD,"quality":"ultra","views":[]})).unwrap();
    println!("{}", best["texture"]);
    assert_eq!(best["texture"]["size"], 4096);
    println!("ultra: {} bytes, {}", best["bytes"], best["ms"]);
    assert_eq!(lab.project().assets["cupboard"].settings["report"]["textureDetail"]["layers"][0]["edge"], 4096);
    assert!(best["bytes"].as_u64().unwrap() < world::budgets::DEFAULT_ASSET_MAX_FILE_BYTES);
}

/// A figure with bones stands as a character: feet on the ground, arms
/// outside its capsule, playing a clip.
#[test]
fn a_rigged_figure_stands_as_a_character() {
    let lab = Lab::new();
    let source = r#"
part("body", limb([[0, 0.1, 0], [0, 0.9, 0], [0, 1.7, 0]], [0.1, 0.2, 0.12]))
part("arms", limb([[-0.8, 1.3, 0], [0, 1.3, 0], [0.8, 1.3, 0]], [0.05, 0.06, 0.05]), { touches: ["body"] })
rig([
  { name: "hips", head: [0, 0.1, 0], tail: [0, 0.9, 0] },
  { name: "chest", parent: "hips", tail: [0, 1.7, 0] },
  { name: "arm", parent: "chest", head: [0.2, 1.3, 0], tail: [0.8, 1.3, 0], mirror: true },
])
clip("idle", { seconds: 1, loop: true, tracks: { arm_left: [{ time: 0, rotate: [0, 0, 0] }, { time: 0.5, rotate: [0, 0, 20] }] } })
clip("bow", { seconds: 1, tracks: { chest: [{ time: 0, rotate: [0, 0, 0] }, { time: 1, rotate: [30, 0, 0] }] } })
"#;
    let first = lab.build(json!({"id":"figure","source":source,"views":[],"quality":"draft","place":{"as":"hero","at":[2,0,1],"turn":90}})).unwrap();
    println!("{}", first["placed"]);
    let hero = lab.project().by_id("hero").unwrap().components.clone();
    let body = serde_json::to_value(hero.body.unwrap()).unwrap();
    assert_eq!(body["kind"], "kinematic");
    let (r, h) = (body["shape"]["radius"].as_f64().unwrap(), body["shape"]["halfHeight"].as_f64().unwrap());
    assert!((0.12..0.25).contains(&r), "{body}");
    let y = hero.transform.translation[1] as f64;
    let visual = hero.visual.unwrap();
    // The capsule reaches from the soles to the top of the head.
    assert!((y - h - r).abs() < 1e-3, "{y} {h} {r}");
    assert!((visual.translation[1] as f64 + y).abs() < 1e-3);
    assert!((2. * (h + r) - first["size"][1].as_f64().unwrap()).abs() < 1e-3);
    assert_eq!(visual.clip.as_deref(), Some("idle"));

    // It keeps its place, and a clip that does not repeat plays once.
    lab.build(json!({"id":"figure","views":[],"place":{"as":"hero","clip":"bow"}})).unwrap();
    let again = lab.project().by_id("hero").unwrap().components.clone();
    assert_eq!(again.transform, hero.transform);
    let visual = again.visual.unwrap();
    assert_eq!((visual.clip.as_deref(), visual.looping), (Some("bow"), false));
    lab.build(json!({"id":"figure","views":[],"place":{"as":"hero"}})).unwrap();
    assert_eq!(lab.project().by_id("hero").unwrap().components.visual.as_ref().unwrap().clip.as_deref(), Some("bow"));

    lab.build(json!({"id":"figure","views":[],"place":{"as":"doll","clip":false,"fixed":true}})).unwrap();
    let doll = lab.project().by_id("doll").unwrap().components.clone();
    assert_eq!(doll.body.unwrap().kind, world::BodyKind::Static);
    assert_eq!(doll.visual.unwrap().clip, None);
    let wrong = lab.build(json!({"id":"figure","views":[],"place":{"as":"hero","clip":"bew"}})).unwrap_err();
    assert_eq!(code(&wrong), "unknown_clip");
}

/// A revision keeps the pictures it was made with, whatever happens to the
/// files, and none of them reach a game.
#[test]
fn an_old_revision_keeps_its_old_pictures() {
    let lab = Lab::new();
    let file = lab.root.join("game/badge.png");
    // Noise, so that the file's bytes can be recognised in a build.
    let paint = |r: u8, g: u8, b: u8| {
        let art = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([r, g, b.wrapping_add((x * y % 7) as u8), 255]));
        art.save(&file).unwrap();
    };
    let source = r#"
const board = part("board", box(0.4, 0.4, 0.02).on([0, 0, 0]), { decals: [{ image: "badge.png", at: "front", size: 0.3 }] })
part("foot", box(0.3, 0.02, 0.2).move([0, -0.01, 0]), { parent: board, touches: ["board"], decals: [{ image: "badge.png", at: "top", size: 0.1 }] })
"#;
    // How much of the picture is red, and how much blue.
    let colours = |v: &Value| {
        let seen = image::open(v["previews"][0].as_str().unwrap()).unwrap().to_rgb8();
        let count = |a: usize, b: usize| seen.pixels().filter(|p| p[a] > 90 && u32::from(p[a]) > 2 * u32::from(p[b])).count();
        (count(0, 2), count(2, 0))
    };
    paint(220, 10, 10);
    let first = lab.build(json!({"id":"sign","source":source,"views":["front"]})).unwrap();
    keep(&first, "sign");
    let (red, blue) = colours(&first);
    assert!(red > 100_000 && blue < 1000, "{red} {blue}");

    // The same recipe with a new file is a different model.
    paint(10, 10, 220);
    let kept = lab.build(json!({"id":"sign","views":["front"]})).unwrap();
    assert!(colours(&kept).0 > 100_000 && kept["notices"].to_string().contains("badge.png changed"), "{kept}");
    let second = lab.build(json!({"id":"sign","source":source,"views":["front"]})).unwrap();
    assert!(colours(&second).1 > 100_000, "{second}");
    assert_eq!(second["changes"]["changed"], json!({"board":"decals","foot":"decals"}));

    // Looking at, restoring from and reverting to the first revision.
    std::fs::remove_file(&file).unwrap();
    let old = lab.look(json!({"id":"sign","revision":first["revision"],"what":"pictures","views":["front"]}));
    assert!(colours(&old).0 > 100_000, "{old}");
    let mixed = lab.build(json!({"id":"sign","restore":{"part":"board","revision":first["revision"]},"views":["front"]})).unwrap();
    assert!(colours(&mixed).0 > 100_000, "{mixed}");
    assert_eq!(mixed["changes"]["changed"], json!({"board":"decals"}), "one part has the old picture, the other the new");
    let again = lab.build(json!({"id":"sign","views":[],"quality":"draft"})).unwrap();
    assert_eq!(again["digest"], mixed["digest"]);

    // A copy of the checked out project has them without the private folder.
    let project = lab.project();
    let copy = lab.root.join("copy");
    std::fs::create_dir_all(&copy).unwrap();
    let game = lab.root.join("game");
    engine::assets::checkout(&game, &project).unwrap();
    std::fs::create_dir_all(copy.join("assets")).unwrap();
    std::fs::rename(game.join("assets/data"), copy.join("assets/data")).unwrap();
    engine::assets::archive(&copy, &project).unwrap();
    let digests: Vec<String> = engine::assets::attached(&project.assets["sign"]).map(|(d, _)| d.to_owned()).collect();
    assert_eq!(digests.len(), 2);
    let bytes: Vec<Vec<u8>> = digests.iter().map(|d| engine::assets::kept(&copy, d, "png").unwrap()).collect();
    assert_eq!(digests, bytes.iter().map(|b| world::digest(b)).collect::<Vec<_>>());

    // Nothing of the recipe or its pictures is in a cooked game.
    let mut placed = project.clone();
    let ops = json!([{"op":"create","id":"sign_1","components":{"Transform":{},"Visual":{"kind":"model","asset":"sign"}}}]);
    engine::author::patch(&mut placed, "scene.patch", &json!({"ops":ops})).unwrap();
    let out = lab.root.join("cooked");
    engine::project::cook_for(&placed, &game, &out).unwrap();
    let mut files = 0;
    let mut open = vec![out];
    while let Some(dir) = open.pop() {
        for f in std::fs::read_dir(dir).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                open.push(f);
                continue;
            }
            files += 1;
            let data = std::fs::read(&f).unwrap();
            let has = |what: &[u8]| data.windows(what.len()).any(|w| w == what);
            assert!(!has(b"badge.png") && !bytes.iter().any(|b| has(&b[b.len() / 2..b.len() / 2 + 24])), "{}", f.display());
        }
    }
    assert!(files > 2);
}
#[test]
fn an_oversized_picture_is_refused() {
    let lab = Lab::new();
    std::fs::File::create(lab.root.join("game/huge.png")).unwrap().set_len(17 * 1024 * 1024).unwrap();
    let source = r#"part("board", box(0.4, 0.4, 0.02), { decals: [{ image: "huge.png", at: "front", size: 0.3 }] })"#;
    let e = lab.build(json!({"id":"sign","source":source,"views":[]})).unwrap_err();
    assert_eq!(code(&e), "picture_too_large");
    let out = lab.build(json!({"id":"sign","source":source.replace("huge.png", "../huge.png"),"views":[]})).unwrap_err();
    assert_eq!(code(&out), "picture_missing");
}

#[test]
fn a_view_can_look_closely_at_a_named_place_or_a_point() {
    let lab = Lab::new();
    let source = r#"part("body", box(1, 1, 1).on([0, 0, 0]), { sockets: { tap: { at: [0, 0.5, -0.5] } } })"#;
    lab.build(json!({"id":"tank","source":source,"views":[],"quality":"draft"})).unwrap();
    let look = |focus: Value| lab.call("model.inspect", json!({"id":"tank","views":[{"view":"front","focus":focus}]}));
    let label = |focus: Value| look(focus).unwrap()["views"][0].as_str().unwrap().to_owned();
    assert!(label(json!({"at":"tap","size":0.1})).ends_with(", tap, 0.1 m wide"));
    assert!(label(json!({"at":[0, 0.5, -0.5]})).contains("near"));
    assert_eq!(code(&look(json!({"at":"tub"})).unwrap_err()), "unknown_place");
    assert_eq!(code(&look(json!({"at":"tap","sise":0.1})).unwrap_err()), "unknown_focus_field");
}

/// A post whose paint is worn at the edges, with dust on top.
const COATED: &str = r##"
part("post", box(0.2, 0.4, 0.2), { material: material("body", "steel", { layers: [
  { name: "coat", preset: "paint", color: "#2c5f8f", except: { edges: mm(8) } },
  { name: "dust", color: "#a3967f", on: { slope: "top" } }] }) })
"##;

#[test]
fn a_layer_or_a_mask_can_be_looked_at_alone() {
    let lab = Lab::new();
    lab.build(json!({"id":"post","source":COATED})).unwrap();
    let look = |more: Value| {
        let mut a = json!({"id":"post","views":[{"view":"hero"}]});
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        lab.call("model.inspect", a)
    };
    let picture = |more: Value| std::fs::read(look(more).unwrap()["previews"][0].as_str().unwrap()).unwrap();
    let all = [json!({}), json!({"layer":"coat"}), json!({"layer":"body.base"}), json!({"mask":"dust"}), json!({"mask":"edges"})].map(&picture);
    for (i, a) in all.iter().enumerate() {
        assert!(all[..i].iter().all(|b| a != b), "picture {i} looks like an earlier one");
    }
    // Without views the usual four are drawn.
    let plain = lab.look(json!({"id":"post","mask":"coat"}));
    assert_eq!((plain["what"].as_str(), plain["views"].as_array().unwrap().len()), (Some("pictures"), 4));
    // Nothing of it is kept: the model still shows whole.
    assert_eq!(picture(json!({})), all[0]);
    let e = look(json!({"layer":"coot"})).unwrap_err();
    assert!(message("model.inspect", &e).to_string().contains("coat"), "{e:?}");
    assert_eq!(code(&e), "unknown_layer");
    assert!(look(json!({"layer":"coat","mask":"coat"})).is_err());
}
