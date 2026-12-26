//! Runs the pieces of code that stand in the text of the guides, as they
//! stand there. A guide example that fails costs a new agent a lot of time.
use anyhow::Result;
use engine::{error::message, project, registry, service::Service};
use serde_json::{Value, json};
use std::cell::Cell;

struct Lab {
    root: std::path::PathBuf,
    service: Service,
    session: String,
    keys: Cell<u32>,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Lab {
    fn new(name: &str) -> Self {
        // The plugins whose commands these guides use.
        pe_ocean::register_all();
        pe_vfx::register_all();
        pe_audio::register_all();
        pe_cinema::register_all();
        pe_navigation::register_all();
        pe_npc::register_all();
        pe_pcg::register_all();
        pe_importers::register_all();
        pe_modeler::register_all();
        pe_fluid_studio::register_all();
        pe_light_baker::register_all();
        let root = std::env::temp_dir().join(format!("pe-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let root = project::canonical(root).unwrap();
        let mut service = Service::local();
        service.state = root.join("state");
        let path = root.join("game");
        service.call("project.create", json!({"path":path,"template":"blank","id":"guide","key":"new"})).unwrap();
        let opened = service.call("session.open", json!({"project":path,"key":"open"})).unwrap();
        Self { root, service, session: opened["session"].as_str().unwrap().to_owned(), keys: Cell::new(0) }
    }
    fn send(&self, op: &str, mut a: Value) -> Result<Value> {
        self.keys.set(self.keys.get() + 1);
        a["session"] = json!(self.session);
        a["requestKey"] = json!(format!("k{}", self.keys.get()));
        let edit = registry::get(op)?.effect == "edit";
        if edit {
            a["base"] = self.service.call("session.attach", json!({"session":self.session}))?["revision"].clone();
        }
        self.service.call(op, a)
    }
    fn call(&self, op: &str, a: Value) -> Value {
        self.send(op, a.clone()).unwrap_or_else(|e| panic!("{op} {a}: {}", message(op, &e)))
    }
    fn patch(&self, ops: Value) {
        self.call("scene.patch", json!({"ops":ops}));
    }
    /// The literal that follows `anchor` in a guide.
    fn literal(&self, topic: &str, anchor: &str) -> Value {
        self.read(&code(topic, anchor))
    }
    fn read(&self, code: &str) -> Value {
        self.call("script.run", json!({"source":format!("return ({code})")}))["result"].clone()
    }
    /// Put the script in, play it and return the run.
    fn play(&self, script: &str, ticks: u32) -> String {
        self.patch(json!([{"op":"script.set","id":"game","source":script}]));
        let run = self.call("run.start", json!({"seat":0}))["run"].as_str().unwrap().to_owned();
        self.call("run.step", json!({"run":run,"ticks":ticks,"expectedTick":0}));
        run
    }
    fn state(&self, run: &str) -> Value {
        self.call("play.inspect", json!({"run":run}))["state"].clone()
    }
}
fn code(topic: &str, anchor: &str) -> String {
    let guide = registry::guide(topic).unwrap();
    let text = guide["guide"].as_str().unwrap();
    let at = text.find(anchor).unwrap_or_else(|| panic!("guide {topic} has no {anchor}")) + anchor.len();
    let from = at + text[at..].find(['{', '[']).unwrap();
    let mut depth = 0;
    let mut quote = None;
    for (i, c) in text[from..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '{' | '[') => depth += 1,
            (None, '}' | ']') => {
                depth -= 1;
                if depth == 0 {
                    return text[from..=from + i].to_owned();
                }
            }
            _ => {}
        }
    }
    panic!("guide {topic}: {anchor} does not end")
}
fn ball(id: &str, at: [f64; 3]) -> Value {
    json!({"op":"create","id":id,"at":at,"components":{"Visual":{"kind":"sphere"},
        "Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.5}}}})
}

#[test]
fn graphics_and_particles() {
    let lab = Lab::new("guide-graphics");
    let mut graph = lab.literal("graphics", "with graph ");
    lab.call("gpu.validate", json!({"graph":graph}));
    let source = "return SurfaceOutput(p.base,p.roughness,p.metallic,vec3f(0.));";
    assert!(registry::guide("graphics").unwrap()["guide"].as_str().unwrap().contains(source.trim_start_matches("return ").trim_end_matches(';')));
    graph["materials"] = json!([{"id":"plain","entities":["ball"],"params":[0,0,0,0],"source":source}]);
    lab.patch(json!([ball("ball", [0., 1., 0.])]));
    lab.call("gpu.install", json!({"graph":graph}));
    assert_eq!(lab.call("gpu.inspect", json!({}))["enabled"], true);

    lab.patch(json!([{"op":"create","id":"fire","components":{"Emitter":lab.literal("particles", "Emitter component ")}}]));
    let seen = lab.call("particles.inspect", json!({"seconds":4}));
    let text = seen.to_string();
    for number in ["64", "200", "272"] {
        assert!(text.contains(number), "{number}: {text}");
    }
}

#[test]
fn geometry() {
    let lab = Lab::new("guide-geometry");
    let items = lab.literal("geometry", "geometry.curve with items ");
    lab.call("geometry.curve", json!({"items":items}));
    let profile = lab.literal("geometry", "with profile ");
    let sweep = json!({"curve":items[0]["curve"],"segments":items[0]["sampling"]["segments"],"profile":profile});
    lab.call("geometry.sweep", json!({"items":[sweep]}));
    let recipe = code("geometry", "requestKey and recipe ").replace("{sweep,", &format!("{{sweep:{sweep},"));
    lab.call("geometry.generate", json!({"id":"road","recipe":lab.read(&recipe)}));
}

#[test]
fn lights_and_decals() {
    let lab = Lab::new("guide-lighting");
    let light = lab.literal("lighting", "Add Light ");
    let plain = light.clone();
    let lamp = |id: &str, more: &[(&str, Value)]| {
        let mut light = plain.clone();
        for (k, v) in more {
            light[*k] = v.clone();
        }
        json!({"op":"create","id":id,"at":[0,2,0],"components":{"Light":light,"Driver":{}}})
    };
    let read = |anchor: &str| lab.literal("lighting", anchor);
    let spot = read("optional spot:");
    lab.patch(json!([lamp("lamp", &[]), lamp("cone", &[("spot", spot.clone()), ("source", read("area light, or "))]),
        lamp("panel", &[("source", read("add source:"))]), lamp("tube", &[("source", read("(emits towards local -Z) or ")), ("scattering", json!(0.7))]),
        {"op":"create","id":"mark","components":{"Decal":{"size":[1,0.5,1],"color":"#802010","shape":"disc","edge":0.1,"opacity":0.8,"roughness":0.6,"metallic":0.0,"emission":0.0}}},
        {"op":"game.set","field":"environment.reflectionProbes","value":[{"id":"room","center":[0,2,0],"halfExtents":[4,2,4]}]}]));
    let change = code("lighting", "same entity and return actors:");
    lab.play(&format!("return {{step(f){{return {{actors:{change}}}}}}}"), 3);
}

#[test]
fn gameplay_controls_and_input() {
    let lab = Lab::new("guide-gameplay");
    let play = lab.literal("gameplay", "Set game.play to ");
    lab.patch(json!([{"op":"game.set","field":"play","value":play}, ball("ball", [0., 3., 0.])]));
    lab.patch(lab.literal("gameplay", "of scene.patch, ops:"));
    lab.patch(json!([{"op":"game.set","field":"play.controls","value":lab.literal("gameplay", "in play.controls: ")}]));
    let run = lab.play("return {step(f){return {state:{x:f.input.moveX||0,use:f.input.use||0,seen:(f.state.seen||0)+(f.pressed.use?1:0)}}}}", 5);
    let command = lab.literal("gameplay", "Use run.input with ");
    let mut press = command.clone();
    press["input"] = json!({"moveX":1,"use":1});
    lab.call("run.input", json!({"run":run,"expectedTick":5,"command":press}));
    lab.call("run.step", json!({"run":run,"ticks":5,"expectedTick":5}));
    assert_eq!(lab.state(&run), json!({"x":1,"use":1,"seen":1}));
    // The guide's own command as it stands, then the empty map.
    for (tick, input, want) in [(10, command["input"].clone(), json!({"x":1,"use":0,"seen":1})), (15, json!({}), json!({"x":0,"use":0,"seen":1}))] {
        lab.call("run.input", json!({"run":run,"expectedTick":tick,"command":{"action":"input","id":format!("at{tick}"),"input":input}}));
        lab.call("run.step", json!({"run":run,"ticks":5,"expectedTick":tick}));
        assert_eq!(lab.state(&run), want);
    }
}

#[test]
fn levels_and_travel() {
    let lab = Lab::new("guide-levels");
    lab.patch(json!([{"op":"create","id":"hero","components":{"Driver":{}}},{"op":"create","id":"gate","components":{"Driver":{}}},
        {"op":"create","id":"chest","tags":["vault"],"components":{"Driver":{}}}]));
    let value = lab.literal("levels", "level.configure with value ");
    lab.call("level.configure", json!({"value":value}));
    lab.call("level.inspect", json!({}));
    lab.call("level.members", json!({"id":"vault"}));
    let go = code("levels", "Return ");
    let run = lab.play(
        &format!("return {{step(f){{const state={{key:1,at:f.level.id,gate:f.level.refs.gate.status}}\nif(f.tick===3)return {{state,...{go}}}\nreturn {{state}}}}}}"),
        120,
    );
    assert_eq!(lab.state(&run)["at"], "vault", "{}", lab.state(&run));

    let mut cells = value;
    cells["cells"] = lab.literal("levels", "add cells:");
    lab.patch(json!([{"op":"create","id":"tower","tags":["landmark"],"components":{"Visual":{"kind":"box"}}}]));
    lab.call("level.configure", json!({"value":cells}));
    lab.call("level.inspect", json!({"id":"shore","segment":lab.literal("levels", "with id and segment:")}));
}

#[test]
fn water_and_its_queries() {
    let lab = Lab::new("guide-water");
    lab.call("water.configure", json!({"value":lab.literal("water", "water.configure with ")}));
    lab.call("water.sample", json!({"points":[[0,0,0]],"tick":0}));
    let ask = code("water", "or return ");
    let run = lab.play(&format!("return {{step(f){{return {{state:{{bay:f.hits.bay??null}},...{ask}}}}}}}"), 4);
    assert!(lab.state(&run)["bay"].is_object(), "{}", lab.state(&run));
    lab.call("water.query", json!({"run":run,"points":[[0,0,0]]}));
}

#[test]
fn walking_a_navigation_mesh() {
    let lab = Lab::new("guide-navigation");
    lab.patch(json!([{"op":"create","id":"walker","at":[-3,1,0],"components":{"Driver":{},"Visual":{"kind":"capsule"},
        "Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}}}]));
    let mut configure = lab.read(&code("navigation", "set navigation.configure ").replace("base,", ""));
    lab.call("navigation.configure", configure.take());
    for table in ["navigation.inspect ", "listed by navigation.inspect "] {
        lab.call("navigation.inspect", lab.literal("navigation", table));
    }
    let routed = lab.call("navigation.route", json!({"actor":"walker","to":[3,0,1]}));
    lab.call("navigation.check", json!({"ticket":routed["ticket"]}));
    let hold = code("navigation", "Hold actor change ");
    let run = lab.play(&format!("return {{step(f){{return {{state:{{at:f.actors.walker.translation}},actors:{{walker:{hold}}}}}}}}}"), 240);
    let at = lab.state(&run)["at"].clone();
    assert!((at[0].as_f64().unwrap() - 3.).abs() < 0.4, "{at}");
    let query = lab.read(&code("navigation", "Use navigation.query ").replace("{run,", "{"));
    lab.call("navigation.query", json!({"run":run,"query":query["query"]}));
}

#[test]
fn sound_graphs() {
    let lab = Lab::new("guide-audio");
    lab.call("audio.set", json!({"id":"bell","value":lab.literal("audio", "base, id and value ")}));
    lab.call("audio.inspect", json!({}));
    let ring = code("audio", "Return ");
    lab.play(&format!("return {{step(f){{return f.tick===1?{ring}:{{}}}}}}"), 3);
    lab.call("audio.render", json!({"mix":lab.literal("audio", "audio.render with mix ")}));
}

#[test]
fn a_script_reads_the_scene() {
    let lab = Lab::new("guide-scripts");
    let ask = code("scripts", "await call('scene.query', ");
    let out = lab.call("script.run", json!({"source":format!("return await call('scene.query', {ask})")}));
    assert_eq!(out["result"]["total"], 0);
}

#[test]
fn a_timeline_and_a_prepared_model() {
    let lab = Lab::new("guide-cinema");
    let steady = lab.literal("cinema", "Set stabilization:");
    let shot = json!({"id":"open","range":[0,24],"camera":"camera","stabilization":steady});
    let seen = lab.call("sequence.validate", json!({"sequence":{"version":1,"fps":[24,1],"shots":[shot]}}));
    assert_eq!(seen["valid"], true, "{seen}");

    lab.call("model.build", json!({"id":"post","quality":"draft","views":[],"source":"part(\"post\", box(0.1, 1, 0.1).on([0, 0, 0]), { material: material(\"m\", \"wood\") })"}));
    // The bake asks for a rig as well, which a post has no use for.
    let mut settings = lab.read(&code("models", "models.prepare with ").replace("base,id,source,", ""))["settings"].clone();
    settings.as_object_mut().unwrap().remove("rig");
    lab.call("models.prepare", json!({"id":"post_low","source":"post","settings":settings}));
}

/// The document people read on the web. Its pieces follow on from each other.
#[test]
fn the_document_on_models() {
    let lab = Lab::new("guide-models");
    let text = include_str!("../../../docs/modeler.md");
    let blocks = |kind: &str| -> Vec<&str> {
        text.split(&format!("```{kind}\n")).skip(1).map(|t| t.split("```").next().unwrap()).collect()
    };
    let (recipes, calls, shell) = (blocks("js"), blocks("json"), blocks("sh"));
    assert_eq!((recipes.len(), calls.len(), shell.len()), (7, 7, 1), "a new piece of code needs its line here");
    let revision = || lab.service.call("session.attach", json!({"session":lab.session})).unwrap()["revision"].clone();
    let clean = |made: &Value| assert_eq!(made["report"]["ok"], true, "{}", made["report"]);

    // The first recipe, with the command below it.
    std::fs::create_dir_all(lab.root.join("game/recipes")).unwrap();
    std::fs::write(lab.root.join("game/recipes/cupboard.js"), recipes[0]).unwrap();
    let words: Vec<&str> = shell[0].split_whitespace().skip_while(|w| *w != "model.build").skip(1).collect();
    let given: std::collections::BTreeMap<&str, &str> = words.chunks(2).map(|w| (w[0].trim_start_matches("--"), w[1])).collect();
    assert_eq!(given.keys().copied().collect::<Vec<_>>(), ["base", "id", "key", "path"]);
    clean(&lab.call("model.build", json!({"id":given["id"],"path":given["path"],"views":[]})));
    let first = revision();

    // Undo one part.
    let edited = recipes[0].replace("sphere(0.015)", "sphere(0.02)");
    assert_ne!(edited, recipes[0]);
    lab.call("model.build", json!({"id":"cupboard","source":edited,"views":[]}));
    let mut undo: Value = serde_json::from_str(calls[0]).unwrap();
    assert_eq!(undo["name"], "model.build");
    undo["args"]["restore"]["revision"] = first;
    undo["args"]["views"] = json!([]);
    let made = lab.call("model.build", undo["args"].take());
    assert!(made["restored"]["knob"].is_string() || made["restored"]["knob"].is_object(), "{made}");

    // A piece of the library.
    let knobless: String = recipes[0].lines().filter(|l| !l.starts_with("part(\"knob\"")).map(|l| format!("{l}\n")).collect();
    clean(&lab.call("model.build", json!({"id":"other","source":knobless + recipes[1],"views":[]})));

    // Place both kinds, and export one.
    let place = |k: usize| serde_json::from_str::<Value>(calls[k]).unwrap()["place"].clone();
    lab.call("model.build", json!({"id":"cupboard","place":place(1),"views":[]}));
    assert_eq!(lab.call("scene.query", json!({"id":"cupboard_1.door","fields":["id"],"limit":1}))["rows"][0]["id"], "cupboard_1.door");
    let recipe = |name: &str| std::fs::read_to_string(format!("{}/../../plugins/modeler/recipes/{name}.psy", env!("CARGO_MANIFEST_DIR"))).unwrap();
    lab.call("model.build", json!({"id":"ranger","source":recipe("ranger"),"quality":"draft","place":place(2),"views":[]}));
    lab.call("model.build", json!({"id":"lamp","source":recipe("lamp"),"quality":"draft","views":[]}));

    // Fur on something small with eyes.
    let animal = "const skin = ellipsoid(0.1, 0.08, 0.15).at([0, 0.08, 0])\nconst eyes = [sphere(0.01).at([0.04, 0.1, -0.135]), sphere(0.01).at([-0.04, 0.1, -0.135])]\n";
    let coated = lab.call("model.build", json!({"id":"animal","source":animal.to_owned() + recipes[2],"quality":"draft","views":[]}));
    assert!(coated["triangles"].as_u64().is_some_and(|t| t > 5000), "{coated}");

    // A door with two leaves, of which one leads.
    let door = lab.call("model.build", json!({"id":"door","source":recipes[3],"quality":"draft","place":{"as":"door_1"},"views":[]}));
    clean(&door);
    assert_eq!(lab.call("scene.query", json!({"id":"door_1.right","fields":["id"],"limit":1}))["rows"][0]["id"], "door_1.right");

    // A ram, placed with the script that moves it.
    let ram = lab.call("model.build", json!({"id":"ram","source":recipes[4],"quality":"draft","place":{"as":"ram_1"},"views":[]}));
    clean(&ram);
    assert_eq!(lab.call("scene.query", json!({"id":"ram_1.rod","fields":["id"],"limit":1}))["rows"][0]["id"], "ram_1.rod");

    // Levels in a recipe, and of a model that was not made by one.
    let made = lab.call("model.build", json!({"id":"levelled","source":recipe("lamp") + recipes[5],"quality":"draft","views":[]}));
    assert!(made["levels"].as_array().is_some_and(|l| !l.is_empty()), "{made}");
    let made = lab.call("model.build", json!({"id":"levelled","source":recipe("lamp") + recipes[6],"quality":"draft","views":[]}));
    let last = made["levels"].as_array().and_then(|l| l.last()).unwrap();
    assert_eq!(last["way"], "shell", "{made}");
    assert!(last["maps"]["texels"].is_u64(), "{made}");
    let (rows, sides) = (40usize, 80usize);
    let point = |i: usize| {
        let (v, u) = ((i / sides) as f64 / (rows - 1) as f64 * std::f64::consts::PI, (i % sides) as f64 / sides as f64 * std::f64::consts::TAU);
        let r = 1. + 0.1 * (3. * u).sin() * v.sin();
        [r * v.sin() * u.cos(), v.cos(), -r * v.sin() * u.sin()]
    };
    let quad = |i: usize| {
        let (a, b) = (i, i / sides * sides + (i + 1) % sides);
        [[a, a + sides, b + sides], [a, b + sides, b]]
    };
    let mesh = json!({"positions":(0..rows * sides).map(point).collect::<Vec<_>>(),"triangles":(0..(rows - 1) * sides).flat_map(quad).collect::<Vec<_>>()});
    lab.call("model.mesh", json!({"id":"rock","mesh":mesh}));
    let levels: Value = serde_json::from_str(calls[3]).unwrap();
    assert_eq!(levels["name"], "model.levels");
    let out = lab.call("model.levels", levels["args"].clone());
    assert_eq!(out["levels"].as_array().map(Vec::len), Some(2), "{out}");
    assert!(out["hull"]["shapes"][0]["shape"].is_object(), "{out}");

    let bake: Value = serde_json::from_str(calls[4]).unwrap();
    assert_eq!(bake["name"], "model.bake");
    let out = lab.call("model.bake", bake["args"].clone());
    assert!(out["maps"]["size"] == 512 && out["rays"]["missed"].as_f64().is_some_and(|x| x < 0.01), "{out}");

    let export: Value = serde_json::from_str(calls[5]).unwrap();
    assert_eq!(export["name"], "model.export");
    let out = lab.call("model.export", export["args"].clone());
    assert!(std::path::Path::new(out["path"].as_str().unwrap()).is_file());
    // The same with a budget, which it keeps.
    let export: Value = serde_json::from_str(calls[6]).unwrap();
    let out = lab.call("model.export", export["args"].clone());
    let (most, has) = (&export["args"]["budget"], &out["contents"]);
    assert!(has["triangles"].as_u64() <= most["triangles"].as_u64() && has["bytes"]["all"].as_u64() <= most["bytes"].as_u64(), "{has}");
    assert!(has["bytes"]["images"][0]["size"][0].as_u64() <= most["maxTexture"].as_u64() && out["compressed"]["to"] == out["bytes"], "{out}");
}
