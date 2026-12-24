//! Assemblies of up to 32 parts and 96 bonds keep their saved bytes, component JSON and script answers.
//! `golden/old_saves.json` was recorded at 24176c00, before part sets could grow. `golden/narrow.json` agreed with
//! that state until the contact solver changed. That moves the debris, so the file was recorded again then. To do so
//! after another such change, name a file in `DESTRUCTION_GOLDEN`.

use crate::rig::{REVISION, Rig, STONE, Wall, set};
use crate::schema::{
    CollectionComponent, ContactTailComponent, DebrisComponent, DispatchComponent,
    FragmentPolicyComponent, HistoryComponent, LinksComponent, NodeComponent, ScheduledComponent,
};
use crate::sim::DestructionState;
use serde_json::{Map, Value, json};
use world::plugin::PluginState;

const GOLDEN: &str = include_str!("golden/narrow.json");
const OLD_SAVES: &str = include_str!("golden/old_saves.json");

/// Hex bytes with runs of zeros as `(count)`.
fn pack(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::new();
    let mut i = 0;
    while i < bytes.len() {
        let zeros = bytes[i..].iter().take_while(|b| **b == 0).count();
        if zeros > 3 {
            write!(text, "({zeros})").unwrap();
            i += zeros;
        } else {
            write!(text, "{:02x}", bytes[i]).unwrap();
            i += 1;
        }
    }
    text
}

fn unpack(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix('(') {
            let (count, tail) = tail.split_once(')').unwrap();
            bytes.resize(bytes.len() + count.parse::<usize>().unwrap(), 0);
            rest = tail;
        } else {
            bytes.push(u8::from_str_radix(&rest[..2], 16).unwrap());
            rest = &rest[2..];
        }
    }
    bytes
}

fn hash(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex()[..20].to_string()
}

/// Every component of the wall as it is written after a load, in the order of its keys.
fn components(wall: &Wall) -> Value {
    let (project, _) = wall.build();
    let mut out = Map::new();
    macro_rules! write {
        ($data:expr, $name:literal, $kind:ty) => {
            let mut value: $kind = match $data.get(concat!("destruction.", $name)) {
                Some(raw) => serde_json::from_value(raw.clone()).unwrap(),
                None => Default::default(),
            };
            value.normalize();
            out.insert(
                $name.into(),
                json!(hash(serde_json::to_string(&value).unwrap().as_bytes())),
            );
        };
    }
    let data = &project.scene.entities[0].components.plugin_data;
    write!(data, "Collection", CollectionComponent);
    write!(data, "Links", LinksComponent);
    write!(data, "Dispatch", DispatchComponent);
    write!(data, "Scheduled", ScheduledComponent);
    write!(data, "History", HistoryComponent);
    write!(data, "ContactTail", ContactTailComponent);
    write!(data, "FragmentPolicy", FragmentPolicyComponent);
    write!(data, "Debris", DebrisComponent);
    let node = &project
        .scene
        .entities
        .last()
        .unwrap()
        .components
        .plugin_data["destruction.Node"];
    let node: NodeComponent = serde_json::from_value(node.clone()).unwrap();
    out.insert("Node".into(), json!(serde_json::to_string(&node).unwrap()));
    Value::Object(out)
}

/// Every query a script can make, as text.
fn answers(rig: &Rig, n: usize) -> String {
    let sequence = rig.ask("signal", json!({}))["sequence"].as_u64().unwrap();
    let rows = [
        rig.ask("handoff", json!({})),
        rig.ask("signal", json!({})),
        rig.ask("inspect", json!({})),
        rig.ask("inspect", json!({"group": set([n - 1, n - 2], n)})),
        rig.ask("connection", json!({"bond": Wall::bond(1)})),
        rig.ask("connection", json!({"bond": 3})),
        rig.ask(
            "select",
            json!({"shape": 1, "extent": [0.8, 0, 0], "point": [0, 1, 0], "falloff": 0.5}),
        ),
        rig.ask("select", json!({"group": set([n - 1], n), "world": true})),
        rig.ask("field", json!({"field": 2})),
        rig.ask("clearance", json!({"group": set([n - 1], n)})),
        rig.ask("support", json!({"part": Wall::part(n - 1)})),
        rig.ask(
            "emission",
            json!({"material": STONE, "bond": Wall::bond(0)}),
        ),
        rig.ask("bursts", json!({})),
        rig.ask("landings", json!({"sequence": sequence})),
        rig.ask("event", json!({"sequence": sequence})),
        rig.ask("events", json!({"after": sequence.saturating_sub(20)})),
        rig.ask(
            "ownerMotion",
            json!({"source": format!("wall.piece{}", n - 1)}),
        ),
    ];
    rows.map(|row| row.to_string()).join("\n")
}

