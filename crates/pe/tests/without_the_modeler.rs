//! A project with recipe models, opened by a `pe` that was built without the
//! modeler. It can move, merge and copy the project, and nothing gets lost for
//! the next one that has it. The command line here has every plugin, and this
//! process only the importer.
use engine::{error::message, service::Service};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

/// With the modeler.
fn full(root: &Path, session: Option<&str>, op: &str, args: Value) -> Value {
    let mut command = Command::new(env!("CARGO_BIN_EXE_engine"));
    command.env("ENGINE_STATE", root.join("state")).env_remove("ENGINE_SOCKET").env_remove("ENGINE_SESSION");
    if let Some(id) = session {
        command.args(["--session", id]);
    }
    let out = command.arg(op).arg(args.to_string()).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{op}: {text} {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_str(&text).unwrap()
}
fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        // What a repository leaves out.
        if name == ".engine" {
            continue;
        }
        if path.is_dir() { copy(&path, &to.join(name)) } else { fs::copy(&path, to.join(name)).map(|_| ()).unwrap() }
    }
}
const SIGN: &str = r#"
const p = params({ width: { value: 0.4, min: 0.2, max: 1 } })
part("board", box(p.width, 0.4, 0.02).on([0, 0, 0]), { decals: [{ image: "badge.png", at: "front", size: 0.3 }] })
"#;

#[test]
fn a_project_with_models_survives_a_pe_that_cannot_build_them() {
    pe_importers::register_all();
    let root = std::env::temp_dir().join(format!("pe-without-modeler-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    let (game, clone) = (root.join("game"), root.join("clone"));

    full(&root, None, "project.create", json!({"path":game,"template":"blank","requestKey":"new"}));
    let open = |a: Value| full(&root, None, "session.open", a);
    let main = open(json!({"project":game,"branch":"main","requestKey":"main"}));
    let session = main["session"].as_str();
    fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/favicons/favicon-48x48.png"), game.join("badge.png")).unwrap();
    let build = |session: Option<&str>, base: &Value, key: &str, mut a: Value| {
        (a["id"], a["base"], a["requestKey"], a["views"], a["quality"]) = (json!("sign"), base.clone(), json!(key), json!([]), json!("draft"));
        full(&root, session, "model.build", a)
    };
    let first = build(session, &main["revision"], "sign", json!({"source":SIGN}));
    let sync = |session: Option<&str>, base: &Value| full(&root, session, "workspace.sync", json!({"base":base,"requestKey":"sync"}));
    sync(session, &first["revision"]);
    fs::remove_file(game.join("badge.png")).unwrap();
    // Another agent makes the sign wider on a branch, and this one narrower.
    let other = open(json!({"project":game,"from":"main","requestKey":"other"}));
    build(other["session"].as_str(), &first["revision"], "wide", json!({"params":{"width":0.6}}));
    let narrow = build(session, &first["revision"], "narrow", json!({"params":{"width":0.3}}));

    // From here on without the modeler.
    let mut plain = Service::local();
    plain.state = root.join("state");
    copy(&game, &clone);
    let opened = plain.call("session.open", json!({"project":clone,"branch":"main","capabilities":["read","stage","commit","execute","acquire"],"requestKey":"clone"})).unwrap();
    let on = |op: &str, mut a: Value| {
        a["session"] = opened["session"].clone();
        plain.call(op, a)
    };
    let place = json!({"op":"create","id":"sign_1","components":{"Transform":{},"Visual":{"kind":"model","asset":"sign"}}});
    let placed = on("scene.patch", json!({"base":opened["revision"],"requestKey":"place","ops":[place]})).unwrap();
    on("workspace.sync", json!({"base":placed["revision"],"requestKey":"sync"})).unwrap();
    // The picture is an ordinary file of the copy, so the copy of it has it too.
    let next = root.join("next");
    copy(&clone, &next);
    let again = open(json!({"project":next,"branch":"main","requestKey":"next"}));
    let session = again["session"].as_str();
    let wide = build(session, &again["revision"], "again", json!({"params":{"width":0.5}}));
    assert_eq!(wide["size"][0], 0.5, "{wide}");
    let same = build(session, &wide["revision"], "back", json!({"params":{"width":0.4}}));
    assert_eq!(same["digest"], first["digest"], "the recipe, its picture and its settings are the same");

    // Nor does it get lost on the way into another project.
    let shop = root.join("shop");
    let item = on("library.add", json!({"id":"sign","scope":"actor","requestKey":"keep"})).unwrap();
    plain.call("project.create", json!({"path":shop,"template":"blank","requestKey":"shop"})).unwrap();
    let there = plain.call("session.open", json!({"project":shop,"branch":"main","requestKey":"there"})).unwrap();
    let used = json!({"session":there["session"],"base":there["revision"],"id":"sign","item":item["item"],"requestKey":"use"});
    let used = plain.call("library.use", used).unwrap();
    let there = open(json!({"project":shop,"branch":"main","requestKey":"shop_too"}));
    let wide = build(there["session"].as_str(), &used["revision"], "there", json!({"params":{"width":0.5}}));
    assert_eq!(wide["size"][0], 0.5, "{wide}");

    // Two changes to one model cannot be joined here, and nothing is made up.
    let own = plain.call("session.open", json!({"project":game,"branch":"main","requestKey":"plain"})).unwrap();
    let merge = json!({"session":own["session"],"base":narrow["revision"],"from":other["branch"],"requestKey":"merge"});
    let refused = message("branch.merge", &plain.call("branch.merge", merge).unwrap_err()).to_string();
    assert!(refused.contains("assets") && refused.contains("sign"), "{refused}");

    // What only the modeler can do says so.
    fs::write(clone.join("parts.psy"), "library({})").unwrap();
    let kit = json!({"base":placed["revision"],"requestKey":"kit","path":"parts.psy"});
    let refused = message("kit.apply", &on("kit.apply", kit).unwrap_err()).to_string();
    assert!(refused.contains("no plugin of this build makes a kit of it"), "{refused}");
    fs::remove_dir_all(root).unwrap();
}
