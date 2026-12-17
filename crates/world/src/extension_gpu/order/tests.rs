use super::*;
use serde_json::{Value, json};

fn graph(list: &[(&str, &str)], edges: Value) -> Graph {
    let mut data = json!({
        "abi":1,
        "budget":{"bytes":400,"vertices":0,"invocations":0},
        "passes":list.iter().map(|(id,stage)|json!({"id":id,"stage":stage})).collect::<Vec<_>>(),
    });
    if !edges.is_null() {
        data["order"] = json!({"version":1,"edges":edges});
    }
    serde_json::from_value(data).unwrap()
}

#[test]
fn legacy_keeps_original_package_and_declaration_order() {
    let a = graph(&[("surface", "draw"), ("composite", "post")], Value::Null);
    let b = graph(&[("seed", "init"), ("go", "compute")], Value::Null);
    assert!(serde_json::to_value(&a).unwrap().get("order").is_none());
    let order = resolve_set(Map::from([("z", Some(&b)), ("a", Some(&a))])).unwrap();
    assert_eq!(order.mode, "package");
    assert_eq!(order.passes, ["a.surface", "a.composite", "z.seed", "z.go"]);
}

#[test]
fn dotted_peers_families_and_interleaved_raster() {
    let a = graph(
        &[("first", "draw"), ("last", "post")],
        json!([
            {"pass":"first","before":"mid.layer.mix"},
            {"pass":"last","after":"mid.layer.mix"}
        ]),
    );
    let m = graph(
        &[("seed", "init"), ("blur", "compute"), ("mix", "post")],
        Value::Null,
    );
    let z = graph(
        &[
            ("reset", "init"),
            ("emit", "particle"),
            ("sample", "update"),
        ],
        Value::Null,
    );
    let order = resolve_set(Map::from([
        ("z", Some(&z)),
        ("mid.layer", Some(&m)),
        ("a", Some(&a)),
    ]))
    .unwrap();
    assert_eq!(order.mode, "ordered");
    assert_eq!(
        order.passes,
        [
            "mid.layer.seed",
            "z.reset",
            "mid.layer.blur",
            "z.emit",
            "z.sample",
            "a.first",
            "mid.layer.mix",
            "a.last"
        ]
    );
    assert_eq!(&order.slots[5..], &[(0, 0), (1, 2), (0, 1)]);
}

#[test]
fn optional_means_absent_owner_only() {
    let mut a = graph(
        &[("consume", "draw")],
        json!([
            {"pass":"consume","after":"z.shine","optional":true}
        ]),
    );
    let z = graph(&[("shine", "draw")], Value::Null);
    let wrong = graph(&[("other", "draw")], Value::Null);
    let lone = resolve_set(Map::from([("a", Some(&a))])).unwrap();
    assert!(!lone.edges[0].active);
    assert_eq!(lone.passes, ["a.consume"]);
    let active = resolve_set(Map::from([("a", Some(&a)), ("z", Some(&z))])).unwrap();
    assert!(active.edges[0].active);
    assert_eq!(active.passes, ["z.shine", "a.consume"]);
    for peer in [None, Some(&wrong)] {
        let msg = resolve_set(Map::from([("a", Some(&a)), ("z", peer)])).unwrap_err();
        assert!(msg.contains("does not expose"), "{msg}");
    }
    a.order.as_mut().unwrap().edges[0].optional = false;
    assert!(
        resolve_set(Map::from([("a", Some(&a))]))
            .unwrap_err()
            .contains("missing required")
    );
}

#[test]
fn cycles_include_implicit_edges_and_exclude_unrelated_passes() {
    let a = graph(
        &[("ready", "draw"), ("first", "draw"), ("last", "post")],
        json!([
            {"pass":"first","after":"b.mix"}
        ]),
    );
    let b = graph(&[("mix", "draw")], json!([{"pass":"mix","after":"a.last"}]));
    let failure = resolve_set(Map::from([("a", Some(&a)), ("b", Some(&b))])).unwrap_err();
    assert_eq!(
        failure,
        "GPU pass order cycle: a.first -> a.last -> b.mix -> a.first"
    );
}

#[test]
fn invalid_edges_are_not_silently_ignored() {
    let input = json!({"pass":"mix","after":"other.input"});
    for edges in [
        json!([{"pass":"mix"}]),
        json!([{"pass":"missing","after":"peer.item"}]),
        json!([{"pass":"mix","after":"target","optional":true}]),
        json!([{"pass":"mix","before":"x.input","after":"y.output"}]),
        json!([input, input]),
        json!(vec![input; MAX_EDGES + 1]),
    ] {
        assert!(validate(&graph(&[("mix", "draw")], edges)).is_err());
    }
    let mut local = graph(&[("mix", "draw")], json!([{"pass":"mix","before":"a.mix"}]));
    assert!(
        resolve_set(Map::from([("a", Some(&local))]))
            .unwrap_err()
            .contains("within a single plugin")
    );
    local.order.as_mut().unwrap().version = 2;
    assert!(validate(&local).is_err());
    let z = graph(
        &[("startup", "init")],
        json!([{"pass":"startup","after":"peer.out"}]),
    );
    let p = graph(&[("out", "update")], Value::Null);
    assert!(
        resolve_set(Map::from([("z", Some(&z)), ("peer", Some(&p))]))
            .unwrap_err()
            .contains("stage barrier")
    );
}

#[test]
fn an_isolated_cpu_probe_never_replaces_full_peer_validation() {
    let graph = graph(
        &[("present", "post")],
        json!([{"pass":"present","after":"peer.draw"}]),
    );
    let mut copy = graph.clone();
    isolate_probe("owner", &mut copy).unwrap();
    assert!(copy.order.is_none());
    assert!(graph.order.is_some());
    assert!(
        resolve_set(Map::from([("owner", Some(&graph))]))
            .unwrap_err()
            .contains("missing required")
    );
    assert!(isolate_probe("peer", &mut graph.clone()).is_err());
}

#[test]
fn all_timestamp_slots_are_addressable() {
    let ids: Vec<_> = (0..64).map(|v| format!("p{v}")).collect();
    let list: Vec<_> = ids.iter().map(|id| (id.as_str(), "draw")).collect();
    let a = graph(&list, json!([{"pass":"p0","after":"z.p63"}]));
    let b = graph(&list, Value::Null);
    let full = resolve_set(Map::from([("z", Some(&b)), ("a", Some(&a))])).unwrap();
    assert_eq!(full.slots.len(), TOTAL_PASSES);
    assert_eq!(full.slots[63], (1, 63));
    assert_eq!(full.slots[64], (0, 0));
    assert!(
        resolve_set(Map::from([
            ("a", Some(&a)),
            ("b", Some(&b)),
            ("z", Some(&b))
        ]))
        .is_err()
    );
}
