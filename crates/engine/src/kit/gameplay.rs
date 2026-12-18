//! Checks for the shipped gameplay kits. Each manifest must embed the script
//! beside it, install on a blank project and replay to the same state.
use super::*;
use world::{OrderPolicy, Run};

const SAVES: &str = include_str!("../../../../kits/saves/1.0.0.json");

fn manifest(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}
fn script(text: &str, id: &str) -> String {
    manifest(text)["sdk"]["scripts"][id].as_str().unwrap().into()
}
fn blank(kits: &[&str]) -> Result<Project> {
    let mut p = project::template("blank")?;
    for text in kits {
        edit(Path::new("."), &mut p, "kit.apply", &json!({"manifest":manifest(text)}))?;
    }
    Ok(p)
}
/// The detached call that sdk.invoke makes, at its largest budget.
fn invoke(p: &Project, library: &str, method: &str, args: Value) -> Result<Value> {
    let mut code = world::sdk::library_factories(p).map_err(anyhow::Error::msg)?;
    code.push_str(
        "\nreturn {step(input){return {result:useLibrary(input.id)[input.method](...input.args)}}}",
    );
    let bytes = world::cook_rules(&code).map_err(anyhow::Error::msg)?;
    let mut vm = world::Rules::new(&bytes).map_err(anyhow::Error::msg)?;
    let reply = vm
        .bounded(&json!({"id":library,"method":method,"args":args}), 250_000)
        .map_err(anyhow::Error::msg)?;
    Ok(reply["result"].clone())
}
/// Install a world script and its starting state, then start seat 0.
fn start(p: &mut Project, game: &str, state: Value) -> Result<Run> {
    p.scripts.insert("game".into(), game.into());
    p.game.play.as_mut().unwrap().state = state;
    let code = project::compile(p)?;
    project::run(p, &code, p.game.seed, 0)
}
/// Deliver one UI event on the next tick and commit it.
fn send(run: &mut Run, event: Value) -> Result<()> {
    run.control(json!({"uiEvents":[event]})).map_err(anyhow::Error::msg)?;
    run.advance(1).map_err(anyhow::Error::msg)?;
    Ok(())
}
fn state(run: &Run) -> &Value {
    &run.state.play.as_ref().unwrap().state
}
fn ui(run: &Run) -> &Value {
    &run.state.play.as_ref().unwrap().ui
}
fn count(run: &Run, kind: &str) -> usize {
    run.events.iter().filter(|e| e.kind == kind).count()
}
/// A recording carries only inputs. Replaying it must reach the same digest,
/// and so must seeking back and forward inside the original run.
fn replays(p: &Project, run: &mut Run) -> Result<()> {
    let saved = run.recording();
    let end = run.state.tick;
    let code = project::compile(p)?;
    let mut again = project::run(p, &code, p.game.seed, 0)?;
    again.restore(&saved).map_err(anyhow::Error::msg)?;
    ensure!(again.state.digest() == saved.digest, "replay reached a different state");
    run.seek(end / 2).map_err(anyhow::Error::msg)?;
    run.seek(end).map_err(anyhow::Error::msg)?;
    ensure!(run.state.digest() == saved.digest, "seeking reached a different state");
    Ok(())
}

const PURSE: &str = include_str!("../../../../kits/saves/example.psy");

#[test]
fn saves_manifest_embeds_its_source() {
    assert_eq!(script(SAVES, "saves.slots"), include_str!("../../../../kits/saves/slots.psy"));
}

