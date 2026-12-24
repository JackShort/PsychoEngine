//! Checks for the shipped gameplay kits. Each manifest must embed the script
//! beside it, install on a blank project and replay to the same state.
use super::*;
use world::{OrderPolicy, Run};

const SAVES: &str = include_str!("../../../../kits/saves/1.1.0.json");
const INVENTORY: &str = include_str!("../../../../kits/inventory/1.0.0.json");
const ITEMS: &str = include_str!("../../../../kits/inventory/example.json");
const QUEST: &str = include_str!("../../../../kits/quest/1.0.0.json");
const QUESTS: &str = include_str!("../../../../kits/quest/example.json");
const DIALOGUE: &str = include_str!("../../../../kits/dialogue/1.0.0.json");
const TALKS: &str = include_str!("../../../../kits/dialogue/example.json");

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
/// A library whose exercise method returns {reply,state}. The state is kept
/// between commands, and a rejected command must leave it untouched. A world
/// in the tail holds other kits' states, which exercise returns by name.
struct Ledger<'a> {
    p: &'a Project,
    library: &'a str,
    head: Vec<Value>,
    state: Value,
    tail: Vec<Value>,
}
impl Ledger<'_> {
    fn call(&self, method: &str, args: Value) -> Result<Value> {
        invoke(self.p, self.library, method, args)
    }
    fn run(&mut self, cmd: Value) -> Result<Value> {
        let mut args = self.head.clone();
        args.extend([self.state.clone(), cmd]);
        args.extend(self.tail.clone());
        let out = self.call("exercise", Value::Array(args))?;
        self.state = out["state"].clone();
        if let Some(world) = self.tail.first_mut().filter(|world| world.is_object()) {
            for kit in ["inventory", "quests"] {
                if !out[kit].is_null() {
                    world[kit]["state"] = out[kit].clone();
                }
            }
        }
        Ok(out["reply"].clone())
    }
    fn accept(&mut self, cmd: Value) -> Result<Value> {
        let reply = self.run(cmd.clone())?;
        ensure!(reply["ok"] == true, "{cmd} was rejected: {reply}");
        Ok(reply)
    }
    fn reject(&mut self, cmd: Value, reason: &str) -> Result<()> {
        let before = (self.state.clone(), self.tail.clone());
        let reply = self.run(cmd.clone())?;
        ensure!(reply["ok"] == false && reply["reason"] == reason, "{cmd} expected {reason}: {reply}");
        ensure!((&self.state, &self.tail) == (&before.0, &before.1), "a rejected command changed the state: {cmd}");
        Ok(())
    }
}
fn kinds(reply: &Value) -> Vec<&str> {
    reply["events"].as_array().unwrap().iter().map(|e| e["kind"].as_str().unwrap()).collect()
}
fn typed(shape: Value, value: &Value) -> Result<()> {
    let shape: world::sdk::Schema = serde_json::from_value(shape)?;
    shape.definition("state", 0).map_err(anyhow::Error::msg)?;
    ensure!(shape.value("state", value).map_err(anyhow::Error::msg)? == *value, "schema changed the state");
    Ok(())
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

/// Coins and the best round outlive the run. The older game had one field for the coins.
const KEEPER: &str = r#"
const saves=useLibrary("saves.slots")
const contract={purse:{version:2,migrations:[{from:1,to:2,rename:{gold:"coins"}}]},best:{version:1}}
return {step(f){
  const s=f.state
  let keep=false
  if(f.progress){
    const known=saves.progress(f.progress,contract)
    s.coins=Math.max(s.coins,known.sections.purse?.data.coins??0)
    s.best=Math.max(s.best,known.sections.best?.data.round??0)
    s.refused=known.refused
    keep=true
  }
  if(f.uiEvents){s.coins+=10;keep=true}
  return {state:s,...(keep&&{progress:{sections:{purse:{version:2,data:{coins:s.coins}},best:{version:1,data:{round:s.best}}}}})}
}}"#;

/// Progress written by an older version of a game reaches the next one through the kit's
/// migrations, and loading an old snapshot does not take back what was earned since.
#[test]
fn progress_outlives_the_run_and_the_version() -> Result<()> {
    let mut p = blank(&[SAVES])?;
    let opening = json!({"coins":0,"best":0,"refused":{}});
    let mut run = start(&mut p, KEEPER, opening.clone())?;
    let hand = |run: &mut Run, serial: u32, resumed: bool, sections: Value| {
        run.offer_progress(json!({"format":1,"serial":serial,"resumed":resumed,"sections":sections})).map_err(anyhow::Error::msg)
    };
    hand(&mut run, 1, false, json!({"purse":{"version":1,"data":{"gold":40}},"best":{"version":3,"data":{}},"other":{"version":1,"data":{}}}))?;
    run.advance(1).map_err(anyhow::Error::msg)?;
    assert_eq!(state(&run), &json!({"coins":40,"best":0,"refused":{"best":"newer"}}));
    assert_eq!(run.take_progress().unwrap()["sections"]["purse"], json!({"version":2,"data":{"coins":40}}));
    run.advance(20).map_err(anyhow::Error::msg)?;
    let monday = run.recording();
    // Tuesday's run earns more. Then the player goes back to Monday's save.
    send(&mut run, json!({"type":"coin"}))?;
    let tuesday = run.take_progress().unwrap()["sections"].clone();
    let mut again = start(&mut p, KEEPER, opening)?;
    again.restore_across(&monday).map_err(anyhow::Error::msg)?;
    hand(&mut again, 2, true, tuesday)?;
    again.advance(1).map_err(anyhow::Error::msg)?;
    assert_eq!(state(&again)["coins"], 50);
    replays(&p, &mut again)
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

#[test]
fn inventory_manifest_embeds_its_source() {
    assert_eq!(script(INVENTORY, "inventory.rules"), include_str!("../../../../kits/inventory/rules.psy"));
}

#[test]
fn inventory_stacks_capacity_equipment_and_transfers() -> Result<()> {
    let p = blank(&[SAVES, INVENTORY])?;
    let book = manifest(ITEMS);
    let call = |method: &str, args: Value| invoke(&p, "inventory.rules", method, args);
    assert_eq!(call("inspect", json!([book]))?, json!({"ok":true,"issues":[]}));
    let mut bag = Ledger { p: &p, library: "inventory.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![] };
    let stacks = |bag: &Ledger, id: &str| bag.state["holders"][id]["stacks"].clone();
    assert_eq!(stacks(&bag, "chest"), json!([{"item":"anvil","count":1},{"item":"herb","count":10},{"item":"herb","count":4},{"item":"sword","count":1}]));
    assert_eq!(bag.state["holders"]["merchant"]["equip"], json!({"hand":"sword"}));
    let moved = bag.accept(json!({"kind":"transfer","from":"chest","to":"hero","item":"sword"}))?;
    assert_eq!(moved["events"], json!([
        {"kind":"inventory.changed","detail":{"holder":"chest","item":"sword","delta":-1,"count":0}},
        {"kind":"inventory.changed","detail":{"holder":"hero","item":"sword","delta":1,"count":1}}]));
    let worn = bag.accept(json!({"kind":"equip","holder":"hero","slot":"hand","item":"sword"}))?;
    assert_eq!(kinds(&worn), ["inventory.equipped", "inventory.changed"]);
    bag.reject(json!({"kind":"equip","holder":"hero","slot":"belt","item":"sword"}), "unfit")?;
    bag.accept(json!({"kind":"equip","holder":"hero","slot":"belt","item":"lantern"}))?;
    bag.reject(json!({"kind":"equip","holder":"hero","slot":"hand","item":"lantern"}), "insufficient")?;
    bag.reject(json!({"kind":"equip","holder":"hero","slot":"hand","item":"sword"}), "equipped")?;
    bag.reject(json!({"kind":"equip","holder":"hero","slot":"head","item":"sword"}), "slot")?;
    // Worn items count toward weight, so the anvil cannot follow.
    assert_eq!(call("weight", json!([book, bag.state, "hero"]))?, 10);
    bag.reject(json!({"kind":"transfer","from":"chest","to":"hero","item":"anvil"}), "weight")?;
    bag.accept(json!({"kind":"transfer","from":"chest","to":"hero","item":"herb","count":14}))?;
    assert_eq!(call("room", json!([book, bag.state, "hero", "herb"]))?, 6);
    bag.reject(json!({"kind":"add","holder":"hero","item":"herb","count":7}), "weight")?;
    let part = bag.accept(json!({"kind":"add","holder":"hero","item":"herb","count":7,"partial":true}))?;
    assert_eq!((&part["added"], &part["left"], &part["count"]), (&json!(6), &json!(1), &json!(20)));
    bag.reject(json!({"kind":"add","holder":"hero","item":"herb","count":1,"partial":true}), "weight")?;
    bag.reject(json!({"kind":"add","holder":"hero","item":"coin","count":300}), "capacity")?;
    bag.accept(json!({"kind":"remove","holder":"hero","item":"herb","count":15}))?;
    assert_eq!(stacks(&bag, "hero"), json!([{"item":"coin","count":12},{"item":"herb","count":5}]));
    bag.reject(json!({"kind":"remove","holder":"hero","item":"herb","count":9}), "insufficient")?;
    bag.accept(json!({"kind":"unequip","holder":"hero","slot":"hand"}))?;
    for (cmd, reason) in [
        (json!({"kind":"unequip","holder":"hero","slot":"hand"}), "empty"),
        (json!({"kind":"transfer","from":"hero","to":"hero","item":"coin"}), "same"),
        (json!({"kind":"transfer","from":"hero","to":"ghost","item":"coin"}), "holder"),
        (json!({"kind":"add","holder":"hero","item":"ghost"}), "item"),
        (json!({"kind":"add","holder":"hero","item":"coin","count":0}), "quantity"),
        (json!({"kind":"add","holder":"hero","item":"coin","count":1.5}), "quantity"),
        (json!({"kind":"drop","holder":"hero","item":"coin"}), "command"),
    ] {
        bag.reject(cmd, reason)?;
    }
    bag.accept(json!({"kind":"unequip","holder":"hero","slot":"belt"}))?;
    bag.accept(json!({"kind":"transfer","from":"hero","to":"merchant","item":"lantern"}))?;
    // Wearing over a worn item returns the old one to the stacks.
    let swap = bag.accept(json!({"kind":"equip","holder":"merchant","slot":"hand","item":"lantern"}))?;
    assert_eq!(swap["previous"], "sword");
    assert_eq!(kinds(&swap), ["inventory.equipped", "inventory.changed", "inventory.changed"]);
    assert_eq!(bag.state["holders"], json!({
        "chest":{"stacks":[{"item":"anvil","count":1}],"equip":{}},
        "hero":{"stacks":[{"item":"coin","count":12},{"item":"herb","count":5},{"item":"sword","count":1}],"equip":{"belt":"","hand":""}},
        "merchant":{"stacks":[{"item":"coin","count":40},{"item":"herb","count":10},{"item":"herb","count":10},{"item":"letter","count":1},{"item":"sword","count":1}],"equip":{"hand":"lantern"}}}));
    let view = call("view", json!([book, bag.state, "hero"]))?;
    assert_eq!((&view["slots"], &view["weight"]), (&json!({"used":3,"limit":5}), &json!({"used":13,"limit":30})));
    assert_eq!(view["stacks"][1], json!({"item":"herb","count":5,"stack":10,"weight":1,"tags":["reagent"]}));
    assert_eq!(view["equip"][1], json!({"slot":"hand","item":"","accepts":["weapon","tool"]}));
    // A player request may only rearrange holders within reach.
    let far = call("request", json!([book, bag.state, {"kind":"transfer","from":"chest","to":"hero","item":"anvil"}, ["hero"]]))?;
    assert_eq!(far, json!({"ok":false,"reason":"reach","id":"chest"}));
    let made = call("request", json!([book, bag.state, {"kind":"add","holder":"hero","item":"coin"}, ["hero"]]))?;
    assert_eq!(made["reason"], "command");
    typed(call("schema", json!([book]))?, &bag.state)?;
    // A full pack refuses a swap that needs one more stack.
    let tight = json!({"version":1,"items":{"a":{"stack":2},"b":{}},
        "holders":{"h":{"slots":1,"equip":{"hand":[]},"start":{"a":2},"worn":{"hand":"b"}}}});
    let mut small = Ledger { p: &p, library: "inventory.rules", head: vec![tight.clone()], state: call("initial", json!([tight]))?, tail: vec![] };
    small.reject(json!({"kind":"equip","holder":"h","slot":"hand","item":"a"}), "capacity")?;
    small.reject(json!({"kind":"unequip","holder":"h","slot":"hand"}), "capacity")?;
    small.accept(json!({"kind":"remove","holder":"h","item":"a"}))?;
    small.accept(json!({"kind":"equip","holder":"h","slot":"hand","item":"a"}))?;
    assert_eq!(small.state["holders"]["h"], json!({"stacks":[{"item":"b","count":1}],"equip":{"hand":"a"}}));
    Ok(())
}

#[test]
fn inventory_catalogs_and_saved_sections_are_checked() -> Result<()> {
    let p = blank(&[SAVES, INVENTORY])?;
    let book = manifest(ITEMS);
    let call = |method: &str, args: Value| invoke(&p, "inventory.rules", method, args);
    let codes = |edit: &dyn Fn(&mut Value)| -> Result<Vec<String>> {
        let mut bad = book.clone();
        edit(&mut bad);
        let report = call("inspect", json!([bad]))?;
        ensure!(report["ok"] == false, "accepted a broken catalog");
        Ok(report["issues"].as_array().unwrap().iter().map(|i| format!("{}:{}", i["code"].as_str().unwrap(), i["path"].as_str().unwrap())).collect())
    };
    assert_eq!(codes(&|b| b["version"] = json!(2))?, ["version:version"]);
    assert_eq!(codes(&|b| b["items"]["coin"]["stack"] = json!(0))?, ["item_bounds:coin"]);
    assert_eq!(codes(&|b| b["items"]["herb"]["tags"] = json!(["no spaces"]))?, ["tag:herb"]);
    assert_eq!(codes(&|b| b["holders"]["hero"]["slots"] = json!(0))?, ["holder_bounds:hero"]);
    assert_eq!(codes(&|b| b["holders"]["hero"]["start"]["ghost"] = json!(1))?, ["item:hero.start.ghost"]);
    assert_eq!(codes(&|b| b["holders"]["hero"]["worn"] = json!({"belt":"sword"}))?, ["unfit:hero.worn.belt"]);
    assert_eq!(codes(&|b| b["holders"]["chest"]["start"]["herb"] = json!(60))?, ["start:chest.start.herb"]);
    assert_eq!(codes(&|b| b["holders"]["hero"]["start"]["anvil"] = json!(1))?, ["start:hero.start.anvil"]);
    let state = call("initial", json!([book]))?;
    let section = call("save", json!([state]))?;
    assert_eq!(section, json!({"version":1,"data":state}));
    assert_eq!(call("contract", json!([]))?, json!({"version":1,"migrations":[]}));
    let back = call("restore", json!([book, section]))?;
    assert_eq!(back["state"], state);
    assert_eq!(back["events"], json!([{"kind":"inventory.restored","detail":{"holders":3}}]));
    let broken = |edit: &dyn Fn(&mut Value)| -> Result<Value> {
        let mut bad = section.clone();
        edit(&mut bad);
        let reply = call("restore", json!([book, bad]))?;
        ensure!(reply["ok"] == false, "restored a broken section");
        Ok(reply["reason"].clone())
    };
    assert_eq!(broken(&|s| s["version"] = json!(2))?, "newer");
    assert_eq!(broken(&|s| s["data"] = json!([]))?, "section");
    assert_eq!(broken(&|s| s["data"]["version"] = json!(0))?, "state");
    assert_eq!(broken(&|s| s["data"]["holders"]["hero"]["stacks"][0]["count"] = json!(1000))?, "quantity");
    assert_eq!(broken(&|s| s["data"]["holders"]["hero"]["stacks"][0]["item"] = json!("ghost"))?, "item");
    assert_eq!(broken(&|s| s["data"]["holders"]["hero"]["equip"]["belt"] = json!("sword"))?, "unfit");
    assert_eq!(broken(&|s| s["data"]["holders"]["hero"]["equip"] = json!({"hand":""}))?, "slot");
    assert_eq!(broken(&|s| s["data"]["holders"]["hero"]["stacks"] = json!([{"item":"anvil","count":1}]))?, "weight");
    assert_eq!(broken(&|s| s["data"]["holders"]["chest"]["stacks"] = json!([{"item":"coin","count":1},{"item":"coin","count":1},{"item":"coin","count":1},{"item":"coin","count":1},{"item":"coin","count":1}]))?, "capacity");
    assert_eq!(broken(&|s| { s["data"]["holders"].as_object_mut().unwrap().remove("chest"); })?, "holder");
    Ok(())
}

#[test]
fn a_slot_restores_an_inventory_and_replays() -> Result<()> {
    let mut p = blank(&[SAVES, INVENTORY])?;
    let game = format!("const book={ITEMS}\n{}", include_str!("../../../../kits/inventory/example.psy"));
    let opening = json!({"last":"",
        "inventory":invoke(&p, "inventory.rules", "initial", json!([manifest(ITEMS)]))?,
        "saves":invoke(&p, "saves.slots", "initial", json!([]))?});
    let mut run = start(&mut p, &game, opening)?;
    let item = |fields: Value| {
        let mut event = json!({"type":"inventory"});
        event.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        event
    };
    send(&mut run, item(json!({"kind":"transfer","from":"chest","to":"hero","item":"sword"})))?;
    send(&mut run, item(json!({"kind":"equip","holder":"hero","slot":"hand","item":"sword"})))?;
    send(&mut run, json!({"type":"saves","kind":"write","slot":"armed","label":"Armed"}))?;
    let kept = state(&run)["inventory"].clone();
    assert_eq!(kept["holders"]["hero"]["equip"]["hand"], "sword");
    send(&mut run, json!({"type":"forage"}))?;
    send(&mut run, item(json!({"kind":"unequip","holder":"hero","slot":"hand"})))?;
    send(&mut run, item(json!({"kind":"transfer","from":"hero","to":"merchant","item":"sword"})))?;
    assert_eq!(state(&run)["last"], "ok");
    // A player can neither create items nor reach an undeclared holder.
    send(&mut run, item(json!({"kind":"add","holder":"hero","item":"coin","count":50})))?;
    assert_eq!(state(&run)["last"], "command");
    send(&mut run, item(json!({"kind":"transfer","from":"vault","to":"hero","item":"coin"})))?;
    assert_eq!(state(&run)["last"], "reach");
    assert_ne!(state(&run)["inventory"], kept);
    assert_eq!(ui(&run)["pack"]["stacks"], json!([
        {"item":"coin","count":12,"stack":99,"weight":0,"tags":[]},
        {"item":"lantern","count":1,"stack":1,"weight":2,"tags":["light","tool"]},
        {"item":"herb","count":2,"stack":10,"weight":1,"tags":["reagent"]}]));
    send(&mut run, json!({"type":"saves","kind":"load","slot":"armed"}))?;
    assert_eq!((&state(&run)["inventory"], &state(&run)["last"]), (&kept, &json!("ok")));
    assert_eq!(ui(&run)["pack"]["equip"][1]["item"], "sword");
    for (kind, total) in [("game.inventory.changed", 7), ("game.inventory.equipped", 2), ("game.inventory.restored", 1), ("game.saves.loaded", 1)] {
        assert_eq!(count(&run, kind), total, "{kind}");
    }
    replays(&p, &mut run)
}

#[test]
fn quest_manifest_embeds_its_source() {
    assert_eq!(script(QUEST, "quest.rules"), include_str!("../../../../kits/quest/rules.psy"));
}

#[test]
fn quests_advance_complete_fail_and_report_progress() -> Result<()> {
    let p = blank(&[SAVES, QUEST])?;
    let book = manifest(QUESTS);
    let call = |method: &str, args: Value| invoke(&p, "quest.rules", method, args);
    assert_eq!(call("inspect", json!([book]))?, json!({"ok":true,"issues":[]}));
    let mut log = Ledger { p: &p, library: "quest.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![json!(0)] };
    let status = |log: &Ledger, id: &str| call("status", json!([book, log.state, id])).unwrap();
    assert_eq!((status(&log, "lamp"), status(&log, "gate"), status(&log, "ghost")), (json!("available"), json!("locked"), json!("unknown")));
    assert_eq!(call("available", json!([book, log.state]))?, json!(["lamp", "rounds"]));
    log.tail = vec![json!(5)];
    log.reject(json!({"kind":"start","quest":"gate"}), "locked")?;
    let begun = log.accept(json!({"kind":"start","quest":"lamp"}))?;
    assert_eq!((&begun["stage"], kinds(&begun)), (&json!("gather"), vec!["quest.started"]));
    for (cmd, reason) in [
        (json!({"kind":"start","quest":"lamp"}), "active"),
        (json!({"kind":"progress","quest":"lamp","objective":"keeper"}), "stage"),
        (json!({"kind":"progress","quest":"lamp","objective":"ghost"}), "objective"),
        (json!({"kind":"progress","quest":"rounds","objective":"posts"}), "inactive"),
        (json!({"kind":"progress","quest":"lamp","objective":"herbs","amount":0}), "quantity"),
        (json!({"kind":"start","quest":"ghost"}), "quest"),
        (json!({"kind":"dance","quest":"lamp"}), "command"),
    ] {
        log.reject(cmd, reason)?;
    }
    log.tail = vec![json!(6)];
    let heard = log.accept(json!({"kind":"notify","signal":"herb.picked","amount":2}))?;
    assert_eq!(heard["events"], json!([{"kind":"quest.progress","detail":{"quest":"lamp","objective":"herbs","count":2,"target":3}}]));
    assert_eq!(call("stage", json!([book, log.state, "lamp"]))?, "gather");
    // Progress stops at the target, and a finished stage hands over to the next.
    let filled = log.accept(json!({"kind":"notify","signal":"herb.picked","amount":5}))?;
    assert_eq!(filled["events"][0]["detail"]["count"], 3);
    assert_eq!(filled["events"][1], json!({"kind":"quest.stage","detail":{"quest":"lamp","stage":"gather","next":"deliver"}}));
    log.reject(json!({"kind":"progress","quest":"lamp","objective":"herbs"}), "stage")?;
    let unheard = log.accept(json!({"kind":"notify","signal":"oil.found"}))?;
    assert_eq!((&unheard["matched"], &unheard["events"]), (&json!(0), &json!([])));
    log.tail = vec![json!(9)];
    let done = log.accept(json!({"kind":"progress","quest":"lamp","objective":"keeper"}))?;
    assert_eq!(kinds(&done), ["quest.progress", "quest.stage", "quest.completed"]);
    assert_eq!((&done["completed"], &done["rewards"]), (&json!(["lamp"]), &json!([{"quest":"lamp","reward":{"coin":20}}])));
    log.reject(json!({"kind":"start","quest":"lamp"}), "completed")?;
    assert_eq!(status(&log, "gate"), "available");
    log.tail = vec![json!(10)];
    log.accept(json!({"kind":"start","quest":"gate"}))?;
    log.tail = vec![json!(11)];
    log.accept(json!({"kind":"notify","signal":"guard.alerted"}))?;
    let rows = call("journal", json!([book, log.state, {"status":"active","tick":11}]))?;
    assert_eq!(rows, json!([{"quest":"gate","status":"active","stage":"cross","index":0,"stages":1,"done":0,"required":1,
        "started":10,"ended":0,"runs":0,"reason":"","remaining":-1,"objectives":[
            {"id":"light","count":0,"target":1,"done":false,"optional":false,"fail":false},
            {"id":"alarm","count":1,"target":2,"done":false,"optional":false,"fail":true}]}]));
    log.tail = vec![json!(101)];
    assert_eq!(log.accept(json!({"kind":"expire"}))?["failed"], json!([]));
    // An objective marked fail ends the quest when it reaches its target.
    let lost = log.accept(json!({"kind":"notify","signal":"guard.alerted"}))?;
    assert_eq!(lost["events"][1], json!({"kind":"quest.failed","detail":{"quest":"gate","reason":"alarm"}}));
    log.reject(json!({"kind":"start","quest":"gate"}), "failed")?;
    log.tail = vec![json!(200)];
    log.accept(json!({"kind":"start","quest":"rounds"}))?;
    assert_eq!(log.accept(json!({"kind":"notify","signal":"post.checked","amount":2}))?["completed"], json!(["rounds"]));
    // A repeatable quest starts again from zero and keeps its run count.
    log.accept(json!({"kind":"start","quest":"rounds"}))?;
    assert_eq!(call("objective", json!([book, log.state, "rounds", "posts"]))?["count"], 0);
    assert_eq!(kinds(&log.accept(json!({"kind":"abandon","quest":"rounds"}))?), ["quest.abandoned"]);
    log.reject(json!({"kind":"abandon","quest":"rounds"}), "inactive")?;
    log.tail = vec![json!(220)];
    log.accept(json!({"kind":"start","quest":"rounds"}))?;
    assert_eq!(call("describe", json!([book, log.state, "rounds", 230]))?["remaining"], 40);
    log.tail = vec![json!(269)];
    assert_eq!(log.accept(json!({"kind":"expire"}))?["failed"], json!([]));
    log.tail = vec![json!(270)];
    let late = log.accept(json!({"kind":"expire"}))?;
    assert_eq!(late["events"], json!([{"kind":"quest.failed","detail":{"quest":"rounds","reason":"timeout"}}]));
    log.tail = vec![json!(300)];
    log.accept(json!({"kind":"start","quest":"rounds"}))?;
    log.accept(json!({"kind":"fail","quest":"rounds","reason":"caught"}))?;
    log.reject(json!({"kind":"fail","quest":"rounds"}), "inactive")?;
    let rows = call("journal", json!([book, log.state]))?;
    let brief: Vec<_> = rows.as_array().unwrap().iter().map(|r| json!([r["quest"], r["status"], r["done"], r["runs"], r["reason"], r["ended"]])).collect();
    assert_eq!(json!(brief), json!([["gate","failed",0,0,"alarm",101],["lamp","completed",2,1,"",9],["rounds","failed",0,1,"caught",300]]));
    typed(call("schema", json!([book]))?, &log.state)?;
    Ok(())
}

#[test]
fn quest_catalogs_and_saved_sections_are_checked() -> Result<()> {
    let p = blank(&[SAVES, QUEST])?;
    let book = manifest(QUESTS);
    let call = |method: &str, args: Value| invoke(&p, "quest.rules", method, args);
    let codes = |edit: &dyn Fn(&mut Value)| -> Result<Vec<String>> {
        let mut bad = book.clone();
        edit(&mut bad);
        let report = call("inspect", json!([bad]))?;
        ensure!(report["ok"] == false, "accepted a broken catalog");
        Ok(report["issues"].as_array().unwrap().iter().map(|i| format!("{}:{}", i["code"].as_str().unwrap(), i["path"].as_str().unwrap())).collect())
    };
    assert_eq!(codes(&|b| b["version"] = json!(3))?, ["version:version"]);
    assert_eq!(codes(&|b| b["quests"]["gate"]["requires"] = json!(["ghost"]))?, ["requires:gate.ghost"]);
    assert_eq!(codes(&|b| b["quests"]["lamp"]["requires"] = json!(["gate"]))?, ["cycle:gate"]);
    assert_eq!(codes(&|b| b["quests"]["lamp"]["stages"][1]["objectives"][0]["id"] = json!("herbs"))?, ["objective:lamp.deliver.herbs"]);
    assert_eq!(codes(&|b| b["quests"]["rounds"]["stages"][0]["objectives"][0]["optional"] = json!(true))?, ["unwinnable:rounds.walk"]);
    assert_eq!(codes(&|b| b["quests"]["lamp"]["stages"][0]["objectives"][0]["target"] = json!(0))?, ["target:lamp.gather.herbs"]);
    assert_eq!(codes(&|b| b["quests"]["rounds"]["limit"] = json!(0))?, ["limit:rounds"]);
    assert_eq!(codes(&|b| b["quests"]["gate"]["stages"] = json!([]))?, ["quest:gate"]);
    let mut state = call("initial", json!([book]))?;
    state = call("exercise", json!([book, state, {"kind":"start","quest":"lamp"}, 4]))?["state"].clone();
    state = call("exercise", json!([book, state, {"kind":"notify","signal":"herb.picked"}, 5]))?["state"].clone();
    let section = call("save", json!([state]))?;
    let back = call("restore", json!([book, section]))?;
    assert_eq!(back["state"], state);
    assert_eq!(back["events"], json!([{"kind":"quest.restored","detail":{"quests":3}}]));
    let broken = |edit: &dyn Fn(&mut Value)| -> Result<Value> {
        let mut bad = section.clone();
        edit(&mut bad);
        let reply = call("restore", json!([book, bad]))?;
        ensure!(reply["ok"] == false, "restored a broken section");
        Ok(reply["reason"].clone())
    };
    assert_eq!(broken(&|s| s["version"] = json!(2))?, "newer");
    assert_eq!(broken(&|s| s["data"]["quests"]["lamp"]["status"] = json!("won"))?, "status");
    assert_eq!(broken(&|s| s["data"]["quests"]["lamp"]["stage"] = json!(9))?, "stage");
    assert_eq!(broken(&|s| s["data"]["quests"]["lamp"]["counts"]["herbs"] = json!(4))?, "quantity");
    assert_eq!(broken(&|s| { s["data"]["quests"]["lamp"]["counts"].as_object_mut().unwrap().remove("oil"); })?, "objective");
    assert_eq!(broken(&|s| { s["data"]["quests"].as_object_mut().unwrap().remove("gate"); })?, "quest");
    Ok(())
}

#[test]
fn a_slot_restores_quests_and_replays() -> Result<()> {
    let mut p = blank(&[SAVES, QUEST])?;
    let game = format!("const book={QUESTS}\n{}", include_str!("../../../../kits/quest/example.psy"));
    let opening = json!({"last":"",
        "quests":invoke(&p, "quest.rules", "initial", json!([manifest(QUESTS)]))?,
        "saves":invoke(&p, "saves.slots", "initial", json!([]))?});
    let mut run = start(&mut p, &game, opening)?;
    send(&mut run, json!({"type":"quest","kind":"start","quest":"lamp"}))?;
    send(&mut run, json!({"type":"happened","signal":"herb.picked"}))?;
    send(&mut run, json!({"type":"happened","signal":"herb.picked"}))?;
    send(&mut run, json!({"type":"saves","kind":"write","slot":"two"}))?;
    let kept = state(&run)["quests"].clone();
    assert_eq!(kept["quests"]["lamp"]["counts"]["herbs"], 2);
    send(&mut run, json!({"type":"happened","signal":"herb.picked"}))?;
    send(&mut run, json!({"type":"happened","signal":"keeper.met"}))?;
    send(&mut run, json!({"type":"quest","kind":"start","quest":"gate"}))?;
    assert_eq!(state(&run)["last"], "ok");
    let rows: Vec<_> = ui(&run)["journal"].as_array().unwrap().iter().map(|r| json!([r["quest"], r["status"], r["stage"]])).collect();
    assert_eq!(json!(rows), json!([["gate","active","cross"],["lamp","completed",""],["rounds","available",""]]));
    send(&mut run, json!({"type":"saves","kind":"load","slot":"two"}))?;
    assert_eq!((&state(&run)["quests"], &state(&run)["last"]), (&kept, &json!("ok")));
    // Loading undid the finished quest, so its dependant is locked again.
    send(&mut run, json!({"type":"quest","kind":"start","quest":"gate"}))?;
    assert_eq!(state(&run)["last"], "locked");
    // The time limit runs on ticks alone.
    send(&mut run, json!({"type":"quest","kind":"start","quest":"rounds"}))?;
    let begun = run.state.tick;
    run.advance(49).map_err(anyhow::Error::msg)?;
    assert_eq!(state(&run)["quests"]["quests"]["rounds"]["status"], "active");
    assert_eq!(ui(&run)["journal"][2]["remaining"], 1);
    run.advance(1).map_err(anyhow::Error::msg)?;
    let rounds = &state(&run)["quests"]["quests"]["rounds"];
    assert_eq!((&rounds["status"], &rounds["reason"], &rounds["ended"]), (&json!("failed"), &json!("timeout"), &json!(begun + 50)));
    for (kind, total) in [("game.quest.started", 3), ("game.quest.progress", 4), ("game.quest.stage", 2),
        ("game.quest.completed", 1), ("game.quest.failed", 1), ("game.quest.restored", 1)] {
        assert_eq!(count(&run, kind), total, "{kind}");
    }
    replays(&p, &mut run)
}

#[test]
fn dialogue_manifest_embeds_its_source() {
    assert_eq!(script(DIALOGUE, "dialogue.rules"), include_str!("../../../../kits/dialogue/rules.psy"));
}

/// The world a conversation reads and changes: both example catalogs with
/// their starting states.
fn world(p: &Project) -> Result<Value> {
    Ok(json!({"tick":7,
        "inventory":{"book":manifest(ITEMS),"state":invoke(p, "inventory.rules", "initial", json!([manifest(ITEMS)]))?},
        "quests":{"book":manifest(QUESTS),"state":invoke(p, "quest.rules", "initial", json!([manifest(QUESTS)]))?}}))
}

#[test]
fn dialogue_branches_gate_choices_and_apply_effects() -> Result<()> {
    let p = blank(&[SAVES, INVENTORY, QUEST, DIALOGUE])?;
    let book = manifest(TALKS);
    let call = |method: &str, args: Value| invoke(&p, "dialogue.rules", method, args);
    let others = json!({"inventory":manifest(ITEMS),"quests":manifest(QUESTS)});
    assert_eq!(call("inspect", json!([book, others]))?, json!({"ok":true,"issues":[]}));
    let mut talk = Ledger { p: &p, library: "dialogue.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![world(&p)?] };
    typed(call("schema", json!([book]))?, &talk.state)?;
    let view = |talk: &Ledger, locale: &str| call("view", json!([book, talk.state, locale, talk.tail[0]]));
    let offered = |line: &Value| -> Vec<Value> { line["choices"].as_array().unwrap().iter().map(|c| json!([c["id"], c["enabled"], c["reason"]])).collect() };
    let pick = |talk: &Ledger, choice: &str| json!({"kind":"choose","choice":choice,"turn":talk.state["turn"]});
    let held = |talk: &Ledger, id: &str, item: &str| invoke(&p, "inventory.rules", "count", json!([manifest(ITEMS), talk.tail[0]["inventory"]["state"], id, item]));
    assert_eq!(view(&talk, "en")?["reason"], "closed");
    talk.reject(json!({"kind":"choose","choice":"ask","turn":0}), "stale")?;
    talk.reject(json!({"kind":"open","dialogue":"ghost"}), "dialogue")?;
    let opened = talk.accept(json!({"kind":"open","dialogue":"keeper"}))?;
    assert_eq!(opened["events"], json!([
        {"kind":"dialogue.opened","detail":{"dialogue":"keeper","node":"greet"}},
        {"kind":"dialogue.line","detail":{"dialogue":"keeper","node":"greet","turn":1}}]));
    talk.reject(json!({"kind":"open","dialogue":"keeper"}), "busy")?;
    let line = view(&talk, "en")?;
    assert_eq!((&line["name"], &line["text"], &line["key"]), (&json!("Lamp keeper"), &json!("The lamp is nearly dry. Do you need something?"), &json!("keeper.greet")));
    assert_eq!(json!(offered(&line)), json!([["ask",true,""],["trade",true,""],["leave",true,""]]));
    assert_eq!(view(&talk, "es")?["choices"][2]["label"], "Adi\u{f3}s.");
    assert_eq!(view(&talk, "fr")?["reason"], "locale");
    // A choice names the turn it was offered on.
    talk.reject(json!({"kind":"choose","choice":"ask","turn":0}), "stale")?;
    talk.reject(pick(&talk, "accept"), "choice")?;
    talk.accept(pick(&talk, "ask"))?;
    let taken = talk.accept(pick(&talk, "accept"))?;
    assert_eq!(kinds(&taken), ["dialogue.chosen", "quest.started", "dialogue.line"]);
    assert_eq!((&talk.state["node"], &talk.state["flags"]["met"]), (&json!("briefed"), &json!(true)));
    assert_eq!(talk.tail[0]["quests"]["state"]["quests"]["lamp"]["started"], 7);
    // A node without choices offers one way on, which here ends the talk.
    assert_eq!(view(&talk, "en")?["choices"], json!([{"id":"continue","key":"leave","label":"Goodbye.","enabled":true,"reason":"","detail":""}]));
    let ended = talk.accept(pick(&talk, "continue"))?;
    assert_eq!((kinds(&ended), &ended["closed"], &talk.state["dialogue"]), (vec!["dialogue.chosen", "dialogue.closed"], &json!(true), &json!("")));
    // The entry now depends on the quest, and the delivery is not ready.
    assert_eq!(talk.accept(json!({"kind":"open","dialogue":"keeper"}))?["node"], "waiting");
    assert_eq!(json!(offered(&view(&talk, "en")?)), json!([["deliver",false,"stage"],["trade",true,""],["leave",true,""]]));
    talk.reject(pick(&talk, "deliver"), "stage")?;
    talk.accept(pick(&talk, "trade"))?;
    // Every effect of a choice applies or none does. With an empty stall the
    // coins would move before the herb fails, so nothing may change.
    let stocked = talk.tail.clone();
    let bare = invoke(&p, "inventory.rules", "exercise", json!([manifest(ITEMS), stocked[0]["inventory"]["state"], {"kind":"remove","holder":"merchant","item":"herb","count":20}]))?;
    talk.tail[0]["inventory"]["state"] = bare["state"].clone();
    assert_eq!(view(&talk, "en")?["choices"][0], json!({"id":"buy","key":"buy","label":"Buy a herb.","enabled":false,"reason":"insufficient","detail":"herb"}));
    talk.reject(pick(&talk, "buy"), "insufficient")?;
    talk.tail = stocked;
    let bought = talk.accept(pick(&talk, "buy"))?;
    assert_eq!(kinds(&bought), ["dialogue.chosen", "inventory.changed", "inventory.changed", "inventory.changed", "inventory.changed", "quest.progress", "dialogue.line"]);
    talk.accept(pick(&talk, "buy"))?;
    let third = talk.accept(pick(&talk, "buy"))?;
    assert!(kinds(&third).contains(&"quest.stage"));
    assert_eq!((held(&talk, "hero", "coin")?, held(&talk, "hero", "herb")?, held(&talk, "merchant", "coin")?), (json!(6), json!(3), json!(46)));
    assert_eq!((&talk.state["counters"]["bought"], &talk.state["visits"]["keeper"]["shop"]), (&json!(3), &json!(4)));
    talk.accept(pick(&talk, "back"))?;
    talk.accept(json!({"kind":"open","dialogue":"keeper"}))?;
    let paid = talk.accept(pick(&talk, "deliver"))?;
    assert_eq!(paid["rewards"], json!([{"quest":"lamp","reward":{"coin":20}}]));
    assert!(kinds(&paid).contains(&"quest.completed"));
    assert_eq!((held(&talk, "hero", "herb")?, &talk.tail[0]["quests"]["state"]["quests"]["lamp"]["status"]), (json!(0), &json!("completed")));
    // Hidden choices appear only while their condition holds.
    assert_eq!(json!(offered(&view(&talk, "en")?)), json!([["gate",true,""],["gift",true,""],["leave",true,""]]));
    talk.accept(pick(&talk, "gift"))?;
    assert_eq!((held(&talk, "hero", "letter")?, &talk.state["flags"]["gifted"], &talk.state["visits"]["keeper"]["thanks"]), (json!(1), &json!(true), &json!(2)));
    assert_eq!(json!(offered(&view(&talk, "en")?)), json!([["gate",true,""],["leave",true,""]]));
    talk.reject(pick(&talk, "gift"), "flag")?;
    talk.accept(pick(&talk, "gate"))?;
    assert_eq!(talk.tail[0]["quests"]["state"]["quests"]["gate"]["status"], "active");
    // Walking away closes the talk without choosing.
    assert_eq!(kinds(&talk.accept(json!({"kind":"close"}))?), ["dialogue.closed"]);
    talk.reject(json!({"kind":"close"}), "closed")?;
    talk.reject(json!({"kind":"sing"}), "command")?;
    let history = talk.state["history"].as_array().unwrap();
    assert_eq!(history.len(), 11);
    assert_eq!(history[10], json!({"tick":7,"dialogue":"keeper","node":"thanks","choice":"gate","next":"warned"}));
    assert_eq!(talk.accept(json!({"kind":"open","dialogue":"keeper"}))?["node"], "thanks");
    assert_eq!(json!(offered(&view(&talk, "en")?)), json!([["leave",true,""]]));
    typed(call("schema", json!([book]))?, &talk.state)?;
    // Without a world, a choice that needs one is closed and says so.
    let mut alone = Ledger { p: &p, library: "dialogue.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![] };
    assert_eq!(alone.accept(json!({"kind":"open","dialogue":"keeper"}))?["node"], "greet");
    alone.accept(pick(&alone, "ask"))?;
    assert_eq!(call("view", json!([book, alone.state, "en"]))?["choices"][0]["detail"], "quests");
    alone.reject(pick(&alone, "accept"), "world")
}

#[test]
fn dialogue_conditions_read_flags_visits_inventory_and_quests() -> Result<()> {
    let p = blank(&[SAVES, INVENTORY, QUEST, DIALOGUE])?;
    let call = |method: &str, args: Value| invoke(&p, "dialogue.rules", method, args);
    let gate = |id: &str, when: Value| json!({"id":id,"label":"go","when":when});
    let book = json!({"version":1,"flags":{"seen":false},"counters":{"knocks":2},"locales":{"en":{"door":"A door.","go":"Go."}},
        "dialogues":{"door":{"entry":"hall","nodes":{"hall":{"text":"door","choices":[
            gate("flag", json!({"not":{"flag":{"id":"seen"}}})),
            gate("counter", json!({"counter":{"id":"knocks","min":2,"max":2}})),
            gate("few", json!({"counter":{"id":"knocks","min":3}})),
            gate("visited", json!({"visited":{"node":"hall","min":2}})),
            gate("item", json!({"item":{"holder":"hero","item":"coin","count":12}})),
            gate("poor", json!({"item":{"holder":"hero","item":"coin","count":13}})),
            {"id":"under","label":"go","effects":[{"add":{"counter":"knocks","amount":-3}}]},
            {"id":"yard","label":"go","next":"yard"}
        ]},"yard":{"text":"door","choices":[
            gate("room", json!({"room":{"holder":"hero","item":"anvil"}})),
            gate("worn", json!({"worn":{"holder":"merchant","slot":"hand","item":"sword"}})),
            gate("bare", json!({"worn":{"holder":"hero","slot":"hand"}})),
            gate("quest", json!({"any":[{"quest":{"id":"gate","is":"available"}},{"quest":{"id":"gate","is":"locked"}}]})),
            gate("stage", json!({"stage":{"quest":"lamp","id":"gather"}})),
            gate("objective", json!({"all":[{"objective":{"quest":"lamp","id":"herbs","min":2}},{"not":{"objective":{"quest":"lamp","id":"herbs"}}}]})),
            {"id":"again","label":"go","next":"hall","effects":[{"add":{"counter":"knocks","amount":-2}},{"set":{"flag":"seen","value":true}}]}
        ]}}}}});
    let others = json!({"inventory":manifest(ITEMS),"quests":manifest(QUESTS)});
    assert_eq!(call("inspect", json!([book, others]))?, json!({"ok":true,"issues":[]}));
    let mut around = world(&p)?;
    let lamp = json!([manifest(QUESTS), around["quests"]["state"], {"kind":"start","quest":"lamp"}, 1]);
    around["quests"]["state"] = invoke(&p, "quest.rules", "exercise", lamp)?["state"].clone();
    let herbs = json!([manifest(QUESTS), around["quests"]["state"], {"kind":"notify","signal":"herb.picked","amount":2}, 2]);
    around["quests"]["state"] = invoke(&p, "quest.rules", "exercise", herbs)?["state"].clone();
    let mut talk = Ledger { p: &p, library: "dialogue.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![around] };
    talk.accept(json!({"kind":"open","dialogue":"door"}))?;
    let open = |talk: &Ledger| -> Result<Vec<String>> {
        let line = call("view", json!([book, talk.state, "en", talk.tail[0]]))?;
        Ok(line["choices"].as_array().unwrap().iter().map(|c| format!("{}:{}", c["id"].as_str().unwrap(), c["reason"].as_str().unwrap())).collect())
    };
    assert_eq!(open(&talk)?, ["flag:", "counter:", "few:counter", "visited:visited", "item:", "poor:item", "under:counter", "yard:"]);
    talk.reject(json!({"kind":"choose","choice":"under","turn":1}), "counter")?;
    talk.accept(json!({"kind":"choose","choice":"yard","turn":1}))?;
    assert_eq!(open(&talk)?, ["room:room", "worn:", "bare:worn", "quest:", "stage:", "objective:", "again:"]);
    talk.accept(json!({"kind":"choose","choice":"again","turn":2}))?;
    assert_eq!(open(&talk)?[..4], ["flag:not", "counter:counter", "few:counter", "visited:"]);
    // The way back would take the counter below zero, so it is closed too.
    talk.accept(json!({"kind":"choose","choice":"yard","turn":3}))?;
    assert_eq!(open(&talk)?[6], "again:counter");
    Ok(())
}

#[test]
fn dialogue_catalogs_and_saved_sections_are_checked() -> Result<()> {
    let p = blank(&[SAVES, INVENTORY, QUEST, DIALOGUE])?;
    let book = manifest(TALKS);
    let call = |method: &str, args: Value| invoke(&p, "dialogue.rules", method, args);
    let others = json!({"inventory":manifest(ITEMS),"quests":manifest(QUESTS)});
    let codes = |edit: &dyn Fn(&mut Value)| -> Result<Vec<String>> {
        let mut bad = book.clone();
        edit(&mut bad);
        let report = call("inspect", json!([bad, others]))?;
        ensure!(report["ok"] == false, "accepted a broken catalog");
        Ok(report["issues"].as_array().unwrap().iter().map(|i| format!("{}:{}", i["code"].as_str().unwrap(), i["path"].as_str().unwrap())).collect())
    };
    let nodes = |b: &mut Value| b["dialogues"]["keeper"]["nodes"].take();
    assert_eq!(codes(&|b| b["version"] = json!(2))?, ["version:version"]);
    assert_eq!(codes(&|b| { b["locales"]["es"].as_object_mut().unwrap().remove("keeper.shop"); })?, ["locale:keeper.shop.es"]);
    assert_eq!(codes(&|b| b["flags"]["met"] = json!(0))?, ["flag:met"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["entry"] = json!("nowhere"))?, ["entry:keeper"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["greet"]["choices"][0]["next"] = json!("ghost"))?, ["target:keeper.greet.ask"]);
    assert_eq!(codes(&|b| { let mut n = nodes(b); n["greet"]["choices"][0]["next"] = json!("shop"); n["offer"]["choices"][1]["next"] = json!("offer"); b["dialogues"]["keeper"]["nodes"] = n; })?,
        ["unreachable:keeper.briefed", "unreachable:keeper.offer"]);
    // A loop is fine while some path leaves it.
    assert_eq!(codes(&|b| { let mut n = nodes(b); n["shop"]["choices"][1]["next"] = json!("shop"); b["dialogues"]["keeper"]["nodes"] = n; })?, ["no_exit:keeper.shop"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["greet"]["choices"][1]["id"] = json!("ask"))?, ["choice:keeper.greet.ask"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["briefed"]["next"] = json!("lost"))?, ["target:keeper.briefed.continue"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["offer"]["choices"][0]["effects"] = json!([{"start":{"quest":"ghost"}},{"set":{"flag":"ghost","value":true}},{"dance":{}}]))?,
        ["quest:keeper.offer.accept.effects.0", "flag:keeper.offer.accept.effects.1", "effect:keeper.offer.accept.effects.2"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["shop"]["choices"][0]["effects"] = json!([{"move":{"from":"hero","to":"ghost","item":"gem","count":0}},{"add":{"counter":"bought","amount":0}},{"progress":{"quest":"lamp","objective":"ghost"}}]))?,
        ["holder:keeper.shop.buy.effects.0", "item:keeper.shop.buy.effects.0", "quantity:keeper.shop.buy.effects.0", "counter:keeper.shop.buy.effects.1", "objective:keeper.shop.buy.effects.2"]);
    assert_eq!(codes(&|b| b["dialogues"]["keeper"]["nodes"]["waiting"]["choices"][0]["when"] = json!({"all":[{"stage":{"quest":"lamp","id":"ghost"}},{"quest":{"id":"lamp","is":"done"}},{"worn":{"holder":"hero","slot":"head"}},{"flag":{"id":"met"},"extra":1}]}))?,
        ["stage:keeper.waiting.deliver.all0", "status:keeper.waiting.deliver.all1", "slot:keeper.waiting.deliver.all2", "condition:keeper.waiting.deliver.all3"]);
    // Without the other catalogs only the dialogue's own references are checked.
    assert_eq!(call("inspect", json!([book]))?, json!({"ok":true,"issues":[]}));
    let mut talk = Ledger { p: &p, library: "dialogue.rules", head: vec![book.clone()], state: call("initial", json!([book]))?, tail: vec![world(&p)?] };
    talk.accept(json!({"kind":"open","dialogue":"keeper"}))?;
    talk.accept(json!({"kind":"choose","choice":"trade","turn":1}))?;
    let section = call("save", json!([talk.state]))?;
    assert_eq!(section, json!({"version":1,"data":talk.state}));
    assert_eq!(call("contract", json!([]))?, json!({"version":1,"migrations":[]}));
    let back = call("restore", json!([book, section]))?;
    assert_eq!(back["state"], talk.state);
    assert_eq!(back["events"], json!([{"kind":"dialogue.restored","detail":{"dialogue":"keeper","node":"shop"}}]));
    let broken = |edit: &dyn Fn(&mut Value)| -> Result<Value> {
        let mut bad = section.clone();
        edit(&mut bad);
        let reply = call("restore", json!([book, bad]))?;
        ensure!(reply["ok"] == false, "restored a broken section");
        Ok(reply["reason"].clone())
    };
    assert_eq!(broken(&|s| s["version"] = json!(2))?, "newer");
    assert_eq!(broken(&|s| s["data"] = json!([]))?, "section");
    assert_eq!(broken(&|s| s["data"]["turn"] = json!(-1))?, "state");
    assert_eq!(broken(&|s| s["data"]["node"] = json!("cellar"))?, "node");
    assert_eq!(broken(&|s| s["data"]["dialogue"] = json!(""))?, "node");
    assert_eq!(broken(&|s| s["data"]["flags"]["extra"] = json!(true))?, "flag");
    assert_eq!(broken(&|s| s["data"]["counters"]["bought"] = json!(1.5))?, "counter");
    assert_eq!(broken(&|s| { s["data"]["visits"]["keeper"].as_object_mut().unwrap().remove("shop"); })?, "dialogue");
    assert_eq!(broken(&|s| s["data"]["history"][0]["tick"] = json!("soon"))?, "history");
    Ok(())
}

#[test]
fn a_slot_restores_inventory_quests_and_dialogue_together() -> Result<()> {
    let mut p = blank(&[SAVES, INVENTORY, QUEST, DIALOGUE])?;
    let game = format!("const items={ITEMS}\nconst tasks={QUESTS}\nconst book={TALKS}\n{}", include_str!("../../../../kits/dialogue/example.psy"));
    let opening = json!({"locale":"en","last":"",
        "inventory":invoke(&p, "inventory.rules", "initial", json!([manifest(ITEMS)]))?,
        "quests":invoke(&p, "quest.rules", "initial", json!([manifest(QUESTS)]))?,
        "talk":invoke(&p, "dialogue.rules", "initial", json!([manifest(TALKS)]))?,
        "saves":invoke(&p, "saves.slots", "initial", json!([]))?});
    let mut run = start(&mut p, &game, opening.clone())?;
    let say = |run: &mut Run, choice: &str| -> Result<()> {
        let turn = state(run)["talk"]["turn"].clone();
        send(run, json!({"type":"dialogue","kind":"choose","choice":choice,"turn":turn}))?;
        ensure!(state(run)["last"] == "ok", "{choice} was refused: {}", state(run)["last"]);
        Ok(())
    };
    let greet = |run: &mut Run| send(run, json!({"type":"dialogue","kind":"open","dialogue":"keeper"}));
    assert_eq!(ui(&run)["line"], Value::Null);
    greet(&mut run)?;
    for choice in ["ask", "accept", "continue"] {
        say(&mut run, choice)?;
    }
    greet(&mut run)?;
    for choice in ["trade", "buy", "buy"] {
        say(&mut run, choice)?;
    }
    // Saved in the middle of the conversation, two herbs into the errand.
    send(&mut run, json!({"type":"saves","kind":"write","slot":"stall","label":"At the stall"}))?;
    let kept = state(&run).clone();
    let line = ui(&run)["line"].clone();
    assert_eq!((&line["node"], &line["text"]), (&json!("shop"), &json!("Two coins a herb.")));
    assert_eq!(kept["quests"]["quests"]["lamp"]["counts"]["herbs"], 2);
    for choice in ["buy", "back"] {
        say(&mut run, choice)?;
    }
    greet(&mut run)?;
    say(&mut run, "deliver")?;
    // The reward arrives as data and this game pays it into the pack.
    let coins = |run: &Run| ui(run)["pack"]["stacks"].as_array().unwrap().iter().find(|s| s["item"] == "coin").unwrap()["count"].clone();
    assert_eq!(coins(&run), 26);
    assert_eq!(ui(&run)["journal"][1]["status"], "completed");
    say(&mut run, "gift")?;
    send(&mut run, json!({"type":"locale","locale":"es"}))?;
    assert_eq!(ui(&run)["line"]["name"], "Farolera");
    let turn = state(&run)["talk"]["turn"].clone();
    send(&mut run, json!({"type":"dialogue","kind":"choose","choice":"gift","turn":turn}))?;
    assert_eq!(state(&run)["last"], "flag");
    // One slot puts all three kits back where they were.
    send(&mut run, json!({"type":"saves","kind":"load","slot":"stall"}))?;
    for part in ["inventory", "quests", "talk"] {
        assert_eq!(state(&run)[part], kept[part], "{part}");
    }
    assert_eq!((&ui(&run)["line"]["node"], coins(&run)), (&json!("shop"), json!(8)));
    say(&mut run, "buy")?;
    assert_eq!(ui(&run)["journal"][1]["stage"], "deliver");
    send(&mut run, json!({"type":"saves","kind":"exportSlot","slot":"stall"}))?;
    let document = ui(&run)["document"].clone();
    assert_eq!(document["sections"].as_object().unwrap().keys().collect::<Vec<_>>(), ["dialogue", "inventory", "quest"]);
    for (kind, total) in [("game.dialogue.opened", 3), ("game.dialogue.chosen", 11), ("game.dialogue.closed", 2), ("game.dialogue.restored", 1),
        ("game.quest.started", 1), ("game.quest.completed", 1), ("game.quest.restored", 1), ("game.inventory.restored", 1), ("game.saves.loaded", 1)] {
        assert_eq!(count(&run, kind), total, "{kind}");
    }
    replays(&p, &mut run)?;
    // A second run takes the document as input and resumes the same line.
    let mut second = start(&mut p, &game, opening)?;
    send(&mut second, json!({"type":"saves","kind":"importSlot","document":document}))?;
    send(&mut second, json!({"type":"saves","kind":"load","slot":"stall"}))?;
    for part in ["inventory", "quests", "talk"] {
        assert_eq!(state(&second)[part], kept[part], "{part}");
    }
    say(&mut second, "buy")?;
    say(&mut second, "back")?;
    greet(&mut second)?;
    say(&mut second, "deliver")?;
    assert_eq!(ui(&second)["journal"][1]["status"], "completed");
    replays(&p, &mut second)
}
