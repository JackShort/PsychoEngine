//! Assemblies of more than 32 parts, from the source document to a game that breaks them with the
//! example drivers.
use super::*;
use crate::DestructionPlugin;
use std::sync::Arc;
use world::Run;
use world::plugin::PluginRegistry;

const DRIVERS: &str = concat!(
    include_str!("../../examples/lib/handoff.psy"),
    include_str!("../../examples/lib/control.psy")
);

/// A wall of blocks on an anchored lowest course, with its top course as the group `roof`.
fn wall(cols: usize, rows: usize) -> Value {
    let name = |col: usize, row: usize| format!("b{row}x{col}");
    let pieces: Vec<Value> = (0..rows)
        .flat_map(|row| (0..cols).map(move |col| (col, row)))
        .map(|(col, row)| {
            json!({"id": name(col, row), "centre": [col as f64, row as f64 * 0.5 + 0.25, 0],
                "size": [1, 0.5, 0.5], "material": "brick"})
        })
        .collect();
    let row = |r: usize| (0..cols).map(|col| name(col, r)).collect::<Vec<_>>();
    json!({"version": 1, "id": "wall", "pieces": pieces, "anchors": row(0),
        "groups": {"roof": row(rows - 1), "ends": [name(0, rows - 1), name(cols - 1, rows - 1)]}})
}

fn with(mut doc: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        doc[key] = value.clone();
    }
    doc
}

fn binding(files: &[Product]) -> Value {
    serde_json::from_slice(&files.iter().find(|f| f.id == "binding").unwrap().data).unwrap()
}

fn compile(doc: &Value) -> Result<Value> {
    Ok(binding(
        &handle("compile", &json!({"source": doc}), &Files::new())?.1,
    ))
}