#[test]
fn save_slots_write_list_load_and_delete() -> Result<()> {
    let p = blank(&[SAVES])?;
    let call = |method: &str, args: Value| invoke(&p, "saves.slots", method, args);
    let store = std::cell::RefCell::new(call("initial", json!([{"slots":2,"bytes":512}]))?);
    assert_eq!(*store.borrow(), json!({"format":1,"serial":0,"limit":{"slots":2,"bytes":512},"slots":[]}));
    let run = |cmd: Value, ctx: Value| -> Result<Value> {
        let out = call("exercise", json!([*store.borrow(), cmd, ctx]))?;
        store.replace(out["state"].clone());
        Ok(out["reply"].clone())
    };
    let purse = |coins: u32| json!({"tick":coins,"sections":{"purse":{"version":1,"data":{"coins":coins}}}});
    let reply = run(json!({"kind":"write","slot":"river","label":"By the river"}), purse(3))?;
    assert_eq!((&reply["ok"], &reply["created"], &reply["serial"]), (&json!(true), &json!(true), &json!(1)));
    assert_eq!(reply["events"][0]["kind"], "saves.written");
    run(json!({"kind":"write","slot":"camp"}), purse(5))?;
    let reply = run(json!({"kind":"write","slot":"river"}), purse(8))?;
    assert_eq!((&reply["created"], &reply["serial"]), (&json!(false), &json!(3)));
    for (cmd, ctx, reason) in [
        (json!({"kind":"write","slot":"third"}), purse(1), "full"),
        (json!({"kind":"write","slot":"bad name"}), purse(1), "name"),
        (json!({"kind":"write","slot":"camp"}), json!({"tick":1,"sections":{}}), "sections"),
        (json!({"kind":"write","slot":"camp"}), json!({"tick":1,"sections":{"purse":{"version":0,"data":{}}}}), "section"),
        (json!({"kind":"write","slot":"camp"}), json!({"tick":1,"sections":{"purse":{"version":1,"data":{"note":"x".repeat(600)}}}}), "size"),
        (json!({"kind":"load","slot":"lost"}), json!({}), "missing"),
        (json!({"kind":"remove","slot":"lost"}), json!({}), "missing"),
        (json!({"kind":"erase","slot":"camp"}), json!({}), "command"),
    ] {
        let before = store.borrow().clone();
        let reply = run(cmd.clone(), ctx)?;
        assert_eq!((&reply["ok"], &reply["reason"]), (&json!(false), &json!(reason)), "{cmd}");
        assert_eq!(*store.borrow(), before, "a rejected request changed the store: {cmd}");
    }
    let rows = call("list", json!([*store.borrow()]))?;
    assert_eq!(rows, json!([
        {"name":"camp","label":"","tick":5,"serial":2,"bytes":42,"sections":[{"id":"purse","version":1}]},
        {"name":"river","label":"By the river","tick":8,"serial":3,"bytes":42,"sections":[{"id":"purse","version":1}]}]));
    let view = call("view", json!([*store.borrow()]))?;
    assert_eq!((&view["latest"], &view["free"], &view["count"]), (&json!("river"), &json!(0), &json!(2)));
    let reply = run(json!({"kind":"load","slot":"river"}), json!({"contract":{"purse":{"version":1}}}))?;
    assert_eq!(reply["sections"], json!({"purse":{"version":1,"data":{"coins":8}}}));
    assert_eq!(reply["migrated"], json!([]));
    let reply = run(json!({"kind":"remove","slot":"camp"}), json!({}))?;
    assert_eq!(reply["events"], json!([{"kind":"saves.deleted","detail":{"slot":"camp"}}]));
    assert_eq!(call("list", json!([*store.borrow()]))?.as_array().unwrap().len(), 1);
    // The store fits the typed state contract a game installs.
    let shape = call("schema", json!([{"purse":{"type":"object","properties":{"coins":{"type":"integer"}}}},{"slots":2}]))?;
    let shape: world::sdk::Schema = serde_json::from_value(shape)?;
    shape.definition("saves", 0).map_err(anyhow::Error::msg)?;
    assert_eq!(shape.value("saves", &store.borrow()).map_err(anyhow::Error::msg)?, *store.borrow());
    Ok(())
}

