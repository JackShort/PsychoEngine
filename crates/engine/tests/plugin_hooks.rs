//! What a plugin can add beyond commands, with two made-up plugins: guides and
//! search words, background jobs, its own way to merge, and kits.
use anyhow::{Result, ensure};
use engine::{
    error::message,
    jobs::{self, JobKind, NewJob},
    plugin::{AuthorPlugin, AuthorPluginRegistry, CommandDef, CommandRegistry, Joined, Merge, register_global_author_plugin},
    registry,
    service::Service,
};
use serde_json::{Map, Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use world::{Project, plugin::PluginId};

/// Each side adds to a number, and a merge adds up what both added.
fn tally<'a>(field: &'static str, m: Merge<'a>) -> Result<Option<Joined<'a>>> {
    let read = |p: &Project| p.game.plugin_configs.get(field).and_then(|c| c["count"].as_i64()).unwrap_or(0);
    let sum = read(m.ours.project) + read(m.theirs.project) - read(m.base.project);
    let (mut ours, mut theirs) = (m.ours.project.clone(), m.theirs.project.clone());
    for p in [&mut ours, &mut theirs] {
        p.game.plugin_configs.insert(field.into(), json!({"count":sum}));
    }
    let finish = move |p: &mut Project| {
        ensure!(read(p) == sum, "the merge lost {field}");
        Ok(Map::from_iter([(field.to_owned(), json!(sum))]))
    };
    Ok(Some(Joined { ours, theirs, finish: Box::new(finish) }))
}

struct Ropes;
impl AuthorPlugin for Ropes {
    fn id(&self) -> PluginId {
        "ropes"
    }
    fn merge<'a>(&self, m: Merge<'a>) -> Result<Option<Joined<'a>>> {
        tally("ropes", m)
    }
}

struct Sails;
impl AuthorPlugin for Sails {
    fn id(&self) -> PluginId {
        "sails"
    }
    fn requires(&self) -> &'static [PluginId] {
        &["ropes"]
    }
    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        reg.register(CommandDef {
            name: "sails.sew",
            domain: "sails",
            grant: "execute",
            effect: "job",
            signature: "seams:integer half?:boolean requestKey",
            result: "id state",
            summary: "Sew canvas.",
            handler: Arc::new(|ctx, a| {
                let (db, s) = ctx.active_session()?;
                let job = NewJob { operation: "sails.sew", revision: &s.head, args: a.clone(), answer: json!({"cloth":"white"}), check: &|_| {
                    ensure!(a["seams"] != 13, "nobody sews 13 seams");
                    Ok(())
                } };
                jobs::submit(db, s, a, job)
            }),
        })?;
        reg.with_pictures(&["sails.sew"])
    }
    fn complete_args(&self, name: &str, args: &mut Value) {
        if name == "sails.sew" && args["half"] == true {
            args["seams"] = json!(args["seams"].as_i64().unwrap_or(0) / 2);
        }
    }
    fn job(&self, operation: &str) -> Option<JobKind> {
        (operation == "sails.sew").then_some(JobKind {
            run: |_, _, args, report| {
                let seams = args["seams"].as_i64().unwrap_or(0);
                report(&json!({"phase":"sew","of":seams}))?;
                ensure!(seams < 100, "the needle broke");
                // Until somebody cancels it.
                if seams == 99 {
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        report(&json!({"phase":"sew","at":format!("{:?}", std::time::Instant::now())}))?;
                    }
                }
                Ok(json!({"sewn":seams}))
            },
            module: "loft",
            recovery: "Thread the needle and sew again",
        })
    }
    fn topics(&self) -> &'static [&'static str] {
        &["sails", "sails knots", "sails canvas", "sails colors", "sails sheets"]
    }
    fn guide(&self, topic: &str) -> Option<&'static str> {
        (self.topics().contains(&topic) || topic == "sails secret").then_some("How to rig a mast with canvas.")
    }
    fn search_words(&self, _: &str, words: &[&str]) -> &'static [&'static str] {
        if words.contains(&"spinnaker") { &["sails.sew", "sails"] } else { &[] }
    }
    fn merge<'a>(&self, m: Merge<'a>) -> Result<Option<Joined<'a>>> {
        tally("sails", m)
    }
    fn read_kit(&self, root: &Path, _: &Project, path: &str) -> Option<Result<Value>> {
        path.ends_with(".sail").then(|| {
            let area: u32 = std::fs::read_to_string(root.join(path))?.trim().parse()?;
            Ok(json!({"id":"loft","version":"1.0.0","engineApi":world::ENGINE_API,"license":"MIT","author":"A","description":"Sails",
                "targets":["headless","web"],"permissions":[],"sails":area}))
        })
    }
    fn verify_kit(&self, _: &Project, kit: &Value) -> Result<()> {
        ensure!(kit["sails"].is_null() || kit["sails"].is_u64(), "a sail needs an area");
        Ok(())
    }
    fn try_kit(&self, _: &Project, kit: &Value) -> Result<Map<String, Value>> {
        ensure!(kit["sails"] != 0, "a sail of no size catches no wind");
        Ok(Map::from_iter([("hoisted".into(), kit["sails"].clone())]))
    }
    fn describe_kit(&self, id: &str, kit: &Value) -> Map<String, Value> {
        Map::from_iter([("sails".into(), json!(format!("{id} has {}", kit["sails"])))])
    }
}

