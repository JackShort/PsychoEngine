//! What the joints of a placed model do once physics runs.
use super::tests::Lab;
use engine::error::Args;
use serde_json::{Value, json};
use std::f64::consts::TAU;

struct Game<'a> {
    lab: &'a Lab,
    run: String,
    tick: u64,
}
impl<'a> Game<'a> {
    /// Build and place a model as `m` on flat ground, and start `script`, which
    /// is made from what the build returned.
    fn new(lab: &'a Lab, source: &str, script: impl Fn(&Value) -> String) -> (Self, Value) {
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"terrain.configure","value":{"form":"flat"}}]})).unwrap();
        let built = lab.build(json!({"id":"model","source":source,"views":[],"quality":"draft","place":{"as":"m"}})).unwrap();
        println!("{}\n{}", built["placed"]["bodies"], built["notices"]);
        lab.put("scene.patch", json!({"base":lab.head(),"ops":[{"op":"script.set","id":"game","source":script(&built)}]})).unwrap();
        let run = lab.put("run.start", json!({"seat":0})).unwrap().text("run").unwrap().to_owned();
        (Self { lab, run, tick: 0 }, built)
    }
    fn step(&mut self, ticks: u64) {
        let out = self.lab.put("run.step", json!({"run":self.run,"ticks":ticks,"expectedTick":self.tick})).unwrap();
        self.tick += ticks;
        assert_eq!(out["tick"], self.tick, "{out}");
    }
    fn at(&self, id: &str) -> [f64; 3] {
        serde_json::from_value(self.read(id, "translation")).unwrap()
    }
    fn read(&self, id: &str, field: &str) -> Value {
        self.lab.call("play.actors", json!({"run":self.run,"id":id,"fields":[field]})).unwrap()["rows"][0][field].clone()
    }
    /// How far the body's own Y leans from upright, in degrees.
    fn lean(&self, id: &str) -> f64 {
        let q: [f64; 4] = serde_json::from_value(self.read(id, "rotation")).unwrap();
        (1. - 2. * (q[0] * q[0] + q[2] * q[2])).clamp(-1., 1.).acos().to_degrees()
    }
}
/// A script that pushes: `actors` is a JavaScript object, read each tick.
fn push(actors: &str) -> String {
    format!("function step(f) {{\n  return {{ state: null, actors: {{ m: {{}}, ...({actors}) }} }}\n}}\nreturn {{step}}")
}

const JAR: &str = r#"
const steel = material("steel")
const jar = part("jar", cylinder(0.1, 0.4).on([0, 0, 0]), { material: steel })
part("cap", tube(0.13, 0.02, 0.1).move([0, 0.4, 0]).add(cylinder(0.13, 0.02).move([0, 0.46, 0])), { parent: jar, touches: [jar], material: steel, joint: screw({ axis: "y", at: jar.at("top"), pitch: 0.02, limits: [0, 1440] }) })
"#;

/// Four turns of 20 mm lift the cap by 80 mm, and there it stops.
#[test]
fn a_screw_turns_and_climbs_together_and_stops_at_its_limits() {
    let lab = Lab::new();
    let turning = |built: &Value| built["placed"]["script"].as_str().unwrap().replace("turnScrews(f, f.state)", "turnScrews(f, f.state, { \"m.cap\": f.tick <= 60 ? 6 : f.tick <= 120 ? 0 : f.tick <= 480 ? 6 : -6 })");
    let (mut game, built) = Game::new(&lab, JAR, turning);
    assert!(built["notices"].to_string().contains("turnScrews"), "{built}");
    let start = game.at("m.cap")[1];
    // How far it climbed, and how far its turn says that it should have.
    let mut climbed = |ticks| {
        game.step(ticks);
        let q: [f64; 4] = serde_json::from_value(game.read("m.cap", "rotation")).unwrap();
        (game.at("m.cap")[1] - start, (2. * q[1].atan2(q[3])).rem_euclid(TAU) / TAU * 0.02)
    };
    // A tick at six radians a second is 0.3 mm.
    let ((one, due), (rest, settled), (later, same), (top, _)) = (climbed(60), climbed(30), climbed(30), climbed(360));
    println!("{one} {due}, {rest} {settled}, {later} {same}, {top}");
    assert!(one > 0.015 && (one - due).abs() < 0.0005, "{one} {due}");
    // Its weight sags the joints by a sixth of a millimetre.
    assert!((rest - settled).abs() < 3e-4 && (later - rest).abs() < 1e-4 && (same - settled).abs() < 1e-4, "it stays where it was left");
    assert!((top - 0.08).abs() < 0.0005, "{top}");
    let down = climbed(420).0;
    assert!(down.abs() < 0.001, "{down}");
    let side = game.at("m.cap");
    assert!(side[0].abs() < 1e-3 && side[2].abs() < 1e-3 && game.lean("m.cap") < 0.5, "{side:?}");
}

