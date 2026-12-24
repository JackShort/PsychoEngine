//! Placed models on uneven ground, on 3D terrain and in worlds with levels.
use super::{drive_tests::{Seen, hill, watch}, tests::Lab};
use engine::error::Args;
use glam::DVec3;
use serde_json::{Value, json};

const CAB: &str = r#"const box_ = part("body", box(1, 1, 0.5).on([0, 0, 0]))
part("door", box(0.98, 0.9, 0.02).at([0, 0.5, -0.27]), { parent: box_, joint: hinge({ axis: "y", at: [-0.49, 0.5, -0.27], limits: [0, 90], physics: { maxTorque: 50 } }) })"#;
/// The hinge, from the middle of the cabinet's floor.
const HINGE: DVec3 = DVec3::new(-0.49, 0.5, -0.27);

fn place(lab: &Lab, source: &str, place: Value) -> Value {
    lab.build(json!({"id":"cab","source":source,"views":[],"quality":"draft","place":place})).unwrap()
}
fn edit(lab: &Lab, ops: Value) {
    lab.put("scene.patch", json!({"base":lab.head(),"ops":ops})).unwrap();
}
/// Where the game has an entity after so many ticks.
struct Game<'a> {
    lab: &'a Lab,
    run: String,
    tick: u64,
}
impl<'a> Game<'a> {
    fn new(lab: &'a Lab) -> Self {
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        Self { lab, run, tick: 0 }
    }
    fn hold(&mut self, input: Value) {
        self.lab.put("run.input", json!({"run":self.run,"expectedTick":self.tick,"command":{"id":format!("k{}", self.tick),"action":"input","input":input}})).unwrap();
    }
    fn step(&mut self, ticks: u64) {
        for n in std::iter::repeat_n(60, (ticks / 60) as usize).chain([ticks % 60]).filter(|n| *n > 0) {
            let went = self.lab.put("run.step", json!({"run":self.run,"ticks":n,"expectedTick":self.tick})).unwrap();
            assert!(went.get("failure").is_none(), "{went}");
            self.tick += n;
        }
    }
    fn see(&self, ids: &[&str]) -> Vec<Seen> {
        watch(self.lab, &self.run, ids, self.tick, 1).remove(0)
    }
    fn at(&self, id: &str) -> DVec3 {
        self.see(&[id])[0].at
    }
    /// One body of the model as the other sees it.
    fn within(&self, body: &str, id: &str) -> DVec3 {
        let seen = self.see(&[body, id]);
        within(seen[0], seen[1])
    }
}
fn within(body: Seen, other: Seen) -> DVec3 {
    body.turn.inverse() * (other.at - body.at)
}

#[test]
fn a_model_on_a_slope_stays_in_one_piece() {
    let lab = Lab::new();
    edit(&lab, json!([hill()]));
    // The door hangs down the slope, and up the slope from the cabinet.
    for (at, turn) in [([16.8, 0., 1.], -90), ([10., 0.5, -4.], 30)] {
        for fixed in [true, false] {
            place(&lab, CAB, json!({"as":"cab1","at":at,"turn":turn,"fixed":fixed}));
            let mut game = Game::new(&lab);
            let ground = f64::from(lab.project().game.terrain().height(at[0] as f32, at[2] as f32));
            let first = game.at("cab1");
            assert!((first - DVec3::new(at[0], ground + at[1], at[2])).length() < 0.002, "{first}");
            assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.002, "{}", game.within("cab1", "cab1.door"));
            game.step(120);
            assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.01, "{at:?} {fixed} {}", game.within("cab1", "cab1.door"));
            if fixed {
                assert_eq!(game.at("cab1"), first);
            }
        }
    }
}