struct Lab {
    root: PathBuf,
    service: Service,
    session: String,
    keys: AtomicU32,
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Lab {
    fn new() -> Self {
        static LABS: AtomicU32 = AtomicU32::new(0);
        register_global_author_plugin(Ropes);
        register_global_author_plugin(Sails);
        let root = std::env::temp_dir().join(format!("engine_hooks_{}_{}", std::process::id(), LABS.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut service = Service::local();
        service.state = root.join("state");
        service.call("project.create", json!({"path":root.join("game"),"template":"blank","id":"lab","requestKey":"create"})).unwrap();
        let mut lab = Self { root, service, session: String::new(), keys: AtomicU32::new(0) };
        lab.session = lab.open(json!({}));
        lab
    }
    fn open(&self, mut a: Value) -> String {
        a["project"] = json!(self.root.join("game"));
        self.in_session("", "session.open", a).unwrap()["session"].as_str().unwrap().into()
    }
    fn in_session(&self, session: &str, op: &str, mut a: Value) -> Result<Value> {
        if !session.is_empty() {
            a["session"] = json!(session);
        }
        a["requestKey"] = json!(format!("k{}", self.keys.fetch_add(1, Ordering::Relaxed)));
        self.service.call(op, a)
    }
    fn call(&self, op: &str, a: Value) -> Result<Value> {
        self.in_session(&self.session, op, a)
    }
    fn at(&self, session: &str) -> Value {
        self.service.call("session.attach", json!({"session":session})).unwrap()
    }
    /// The error as an agent reads it.
    fn refused(&self, op: &str, a: Value) -> String {
        message(op, &self.call(op, a).unwrap_err()).to_string()
    }
    fn edit(&self, session: &str, op: &str, mut a: Value) -> Result<Value> {
        a["base"] = self.at(session)["revision"].clone();
        self.in_session(session, op, a)
    }
    fn count(&self, session: &str, sails: i64, ropes: i64) {
        let value = json!({"sails":{"count":sails},"ropes":{"count":ropes}});
        self.edit(session, "scene.patch", json!({"ops":[{"op":"game.set","field":"pluginConfigs","value":value}]})).unwrap();
    }
}

#[test]
fn a_plugin_runs_its_own_jobs_and_names_what_went_wrong() {
    let lab = Lab::new();
    let sew = |a: Value| lab.call("sails.sew", a).unwrap();
    let wait = |job: &Value| lab.call("job.wait", json!({"job":job["id"],"timeoutMs":20000})).unwrap();

    let job = sew(json!({"seams":8,"half":true}));
    assert_eq!((&job["state"], &job["cloth"]), (&json!("queued"), &json!("white")));
    let done = wait(&job);
    assert_eq!((&done["state"], &done["result"]["sewn"]), (&json!("succeeded"), &json!(4)), "{done}");

    let done = wait(&sew(json!({"seams":100})));
    assert_eq!(done["state"], "failed", "{done}");
    let told = done["error"].to_string();
    for part in ["the needle broke", "loft", "Thread the needle and sew again", "\"of\":100"] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert!(lab.refused("sails.sew", json!({"seams":13})).contains("nobody sews 13 seams"));

    // A cancelled job stops at its next report, and its slot is free again.
    let job = sew(json!({"seams":99}));
    lab.call("job.cancel", json!({"job":job["id"]})).unwrap();
    assert_eq!(wait(&job)["state"], "cancelled");
    assert_eq!(wait(&sew(json!({"seams":2})))["state"], "succeeded");
    assert!(registry::pictures("sails.sew") && !registry::pictures("scene.patch"));
}

#[test]
fn guides_and_searches_know_the_topics_of_plugins() {
    Lab::new();
    let guide = registry::guide("sails knots").unwrap();
    assert!(guide["guide"].as_str().unwrap().contains("rig a mast"));
    let sections = guide["sections"].as_array().unwrap();
    assert!(sections.contains(&json!("sails")) && !sections.contains(&json!("sails knots")), "{sections:?}");
    assert!(registry::guide("sails secret").is_ok());
    let names = |q: &str| -> Vec<String> {
        let found = registry::search(&json!({"query":q})).unwrap();
        found["matches"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_owned()).collect()
    };
    assert!(names("spinnaker").contains(&"sails.sew".to_owned()), "{:?}", names("spinnaker"));
    // Five topics match as well as the command does. It still has a place.
    let found = names("sails");
    assert!(found.iter().take(5).any(|n| n == "sails.sew"), "{found:?}");
}

#[test]
fn several_plugins_merge_what_is_theirs() {
    let lab = Lab::new();
    lab.count(&lab.session, 1, 10);
    let from = lab.at(&lab.session)["branch"].clone();
    let other = lab.open(json!({"from":from}));
    lab.count(&lab.session, 3, 11);
    lab.count(&other, 6, 15);
    let out = lab.edit(&lab.session, "branch.merge", json!({"from":lab.at(&other)["branch"]})).unwrap();
    assert_eq!((&out["details"]["sails"], &out["details"]["ropes"]), (&json!(8), &json!(16)), "{out}");
    assert!(out["details"]["common"].is_string());
}

#[test]
fn a_plugin_reads_checks_and_tries_its_kits() {
    let lab = Lab::new();
    let game = lab.root.join("game");
    let apply = |a: Value| lab.edit(&lab.session, "kit.apply", a);
    std::fs::write(game.join("big.sail"), "42").unwrap();
    std::fs::write(game.join("none.sail"), "0").unwrap();
    std::fs::write(game.join("odd.rope"), "hemp").unwrap();
    assert!(apply(json!({"path":"none.sail"})).unwrap_err().to_string().contains("catches no wind"));
    let out = apply(json!({"path":"big.sail"})).unwrap();
    assert_eq!(out["details"]["hoisted"], 42, "{out}");
    let list = lab.call("kit.list", json!({})).unwrap();
    assert_eq!(list["kits"][0]["sails"], "loft has 42");

    let odd = message("kit.apply", &apply(json!({"path":"odd.rope"})).unwrap_err()).to_string();
    assert!(odd.contains("no plugin of this build makes a kit of it"), "{odd}");
    let mut kit = Sails.read_kit(&game, &engine::project::template("blank").unwrap(), "big.sail").unwrap().unwrap();
    (kit["sails"], kit["version"]) = (json!("large"), json!("1.1.0"));
    let large = message("kit.apply", &apply(json!({"manifest":kit})).unwrap_err()).to_string();
    assert!(large.contains("needs an area"), "{large}");
}

/// Offers one thing that cannot be.
struct Wrong(&'static str);
impl AuthorPlugin for Wrong {
    fn id(&self) -> PluginId {
        "wrong"
    }
    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        match self.0 {
            "patch" => reg.in_patch(&["wrong.edit"]),
            "pictures" => reg.with_pictures(&["wrong.look"]),
            _ => Ok(()),
        }
    }
    fn topics(&self) -> &'static [&'static str] {
        match self.0 {
            "core topic" => &["water"],
            "taken topic" => &["sails knots"],
            _ => &[],
        }
    }
}
#[test]
fn a_registration_that_cannot_work_is_refused_with_the_reason() {
    let mut reg = AuthorPluginRegistry::default();
    let missing = reg.register(Sails).unwrap_err().to_string();
    assert_eq!(missing, "the plugin sails needs the plugin ropes. Link it and register it first");
    reg.register(Ropes).unwrap();
    reg.register(Sails).unwrap();
    for (what, want) in [("patch", "wrong.edit"), ("pictures", "wrong.look"), ("core topic", "\"water\""), ("taken topic", "\"sails knots\"")] {
        let e = reg.register(Wrong(what)).unwrap_err().to_string();
        assert!(e.contains(want), "{what}: {e}");
        assert!(reg.get("wrong").is_none());
    }
}