/// A pose, a clip and the limits of a ball agree: as far one way as the other.
#[test]
fn a_ball_can_be_posed_both_ways_and_no_further_unnoticed() {
    let lab = Lab::new();
    let source = "const base = part(\"base\", box(1, 0.1, 1).on([0, 0, 0]))\npart(\"pad\", box(0.5, 0.05, 0.5).move([0, 0.6, 0]).add(cylinder(0.03, 0.5).move([0, 0.35, 0])), { parent: base, touches: [base], joint: ball({ at: [0, 0.1, 0], lean: 6 }) })\nclip(\"rock\", { loop: true, tracks: { pad: [[0, -6], [0.5, 6], [1, -6]] } })";
    let built = lab.build(json!({"id":"pad","source":source,"views":[]})).unwrap();
    assert!(built["notices"].is_null() && !built["report"].to_string().contains("clip_past_limits"), "{built}");
    let ask = |x: f64| lab.look(json!({"id":"pad","poses":[{"pad":x}]}));
    assert!(ask(-6.)["notices"].is_null() && ask(6.)["notices"].is_null());
    assert!(ask(-8.)["notices"][0].as_str().unwrap().contains("`pad` at -8 (-6 to 6)"), "{}", ask(-8.));
}

/// The same recipe as a spin leaves nothing of the screw's script behind.
#[test]
fn a_screw_that_becomes_a_spin_loses_its_slide() {
    let lab = Lab::new();
    let ids = || -> Vec<String> { lab.project().scene.entities.iter().map(|e| e.id.clone()).filter(|id| id.starts_with('m')).collect() };
    lab.build(json!({"id":"model","source":JAR,"views":[],"quality":"draft","place":{"as":"m"}})).unwrap();
    assert_eq!(ids().len(), 3, "{:?}", ids());
    let spin = JAR.replace("pitch: 0.02, limits: [0, 1440] ", "").replace("screw(", "spin(");
    let built = lab.build(json!({"id":"model","source":spin,"views":[],"quality":"draft","place":{"as":"m"}})).unwrap();
    assert_eq!(ids().len(), 2, "{:?}", ids());
    assert!(built["placed"]["script"].is_null());
    assert_eq!(lab.project().game.play.unwrap().physics.joints.len(), 1);
}

/// A level drawer goes where it is pushed and stays there.
#[test]
fn a_slider_that_gravity_does_not_hold_does_not_drift() {
    let lab = Lab::new();
    let source = r#"
const steel = material("steel")
const rail = part("rail", box(1, 0.5, 0.3).on([0, 0, 0]), { material: steel })
part("tray", box(0.3, 0.04, 0.3).on(rail), { parent: rail, touches: [rail], material: steel, joint: slider({ axis: "x", at: [0, 0.52, 0], limits: [-0.35, 0.35] }) })
"#;
    // Ten ticks of a push, then nobody touches it.
    let (mut game, _) = Game::new(&lab, source, |_| push("f.tick < 10 ? { \"m.tray\": { force: [250, 0, 0] } } : {}"));
    game.step(40);
    let left = game.at("m.tray")[0];
    game.step(240);
    let later = game.at("m.tray")[0];
    println!("{left} {later}");
    assert!(left > 0.005 && left < 0.3, "{left}");
    assert!((later - left).abs() < 0.002, "{left} {later}");
}

/// The ring has no collider, and a cap ten times as heavy spins on it.
#[test]
fn a_heavy_part_on_one_without_a_collider_stays_upright() {
    let lab = Lab::new();
    let source = r#"
const steel = material("steel")
const post = part("post", box(0.2, 0.6, 0.2).on([0, 0, 0]), { material: steel })
const ring = part("ring", tube(0.12, 0.02, 0.02, { axis: "x" }).move([0.2, 0.5, 0]), { parent: post, touches: [post], material: steel, collider: "none", joint: slider({ axis: "x", at: [0.1, 0.5, 0], limits: [0, 0.2] }) })
part("cap", cylinder(0.12, 0.1, { axis: "x" }).move([0.3, 0.5, 0]), { parent: ring, touches: [post, ring], material: steel, joint: spin({ axis: "x", at: [0.3, 0.5, 0] }) })
"#;
    let (mut game, _) = Game::new(&lab, source, |_| push("{ \"m.cap\": { torque: [f.tick < 60 ? 4 : 0, 0, 0] }, \"m.ring\": { force: [f.tick < 60 ? 150 : 0, 0, 0] } }"));
    let mut worst = 0f64;
    for _ in 0..20 {
        game.step(15);
        let q: [f64; 4] = serde_json::from_value(game.read("m.cap", "rotation")).unwrap();
        // Its axle is X, so what leaves X is what tumbles.
        worst = worst.max((1. - 2. * (q[1] * q[1] + q[2] * q[2])).clamp(-1., 1.).acos().to_degrees()).max(game.lean("m.ring"));
        let at = game.at("m.cap");
        assert!((at[1] - 0.5).abs() < 0.02 && at[2].abs() < 0.02, "{at:?}, tilted by {worst}");
    }
    println!("tilts by {worst}");
    assert!(worst < 1., "{worst}");
}
