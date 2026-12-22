//! Holes and painted layers as the rest of the simulation meets them.
use crate::{
    Body, BodyKind, Physics, Shape, Terrain,
    navigation::walk::{Config, Mesh},
    physics::{PhysicsQuery, QueryFilter},
};
use serde_json::{Value, json};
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
fn ball(p: &mut Physics, id: &str, at: [f32; 3]) {
    let shape = Shape::Sphere { radius: 0.4 };
    p.insert(id, &Body { shape, ..Default::default() }, at, UNIT).unwrap();
}
fn down(t: &Terrain, p: &Physics, x: f32, z: f32) -> usize {
    let filter = QueryFilter::default();
    p.query(t, &PhysicsQuery::Ray { origin: [x, 5., z], direction: [0., -1., 0.], distance: 50., filter }).unwrap().len()
}
#[test]
fn bodies_and_rays_pass_through_a_hole_and_stop_beside_it() {
    let t = slotted(false);
    let mut p = Physics::default();
    ball(&mut p, "falls", [0., 2., 0.]);
    ball(&mut p, "rests", [5., 2., 0.]);
    for _ in 0..180 {
        p.step(&t, -1000.).unwrap();
    }
    let height = |id: &str| p.pose(id).unwrap().translation[1];
    assert!(height("falls") < -10., "{}", height("falls"));
    assert!((height("rests") - 0.4).abs() < 0.05, "{}", height("rests"));
    assert_eq!((down(&t, &p, 1., -1.), down(&t, &p, 8., 3.)), (0, 1));
}
#[test]
fn a_ray_from_below_a_hole_reaches_the_sky_and_one_beside_it_does_not() {
    let t = slotted(false);
    let p = Physics::default();
    let up = |x: f32| {
        let filter = QueryFilter::default();
        p.query(&t, &PhysicsQuery::Ray { origin: [x, -3., 0.], direction: [0., 1., 0.], distance: 50., filter }).unwrap().len()
    };
    assert_eq!((up(0.), up(6.)), (0, 1));
}
fn walker() -> Physics {
    let mut p = Physics::default();
    let shape = Shape::Capsule { radius: 0.3, half_height: 0.6 };
    p.insert("walker", &Body { kind: BodyKind::Kinematic, shape, ..Default::default() }, [-5.25, 0.9, 0.25], UNIT).unwrap();
    p
}
fn route(t: &Terrain) -> Value {
    let p = walker();
    let config: Config = parse(json!({"bounds":[-7,-4,7,6]}));
    let mesh = Mesh::bake(&config, t, -1000., &p).unwrap();
    mesh.route(t, &p, &parse(json!({"actor":"walker","to":[5.25,0,0.25]})), 8192).unwrap()
}
#[test]
fn routes_go_around_a_hole_or_report_none() {
    let around = route(&slotted(true));
    assert_eq!(around["reachable"], json!(true), "{around}");
    let far = around["path"].as_array().unwrap().iter().any(|p| p[2].as_f64().unwrap() > 1.);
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