/// Break, load, weaken, cancel, push, block, abort and restore a wall. Returns what to compare.
fn play(wall: &Wall) -> Value {
    let n = wall.parts();
    let top = n - wall.cols;
    let mut rig = wall.rig();
    let mut out = vec![];
    let mut replies = vec![];
    let mut kept = String::new();
    for tick in 1..=260u32 {
        rig.begin();
        let mut send = |method: &str, args: Value| {
            let reply = rig.send(method, args);
            replies.push(format!("{tick} {method} {reply}"));
        };
        match tick {
            2 => send(
                "apply",
                json!({"request": 1, "amount": 0.4, "shape": 1, "point": [0, 1.0, 0], "extent": [0.9, 0, 0], "falloff": 0.3, "cause": 5}),
            ),
            4 => send(
                "apply",
                json!({"request": 2, "amount": 0.5, "group": set([top], n), "delay": 3, "duration": 6, "cause": 77}),
            ),
            5 => {
                send(
                    "apply",
                    json!({"request": 3, "amount": 0.1, "delay": 2, "duration": 100, "mode": 2}),
                );
                send(
                    "apply",
                    json!({"request": 3, "amount": 0.1, "delay": 2, "duration": 100, "mode": 2}),
                );
                send("apply", json!({"request": 3, "amount": 0.2}));
            }
            8 => send("cancel", json!({"request": 4, "field": 3})),
            20 => send(
                "detach",
                json!({"request": 5, "group": set([n - 1], n), "cause": 9}),
            ),
            22 => send(
                "impulse",
                json!({"request": 6, "group": set([n - 1], n), "point": wall.at(n - 1), "vector": [30, 10, 5]}),
            ),
            24 => send(
                "impulse",
                json!({"request": 7, "group": set([0], n), "vector": [1, 0, 0]}),
            ),
            40 => send(
                "detach",
                json!({"request": 7, "group": set(top..n, n), "cause": 12}),
            ),
            41 => send("restore", json!({"request": 8, "group": set([n - 1], n)})),
            60 => send("detach", json!({"request": 8, "bond": Wall::bond(3)})),
            62 => send(
                "anchor",
                json!({"request": 9, "group": set([wall.cols], n)}),
            ),
            64 => send(
                "anchor",
                json!({"request": 10, "group": set([wall.cols], n), "release": true}),
            ),
            66 => send("connect", json!({"request": 11, "bond": Wall::bond(3)})),
            70 => send(
                "cue",
                json!({"request": 1, "material": STONE, "point": [1, 2, 0]}),
            ),
            90 => send(
                "retire",
                json!({"request": 2, "shape": 1, "point": [1, 1, 0], "extent": [3, 0, 0]}),
            ),
            // No body was made for these two together.
            120 => send(
                "detach",
                json!({"request": 12, "group": set([wall.cols, wall.cols + 1], n)}),
            ),
            150 => send("restore", json!({"request": 12, "group": 0})),
            151 => send(
                "detach",
                json!({"request": 12, "group": set([top + 1], n), "cause": 4}),
            ),
            200 => send(
                "apply",
                json!({"request": 13, "mode": 3, "shape": 2, "point": [0, 0.75, 0], "extent": [0.8, 0.3, 1]}),
            ),
            _ => {}
        }
        rig.finish().unwrap_or_else(|e| panic!("tick {tick}: {e}"));
        let bytes = rig.state.snapshot();
        if tick % 10 == 1 {
            out.push(json!([
                tick,
                hash(&bytes),
                hash(answers(&rig, n).as_bytes())
            ]));
        }
        if tick == 43 {
            kept = pack(&bytes);
        }
    }
    let state = rig
        .state
        .as_any()
        .downcast_ref::<DestructionState>()
        .unwrap();
    let topology = state.collections["wall"].dispatch.topology;
    assert!(
        topology > 5 && rig.swaps > 5,
        "{topology} changes and {} swaps",
        rig.swaps
    );
    json!({"components": components(wall), "ticks": out, "replies": replies, "saved": kept})
}

fn walls() -> Vec<(&'static str, Wall)> {
    let sets = |cols: usize, rows: usize| -> Vec<Vec<usize>> {
        let n = cols * rows;
        let top = n - cols;
        // Loose runs of the top row, and everything above the lowest row.
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for a in top..n {
            for b in a + 1..n {
                groups.push((a..=b).collect());
            }
        }
        groups.push((cols..n).collect());
        groups
    };
    let small = Wall {
        groups: sets(3, 3),
        braced: false,
        ..Wall::new(3, 3)
    };
    let full = Wall {
        groups: sets(8, 4),
        rate: 5,
        ..Wall::new(8, 4)
    };
    vec![("small", small), ("full", full)]
}

#[test]
fn small_assemblies_keep_their_bytes() {
    let mut fresh = Map::new();
    for (name, wall) in walls() {
        fresh.insert(name.into(), play(&wall));
    }
    if let Ok(path) = std::env::var("DESTRUCTION_GOLDEN") {
        std::fs::write(path, serde_json::to_string_pretty(&fresh).unwrap()).unwrap();
        return;
    }
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    for (name, _) in walls() {
        let (new, old) = (&fresh[name], &golden[name]);
        assert_eq!(
            new["components"], old["components"],
            "{name}: component JSON"
        );
        assert_eq!(new["replies"], old["replies"], "{name}: command replies");
        for (new, old) in new["ticks"]
            .as_array()
            .unwrap()
            .iter()
            .zip(old["ticks"].as_array().unwrap())
        {
            assert_eq!(new, old, "{name}: tick, snapshot and answers");
        }
        assert_eq!(new["saved"], old["saved"], "{name}: snapshot at tick 43");
    }
}

#[test]
fn an_old_save_still_loads() {
    let saves: Value = serde_json::from_str(OLD_SAVES).unwrap();
    for (name, _) in walls() {
        let saved = unpack(saves[name].as_str().unwrap());
        assert_eq!(&saved[..8], b"PEDE\x01\0\0\0");
        let mut state = DestructionState::default();
        state.restore(&saved).unwrap();
        assert_eq!(state.collections["wall"].collection.revision, REVISION);
        assert_eq!(state.snapshot(), saved, "{name}");
    }
}