fn play(binding: &Value, source: &str) -> Run {
    let mut p = world::fixtures::example();
    p.game
        .plugin_configs
        .insert("destruction".into(), json!({}));
    p.game.play.as_mut().unwrap().sdk =
        Some(serde_json::from_value(json!({"version": 1})).unwrap());
    let records = |id: &str| -> Value {
        let rows = binding["records"][id].as_object().unwrap();
        rows.iter()
            .map(|(k, v)| (format!("destruction.{k}"), v.clone()))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    let mut add = |id: &str, components: Value| {
        let entity = json!({"id": id, "name": id, "components": components});
        p.scene
            .entities
            .push(serde_json::from_value(entity).unwrap());
    };
    let target = binding["target"].as_str().unwrap();
    let still = json!({"translation": [0, 0, 0], "rotation": [0, 0, 0, 1]});
    add(
        target,
        json!({"Transform": still, "PluginData": records(target)}),
    );
    for (id, a) in binding["actors"].as_object().unwrap() {
        let at = json!({"translation": a["at"], "rotation": a["rotation"]});
        add(
            id,
            json!({"Transform": at, "Driver": {"hidden": a["visible"] == false}, "Visual": a["visual"],
            "Body": a["body"], "PluginData": records(id)}),
        );
    }
    // A wide controller is too large for the state of a game, so it is part of the script.
    let source = format!("const cfg={}\n{DRIVERS}\n{source}", binding["controller"]);
    p.scripts.insert(p.game.rules.clone(), source.clone());
    let code = world::cook_rules(&world::sdk::link(&p, &source).unwrap()).unwrap();
    let mut plugins = PluginRegistry::new();
    plugins.register(DestructionPlugin).unwrap();
    Run::new_with_plugins(&p, &code, 7, 0, Arc::new(plugins)).unwrap()
}

/// Breaks the top course off, then the block at each of its ends.
const BREAK: &str = r#"
return {step(f){
  const s=f.state,actors={}
  s.memory=s.memory||{}
  s.log=s.log||[]
  const wall=destructionControl(f,cfg,s.memory,actors,f.plugin("destruction"))
  if(!wall.available)throw Error(wall.detail)
  if(f.tick===5)wall.send("roof","detach",{group:"roof"})
  if(f.tick===20)wall.send("ends","detach",{group:"ends"})
  for(const [label,r] of Object.entries(wall.receipts))s.log.push([f.tick,label,r.reason])
  if(wall.changing)s.log.push([f.tick,"swap",wall.activated.length,wall.retired.length])
  if(f.tick===4)s.held=[partsWithin(cfg.groups.roof,wall.supported),partsNone(wall.supported)]
  if(f.tick===40)s.after=[partsWithin(cfg.groups.roof,wall.supported),partsWithin(cfg.groups.ends,wall.supported)]
  return {state:s,actors}
}}"#;

fn state(run: &Run) -> &Value {
    &run.state.play.as_ref().unwrap().state
}

#[test]
fn a_wide_wall_goes_from_its_source_to_a_running_game() {
    // The same game runs with one mask for each set of parts and with arrays of words.
    for (cols, rows) in [(6, 5), (10, 4), (12, 7)] {
        let n = cols * rows;
        let doc = with(
            wall(cols, rows),
            json!({"clusters": ["roof"], "split": true, "rate": 96}),
        );
        let binding = compile(&doc).unwrap();
        let controller = &binding["controller"];
        let roof = &controller["groups"]["roof"];
        let set = &binding["records"]["wall"];
        assert_eq!(controller["n"], n);
        if n <= 32 {
            assert!(roof.is_u64() && set["Links"]["edge"][0].is_u64());
            assert_eq!(set["Links"]["edge"].as_array().unwrap().len(), B);
        } else {
            assert_eq!(roof.as_array().unwrap().len(), n.div_ceil(32));
            let edges = set["Links"]["edge"].as_array().unwrap();
            assert_eq!(edges.len(), 96.max((cols - 1) * rows + cols * (rows - 1)));
            assert!(
                edges
                    .iter()
                    .all(|e| *e == json!([0, 0]) || e[0].as_u64() < e[1].as_u64())
            );
            assert_eq!(
                set["Dispatch"]["members"][0].as_array().unwrap().len(),
                n.div_ceil(32)
            );
            // One body for each part and one for the cluster.
            assert_eq!(set["Dispatch"]["poolSize"], n + 1);
        }

        let mut run = play(&binding, BREAK);
        run.advance(5).unwrap_or_else(|e| panic!("{n} parts: {e}"));
        let mut digests = vec![];
        for tick in 6..=90 {
            run.step()
                .unwrap_or_else(|e| panic!("{n} parts, tick {tick}: {e}"));
            digests.push(run.state.digest());
        }
        let end = state(&run).clone();
        assert_eq!(end["held"], json!([true, false]), "{n} parts");
        assert_eq!(end["after"], json!([false, false]), "{n} parts");
        let log = end["log"].as_array().unwrap();
        assert!(log.iter().all(|row| row[2] != "pool"), "{n} parts: {log:?}");
        // The roof comes off as one body and takes the place of its blocks. Then its two ends come
        // off that body, which leaves nothing of it.
        let swaps: Vec<_> = log.iter().filter(|row| row[1] == "swap").collect();
        assert_eq!(swaps.len(), 2, "{n} parts: {log:?}");
        assert_eq!(
            (&swaps[0][2], &swaps[0][3]),
            (&json!(1), &json!(cols)),
            "{n} parts: {log:?}"
        );
        assert_eq!(swaps[1][3], 1, "{n} parts: {log:?}");
        // The same ticks again from a tick in the middle of each swap.
        for swap in swaps {
            let tick = swap[0].as_u64().unwrap() as u32;
            for back in [tick - 1, tick] {
                run.seek(back).unwrap();
                run.advance(90 - back).unwrap();
                assert_eq!(
                    &run.state.digest(),
                    digests.last().unwrap(),
                    "{n} parts, from tick {back}"
                );
            }
        }
    }
}

#[test]
fn wide_sources_have_their_own_defaults_and_limits() {
    let binding = compile(&wall(10, 4)).unwrap();
    let set = &binding["records"]["wall"];
    // Without `clusters` only the single parts have bodies, and the collection says nothing of `split`.
    assert_eq!(set["Dispatch"]["poolSize"], 40);
    assert_eq!(set["Collection"]["active"], 40);
    assert!(set["Collection"].get("split").is_none());
    let report = |fields: Value| {
        let doc = with(wall(10, 4), fields);
        handle("prepare", &json!({"source": doc}), &Files::new())
            .unwrap()
            .0
            .to_string()
    };
    assert!(report(json!({})).contains("pool.incomplete"));
    assert!(!report(json!({"split": true})).contains("pool.incomplete"));
    // A limit asks for the search of connected sets that narrow assemblies always make.
    let searched = compile(&with(wall(10, 4), json!({"poolLimit": 200}))).unwrap();
    assert_eq!(searched["records"]["wall"]["Dispatch"]["poolSize"], 200);

    let refused = |fields: Value| compile(&with(wall(10, 4), fields)).unwrap_err().to_string();
    assert!(refused(json!({"clusters": ["ends"]})).contains("do not hang together"));
    assert!(refused(json!({"clusters": ["lost"]})).contains("Unknown cluster"));
    refused(json!({"split": 1}));
    refused(json!({"active": 41}));
    refused(json!({"poolLimit": MAX_POOL + 1}));

    // The name of a body depends on its parts and not on where they stand in the source.
    let mut grown = wall(10, 4);
    let far =
        json!({"id": "extra", "centre": [20, 0.25, 0], "size": [1, 0.5, 0.5], "material": "brick"});
    grown["pieces"].as_array_mut().unwrap().insert(0, far);
    grown["anchors"]
        .as_array_mut()
        .unwrap()
        .push(json!("extra"));
    let grown = compile(&grown).unwrap();
    let ids = |b: &Value| -> BTreeSet<String> {
        b["actors"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| k.contains(".piece"))
            .cloned()
            .collect()
    };
    assert!(ids(&binding).is_subset(&ids(&grown)));
}

#[test]
fn a_building_of_three_hundred_parts_cooks() {
    let doc = with(wall(20, 16), json!({"clusters": ["roof"], "split": true}));
    let started = std::time::Instant::now();
    let (_, files) = handle("compile", &json!({"source": doc}), &Files::new()).unwrap();
    let binding = binding(&files);
    let cooked: usize = files.iter().map(|f| f.data.len()).sum();
    println!(
        "320 parts: source {} KiB, binding {} KiB, all files {} KiB, controller {} KiB, {:?}",
        doc.to_string().len() / 1024,
        binding.to_string().len() / 1024,
        cooked / 1024,
        binding["controller"].to_string().len() / 1024,
        started.elapsed()
    );
    assert_eq!(binding["records"]["wall"]["Collection"]["count"], 320);
    assert_eq!(binding["records"]["wall"]["Dispatch"]["poolSize"], 321);
    let mut run = play(&binding, BREAK);
    run.advance(60).unwrap();
    assert_eq!(state(&run)["after"], json!([false, false]));

    // The whole wall comes loose at once. The game swaps every body in one tick.
    let everything = r#"
return {step(f){
  const s=f.state,actors={}
  s.memory=s.memory||{}
  const wall=destructionControl(f,cfg,s.memory,actors,f.plugin("destruction"))
  if(f.tick===5)wall.send("all","detach",{group:cfg.groups.all})
  if(wall.changing)s.swap=[wall.activated.length,wall.retired.length]
  if(f.tick===40)s.none=partsNone(wall.supported)
  return {state:s,actors}
}}"#;
    let mut all = wall(20, 16);
    all["groups"]["all"] = all["pieces"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].clone())
        .collect();
    let all = compile(&with(all, json!({"clusters": ["roof"], "split": true}))).unwrap();
    let mut run = play(&all, everything);
    run.advance(45).unwrap();
    assert_eq!(state(&run)["swap"], json!([301, 320]));
    assert_eq!(state(&run)["none"], true);
}

#[test]
fn one_solid_breaks_into_more_than_thirty_two_pieces() {
    let mut doc = surface::preset();
    doc["pattern"] =
        json!({"type": "masonry", "courses": 6, "blocks": 8, "variation": 0.1, "seed": 3});
    doc["split"] = json!(true);
    let (_, files) = handle("compileSolid", &json!({"source": doc}), &Files::new()).unwrap();
    let out = binding(&files);
    let count = out["controller"]["n"].as_u64().unwrap();
    assert!(count > 32, "{count}");
    assert_eq!(
        out["records"][out["target"].as_str().unwrap()]["Collection"]["split"],
        true
    );
}