#[test]
fn save_sections_migrate_and_documents_are_checked() -> Result<()> {
    let p = blank(&[SAVES])?;
    let call = |method: &str, args: Value| invoke(&p, "saves.slots", method, args);
    let old = json!({"version":1,"data":{"gold":4,"scratch":true}});
    let steps = json!([
        {"from":1,"to":2,"rename":{"gold":"coins"},"remove":["scratch"]},
        {"from":2,"to":3,"defaults":{"gems":0,"coins":99}}]);
    let reply = call("upgrade", json!([old, {"version":3,"migrations":steps}]))?;
    assert_eq!(reply, json!({"ok":true,"version":3,"from":1,"data":{"coins":4,"gems":0}}));
    for (want, reason) in [
        (json!({"version":3,"migrations":[steps[0]]}), "migration"),
        (json!({"version":2,"migrations":[{"from":1,"to":2,"rename":{"gold":"scratch"}}]}), "migration"),
    ] {
        assert_eq!(call("upgrade", json!([old, want]))?["reason"], reason);
    }
    assert_eq!(call("upgrade", json!([{"version":4,"data":{}}, {"version":3}]))?["reason"], "newer");
    // A slot written by an older release loads through the reader's contract.
    let store = call("initial", json!([]))?;
    let written = call("exercise", json!([store, {"kind":"write","slot":"old"}, {"tick":9,"sections":{"purse":old,"notes":{"version":1,"data":{}}}}]))?;
    let store = written["state"].clone();
    let contract = json!({"purse":{"version":3,"migrations":steps},"map":{"version":1,"optional":true}});
    let loaded = call("load", json!([store, "old", contract]))?;
    assert_eq!(loaded["sections"], json!({"purse":{"version":3,"data":{"coins":4,"gems":0}}}));
    assert_eq!(loaded["migrated"], json!([{"id":"purse","from":1,"to":3}]));
    assert_eq!(call("load", json!([store, "old", {"map":{"version":1}}]))?["reason"], "absent");
    assert_eq!(call("load", json!([store, "old", {"purse":{"version":3}}]))?, json!({"ok":false,"reason":"migration","id":"purse"}));
    // Stored data is untouched by a migrating read.
    assert_eq!(call("load", json!([store, "old"]))?["sections"]["purse"], old);
    // A document leaves one store and enters another unchanged.
    let document = call("exportSlot", json!([store, "old"]))?["document"].clone();
    assert_eq!(document["format"], 1);
    let fresh = call("initial", json!([]))?;
    let moved = call("exercise", json!([fresh, {"kind":"importSlot","document":document,"as":"copy"}, {}]))?;
    assert_eq!(moved["reply"]["events"][0]["kind"], "saves.imported");
    assert_eq!(call("load", json!([moved["state"], "copy"]))?["sections"], call("load", json!([store, "old"]))?["sections"]);
    let again = call("exercise", json!([moved["state"], {"kind":"importSlot","document":document,"as":"copy"}, {}]))?;
    assert_eq!(again["reply"]["reason"], "exists");
    let again = call("exercise", json!([moved["state"], {"kind":"importSlot","document":document,"as":"copy","overwrite":true}, {}]))?;
    assert_eq!(again["reply"]["created"], false);
    let mut edited = document.clone();
    edited["sections"]["purse"]["data"]["gold"] = json!(400);
    let mut newer = document.clone();
    newer["format"] = json!(2);
    let mut extra = document.clone();
    extra["owner"] = json!("someone");
    for (doc, reason) in [(edited, "damaged"), (newer, "newer"), (extra, "document"), (json!("text"), "format")] {
        let reply = call("importSlot", json!([fresh, doc, {}]))?;
        assert_eq!((&reply["ok"], &reply["reason"]), (&json!(false), &json!(reason)));
    }
    let mut future = store.clone();
    future["format"] = json!(2);
    assert_eq!(call("adopt", json!([future]))?["reason"], "newer");
    assert_eq!(call("adopt", json!([store]))?["store"], store);
    Ok(())
}

#[test]
fn a_slot_restores_state_in_a_run_and_in_a_second_run() -> Result<()> {
    let mut p = blank(&[SAVES])?;
    let store = invoke(&p, "saves.slots", "initial", json!([{"slots":2}]))?;
    let opening = json!({"coins":0,"last":"","saves":store});
    let mut run = start(&mut p, PURSE, opening.clone())?;
    run.advance(4).map_err(anyhow::Error::msg)?;
    send(&mut run, json!({"type":"saves","kind":"write","slot":"camp","label":"Camp"}))?;
    assert_eq!(state(&run)["coins"], 15);
    assert_eq!(ui(&run)["saves"]["slots"][0]["tick"], 5);
    run.advance(5).map_err(anyhow::Error::msg)?;
    assert_eq!(state(&run)["coins"], 55);
    send(&mut run, json!({"type":"saves","kind":"load","slot":"camp"}))?;
    assert_eq!((&state(&run)["coins"], &state(&run)["last"]), (&json!(15), &json!("ok")));
    send(&mut run, json!({"type":"saves","kind":"load","slot":"nowhere"}))?;
    assert_eq!(state(&run)["last"], "missing");
    send(&mut run, json!({"type":"saves","kind":"exportSlot","slot":"camp"}))?;
    let document = ui(&run)["document"].clone();
    assert_eq!(document["sections"]["purse"]["data"]["coins"], 15);
    for kind in ["game.saves.written", "game.saves.loaded"] {
        assert_eq!(count(&run, kind), 1, "{kind}");
    }
    replays(&p, &mut run)?;
    // A second run starts empty. The document arrives as recorded input, so
    // its own replay needs nothing from the first run.
    let mut second = start(&mut p, PURSE, opening)?;
    second.advance(2).map_err(anyhow::Error::msg)?;
    send(&mut second, json!({"type":"saves","kind":"importSlot","document":document}))?;
    send(&mut second, json!({"type":"saves","kind":"load","slot":"camp"}))?;
    assert_eq!((&state(&second)["coins"], &state(&second)["last"]), (&json!(15), &json!("ok")));
    send(&mut second, json!({"type":"saves","kind":"remove","slot":"camp"}))?;
    assert_eq!(state(&second)["saves"]["slots"], json!([]));
    replays(&p, &mut second)
}