#[test]
fn a_model_stands_on_the_terrain_of_the_plugin_and_not_on_the_flat_below_it() {
    let lab = Lab::new();
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"void","water":"dry"}}]));
    lab.put("terrain.build", json!({"base":lab.head(),"spec":{"id":"hills","seed":17,"bounds":{"min":[-32, -32],"max":[32, 32],"minY":-20,"maxY":60},
        "partitionSize":32,"resolution":"draft","modifiers":[{"kind":"landform","primitive":"fbm","amplitude":6,"wavelength":60,"octaves":2,"offsetY":8},
            {"kind":"arch","id":"arch","start":[-14, 6, -20],"end":[14, 6, -20],"rise":12,"thickness":3,"width":6}]}})).unwrap();
    let floors = |x: f32, z: f32| -> Vec<f64> {
        world::terrain_surface::sample_column(&lab.project(), x, z).iter().filter(|s| s.normal[1] > 0.).map(|s| f64::from(s.point[1])).collect()
    };
    let top = floors(6., 9.)[0];
    assert!(top.abs() > 2., "this ground is level, so it proves nothing: {top}");
    place(&lab, CAB, json!({"as":"cab1","at":[6, 0, 9],"fixed":true}));
    let mut game = Game::new(&lab);
    assert!((game.at("cab1").y - top).abs() < 0.01, "{} {top}", game.at("cab1"));
    game.step(120);
    assert!((game.at("cab1").y - top).abs() < 0.01 && game.within("cab1", "cab1.door").distance(HINGE) < 0.01, "{}", game.at("cab1"));
    // Placed again without a place, it stays.
    place(&lab, CAB, json!({"as":"cab1"}));
    assert!((Game::new(&lab).at("cab1").y - top).abs() < 0.01, "{} {top}", Game::new(&lab).at("cab1"));

    // On the arch, and under it.
    let both = floors(0., -20.);
    assert!(both.len() == 2 && both[1] - both[0] > 4., "{both:?}");
    let told = place(&lab, CAB, json!({"as":"cab1","at":[0, 0, -20]}));
    let lower = format!("give {:.2} as the height", both[0] - both[1]);
    assert!(told["notices"].to_string().contains(&lower), "{lower}: {}", told["notices"]);
    assert!((Game::new(&lab).at("cab1").y - both[1]).abs() < 0.01);
    place(&lab, CAB, json!({"as":"cab1","at":[0, both[0] - both[1], -20]}));
    assert!((Game::new(&lab).at("cab1").y - both[0]).abs() < 0.01);

    // A car comes to rest where it was put.
    lab.build(json!({"id":"pickup","source":include_str!("../recipes/pickup.psy"),"views":[],"quality":"draft",
        "place":{"as":"truck","at":[-8, 0, 12],"turn":40,"drive":true}})).unwrap();
    let mut game = Game::new(&lab);
    let first = game.see(&["truck"])[0];
    assert!(first.up() < 0.9999, "level ground proves nothing: {}", first.up());
    game.step(180);
    let last = game.see(&["truck"])[0];
    assert!(last.at.distance(first.at) < 0.2 && (last.up() - first.up()).abs() < 0.02, "{} {} {} {}", first.at, last.at, first.up(), last.up());
}

/// Cells of 32 m with hills of their own, that load around the camera.
fn streamed(lab: &Lab) {
    let camera = lab.project().scene.entities.iter().find(|e| e.components.camera.is_some()).unwrap().id.clone();
    edit(lab, json!([{"op":"terrain.configure","value":{"form":"flat","water":"dry"}},
        {"op":"level.configure","value":{"version":1,"initial":"start","shared":[camera],"scenes":{"start":{}},
            "cells":{"size":32,"origins":{"start":[0, 0, 0]},"terrain":{"segments":16,"seed":9,"relief":1.2,"ridges":8},
                "stream":{"extent":{"min":[-8, 0, -8],"max":[8, 0, 8]},"assign":true}}}}]));
}

