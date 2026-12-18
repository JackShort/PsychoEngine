//! Checks for the shipped gameplay kits. Each manifest must embed the script
//! beside it, install on a blank project and replay to the same state.
use super::*;
use world::{OrderPolicy, Run};

const SAVES: &str = include_str!("../../../../kits/saves/1.0.0.json");
const INVENTORY: &str = include_str!("../../../../kits/inventory/1.0.0.json");
const ITEMS: &str = include_str!("../../../../kits/inventory/example.json");
const QUEST: &str = include_str!("../../../../kits/quest/1.0.0.json");
const QUESTS: &str = include_str!("../../../../kits/quest/example.json");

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
/// between commands, and a rejected command must leave it untouched.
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
        Ok(out["reply"].clone())
    }
    fn accept(&mut self, cmd: Value) -> Result<Value> {
        let reply = self.run(cmd.clone())?;
        ensure!(reply["ok"] == true, "{cmd} was rejected: {reply}");
        Ok(reply)
    }
    fn reject(&mut self, cmd: Value, reason: &str) -> Result<()> {
        let before = self.state.clone();
        let reply = self.run(cmd.clone())?;
        ensure!(reply["ok"] == false && reply["reason"] == reason, "{cmd} expected {reason}: {reply}");
        ensure!(self.state == before, "a rejected command changed the state: {cmd}");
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
