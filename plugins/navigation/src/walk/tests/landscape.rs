//! Landscape hole and non-walkable painted layer routing tests (migrated from `world::landscape::world_tests`).
use serde_json::{Value, json};
use world::navigation::walk::{Config, Mesh};
use world::{Body, BodyKind, Physics, Shape, Terrain};

const UNIT: [f32; 4] = [0., 0., 0., 1.];

fn parse<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

/// Flat ground with a 4 m wide slot across the way from -X to +X. `bridge`
/// leaves ground at one end.
fn slotted(bridge: bool) -> Terrain {
    let depth = if bridge { 6. } else { 20. };
    let t: Terrain = parse(json!({"form":"flat","water":"dry","landscape":{
        "spacing":1.,"cells":64,"holes":[{"center":[0,-2],"size":[4,depth]}]}}));
    t.validate().unwrap();
    t
}

fn walker() -> Physics {
    let mut p = Physics::default();
    let shape = Shape::Capsule {
        radius: 0.3,
        half_height: 0.6,
    };
    p.insert(
        "walker",
        &Body {
            kind: BodyKind::Kinematic,
            shape,
            ..Default::default()
        },
        [-5.25, 0.9, 0.25],
        UNIT,
    )
    .unwrap();
    p
}

fn route(t: &Terrain) -> Value {
    crate::register_sim();
    let p = walker();
    let config: Config = parse(json!({"bounds":[-7,-4,7,6]}));
    let mesh = Mesh::bake(&config, t, -1000., &p).unwrap();
    mesh.route(
        t,
        &p,
        &parse(json!({"actor":"walker","to":[5.25,0,0.25]})),
        8192,
    )
    .unwrap()
}

#[test]
fn routes_go_around_a_hole_or_report_none() {
    let around = route(&slotted(true));
    assert_eq!(around["reachable"], json!(true), "{around}");
    let far = around["path"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p[2].as_f64().unwrap() > 1.);
    assert!(far, "the route must leave the slot's row: {around}");
    let none = route(&slotted(false));
    assert_ne!(none["reachable"], json!(true), "{none}");
}

#[test]
fn routes_avoid_a_layer_that_is_not_walkable() {
    let ground = |walkable: bool| -> Terrain {
        parse(json!({"form":"flat","water":"dry","surfaces":{"ground":{"material":"grass","meters":2}},"landscape":{
            "spacing":1.,"cells":64,"layers":[{"id":"lava","material":"lava","meters":2,"walkable":walkable}],
            "paint":[{"layer":"lava","points":[[0,-20],[0,20]],"radius":2,"core":0.9}]}}))
    };
    assert_eq!(route(&ground(true))["reachable"], json!(true));
    assert_ne!(route(&ground(false))["reachable"], json!(true));
}