#[test]
fn a_model_with_joints_stands_in_a_streamed_world() {
    let lab = Lab::new();
    streamed(&lab);
    // Across the edge of a cell.
    let told = place(&lab, CAB, json!({"as":"cab1","at":[15.8, 0, 6],"turn":-90}));
    assert!(told["notices"].to_string().contains("levels.shared"), "{}", told["notices"]);
    let mut game = Game::new(&lab);
    let first = game.at("cab1");
    assert!(first.y.abs() > 0.05, "this ground is level, so it proves nothing: {first}");
    assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.002, "{}", game.within("cab1", "cab1.door"));
    game.step(120);
    assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.01, "{}", game.within("cab1", "cab1.door"));
    assert_eq!(game.at("cab1"), first);

    // Placing it again adds nothing, and a door that is gone leaves the list.
    let shared = || lab.project().game.play.as_ref().unwrap().levels.as_ref().unwrap().shared.clone();
    let before = shared();
    place(&lab, CAB, json!({"as":"cab1"}));
    assert_eq!(shared(), before);
    place(&lab, &CAB.replace("\"door\"", "\"gate\""), json!({"as":"cab1"}));
    assert!(shared().contains(&"cab1.gate".to_owned()) && !shared().contains(&"cab1.door".to_owned()), "{:?}", shared());
}

#[test]
fn a_model_in_another_level_stands_on_the_ground_of_that_level() {
    let lab = Lab::new();
    edit(&lab, json!([{"op":"terrain.configure","value":{"form":"flat"}}]));
    place(&lab, CAB.lines().next().unwrap(), json!({"as":"cab1","at":[3, 0, 2]}));
    let camera = lab.project().scene.entities.iter().find(|e| e.components.camera.is_some()).unwrap().id.clone();
    let hills = json!({"form":"hills","seed":4,"relief":6,"wavelength":24});
    edit(&lab, json!([{"op":"level.configure","value":{"version":1,"initial":"vault","shared":[camera],
        "scenes":{"shore":{},"vault":{"roots":["cab1"],"terrain":hills}}}}]));
    // The door is new, and comes to the level where the cabinet is.
    place(&lab, CAB, json!({"as":"cab1"}));
    let mut game = Game::new(&lab);
    assert!(game.at("cab1").y.abs() > 0.02, "{}", game.at("cab1"));
    assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.002, "{}", game.within("cab1", "cab1.door"));
    game.step(60);
    assert!(game.within("cab1", "cab1.door").distance(HINGE) < 0.01, "{}", game.within("cab1", "cab1.door"));
}

#[test]
fn a_car_drives_through_a_streamed_world() {
    let lab = Lab::new();
    streamed(&lab);
    let source = include_str!("../recipes/pickup.psy");
    lab.build(json!({"id":"pickup","source":source,"views":[],"quality":"draft","place":{"as":"truck","drive":true}})).unwrap();
    let mut game = Game::new(&lab);
    game.step(120);
    game.hold(json!({"moveY":0.5}));
    game.step(900);
    // A quarter of a second at a time, in which it never comes as far as half a cell.
    let seen = watch(&lab, &game.run, &["truck", "truck.wheel_rear_left", "truck.door_left"], 120, 15);
    assert_eq!(seen.len(), 61);
    assert!(seen[0][0].up() > 0.9 && seen[0][0].at.length() < 3., "{}", seen[0][0].at);
    let (mut far, mut moved) = (0., 0);
    for pair in seen.windows(2) {
        let (last, truck) = (pair[0][0].at, pair[1][0]);
        assert!(truck.up() > 0.6, "it fell over at {}", truck.at);
        // The frame moves by whole cells and takes everything along.
        let jump = ((truck.at - last) / 32.).round() * 32.;
        moved += usize::from(jump != DVec3::ZERO);
        let went = (truck.at - last - jump).length();
        assert!(went < 12., "{last} {}", truck.at);
        far += went;
        for part in &pair[1][1..] {
            assert!(within(truck, *part).length() < 2.2, "a part stayed behind: {}", within(truck, *part));
        }
    }
    println!("{far} m, and the frame moved {moved} times");
    assert!(far > 70. && moved > 0, "{far} {moved}");
}
